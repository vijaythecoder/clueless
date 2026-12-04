//! Joins a meeting from its link through the capture service and streams the
//! named transcript into a local call. The service address and control token
//! are saved in macOS Keychain from Settings, or read from the app's
//! environment at run time. They're never compiled into a build, because the
//! token controls the service's bot account.

use std::time::Duration;

use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;

use crate::{
    Call, Desktop, TurnEvent,
    backend::{Api, Conversation},
    settings::{read_credential, remove_credential, write_credential},
    show_status,
};

const SERVICE_ACCOUNT: &str = "meeting-service";
const NOT_SET_UP: &str = "Set up joining by link in Settings › Connections";
const INVALID_SAVED: &str =
    "The saved meeting service settings can't be used. Remove them in Settings › Connections";

#[derive(Deserialize, Serialize)]
struct Connection {
    base_url: String,
    access_token: String,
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

fn environment_connection() -> Result<Option<Connection>, String> {
    let base_url = std::env::var("CLUELESS_HOSTED_URL").ok();
    let access_token = std::env::var("CLUELESS_HOSTED_CONTROL_TOKEN").ok();
    let (Some(base_url), Some(access_token)) = (base_url, access_token) else {
        return Ok(None);
    };
    checked(&base_url, access_token).map(Some)
}

fn checked(base_url: &str, access_token: String) -> Result<Connection, String> {
    let base_url = normalize_origin(base_url)?;
    validate_token(&access_token)?;
    Ok(Connection {
        base_url,
        access_token,
    })
}

/// `None` when nothing is saved. The inner error means the saved entry can't be
/// used, which Settings shows so it can be removed.
async fn saved_connection() -> Result<Option<Result<Connection, String>>, String> {
    let Some(raw) = read_credential(SERVICE_ACCOUNT).await? else {
        return Ok(None);
    };
    Ok(Some(
        serde_json::from_str::<Connection>(&raw)
            .map_err(|_| INVALID_SAVED.to_owned())
            .and_then(|saved| checked(&saved.base_url, saved.access_token))
            .map_err(|_| INVALID_SAVED.to_owned()),
    ))
}

/// Settings saved in Keychain win over the environment.
async fn connection() -> Result<Option<Connection>, String> {
    match saved_connection().await? {
        Some(saved) => saved.map(Some),
        None => environment_connection(),
    }
}

fn normalize_origin(input: &str) -> Result<String, String> {
    let url = Url::parse(input.trim()).map_err(|_| "The meeting service address is invalid")?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !(local && url.scheme() == "http"))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("The meeting service address is invalid".into());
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
        .ok_or_else(|| "The meeting service token is invalid".into())
}

impl Hosted {
    async fn new() -> Result<Self, String> {
        Self::with(connection().await?.ok_or(NOT_SET_UP)?)
    }

