mod recall;
mod store;

use std::{env, process::ExitCode, sync::Arc, time::Duration};

use laravel::axum::http::header::CACHE_CONTROL;
use laravel::config::Env;
use laravel::crypt::{Cipher, Encrypter};
use laravel::http::sse::{Event, EventStream};
use laravel::prelude::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

struct Settings {
    meeting_id: String,
    bot_id: String,
    signing_key: Vec<u8>,
    viewers: [[u8; 32]; 2],
    unassigned_viewer: Option<[u8; 32]>,
}

impl Settings {
    fn load() -> Result<Self, &'static str> {
        let meeting_id = required("HOSTED_MEETING_ID")?;
        let bot_id = required("HOSTED_RECALL_BOT_ID")?;
        let signing_key = recall::decode_secret(&required("HOSTED_RECALL_SECRET")?)
            .ok_or("HOSTED_RECALL_SECRET must be a whsec_ base64 signing key")?;
        let tokens = required("HOSTED_VIEWER_TOKENS")?;
        let (first, second) = tokens
            .split_once(',')
            .filter(|(first, second)| valid_token(first) && valid_token(second) && first != second)
            .ok_or(
                "HOSTED_VIEWER_TOKENS must contain two distinct tokens of 32 or more characters",
            )?;
        let other = env::var("HOSTED_UNASSIGNED_VIEWER_TOKEN").ok();
        if other
            .as_deref()
            .is_some_and(|token| !valid_token(token) || [first, second].contains(&token))
        {
            return Err("HOSTED_UNASSIGNED_VIEWER_TOKEN must be a distinct token");
        }
        Ok(Self {
            meeting_id,
            bot_id,
            signing_key,
            viewers: [token_digest(first), token_digest(second)],
            unassigned_viewer: other.as_deref().map(token_digest),
        })
    }

    fn authorize(&self, request: &Request, meeting_id: &str) -> Result<(), StatusCode> {
        let token = request
            .header("authorization")
            .and_then(|header| header.split_once(' '))
            .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("Bearer") && valid_token(token))
            .map(|(_, token)| token_digest(token))
            .ok_or(StatusCode::UNAUTHORIZED)?;

        if bool::from(token.ct_eq(&self.viewers[0]) | token.ct_eq(&self.viewers[1])) {
            return if meeting_id == self.meeting_id {
                Ok(())
            } else {
                Err(StatusCode::NOT_FOUND)
            };
        }
        if self
            .unassigned_viewer
            .is_some_and(|other| bool::from(token.ct_eq(&other)))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Err(StatusCode::UNAUTHORIZED)
    }
}

fn valid_token(token: &str) -> bool {
    (32..=512).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn token_digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn required(name: &'static str) -> Result<String, &'static str> {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or(name)
}

fn main() -> ExitCode {
    let settings = match Settings::load() {
        Ok(settings) => Arc::new(settings),
        Err(error) => {
            eprintln!("Invalid or missing prototype configuration: {error}");
            return ExitCode::FAILURE;
        }
    };
    let Ok(url) = required("HOSTED_DATABASE_URL") else {
        eprintln!("HOSTED_DATABASE_URL is required");
        return ExitCode::FAILURE;
    };
    if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
        eprintln!("HOSTED_DATABASE_URL must point to a Postgres database");
        return ExitCode::FAILURE;
    }
    let app_url = env::var("HOSTED_APP_URL").unwrap_or_else(|_| "http://127.0.0.1".to_owned());

    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "production"),
            ("APP_DEBUG", "false"),
            ("APP_URL", &app_url),
            ("APP_BASE_PATH", env!("CARGO_MANIFEST_DIR")),
            ("CACHE_STORE", "memory"),
            ("DB_CONNECTION", "pgsql"),
            ("DATABASE_URL", &url),
        ]))
        .with_config(|config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_routing(move |routing, _| {
            routing.health("/up").api_prefix("").api(move |route| {
                let webhook_settings = settings.clone();
                route.post("/webhooks/recall", move |request: Request| {
                    webhook(request, webhook_settings.clone())
                });
                let transcript_settings = settings.clone();
                route.get(
                    "/meetings/{meeting}/transcript",
                    move |Params(meeting): Params<String>,
                          Query(cursor): Query<Cursor>,
                          request: Request| {
                        transcript(meeting, cursor, request, transcript_settings.clone())
                    },
                );
                route.get(
                    "/meetings/{meeting}/stream",
                    move |Params(meeting): Params<String>,
                          Query(cursor): Query<Cursor>,
                          request: Request| {
                        stream(meeting, cursor, request, settings.clone())
                    },
                );
            });
        })
        .create()
        .run()
}

#[laravel::query]
struct Cursor {
    after: Option<String>,
}

impl Cursor {
    fn value(&self, last_event_id: Option<&str>) -> Result<i64, StatusCode> {
        match last_event_id.or(self.after.as_deref()) {
            None => Ok(0),
            Some(value) => value
                .parse::<i64>()
                .ok()
                .filter(|cursor| *cursor >= 0)
                .ok_or(StatusCode::BAD_REQUEST),
        }
    }
}

#[derive(Serialize)]
struct Transcript {
    turns: Vec<store::Turn>,
    cursor: i64,
}

async fn webhook(request: Request, settings: Arc<Settings>) -> Result<StatusCode, StatusCode> {
    let (delivery, body) = recall::verified_body(&request, &settings.signing_key)?;
    let Some(turn) = recall::final_turn(body, &settings.bot_id)? else {
        return Ok(StatusCode::NO_CONTENT);
    };
    let store = store::connection().map_err(database_error)?;
    let bound = store::ingest(
        &store,
        &settings.meeting_id,
        &settings.bot_id,
        delivery,
        turn,
    )
    .await
    .map_err(database_error)?;
    if !bound {
        return Err(StatusCode::CONFLICT);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn transcript(
    meeting: String,
    cursor: Cursor,
    request: Request,
    settings: Arc<Settings>,
) -> Result<impl IntoResponse, StatusCode> {
    settings.authorize(&request, &meeting)?;
    let after = cursor.value(None)?;
    let store = store::connection().map_err(database_error)?;
    let turns = store::page(&store, &meeting, after)
        .await
        .map_err(database_error)?;
    let cursor = turns.last().map_or(after, |turn| turn.id);
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(Transcript { turns, cursor }),
    ))
}

async fn stream(
    meeting: String,
    cursor: Cursor,
    request: Request,
    settings: Arc<Settings>,
) -> Result<EventStream, StatusCode> {
    settings.authorize(&request, &meeting)?;
    let mut after = cursor.value(request.header("last-event-id"))?;
    let store = store::connection().map_err(database_error)?;
    let events = async_stream::stream! {
        loop {
            let turns = match store::page(&store, &meeting, after).await {
                Ok(turns) => turns,
                Err(error) => {
                    database_error(error);
                    break;
                }
            };
            let more = turns.len() == store::PAGE_SIZE;
            for turn in turns {
                after = turn.id;
                yield Event::new("transcript", Json(turn)).id(after.to_string());
            }
            if !more {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    };

    Ok(EventStream::new(events)
        .without_end_event()
        .keep_alive(1.seconds())
        .with_header(CACHE_CONTROL, "no-store")
        .with_header("x-accel-buffering", "no"))
}

fn database_error(_error: laravel::Error) -> StatusCode {
    eprintln!("Hosted transcript database operation failed");
    StatusCode::SERVICE_UNAVAILABLE
}
