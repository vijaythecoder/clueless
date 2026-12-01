use std::time::Duration;

use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;

use crate::{
    Call, Desktop, TurnEvent,
    backend::{Api, Conversation},
    settings, show_status,
};

const ACCOUNT: &str = "hosted-teams-connection";

#[derive(Deserialize, Serialize)]
struct Connection {
    base_url: String,
    access_token: String,
}

#[derive(Serialize)]
pub struct ConnectionStatus {
    base_url: String,
    configured: bool,
}

#[derive(Deserialize, Serialize)]
struct Link {
    origin: String,
    remote_id: String,
}

#[derive(Deserialize)]
struct RemoteCapture {
    id: String,
    status: String,
}

#[derive(Deserialize)]
struct RemoteTurn {
    id: i64,
    participant: String,
    participant_id: Option<i64>,
    text: String,
}

#[derive(Deserialize)]
struct Page {
    turns: Vec<RemoteTurn>,
    cursor: i64,
    status: String,
}

struct Hosted {
    connection: Connection,
    http: Client,
}

#[tauri::command]
pub async fn teams_connection() -> Result<ConnectionStatus, String> {
    Ok(connection_status(connection().await?))
}

#[tauri::command]
pub async fn save_teams_connection(
    base_url: String,
    access_token: Option<String>,
) -> Result<ConnectionStatus, String> {
    let base_url = normalize_origin(&base_url)?;
    let old = connection().await?;
    let access_token = access_token
        .filter(|token| !token.trim().is_empty())
        .or_else(|| {
            old.filter(|config| config.base_url == base_url)
                .map(|connection| connection.access_token)
        })
        .ok_or("Enter the access token for this hosted service")?;
    validate_token(&access_token)?;
    let next = Connection {
        base_url,
        access_token,
    };
    let value =
        serde_json::to_string(&next).map_err(|_| "Could not encode the Teams connection")?;
    settings::write_credential(ACCOUNT, value).await?;
    Ok(connection_status(Some(next)))
}

fn connection_status(connection: Option<Connection>) -> ConnectionStatus {
    ConnectionStatus {
        configured: connection.is_some(),
        base_url: connection.map(|item| item.base_url).unwrap_or_default(),
    }
}

async fn connection() -> Result<Option<Connection>, String> {
    if let Some(saved) = settings::read_credential(ACCOUNT).await? {
        return serde_json::from_str(&saved)
            .map(Some)
            .map_err(|_| "The saved Teams connection is invalid".into());
    }
    let (Ok(base_url), Ok(access_token)) = (
        std::env::var("CLUELESS_HOSTED_URL"),
        std::env::var("CLUELESS_HOSTED_CONTROL_TOKEN"),
    ) else {
        return Ok(None);
    };
    let base_url = normalize_origin(&base_url)?;
    validate_token(&access_token)?;
    Ok(Some(Connection {
        base_url,
        access_token,
    }))
}

fn normalize_origin(input: &str) -> Result<String, String> {
    let url = Url::parse(input.trim()).map_err(|_| "Enter the hosted service URL")?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !(local && url.scheme() == "http"))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Enter an HTTPS origin or a local HTTP address without a path".into());
    }
    Ok(url.origin().ascii_serialization())
}

fn validate_token(token: &str) -> Result<(), String> {
    let valid = (32..=512).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid
        .then_some(())
        .ok_or_else(|| "Enter a valid hosted service access token".into())
}

impl Hosted {
    async fn new() -> Result<Self, String> {
        let connection = connection()
            .await?
            .ok_or("Configure the hosted Teams service first")?;
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| "Could not prepare the hosted service client")?;
        Ok(Self { connection, http })
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, String> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.connection.base_url))
            .bearer_auth(&self.connection.access_token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|_| "Could not reach the hosted Teams service")?;
        if !response.status().is_success() {
            return Err(format!(
                "Hosted Teams service returned HTTP {}",
                response.status().as_u16()
            ));
        }
        response
            .json()
            .await
            .map_err(|_| "The hosted service returned invalid Teams data".into())
    }
}

