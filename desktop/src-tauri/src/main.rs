mod backend;
mod briefs;
mod calls;
mod history;
mod live;
mod meeting;
mod participants;
mod sales_tools;
mod screen;
mod settings;
mod transcribe;
mod update;

use std::{
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use backend::{Api, Backend, Conversation, Turn, sibling};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::{Mutex, mpsc, oneshot, watch},
};

struct Desktop {
    backend: Backend,
    call: Mutex<Option<Call>>,
    live: Mutex<Option<live::LiveCall>>,
}

struct Call {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<(), String>>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Mic,
    System,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mic => "mic",
            Self::System => "system",
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum CaptureEvent {
    Ready { source: Source },
    Pcm { source: Source, audio: String },
    Error { source: Source, message: String },
}

#[derive(Clone, Serialize)]
pub struct TurnEvent {
    conversation_id: i64,
    turn: Turn,
}

#[derive(Clone, Serialize)]
struct StatusEvent {
    source: &'static str,
    state: &'static str,
    message: Option<String>,
}

fn show_status(
    app: &AppHandle,
    source: &'static str,
    state: &'static str,
    message: Option<String>,
) {
    let _ = app.emit(
        "desktop-status",
        StatusEvent {
            source,
            state,
            message,
        },
    );
}

#[tauri::command]
async fn list_conversations(state: State<'_, Desktop>) -> Result<Vec<Conversation>, String> {
    state.backend.api.list_conversations().await
}

#[tauri::command]
async fn list_turns(conversation_id: i64, state: State<'_, Desktop>) -> Result<Vec<Turn>, String> {
    state.backend.api.list_turns(conversation_id).await
}

use settings::openai_api_key;

#[tauri::command]
async fn start_call(
    app: AppHandle,
    state: State<'_, Desktop>,
    playbook_id: Option<String>,
    brief_id: Option<i64>,
) -> Result<Conversation, String> {
    let mut active = state.call.lock().await;
    if active.as_ref().is_some_and(|call| !call.task.is_finished()) {
        return Err("A call is already running".into());
    }
    let key = openai_api_key().await?;
    let helper = sibling("clueless-audio").map_err(|_| "Couldn't locate the audio helper")?;
    if !helper.is_file() {
        return Err("The macOS audio helper is missing from this build".into());
    }
    let conversation = state.backend.api.start_conversation().await?;
    let (stop, stopped) = oneshot::channel();
    let api = state.backend.api.clone();
    let id = conversation.id;
    let coach_updates = live::start(
        &app,
        &api,
        id,
        conversation.created_at.clone(),
        live::Guide {
            playbook_id,
            brief_id,
        },
    )
    .await;
    let task = tokio::spawn(async move {
        let config = Capture {
            app,
            api,
            conversation_id: id,
            key,
            coach_updates,
        };
        let recording = config.record(helper, stopped).await;
        let finish = config.api.finish_conversation(id, recording.is_err()).await;
        if let Err(error) = recording {
            show_status(&config.app, "call", "error", Some(error));
        }
        calls::after_call(&config.app, &config.api, id);
        finish
    });
    *active = Some(Call { stop, task });
    Ok(conversation)
}

/// The floating mini window: always on top, and hidden from screen sharing unless
/// the user chose to show Clueless.
#[tauri::command]
async fn toggle_mini(app: AppHandle) -> Result<serde_json::Value, String> {
    if let Some(window) = app.get_webview_window("mini") {
        window
            .close()
            .map_err(|_| "Couldn't close the mini window")?;
        return Ok(serde_json::json!({"open": false}));
    }
    WebviewWindowBuilder::new(&app, "mini", WebviewUrl::App("index.html#mini".into()))
        .title("Clueless")
        .inner_size(380.0, 344.0)
        .min_inner_size(320.0, 300.0)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .content_protected(screen::protected())
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .build()
        .map_err(|_| "Couldn't open the mini window")?;
    Ok(serde_json::json!({"open": true}))
}

#[tauri::command]
async fn stop_call(state: State<'_, Desktop>) -> Result<(), String> {
    // Keep the guard until the old capture has drained. A new call cannot start in the interim.
    let mut active = state.call.lock().await;
    if let Some(call) = active.take() {
        let _ = call.stop.send(());
        call.task.await.map_err(|_| "Couldn't stop the call")??;
    }
    Ok(())
}

struct Capture {
    app: AppHandle,
    api: Api,
    conversation_id: i64,
    key: String,
    coach_updates: Option<watch::Sender<()>>,
}

impl Capture {
    async fn record(
        &self,
        helper: std::path::PathBuf,
        mut stopped: oneshot::Receiver<()>,
    ) -> Result<(), String> {
        let microphone_only = std::env::var("CLUELESS_MICROPHONE_ONLY").as_deref() == Ok("1");
        show_status(&self.app, "mic", "starting", None);
        let mut helper = Command::new(helper);
        if microphone_only {
            // The audio helper omits ScreenCaptureKit entirely for isolated mic tests.
            helper.arg("--microphone-only");
            if let Ok(device) = std::env::var("CLUELESS_MICROPHONE_DEVICE")
                && !device.trim().is_empty()
            {
                helper.arg("--microphone-device").arg(device);
            }
            show_status(
                &self.app,
                "system",
                "disabled",
                Some("System audio is disabled for this microphone test.".into()),
            );
        } else {
            show_status(&self.app, "system", "starting", None);
        }
        let mut helper = helper
            .env_remove("OPENAI_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Couldn't start the macOS audio helper")?;
        let stdout = helper
            .stdout
            .take()
            .ok_or("Couldn't open the audio helper output")?;
        let mut lines = BufReader::new(stdout).lines();
        let (mic_tx, mic) = mpsc::channel(96);
        let (system_tx, system) = mpsc::channel(96);
        let mut mic_tx = Some(mic_tx);
        let mut system_tx = Some(system_tx);
        let mic_ready = Arc::new(AtomicBool::new(false));
        let system_ready = Arc::new(AtomicBool::new(false));
        let mut mic = Some(mic);
        let mut system = Some(system);
        let mut workers = Vec::with_capacity(2);

        let clean_stop = loop {
            tokio::select! {
                _ = &mut stopped => break true,
                input = lines.next_line() => match input {
                    Ok(Some(line)) => {
                        if let Ok(event) = serde_json::from_str(&line) {
                            match event {
                                CaptureEvent::Ready { source } => {
                                    let (channel, ready) = match source {
                                        Source::Mic => (&mut mic, &mic_ready),
                                        Source::System => (&mut system, &system_ready),
                                    };
                                    if let Some(channel) = channel.take() {
                                        workers.push(tokio::spawn(transcribe::run(
                                            self.app.clone(), self.api.clone(), self.conversation_id,
                                            source, self.key.clone(), channel, ready.clone(), self.coach_updates.clone(),
                                        )));
                                    }
                                }
                                CaptureEvent::Error { source, message } => {
                                    let input = match source { Source::Mic => &mut mic_tx, Source::System => &mut system_tx };
                                    input.take();
                                    show_status(&self.app, source.label(), "error", Some(message));
                                }
                                CaptureEvent::Pcm { source, audio } => {
                                    let (input, ready) = match source {
                                        Source::Mic => (&mut mic_tx, &mic_ready),
                                        Source::System => (&mut system_tx, &system_ready),
                                    };
                                    // While the source is connecting, do not queue audio the user has not been
                                    // told the app can transcribe yet.
                                    if ready.load(Ordering::Acquire)
                                        && let Some(channel) = input
                                        && let Err(error) = channel.try_send(audio)
                                    {
                                        input.take();
                                        if matches!(error, mpsc::error::TrySendError::Full(_)) {
                                            show_status(&self.app, source.label(), "error", Some("Audio could not keep up with transcription. This audio source stopped.".into()));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => break false,
                }
            }
        };

        drop(helper.stdin.take());
        drop(mic_tx);
        drop(system_tx);
        if tokio::time::timeout(Duration::from_millis(800), helper.wait())
            .await
            .is_err()
        {
            let _ = helper.kill().await;
        }
        // Both source tasks drain independently. Successful finals have already committed to SQLite.
        for worker in workers {
            if worker.await.is_err() {
                return Err("A transcription worker stopped unexpectedly".into());
            }
        }
        if !clean_stop {
            return Err("The macOS audio helper stopped unexpectedly".into());
        }
        Ok(())
    }
}

fn main() {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("Couldn't initialize TLS for OpenAI transcription");
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let data = app.path().app_data_dir()?;
            let backend = Backend::start(&data).map_err(std::io::Error::other)?;
            app.manage(Desktop {
                backend,
                call: Mutex::new(None),
                live: Mutex::new(None),
            });
            app.manage(update::Ready::default());
            update::spawn(app.handle());
            screen::restore(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_conversations,
            list_turns,
            history::conversation_details,
            history::update_conversation,
            history::delete_conversation,
            history::import_legacy_history,
            participants::list_participants,
            participants::assign_salesperson,
            sales_tools::connections,
            calls::playbooks,
            briefs::list_briefs,
            briefs::match_brief,
            briefs::delete_brief,
            briefs::mcp_server_path,
            screen::screen_share,
            screen::set_screen_share,
            calls::knowledge,
            calls::save_knowledge,
            calls::todos,
            calls::run_todo,
            calls::decide_todo,
            calls::call_review,
            calls::review_call,
            calls::draft_followup,
            calls::export_call,
            live::active_call,
            live::live_state,
            live::live_action,
            settings::openai_key_status,
            settings::save_openai_key,
            settings::remove_openai_key,
            meeting::meeting_service_status,
            meeting::save_meeting_service,
            meeting::remove_meeting_service,
            meeting::start_meeting_call,
            meeting::resume_meeting_call,
            update::update_ready,
            update::restart_to_update,
            start_call,
            stop_call,
            toggle_mini
        ])
        .run(tauri::generate_context!())
        .expect("Couldn't start Clueless");
}