    fn with(connection: Connection) -> Result<Self, String> {
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| "Couldn't prepare the meeting connection")?;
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
            .map_err(|_| "Couldn't reach the meeting service")?;
        if !response.status().is_success() {
            return Err(format!(
                "The meeting service returned HTTP {}",
                response.status().as_u16()
            ));
        }
        response
            .json()
            .await
            .map_err(|_| "The meeting service returned an unexpected reply".into())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceSource {
    Saved,
    Invalid,
    Environment,
    Missing,
}

#[derive(Serialize)]
pub struct ServiceStatus {
    source: ServiceSource,
    address: Option<String>,
}

#[tauri::command]
pub async fn meeting_service_status() -> Result<ServiceStatus, String> {
    match saved_connection().await? {
        Some(Ok(saved)) => {
            return Ok(ServiceStatus {
                source: ServiceSource::Saved,
                address: Some(saved.base_url),
            });
        }
        Some(Err(_)) => {
            return Ok(ServiceStatus {
                source: ServiceSource::Invalid,
                address: None,
            });
        }
        None => {}
    }
    Ok(match environment_connection() {
        Ok(Some(found)) => ServiceStatus {
            source: ServiceSource::Environment,
            address: Some(found.base_url),
        },
        _ => ServiceStatus {
            source: ServiceSource::Missing,
            address: None,
        },
    })
}

/// Checks the address and token against the service, then saves them in
/// Keychain. A blank token keeps the one already saved.
#[tauri::command]
pub async fn save_meeting_service(
    address: String,
    token: Option<String>,
) -> Result<ServiceStatus, String> {
    let token = match token.map(|token| token.trim().to_owned()) {
        Some(token) if !token.is_empty() => token,
        _ => saved_connection()
            .await?
            .and_then(Result::ok)
            .map(|saved| saved.access_token)
            .ok_or("Enter the meeting service token")?,
    };
    let hosted = Hosted::with(checked(&address, token)?)?;
    verify(&hosted).await?;
    let base_url = hosted.connection.base_url.clone();
    let saved = serde_json::to_string(&hosted.connection)
        .map_err(|_| "Couldn't save the meeting service settings")?;
    write_credential(SERVICE_ACCOUNT, saved).await?;
    Ok(ServiceStatus {
        source: ServiceSource::Saved,
        address: Some(base_url),
    })
}

#[tauri::command]
pub async fn remove_meeting_service() -> Result<ServiceStatus, String> {
    remove_credential(SERVICE_ACCOUNT).await?;
    meeting_service_status().await
}

#[derive(Deserialize)]
struct ConnectionCheck {
    service: String,
}

/// Only a meeting service that is set up for joining by link and accepts the
/// token answers `/connection` with its name.
async fn verify(hosted: &Hosted) -> Result<(), String> {
    const NOT_A_SERVICE: &str =
        "That address isn't a meeting service that's set up for joining by link";
    let response = hosted
        .http
        .get(format!("{}/connection", hosted.connection.base_url))
        .bearer_auth(&hosted.connection.access_token)
        .send()
        .await
        .map_err(|_| "Couldn't reach the meeting service at that address")?;
    match response.status().as_u16() {
        200 => match response.json::<ConnectionCheck>().await {
            Ok(check) if check.service == "clueless-meeting-bot" => Ok(()),
            _ => Err(NOT_A_SERVICE.into()),
        },
        401 | 403 => Err("The meeting service didn't accept that token".into()),
        404 => Err(NOT_A_SERVICE.into()),
        status => Err(format!("The meeting service returned HTTP {status}")),
    }
}

/// A join link for Zoom, Google Meet, Microsoft Teams, Webex or GoTo Meeting.
fn meeting_link(meeting_url: &str) -> Result<Url, String> {
    const INVALID: &str = "Enter a Zoom, Google Meet, Teams, Webex or GoTo meeting link";
    let url = Url::parse(meeting_url.trim()).map_err(|_| INVALID)?;
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let path = url.path();
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    let supported = if under("zoom.us") || under("zoomgov.com") {
        ["/j/", "/w/", "/s/", "/my/", "/wc/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
    } else if host == "meet.google.com" {
        path.len() > 1 && !path.contains("/landing")
    } else if matches!(
        host.as_str(),
        "teams.microsoft.com" | "teams.live.com" | "teams.cloud.microsoft" | "teams.microsoft.us"
    ) {
        path.starts_with("/meet/") || path.starts_with("/l/meetup-join/")
    } else if under("webex.com") {
        path.len() > 1
    } else if host == "meet.goto.com" || under("gotomeeting.com") || host == "gotomeet.me" {
        path.len() > 1 || url.query_pairs().any(|(key, _)| key == "meetingId")
    } else {
        false
    };
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !supported
    {
        return Err(INVALID.into());
    }
    Ok(url)
}

/// The name other participants see when Clueless joins. Blank means the
/// hosted service's default.
fn bot_name(input: Option<&str>) -> Result<Option<String>, String> {
    let name = input.map(str::trim).unwrap_or_default();
    if name.is_empty() {
        return Ok(None);
    }
    if name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err("Use a meeting name of up to 100 characters".into());
    }
    Ok(Some(name.to_owned()))
}

#[tauri::command]
pub async fn start_meeting_call(
    app: AppHandle,
    state: State<'_, Desktop>,
    meeting_url: String,
    bot_name: Option<String>,
    playbook_id: Option<String>,
    brief_id: Option<i64>,
) -> Result<Conversation, String> {
    let mut active = state.call.lock().await;
    ensure_idle(active.as_ref())?;
    let url = meeting_link(&meeting_url)?;
    let brief_id = match brief_id {
        Some(id) => Some(id),
        None => crate::briefs::matching(&state.backend.api, url.as_str()).await,
    };
    let bot_name = self::bot_name(bot_name.as_deref())?;
    let hosted = Hosted::new().await?;
    let remote: RemoteCapture = hosted
        .request(
            Method::POST,
            "/captures",
            Some(json!({"meeting_url":url.as_str(),"bot_name":bot_name})),
        )
        .await?;
    match remote.status.as_str() {
        "starting" | "active" | "uncertain" => {}
        "stopping" => {
            return Err("Clueless is still leaving that meeting. Try again in a moment.".into());
        }
        _ => return Err("Couldn't join that meeting".into()),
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
            linked.created_at.clone(),
            crate::live::Guide {
                playbook_id,
                brief_id,
            },
        )
        .await,
    );
    Ok(linked)
}