fn meeting_link(meeting_url: &str) -> Result<Url, String> {
    let url = Url::parse(meeting_url.trim()).map_err(|_| "Enter a Microsoft Teams meeting link")?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(host == "teams.microsoft.com"
            || host == "teams.live.com"
            || host == "teams.cloud.microsoft")
        || !(url.path().starts_with("/meet/") || url.path().starts_with("/l/meetup-join/"))
    {
        return Err("Enter a Microsoft Teams meeting link".into());
    }
    Ok(url)
}

#[tauri::command]
pub async fn open_teams_link(meeting_url: String) -> Result<(), String> {
    let url = meeting_link(&meeting_url)?;
    let status = tokio::process::Command::new("/usr/bin/open")
        .arg(url.as_str())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map_err(|_| "Couldn't open the Teams link")?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| "Couldn't open the Teams link".into())
}

#[tauri::command]
pub async fn start_teams_call(
    app: AppHandle,
    state: State<'_, Desktop>,
    meeting_url: String,
    template_id: Option<String>,
    sales_tools_enabled: Option<bool>,
) -> Result<Conversation, String> {
    let mut active = state.call.lock().await;
    ensure_idle(active.as_ref())?;
    let url = meeting_link(&meeting_url)?;
    let hosted = Hosted::new().await?;
    let remote: RemoteCapture = hosted
        .request(
            Method::POST,
            "/captures",
            Some(json!({"meeting_url":url.as_str()})),
        )
        .await?;
    if remote.status == "failed" {
        return Err("The hosted service could not start the Teams bot".into());
    }
    let api = &state.backend.api;
    let linked = attach(api, &hosted, &remote.id).await?;
    *active = Some(
        spawn(
            app,
            api.clone(),
            hosted,
            linked.id,
            remote.id,
            template_id,
            sales_tools_enabled.unwrap_or(false),
        )
        .await,
    );
    Ok(linked)
}

#[tauri::command]
pub async fn resume_teams_call(
    app: AppHandle,
    state: State<'_, Desktop>,
    conversation_id: i64,
    template_id: Option<String>,
    sales_tools_enabled: Option<bool>,
) -> Result<Conversation, String> {
    let mut active = state.call.lock().await;
    ensure_idle(active.as_ref())?;
    let api = &state.backend.api;
    let link: Link = api
        .local_get(&format!("conversations/{conversation_id}/teams"))
        .await?;
    let hosted = Hosted::new().await?;
    if link.origin != hosted.connection.base_url {
        return Err("Reconnect the hosted service used for this conversation".into());
    }
    let linked = attach(api, &hosted, &link.remote_id).await?;
    *active = Some(
        spawn(
            app,
            api.clone(),
            hosted,
            linked.id,
            link.remote_id,
            template_id,
            sales_tools_enabled.unwrap_or(false),
        )
        .await,
    );
    Ok(linked)
}

fn ensure_idle(active: Option<&Call>) -> Result<(), String> {
    if active.is_some_and(|call| !call.task.is_finished()) {
        return Err("Stop the current recording before starting another call".into());
    }
    Ok(())
}

async fn attach(api: &Api, hosted: &Hosted, remote_id: &str) -> Result<Conversation, String> {
    if uuid::Uuid::parse_str(remote_id).is_err() {
        return Err("The hosted service returned an invalid capture ID".into());
    }
    api.local_action(
        "teams/link",
        &json!({"origin":hosted.connection.base_url,"remote_id":remote_id}),
    )
    .await
}

