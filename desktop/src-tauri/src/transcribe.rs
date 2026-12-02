use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};

use crate::{Source, TurnEvent, backend::Api, show_status};

const TRANSCRIPTION_URL: &str = "wss://api.openai.com/v1/realtime?intent=transcription";
const BYTES_PER_MS: usize = 48;

pub async fn run(
    app: AppHandle,
    api: Api,
    conversation_id: i64,
    source: Source,
    key: String,
    audio: mpsc::Receiver<String>,
    ready: Arc<AtomicBool>,
    coach_updates: Option<watch::Sender<()>>,
) {
    let result = transcribe(
        &app,
        &api,
        conversation_id,
        source,
        &key,
        audio,
        &ready,
        coach_updates.as_ref(),
    )
    .await;
    ready.store(false, Ordering::Release);
    if let Err(error) = result {
        eprintln!("{}: {error}", source.label());
        show_status(&app, source.label(), "error", Some(error));
    }
}

async fn transcribe(
    app: &AppHandle,
    api: &Api,
    conversation_id: i64,
    source: Source,
    key: &str,
    mut audio: mpsc::Receiver<String>,
    ready: &AtomicBool,
    coach_updates: Option<&watch::Sender<()>>,
) -> Result<(), String> {
    let mut request = TRANSCRIPTION_URL
        .into_client_request()
        .map_err(|_| "Invalid transcription endpoint")?;
    let mut authorization =
        HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| "Invalid OpenAI API key")?;
    authorization.set_sensitive(true);
    request.headers_mut().insert("authorization", authorization);
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(12), connect_async(request))
        .await
        .map_err(|_| "The OpenAI connection timed out")?
        .map_err(|error| match error {
            tokio_tungstenite::tungstenite::Error::Http(response) => {
                format!("OpenAI connection HTTP {}", response.status().as_u16())
            }
            _ => "Couldn't connect to OpenAI Realtime".to_owned(),
        })?;
    let settings = Message::text(
        json!({"type":"session.update", "session":{
            "type":"transcription", "audio":{"input":{
                "format":{"type":"audio/pcm","rate":24000},
                "transcription":{"model":"gpt-live-transcribe","language":"en"},
                "turn_detection":null
            }}
        }})
        .to_string(),
    );
    socket
        .send(settings)
        .await
        .map_err(|_| "Couldn't configure the transcription session")?;
    tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(message) = socket.next().await {
            let message = message.map_err(|_| "The transcription session disconnected")?;
            if let Ok(text) = message.to_text() {
                let event: Value = serde_json::from_str(text).unwrap_or(Value::Null);
                match event["type"].as_str() {
                    Some("session.updated" | "transcription_session.updated") => return Ok(()),
                    Some("error") => return Err(provider_error(&event)),
                    _ => {}
                }
            }
        }
        Err("The transcription session ended before it was ready".to_owned())
    })
    .await
    .map_err(|_| "OpenAI did not acknowledge the transcription session")??;
    ready.store(true, Ordering::Release);
    show_status(app, source.label(), "listening", None);

    let mut segmenter = Segmenter::new(source);
    let diagnostics = matches!(source, Source::Mic)
        && std::env::var("CLUELESS_MICROPHONE_ONLY").as_deref() == Ok("1");
    let mut meter = tokio::time::interval(Duration::from_secs(1));
    let mut packets = 0u64;
    let mut peak_rms = 0.0f32;
    let mut open = true;
    let mut remaining = 0usize;
    let mut in_order = VecDeque::<String>::new();
    let mut received = HashMap::<String, Option<String>>::new();
    let mut partial = HashMap::<String, String>::new();
    let idle = tokio::time::sleep(Duration::from_secs(3600));
    let closing = tokio::time::sleep(Duration::from_secs(3600));
    tokio::pin!(idle, closing);

    loop {
        let mut action = Action::default();
        tokio::select! {
            data = audio.recv(), if open => {
                if let Some(data) = data {
                    action = segmenter.push(data);
                    if diagnostics && let Some(rms) = action.rms {
                        packets += 1;
                        peak_rms = peak_rms.max(rms);
                    }
                    idle.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(750));
                } else {
                    open = false;
                    action.commit = segmenter.finish();
                    closing.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(8));
                }
            }
            _ = meter.tick(), if diagnostics && open => {
                show_status(app, source.label(), "listening", Some(format!(
                    "Mic input: {packets} PCM packets · peak RMS {:.0} · speech gate {:.0}",
                    peak_rms, segmenter.threshold
                )));
            }
            _ = &mut idle, if open && segmenter.active_bytes > 0 => {
                action.commit = segmenter.finish();
            }
            _ = &mut closing, if !open => return Err("OpenAI timed out while finalizing the last turn".into()),
            event = socket.next() => {
                let event = event.ok_or("The transcription connection closed")?
                    .map_err(|_| "The transcription connection closed")?;
                if let Message::Text(event) = event {
                    let data: Value = serde_json::from_str(event.as_ref()).unwrap_or(Value::Null);
                    let item_id = data["item_id"].as_str();
                    match (data["type"].as_str(), item_id) {
                        (Some("input_audio_buffer.committed"), Some(id)) => in_order.push_back(id.to_owned()),
                        (Some("conversation.item.input_audio_transcription.delta"), Some(id)) => {
                            // Show the line while it's still being spoken. The final turn replaces it.
                            if let Some(delta) = data["delta"].as_str() {
                                let text = partial.entry(id.to_owned()).or_default();
                                text.push_str(delta);
                                let _ = app.emit("desktop-partial", json!({
                                    "conversation_id": conversation_id, "source": source.label(),
                                    "item_id": id, "text": text.trim(), "speaker": Value::Null,
                                }));
                            }
                        }
                        (Some("conversation.item.input_audio_transcription.completed"), Some(id)) => {
                            partial.remove(id);
                            received.insert(id.to_owned(), data["transcript"].as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned));
                        }
                        (Some("conversation.item.input_audio_transcription.failed"), Some(id)) => {
                            partial.remove(id);
                            received.insert(id.to_owned(), None);
                            show_status(app, source.label(), "warning", Some("OpenAI could not transcribe a turn".into()));
                        }
                        (Some("error"), _) => return Err(provider_error(&data)),
                        _ => {}
                    }
                    while let Some(id) = in_order.front() {
                        let Some(text) = received.remove(id) else { break };
                        if let Some(text) = text {
                            let turn = api.save(conversation_id, source.label(), id, &text).await?;
                            let _ = app.emit("desktop-turn", TurnEvent { conversation_id, turn });
                            if let Some(updates) = coach_updates {
                                let _ = updates.send(());
                            }
                        }
                        in_order.pop_front();
                        remaining = remaining.saturating_sub(1);
                    }
                } else if matches!(event, Message::Close(_)) {
                    return Err("OpenAI closed the transcription connection".into());
                }
            }
        }
        for chunk in action.chunks {
            socket
                .send(Message::text(
                    json!({"type":"input_audio_buffer.append","audio":chunk}).to_string(),
                ))
                .await
                .map_err(|_| "Couldn't send a frame to OpenAI")?;
        }
        if action.commit {
            socket
                .send(Message::text(r#"{"type":"input_audio_buffer.commit"}"#))
                .await
                .map_err(|_| "Couldn't finalize captured audio")?;
            remaining += 1;
        }
        if !open && remaining == 0 {
            let _ = socket.close(None).await;
            return Ok(());
        }
    }
}