#[tauri::command]
pub async fn resume_meeting_call(
    app: AppHandle,
    state: State<'_, Desktop>,
    conversation_id: i64,
    playbook_id: Option<String>,
) -> Result<Conversation, String> {
    let mut active = state.call.lock().await;
    ensure_idle(active.as_ref())?;
    let api = &state.backend.api;
    let link: Link = api
        .local_get(&format!("conversations/{conversation_id}/teams"))
        .await?;
    let hosted = Hosted::new().await?;
    if link.origin != hosted.connection.base_url {
        return Err("This call was joined through a different meeting service".into());
    }
    let linked = attach(api, &hosted, &link.remote_id).await?;
    *active = Some(
        spawn(
            app,
            api.clone(),
            hosted,
            linked.id,
            link.remote_id,
            linked.created_at.clone(),
            crate::live::Guide {
                playbook_id,
                brief_id: None,
            },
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
        return Err("The meeting service returned an invalid capture ID".into());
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
    started_at: String,
    guide: crate::live::Guide,
) -> Call {
    let (stop, stopped) = oneshot::channel();
    let updates = crate::live::start(&app, &api, id, started_at, guide).await;
    let task = tokio::spawn(async move {
        let result = stream(&app, &api, &hosted, id, &remote_id, stopped, updates).await;
        if let Err(err) = &result {
            show_status(&app, "meeting", "warning", Some(err.clone()));
        }
        let finished = api.finish_conversation(id, result.is_err()).await;
        crate::calls::after_call(&app, &api, id);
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
                request.map_err(|_| "The meeting connection closed")?;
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
                        show_status(app,"meeting","reconnecting",Some(error));
                        next.reset_after(Duration::from_secs(3));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if page.status != last_status {
                    show_status(app, "meeting", state_label(&page.status), None);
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
                            return if page.status == "stopped" { Ok(()) } else { Err("Clueless left the meeting because of an error".into()) };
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

#[cfg(test)]
mod tests {
    use super::{bot_name, meeting_link};

    #[test]
    fn bot_name_is_optional_trimmed_and_limited() {
        assert_eq!(bot_name(None).unwrap(), None);
        assert_eq!(bot_name(Some("  ")).unwrap(), None);
        assert_eq!(
            bot_name(Some(" Jordan's notetaker ")).unwrap().as_deref(),
            Some("Jordan's notetaker")
        );
        assert!(bot_name(Some(&"a".repeat(101))).is_err());
        assert!(bot_name(Some("Tab\there")).is_err());
    }

    #[test]
    fn accepts_links_from_supported_platforms() {
        for link in [
            "https://us02web.zoom.us/j/81234567890?pwd=abc",
            "https://zoom.us/j/81234567890",
            "https://meet.google.com/abc-defg-hij",
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0",
            "https://teams.live.com/meet/9876543210",
            "https://acme.webex.com/meet/jordan",
            "https://meet.goto.com/123456789",
            "https://app.gotomeeting.com/?meetingId=123456789",
        ] {
            assert!(meeting_link(link).is_ok(), "{link}");
        }
    }

    #[test]
    fn rejects_other_links() {
        for link in [
            "http://zoom.us/j/1",
            "https://zoom.us/",
            "https://evilzoom.us/j/1",
            "https://meet.google.com/",
            "https://teams.microsoft.com/",
            "https://example.com/j/1",
            "https://user:pw@meet.google.com/abc-defg-hij",
            "not a link",
        ] {
            assert!(meeting_link(link).is_err(), "{link}");
        }
    }
}
