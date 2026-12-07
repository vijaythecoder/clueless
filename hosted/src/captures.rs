use std::{env, sync::Arc};

use laravel::db::sqlx::{Row, postgres::PgRow};
use laravel::http::client::{Client, reqwest::Url};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    Cursor, Settings, authorization_token, database_error, store, token_digest, valid_token,
};

pub(crate) struct Control {
    token: [u8; 32],
    key: String,
    endpoint: String,
    webhook_url: String,
    client: Client,
}

impl Control {
    pub(crate) fn load(app_url: &str) -> Result<Option<Self>, &'static str> {
        let key = env::var("HOSTED_RECALL_API_KEY").ok();
        let region = env::var("HOSTED_RECALL_REGION").ok();
        let token = env::var("HOSTED_CONTROL_TOKEN").ok();
        match (key, region, token) {
            (None, None, None) => Ok(None),
            (Some(key), Some(region), Some(token)) => {
                if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
                    return Err("HOSTED_RECALL_API_KEY must be a nonempty API key");
                }
                if !(2..=40).contains(&region.len())
                    || !region.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
                    || region.starts_with('-')
                    || region.ends_with('-')
                {
                    return Err("HOSTED_RECALL_REGION must be a Recall region slug");
                }
                if !valid_token(&token) {
                    return Err(
                        "HOSTED_CONTROL_TOKEN must be a URL-safe token of 32-512 characters",
                    );
                }
                let raw = env::var("HOSTED_RECALL_WEBHOOK_URL").unwrap_or_else(|_| {
                    format!("{}/webhooks/recall", app_url.trim_end_matches('/'))
                });
                let callback = Url::parse(&raw)
                    .ok()
                    .filter(|url| {
                        url.scheme() == "https"
                            && url.host_str().is_some()
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.fragment().is_none()
                            && url.query().is_none()
                            && url.path() == "/webhooks/recall"
                    })
                    .ok_or("Configure a public HTTPS /webhooks/recall callback")?;

                Ok(Some(Self {
                    token: token_digest(&token),
                    key,
                    endpoint: format!("https://{region}.recall.ai/api/v1/bot/"),
                    webhook_url: callback.to_string(),
                    client: Client::for_provider()
                        .connect_timeout(4.seconds())
                        .timeout(10.seconds()),
                }))
            }
            _ => Err(
                "Set HOSTED_RECALL_API_KEY, HOSTED_RECALL_REGION, and HOSTED_CONTROL_TOKEN together",
            ),
        }
    }

    pub(crate) fn uses_token(&self, token: &[u8; 32]) -> bool {
        bool::from(self.token.ct_eq(token))
    }

    fn authorize(&self, request: &Request) -> Result<(), StatusCode> {
        if authorization_token(request).is_some_and(|received| self.uses_token(&received)) {
            Ok(())
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    }

    async fn create(&self, meeting_url: &Url, capture: &Capture, bot_name: &str) -> CreateOutcome {
        let result = self.client.post(&self.endpoint)
            .header("Authorization", &self.key)
            .accept_json()
            .json(json!({
                "meeting_url": meeting_url.as_str(),
                "bot_name": bot_name,
                "metadata": {
                    "clueless_capture_id": capture.id,
                    "clueless_idempotency_key": capture.provider_key
                },
                "recording_config": {
                    "transcript": {
                        "provider": { "recallai_streaming": { "mode": "prioritize_low_latency", "language_code": "en" } },
                        "diarization": { "use_separate_streams_when_available": true }
                    },
                    "realtime_endpoints": [{
                        "type": "webhook",
                        "url": self.webhook_url,
                        "events": ["transcript.data"]
                    }]
                }
            }))
            .await;

        match result {
            Ok(response) if response.status().is_success() => response
                .json::<ProviderBot>()
                .ok()
                .filter(|bot| provider_id(&bot.id))
                .map_or(CreateOutcome::Uncertain, |bot| CreateOutcome::Bound(bot.id)),
            // These explicit Recall rejections do not create a bot. A deadline, 5xx,
            // redirect or malformed acknowledgment leaves the reservation in place.
            Ok(response)
                if matches!(
                    response.status().as_u16(),
                    400 | 401 | 403 | 404 | 422 | 429
                ) =>
            {
                CreateOutcome::Rejected
            }
            _ => CreateOutcome::Uncertain,
        }
    }

    async fn lookup(&self, capture: &Capture) -> Option<String> {
        let response = self
            .client
            .get(&self.endpoint)
            .header("Authorization", &self.key)
            .accept_json()
            .timeout(3.seconds())
            .query([("metadata__clueless_idempotency_key", &capture.provider_key)])
            .ensure_successful()
            .await
            .ok()?;
        let list: ProviderList = response.json().ok()?;
        if list.next.is_some() {
            return None;
        }
        let mut matches = list.results.into_iter().filter(|bot| {
            provider_id(&bot.id)
                && bot
                    .metadata
                    .get("clueless_capture_id")
                    .and_then(|value| value.as_str())
                    == Some(capture.id.as_str())
                && bot
                    .metadata
                    .get("clueless_idempotency_key")
                    .and_then(|value| value.as_str())
                    == Some(capture.provider_key.as_str())
        });
        let first = matches.next()?;
        matches.next().is_none().then_some(first.id)
    }

    async fn terminal_status(&self, bot_id: &str) -> Option<&'static str> {
        let response = self
            .client
            .get(format!("{}{bot_id}/", self.endpoint))
            .header("Authorization", &self.key)
            .accept_json()
            .timeout(3.seconds())
            .ensure_successful()
            .await
            .ok()?;
        let bot: ProviderBot = response.json().ok()?;
        if bot.id != bot_id {
            return None;
        }
        terminal_status(bot.status_changes.last()?.code.as_str())
    }

    async fn leave(&self, bot_id: &str) {
        // Leaving an already-ended bot is harmless. Only a terminal status proves
        // the meeting is free for another bot, so the response never releases it.
        let _ = self
            .client
            .post(format!("{}{bot_id}/leave_call/", self.endpoint))
            .header("Authorization", &self.key)
            .timeout(4.seconds())
            .await;
    }
}

