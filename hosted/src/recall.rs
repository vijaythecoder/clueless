use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use laravel::http::{Request, StatusCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub fn decode_secret(secret: &str) -> Option<Vec<u8>> {
    STANDARD
        .decode(secret.strip_prefix("whsec_")?)
        .ok()
        .filter(|key| !key.is_empty())
}

pub fn verified_body<'a>(
    request: &'a Request,
    key: &[u8],
) -> Result<(&'a str, &'a [u8]), StatusCode> {
    let unauthorized = StatusCode::UNAUTHORIZED;
    let id = request
        .header("webhook-id")
        .filter(|id| !id.is_empty() && id.len() <= 255)
        .ok_or(unauthorized)?;
    let timestamp = request.header("webhook-timestamp").ok_or(unauthorized)?;
    let signatures = request.header("webhook-signature").ok_or(unauthorized)?;
    let body = request.content().ok_or(unauthorized)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .as_secs();
    let sent = timestamp.parse::<u64>().map_err(|_| unauthorized)?;
    if now.abs_diff(sent) > 300 {
        return Err(unauthorized);
    }
    if body.len() > 256 * 1024 {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }

    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| unauthorized)?;
    mac.update(id.as_bytes());
    mac.update(b".");
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    let valid = signatures
        .split_ascii_whitespace()
        .filter_map(|part| STANDARD.decode(part.strip_prefix("v1,")?).ok())
        .any(|signature| mac.clone().verify_slice(&signature).is_ok());

    valid.then_some((id, body.as_ref())).ok_or(unauthorized)
}

#[derive(Deserialize)]
struct Envelope {
    event: String,
    data: serde_json::Value,
}

#[derive(Deserialize)]
struct FinalData {
    bot: Bot,
    data: TranscriptData,
}

#[derive(Deserialize)]
pub struct Bot {
    pub id: String,
    #[serde(default)]
    metadata: serde_json::Value,
}

impl Bot {
    pub fn capture_hint(&self) -> Option<(&str, &str)> {
        let id = self.metadata.get("clueless_capture_id")?.as_str()?;
        let claim = self.metadata.get("clueless_idempotency_key")?.as_str()?;
        Some((id, claim))
    }
}

#[derive(Deserialize)]
struct BotEvent {
    bot: Bot,
}

#[derive(Deserialize)]
struct TranscriptData {
    participant: Participant,
    words: Vec<Word>,
}

#[derive(Deserialize)]
struct Participant {
    id: i64,
    name: Option<String>,
}

#[derive(Deserialize)]
struct Word {
    text: String,
    start_timestamp: Option<Timestamp>,
    end_timestamp: Option<Timestamp>,
}

#[derive(Deserialize)]
struct Timestamp {
    relative: Option<f64>,
}

pub struct FinalTurn {
    pub utterance_key: [u8; 32],
    pub participant_id: i64,
    pub participant: String,
    pub text: String,
}

pub enum Action {
    Turn(FinalTurn),
    Ended(&'static str),
    Observed,
}

pub struct ProviderEvent {
    pub bot: Bot,
    pub action: Action,
}

pub fn event(body: &[u8]) -> Result<Option<ProviderEvent>, StatusCode> {
    let malformed = StatusCode::UNPROCESSABLE_ENTITY;
    let envelope: Envelope = serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)?;
    if let Some(code) = envelope.event.strip_prefix("bot.") {
        let BotEvent { bot } = serde_json::from_value(envelope.data).map_err(|_| malformed)?;
        let action = crate::captures::terminal_status(code).map_or(Action::Observed, Action::Ended);
        return Ok(Some(ProviderEvent { bot, action }));
    }
    if envelope.event != "transcript.data" {
        return Ok(None);
    }
    let data: FinalData = serde_json::from_value(envelope.data).map_err(|_| malformed)?;
    let text = data
        .data
        .words
        .iter()
        .flat_map(|word| word.text.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return Ok(None);
    }

    let start = data
        .data
        .words
        .iter()
        .filter_map(|word| milliseconds(&word.start_timestamp))
        .min()
        .ok_or(malformed)?;
    let end = data
        .data
        .words
        .iter()
        .filter_map(|word| milliseconds(&word.end_timestamp))
        .max()
        .filter(|end| *end >= start)
        .ok_or(malformed)?;
    let mut hash = Sha256::new();
    hash.update(data.data.participant.id.to_be_bytes());
    hash.update(start.to_be_bytes());
    hash.update(end.to_be_bytes());
    hash.update(text.as_bytes());

    let turn = FinalTurn {
        utterance_key: hash.finalize().into(),
        participant_id: data.data.participant.id,
        participant: data
            .data
            .participant
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("Participant")
            .to_owned(),
        text,
    };
    Ok(Some(ProviderEvent {
        bot: data.bot,
        action: Action::Turn(turn),
    }))
}

fn milliseconds(timestamp: &Option<Timestamp>) -> Option<i64> {
    let value = timestamp.as_ref()?.relative? * 1_000.0;
    (value.is_finite() && value >= 0.0 && value < i64::MAX as f64).then_some(value.round() as i64)
}
