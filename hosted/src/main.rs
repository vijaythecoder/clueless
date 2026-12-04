mod captures;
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
    preassigned: Option<Preassigned>,
    signing_key: Vec<u8>,
    control: Option<captures::Control>,
}

struct Preassigned {
    meeting_id: String,
    bot_id: String,
    viewers: [[u8; 32]; 2],
    unassigned_viewer: Option<[u8; 32]>,
}

impl Settings {
    fn load(app_url: &str) -> Result<Self, &'static str> {
        let signing_key = recall::decode_secret(&required("HOSTED_RECALL_SECRET")?)
            .ok_or("HOSTED_RECALL_SECRET must be a whsec_ base64 signing key")?;
        let control = captures::Control::load(app_url)?;
        let preassigned = Preassigned::load()?;
        if preassigned.is_none() && control.is_none() {
            return Err("Configure a preassigned meeting or dynamic Recall control");
        }
        if let (Some(preassigned), Some(control)) = (&preassigned, &control)
            && (preassigned
                .viewers
                .iter()
                .any(|token| control.uses_token(token))
                || preassigned
                    .unassigned_viewer
                    .is_some_and(|token| control.uses_token(&token)))
        {
            return Err("HOSTED_CONTROL_TOKEN must be distinct from the viewer tokens");
        }
        Ok(Self {
            preassigned,
            signing_key,
            control,
        })
    }

    fn authorize(&self, request: &Request, meeting_id: &str) -> Result<(), StatusCode> {
        self.preassigned
            .as_ref()
            .ok_or(StatusCode::NOT_FOUND)?
            .authorize(request, meeting_id)
    }
}

impl Preassigned {
    fn load() -> Result<Option<Self>, &'static str> {
        let meeting_id = env::var("HOSTED_MEETING_ID").ok();
        let bot_id = env::var("HOSTED_RECALL_BOT_ID").ok();
        let tokens = env::var("HOSTED_VIEWER_TOKENS").ok();
        let other = env::var("HOSTED_UNASSIGNED_VIEWER_TOKEN").ok();
        if meeting_id.is_none() && bot_id.is_none() && tokens.is_none() && other.is_none() {
            return Ok(None);
        }
        let meeting_id = meeting_id
            .filter(|id| !id.is_empty())
            .ok_or("HOSTED_MEETING_ID")?;
        let bot_id = bot_id
            .filter(|id| !id.is_empty())
            .ok_or("HOSTED_RECALL_BOT_ID")?;
        let tokens = tokens.ok_or("HOSTED_VIEWER_TOKENS")?;
        let (first, second) = tokens
            .split_once(',')
            .filter(|(first, second)| valid_token(first) && valid_token(second) && first != second)
            .ok_or(
                "HOSTED_VIEWER_TOKENS must contain two distinct tokens of 32 or more characters",
            )?;
        if other
            .as_deref()
            .is_some_and(|token| !valid_token(token) || [first, second].contains(&token))
        {
            return Err("HOSTED_UNASSIGNED_VIEWER_TOKEN must be a distinct token");
        }
        Ok(Some(Self {
            meeting_id,
            bot_id,
            viewers: [token_digest(first), token_digest(second)],
            unassigned_viewer: other.as_deref().map(token_digest),
        }))
    }

    fn authorize(&self, request: &Request, meeting_id: &str) -> Result<(), StatusCode> {
        let token = authorization_token(request).ok_or(StatusCode::UNAUTHORIZED)?;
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

fn authorization_token(request: &Request) -> Option<[u8; 32]> {
    request
        .header("authorization")
        .and_then(|header| header.split_once(' '))
        .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("Bearer") && valid_token(token))
        .map(|(_, token)| token_digest(token))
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
    let app_url = env::var("HOSTED_APP_URL").unwrap_or_else(|_| "http://127.0.0.1".to_owned());
    let settings = match Settings::load(&app_url) {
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
                let start_settings = settings.clone();
                route.post("/captures", move |request: Request| {
                    captures::start(request, start_settings.clone())
                });
                let connection_settings = settings.clone();
                route.get("/connection", move |request: Request| {
                    captures::connection(request, connection_settings.clone())
                });
                let stop_settings = settings.clone();
                route.post(
                    "/captures/{id}/stop",
                    move |Params(id): Params<String>, request: Request| {
                        captures::stop(id, request, stop_settings.clone())
                    },
                );
                let turns_settings = settings.clone();
                route.get(
                    "/captures/{id}/turns",
                    move |Params(id): Params<String>,
                          Query(cursor): Query<Cursor>,
                          request: Request| {
                        captures::turns(id, cursor, request, turns_settings.clone())
                    },
                );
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
    let Some(event) = recall::event(body)? else {
        return Ok(StatusCode::NO_CONTENT);
    };
    let store = store::connection().map_err(database_error)?;
    let meeting = if let Some(setup) = &settings.preassigned
        && setup.bot_id == event.bot.id
    {
        if !matches!(&event.action, recall::Action::Turn(_)) {
            return Ok(StatusCode::NO_CONTENT);
        }
        setup.meeting_id.clone()
    } else if settings.control.is_some() {
        let Some(id) = captures::resolve_bot(&store, &event.bot.id, event.bot.capture_hint())
            .await
            .map_err(database_error)?
        else {
            return Ok(StatusCode::NO_CONTENT);
        };
        id
    } else {
        return Ok(StatusCode::NO_CONTENT);
    };

    match event.action {
        recall::Action::Turn(turn) => {
            let bound = store::ingest(&store, &meeting, &event.bot.id, delivery, turn)
                .await
                .map_err(database_error)?;
            if !bound {
                return Err(StatusCode::CONFLICT);
            }
        }
        recall::Action::Ended(status) => {
            captures::finish(&store, &meeting, status)
                .await
                .map_err(database_error)?;
        }
        recall::Action::Observed => {}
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