#[derive(Deserialize)]
struct ProviderList {
    results: Vec<ProviderBot>,
    next: Option<String>,
}

#[derive(Deserialize)]
struct ProviderBot {
    id: String,
    #[serde(default)]
    metadata: serde_json::Value,
    #[serde(default)]
    status_changes: Vec<ProviderStatus>,
}

#[derive(Deserialize)]
struct ProviderStatus {
    code: String,
}

enum CreateOutcome {
    Bound(String),
    Rejected,
    Uncertain,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartInput {
    meeting_url: String,
    #[serde(default)]
    bot_name: Option<String>,
}

const DEFAULT_BOT_NAME: &str = "Clueless";

/// The name other participants see when the bot joins. A missing or blank name
/// falls back to the default; anything longer than 100 characters or holding
/// control characters is rejected.
fn bot_name(input: Option<&str>) -> Result<String, StatusCode> {
    let name = input.map(str::trim).unwrap_or_default();
    if name.is_empty() {
        return Ok(DEFAULT_BOT_NAME.to_owned());
    }
    if name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(name.to_owned())
}

#[derive(Serialize)]
pub(crate) struct Capture {
    pub(crate) id: String,
    status: String,
    #[serde(skip)]
    bot_id: Option<String>,
    #[serde(skip)]
    provider_key: String,
}

impl Capture {
    fn from_row(row: PgRow) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            status: row.try_get("status")?,
            bot_id: row.try_get("bot_id")?,
            provider_key: row.try_get("provider_key")?,
        })
    }
}

#[derive(Serialize)]
struct CaptureTranscript {
    turns: Vec<store::Turn>,
    cursor: i64,
    status: String,
}