async fn spawn(
    app: AppHandle,
    api: Api,
    hosted: Hosted,
    id: i64,
    remote_id: String,
    template_id: Option<String>,
    sales_tools_enabled: bool,
) -> Call {
    let (stop, stopped) = oneshot::channel();
    let updates =
        crate::configured_coaching(&app, &api, id, template_id, sales_tools_enabled).await;
    let task = tokio::spawn(async move {
        let result = stream(&app, &api, &hosted, id, &remote_id, stopped, updates).await;
        if let Err(err) = &result {
            show_status(&app, "teams", "warning", Some(err.clone()));
        }
        let finished = api.finish_conversation(id, result.is_err()).await;
        let _ = app.emit("desktop-call-ended", json!({"conversation_id": id}));
        finished
    });
    Call { stop, task }
}

async fn stream(
    app: &AppHandle,
    api: &Api,
    hosted: &Hosted,
    id: i64,
    remote_id: &str,
    mut stop: oneshot::Receiver<()>,
    updates: Option<tokio::sync::watch::Sender<()>>,
) -> Result<(), String> {
    let captures = format!("/captures/{remote_id}");
    let mut cursor = 0;
    let mut last_status = String::new();
    let mut next = tokio::time::interval(Duration::from_secs(1));
    let mut stop_deadline = None;
    let mut final_polls = 0;
    loop {
        tokio::select! {
            request = &mut stop, if stop_deadline.is_none() => {
                request.map_err(|_| "The local Teams connection closed")?;
                let stopped: RemoteCapture = hosted.request(Method::POST, &format!("{captures}/stop"), Some(json!({}))).await?;
                if stopped.id != remote_id {
                    return Err("The hosted service changed the capture ID".into());
                }
                stop_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(10));
            }
            _ = next.tick() => {
                let page: Page = match hosted.request(Method::GET, &format!("{captures}/turns?after={cursor}"), None).await {
                    Ok(page) => page,
                    Err(error) if stop_deadline.is_none() => {
                        show_status(app,"teams","reconnecting",Some(error));
                        next.reset_after(Duration::from_secs(3));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if page.status != last_status {
                    show_status(app, "teams", state_label(&page.status), None);
                    last_status = page.status.clone();
                }
                let page_count = page.turns.len();
                for turn in page.turns.into_iter().filter(|item| !item.text.trim().is_empty()) {
                    if turn.id <= cursor { continue; }
                    let saved = api.save_hosted(id, &turn).await?;
                    cursor = turn.id;
                    let _ = app.emit("desktop-turn", TurnEvent { conversation_id:id, turn:saved });
                    if let Some(updates) = &updates {
                        let _ = updates.send(());
                    }
                }
                cursor = cursor.max(page.cursor);
                if page_count < 100 {
                    if matches!(page.status.as_str(), "stopped" | "failed") {
                        // A terminal status webhook can arrive ahead of the final transcript.
                        final_polls = if page_count == 0 { final_polls + 1 } else { 0 };
                        if final_polls >= 3 {
                            return if page.status == "stopped" { Ok(()) } else { Err("The hosted Teams bot ended with an error".into()) };
                        }
                    } else {
                        final_polls = 0;
                    }
                }
                if stop_deadline.is_some_and(|until| tokio::time::Instant::now() >= until) {
                    return Err("The bot is still leaving. Reconnect this call later to retrieve any final turns.".into());
                }
            }
        }
    }
}

fn state_label(status: &str) -> &'static str {
    match status {
        "active" => "capturing",
        "stopped" => "stopped",
        "stopping" => "stopping",
        "failed" => "failed",
        "uncertain" => "uncertain",
        _ => "connecting",
    }
}

impl Api {
    async fn save_hosted(
        &self,
        conversation_id: i64,
        turn: &RemoteTurn,
    ) -> Result<crate::Turn, String> {
        self.local_action(&format!("conversations/{conversation_id}/turns"), &json!({
            "source": "system", "item_id": format!("hosted:{}", turn.id), "text": turn.text,
            "speaker":turn.participant, "participant_id":turn.participant_id.map(|id| id.to_string()),
        })).await
    }
}