fn provider_error(data: &Value) -> String {
    let code = data["error"]["code"]
        .as_str()
        .filter(|code| {
            code.len() < 100 && code.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
        .unwrap_or("unavailable");
    format!("OpenAI transcription error ({code})")
}

#[derive(Default)]
struct Action {
    chunks: Vec<String>,
    commit: bool,
    rms: Option<f32>,
}

struct Segmenter {
    threshold: f32,
    recent: VecDeque<(String, usize)>,
    recent_bytes: usize,
    active_bytes: usize,
    silence_bytes: usize,
}

impl Segmenter {
    fn new(source: Source) -> Self {
        Self {
            threshold: match source {
                Source::Mic => 280.0,
                Source::System => 130.0,
            },
            recent: VecDeque::new(),
            recent_bytes: 0,
            active_bytes: 0,
            silence_bytes: 0,
        }
    }

    fn push(&mut self, audio: String) -> Action {
        let Ok(bytes) = STANDARD.decode(&audio) else {
            return Action::default();
        };
        if bytes.is_empty() || bytes.len() % 2 != 0 {
            return Action::default();
        }
        let energy: f32 = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|sample| {
                let value = f32::from(i16::from_le_bytes(*sample));
                value * value
            })
            .sum();
        let rms = (energy / (bytes.len() / 2) as f32).sqrt();
        let speech = rms >= self.threshold;
        let size = bytes.len();

        if self.active_bytes == 0 && !speech {
            self.recent_bytes += size;
            self.recent.push_back((audio, size));
            while self.recent_bytes > 250 * BYTES_PER_MS {
                if let Some((_, size)) = self.recent.pop_front() {
                    self.recent_bytes -= size;
                }
            }
            return Action {
                rms: Some(rms),
                ..Action::default()
            };
        }

        let mut chunks = Vec::new();
        if self.active_bytes == 0 {
            self.active_bytes = self.recent_bytes;
            self.recent_bytes = 0;
            chunks.extend(self.recent.drain(..).map(|(audio, _)| audio));
        }
        chunks.push(audio);
        self.active_bytes += size;
        self.silence_bytes = if speech { 0 } else { self.silence_bytes + size };
        let commit = (self.silence_bytes >= 675 * BYTES_PER_MS
            || self.active_bytes >= 15_000 * BYTES_PER_MS)
            && self.finish();
        Action {
            chunks,
            commit,
            rms: Some(rms),
        }
    }

    fn finish(&mut self) -> bool {
        self.silence_bytes = 0;
        std::mem::take(&mut self.active_bytes) >= 100 * BYTES_PER_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(amplitude: i16, milliseconds: usize) -> String {
        let bytes = amplitude.to_le_bytes().repeat(24 * milliseconds);
        STANDARD.encode(bytes)
    }

    #[test]
    fn pre_roll_preserves_audio_order_and_silence_commits_once() {
        let mut segmenter = Segmenter::new(Source::Mic);
        let first = samples(10, 50);
        let second = samples(20, 50);
        let speech = samples(1200, 250);
        assert!(segmenter.push(first.clone()).chunks.is_empty());
        assert!(segmenter.push(second.clone()).chunks.is_empty());
        assert_eq!(
            segmenter.push(speech.clone()).chunks,
            [first, second, speech]
        );
        assert!(!segmenter.push(samples(0, 300)).commit);
        assert!(segmenter.push(samples(0, 375)).commit);
        assert!(!segmenter.finish());
    }
}