pub(crate) async fn start(
    request: Request,
    settings: Arc<Settings>,
) -> Result<impl IntoResponse, StatusCode> {
    let control = settings.control.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    control.authorize(&request)?;
    let bytes = request.content().ok_or(StatusCode::BAD_REQUEST)?;
    if bytes.len() > 16 * 1024 {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let input: StartInput = serde_json::from_slice(bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    let (meeting_url, key) = meeting_identity(&input.meeting_url)?;
    let bot_name = bot_name(input.bot_name.as_deref())?;
    let store = store::connection().map_err(database_error)?;
    let (mut capture, mut reserved) = reserve(&store, &key).await?;
    if !reserved {
        // The meeting already has a capture. Check it with the provider: if it has
        // ended since, the meeting is free again and this start gets a new bot.
        probe(&store, control, &capture.id)
            .await
            .map_err(database_error)?;
        let existing = get(&store, &capture.id)
            .await
            .map_err(database_error)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if matches!(existing.status.as_str(), "stopped" | "failed") {
            (capture, reserved) = reserve(&store, &key).await?;
        }
    }

    if reserved {
        match control.create(&meeting_url, &capture, &bot_name).await {
            CreateOutcome::Bound(bot) => {
                if let Some(bound) = bind(&store, &capture.id, &capture.provider_key, &bot)
                    .await
                    .map_err(database_error)?
                    && bound.status == "stopping"
                {
                    control.leave(&bot).await;
                }
            }
            CreateOutcome::Rejected => create_problem(&store, &capture.id, true)
                .await
                .map_err(database_error)?,
            CreateOutcome::Uncertain => create_problem(&store, &capture.id, false)
                .await
                .map_err(database_error)?,
        }
    }

    let current = get(&store, &capture.id)
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(([(crate::CACHE_CONTROL, "no-store")], Json(current)))
}

/// Reserves the meeting for a new capture, or returns the capture that still
/// holds it. The flag says whether the returned capture is the new reservation.
async fn reserve(
    store: &store::TranscriptStore,
    key: &[u8; 32],
) -> Result<(Capture, bool), StatusCode> {
    let row = store
        .query(
            "WITH proposed AS (SELECT gen_random_uuid()::text AS id)
         INSERT INTO hosted_recall_captures (id, meeting_key, status)
         SELECT id, $1, 'starting' FROM proposed
         ON CONFLICT (meeting_key) WHERE status IN ('starting', 'active', 'uncertain', 'stopping')
         DO UPDATE SET meeting_key = EXCLUDED.meeting_key
         RETURNING id, status, bot_id, provider_key, id = (SELECT id FROM proposed) AS reserved",
        )
        .bind(key.to_vec())
        .select_one()
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let reserved: bool = row
        .try_get("reserved")
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let capture = Capture::from_row(row).map_err(database_error)?;
    Ok((capture, reserved))
}

pub(crate) async fn stop(
    id: String,
    request: Request,
    settings: Arc<Settings>,
) -> Result<impl IntoResponse, StatusCode> {
    let control = settings.control.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    control.authorize(&request)?;
    let store = store::connection().map_err(database_error)?;
    store
        .query(
            "UPDATE hosted_recall_captures SET status = 'stopping', probed_at = NULL WHERE id = $1
         AND status IN ('starting', 'active', 'uncertain')",
        )
        .bind(id.clone())
        .statement()
        .await
        .map_err(database_error)?;
    probe(&store, control, &id).await.map_err(database_error)?;
    let current = get(&store, &id)
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(([(crate::CACHE_CONTROL, "no-store")], Json(current)))
}

/// Answers only when joining by link is set up and the token is right, so the
/// app can check an address and token before saving them.
pub(crate) async fn connection(
    request: Request,
    settings: Arc<Settings>,
) -> Result<impl IntoResponse, StatusCode> {
    let control = settings.control.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    control.authorize(&request)?;
    Ok((
        [(crate::CACHE_CONTROL, "no-store")],
        Json(json!({ "service": "clueless-meeting-bot" })),
    ))
}

pub(crate) async fn turns(
    id: String,
    cursor: Cursor,
    request: Request,
    settings: Arc<Settings>,
) -> Result<impl IntoResponse, StatusCode> {
    let control = settings.control.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    control.authorize(&request)?;
    let after = cursor.value(None)?;
    let store = store::connection().map_err(database_error)?;
    probe(&store, control, &id).await.map_err(database_error)?;
    let capture = get(&store, &id)
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let turns = store::page(&store, &id, after)
        .await
        .map_err(database_error)?;
    let cursor = turns.last().map_or(after, |turn| turn.id);
    Ok((
        [(crate::CACHE_CONTROL, "no-store")],
        Json(CaptureTranscript {
            turns,
            cursor,
            status: capture.status,
        }),
    ))
}

async fn get(store: &store::TranscriptStore, id: &str) -> laravel::Result<Option<Capture>> {
    store
        .query("SELECT id, status, bot_id, provider_key FROM hosted_recall_captures WHERE id = $1")
        .bind(id.to_owned())
        .select_one()
        .await?
        .map(Capture::from_row)
        .transpose()
}

async fn bind(
    store: &store::TranscriptStore,
    id: &str,
    claim: &str,
    bot: &str,
) -> laravel::Result<Option<Capture>> {
    store
        .query(
            "UPDATE hosted_recall_captures SET bot_id = $3,
         status = CASE WHEN status IN ('starting', 'uncertain') THEN 'active' ELSE status END
         WHERE id = $1 AND provider_key = $2 AND (bot_id IS NULL OR bot_id = $3)
           AND status IN ('starting', 'active', 'uncertain', 'stopping')
         RETURNING id, status, bot_id, provider_key",
        )
        .bind(id.to_owned())
        .bind(claim.to_owned())
        .bind(bot.to_owned())
        .select_one()
        .await?
        .map(Capture::from_row)
        .transpose()
}

async fn create_problem(
    store: &store::TranscriptStore,
    id: &str,
    definitive: bool,
) -> laravel::Result<()> {
    store
        .query(
            "UPDATE hosted_recall_captures SET status = CASE WHEN $2 THEN 'failed'
         WHEN status = 'starting' THEN 'uncertain' ELSE status END
         WHERE id = $1 AND bot_id IS NULL AND status IN ('starting', 'stopping', 'uncertain')",
        )
        .bind(id.to_owned())
        .bind(definitive)
        .statement()
        .await?;
    Ok(())
}

pub(crate) async fn resolve_bot(
    store: &store::TranscriptStore,
    bot: &str,
    hint: Option<(&str, &str)>,
) -> laravel::Result<Option<String>> {
    if !provider_id(bot) {
        return Ok(None);
    }
    if let Some(row) = store
        .query("SELECT id FROM hosted_recall_captures WHERE bot_id = $1")
        .bind(bot.to_owned())
        .select_one()
        .await?
    {
        return Ok(Some(row.try_get("id")?));
    }
    if let Some((id, claim)) = hint.filter(|(id, claim)| provider_id(id) && provider_id(claim)) {
        return Ok(bind(store, id, claim, bot).await?.map(|capture| capture.id));
    }
    Ok(None)
}

pub(crate) async fn finish(
    store: &store::TranscriptStore,
    id: &str,
    state: &'static str,
) -> laravel::Result<()> {
    store
        .query(
            "UPDATE hosted_recall_captures SET status = $2 WHERE id = $1 AND bot_id IS NOT NULL
         AND status NOT IN ('stopped', 'failed')",
        )
        .bind(id.to_owned())
        .bind(state)
        .statement()
        .await?;
    Ok(())
}

async fn probe(store: &store::TranscriptStore, control: &Control, id: &str) -> laravel::Result<()> {
    let row = store.query(
        "UPDATE hosted_recall_captures SET probed_at = clock_timestamp(),
         status = CASE WHEN status = 'starting' AND created_at < clock_timestamp() - INTERVAL '20 seconds'
                       THEN 'uncertain' ELSE status END
         WHERE id = $1 AND status IN ('starting', 'active', 'uncertain', 'stopping')
           AND (probed_at IS NULL OR probed_at < clock_timestamp() - INTERVAL '10 seconds')
         RETURNING id, status, bot_id, provider_key",
    ).bind(id.to_owned()).select_one().await?;
    let Some(capture) = row.map(Capture::from_row).transpose()? else {
        return Ok(());
    };
    if let Some(bot) = &capture.bot_id {
        if let Some(terminal) = control.terminal_status(bot).await {
            finish(store, id, terminal).await?;
        } else if capture.status == "stopping" {
            control.leave(bot).await;
        }
    } else if let Some(bot) = control.lookup(&capture).await
        && let Some(bound) = bind(store, id, &capture.provider_key, &bot).await?
        && bound.status == "stopping"
    {
        control.leave(&bot).await;
    }
    Ok(())
}

pub(crate) fn terminal_status(code: &str) -> Option<&'static str> {
    match code {
        "call_ended" | "done" => Some("stopped"),
        "fatal" => Some("failed"),
        _ => None,
    }
}

fn provider_id(value: &str) -> bool {
    value.len() == 36
        && value.as_bytes().iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn meeting_identity(raw: &str) -> Result<(Url, [u8; 32]), StatusCode> {
    if raw.is_empty() || raw.len() > 8 * 1024 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut url = Url::parse(raw).map_err(|_| StatusCode::BAD_REQUEST)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let path = url.path().trim_end_matches('/').to_owned();
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    // Queries can differ between invitees and may contain credentials. Forward the
    // supplied URL but reserve by the stable part of the join link.
    let stable = if under("zoom.us") || under("zoomgov.com") {
        ["/j/", "/w/", "/s/", "/my/", "/wc/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
            .then(|| format!("zoom.us{path}"))
    } else if host == "meet.google.com" {
        (path.len() > 1).then(|| format!("{host}{path}"))
    } else if matches!(
        host.as_str(),
        "teams.microsoft.com" | "teams.cloud.microsoft" | "teams.microsoft.us" | "teams.live.com"
    ) {
        let host = if host == "teams.cloud.microsoft" {
            "teams.microsoft.com"
        } else {
            &host
        };
        (path.starts_with("/meet/") || path.starts_with("/l/meetup-join/"))
            .then(|| format!("{host}{path}"))
    } else if under("webex.com") {
        // Scheduled Webex links share one path and name the meeting with MTID.
        let id = url
            .query_pairs()
            .find(|(key, _)| key.eq_ignore_ascii_case("MTID"))
            .map(|(_, value)| value.into_owned())
            .filter(|id| !id.is_empty());
        match id {
            Some(id) => Some(format!("{host}{path}?MTID={id}")),
            None => (path.len() > 1).then(|| format!("{host}{path}")),
        }
    } else if host == "meet.goto.com" || under("gotomeeting.com") || host == "gotomeet.me" {
        let id = url
            .query_pairs()
            .find(|(key, _)| key == "meetingId")
            .map(|(_, value)| value.into_owned());
        match id {
            Some(id) if !id.is_empty() => Some(format!("goto/{id}")),
            _ => (path.len() > 1).then(|| format!("{host}{path}")),
        }
    } else {
        None
    };
    let stable = stable.ok_or(StatusCode::BAD_REQUEST)?;
    let key = Sha256::digest(stable.as_bytes()).into();
    url.set_fragment(None);
    Ok((url, key))
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_BOT_NAME, bot_name, meeting_identity};

    #[test]
    fn webex_meetings_on_one_site_get_their_own_key() {
        let key = |url: &str| meeting_identity(url).unwrap().1;
        assert_ne!(
            key("https://acme.webex.com/acme/j.php?MTID=m111"),
            key("https://acme.webex.com/acme/j.php?MTID=m222")
        );
        assert_eq!(
            key("https://acme.webex.com/acme/j.php?MTID=m111&pwd=a"),
            key("https://acme.webex.com/acme/j.php?pwd=b&MTID=m111")
        );
        assert_eq!(
            key("https://acme.webex.com/meet/pat?launchApp=true"),
            key("https://acme.webex.com/meet/pat")
        );
    }

    #[test]
    fn bot_name_defaults_when_missing_or_blank() {
        assert_eq!(bot_name(None).unwrap(), DEFAULT_BOT_NAME);
        assert_eq!(bot_name(Some("   ")).unwrap(), DEFAULT_BOT_NAME);
    }

    #[test]
    fn bot_name_is_trimmed_and_limited() {
        assert_eq!(
            bot_name(Some("  Jordan's notetaker ")).unwrap(),
            "Jordan's notetaker"
        );
        assert_eq!(bot_name(Some(&"é".repeat(100))).unwrap(), "é".repeat(100));
        assert!(bot_name(Some(&"a".repeat(101))).is_err());
        assert!(bot_name(Some("Line\nbreak")).is_err());
    }
}
