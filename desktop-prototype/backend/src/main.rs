mod coach;
mod history;
mod participants;
mod sales_tools;
mod store;
mod teams;
mod templates;
mod variables;

use std::{env, fs::OpenOptions, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

use laravel::axum::http::{HeaderName, header::CACHE_CONTROL};
use laravel::config::{Env, database::ConnectionConfig};
use laravel::crypt::{Cipher, Encrypter};
use laravel::db::sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use laravel::prelude::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const LOOPBACK: &str = "127.0.0.1";
const MAX_JSON_BYTES: usize = 256 * 1024;

#[derive(Serialize)]
struct Health {
    service: &'static str,
    status: &'static str,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Mic,
    System,
}

impl Source {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Mic => "mic",
            Self::System => "system",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TurnInput {
    source: Source,
    item_id: String,
    text: String,
    speaker: Option<String>,
    participant_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishInput {
    interrupted: bool,
}

type ApiResult<T> = Result<(StatusCode, [(HeaderName, &'static str); 1], Json<T>), StatusCode>;

fn main() -> ExitCode {
    let (serving, loopback_only) = serve_binding();
    if !loopback_only {
        eprintln!("The desktop backend only serves on 127.0.0.1");
        return ExitCode::FAILURE;
    }
    let Some(database_path) = env::var_os("DESKTOP_DB_PATH")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.file_name().is_some())
    else {
        eprintln!("DESKTOP_DB_PATH must be an absolute SQLite file path");
        return ExitCode::FAILURE;
    };
    let Some(token) = env::var("DESKTOP_API_TOKEN")
        .ok()
        .filter(|token| valid_token(token))
    else {
        eprintln!("DESKTOP_API_TOKEN must be a URL-safe token of 32–512 characters");
        return ExitCode::FAILURE;
    };
    let credentials = Arc::new(token_digest(&token));
    let parent_pipe = serving && env::var("DESKTOP_PARENT_PIPE").as_deref() == Ok("1");
    let data_path = database_path
        .parent()
        .expect("absolute database path has a parent");
    if std::fs::create_dir_all(data_path).is_err() {
        eprintln!("Could not prepare the desktop data directory");
        return ExitCode::FAILURE;
    }
    // Keep one service responsible for the database. Only its next launch may
    // mark calls left recording by the previous process as interrupted.
    let _database_owner = if serving {
        let mut lock_path = database_path.as_os_str().to_owned();
        lock_path.push(".lock");
        let Ok(file) = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
        else {
            eprintln!("Could not open the transcript database lock");
            return ExitCode::FAILURE;
        };
        if file.try_lock().is_err() {
            eprintln!("The transcript database is already open or could not be locked");
            return ExitCode::FAILURE;
        }
        Some(file)
    } else {
        None
    };
    let data_path = data_path.to_owned();
    let database = SqliteConnectOptions::new()
        .filename(database_path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
        .busy_timeout(Duration::from_secs(5));

    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "production"),
            ("APP_DEBUG", "false"),
            ("APP_URL", "http://127.0.0.1"),
            ("CACHE_STORE", "memory"),
        ]))
        .with_config(move |config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
            config.app.base_path = data_path;
            config.server.host = LOOPBACK.to_owned();
            config.database.default = "sqlite".into();
            config
                .database
                .connections
                .insert("sqlite".into(), ConnectionConfig::sqlite(database));
        })
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .booted(move |_| async move {
            if serving {
                let db = store::connection()?;
                store::recover_interrupted_conversations(&db).await?;
                sales_tools::recover_interrupted(&db).await?;
            }
            if parent_pipe {
                std::thread::Builder::new()
                    .name("desktop-parent-pipe".into())
                    .spawn(|| {
                        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
                        std::process::exit(0);
                    })?;
            }
            Ok::<(), laravel::Error>(())
        })
        .with_routing(move |routing, _| {
            routing.api_prefix("/api").api(move |route| {
                let health_credentials = credentials.clone();
                route.get("/health", move |request: Request| {
                    health(request, health_credentials.clone())
                });
                let read_credentials = credentials.clone();
                route.get("/conversations", move |request: Request| {
                    conversations(request, read_credentials.clone())
                });
                let new_credentials = credentials.clone();
                route.post("/conversations", move |request: Request| {
                    create_conversation(request, new_credentials.clone())
                });
                history::routes(route, credentials.clone());
                teams::routes(route, credentials.clone());
                participants::routes(route, credentials.clone());
                let sales_credentials = credentials.clone();
                route.post("/sales-tools", move |request: Request| {
                    sales_tools::handle(request, sales_credentials.clone())
                });
                let template_credentials = credentials.clone();
                route.post("/templates", move |request: Request| {
                    templates::handle(request, template_credentials.clone())
                });
                let variable_credentials = credentials.clone();
                route.post("/variables", move |request: Request| {
                    variables::handle(request, variable_credentials.clone())
                });
                let coach_reads = credentials.clone();
                route.get(
                    "/conversations/{id}/coach",
                    move |Params(id): Params<i64>, request: Request| {
                        coach::list(id, request, coach_reads.clone())
                    },
                );
                let coach_input = credentials.clone();
                route.get(
                    "/conversations/{id}/coach/input",
                    move |Params(id): Params<i64>, request: Request| {
                        coach::input(id, request, coach_input.clone())
                    },
                );
                let coach_writes = credentials.clone();
                route.post(
                    "/conversations/{id}/coach",
                    move |Params(id): Params<i64>, request: Request| {
                        coach::save(id, request, coach_writes.clone())
                    },
                );
                let finish_credentials = credentials.clone();
                route.post(
                    "/conversations/{id}/finish",
                    move |Params(id): Params<i64>, request: Request| {
                        finish_conversation(id, request, finish_credentials.clone())
                    },
                );
                let turn_credentials = credentials.clone();
                route.get(
                    "/conversations/{id}/turns",
                    move |Params(id): Params<i64>, request: Request| {
                        turns(id, request, turn_credentials.clone())
                    },
                );
                route.post(
                    "/conversations/{id}/turns",
                    move |Params(id): Params<i64>, request: Request| {
                        append_turn(id, request, credentials.clone())
                    },
                );
            });
        })
        .create()
        .run()
}

fn serve_binding() -> (bool, bool) {
    let mut args = env::args().skip(1);
    if args.next().as_deref() != Some("serve") {
        return (false, true);
    }
    while let Some(argument) = args.next() {
        if argument == "--host" && args.next().as_deref() != Some(LOOPBACK) {
            return (true, false);
        }
        if let Some(address) = argument.strip_prefix("--host=")
            && address != LOOPBACK
        {
            return (true, false);
        }
    }
    (true, true)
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

fn authorize(request: &Request, expected: &[u8; 32]) -> Result<(), StatusCode> {
    let received = request
        .header("authorization")
        .and_then(|header| header.split_once(' '))
        .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("Bearer") && valid_token(token))
        .map(|(_, token)| token_digest(token))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    bool::from(received.ct_eq(expected))
        .then_some(())
        .ok_or(StatusCode::UNAUTHORIZED)
}

fn request_json<T: DeserializeOwned>(request: &Request) -> Result<T, StatusCode> {
    if !request
        .header("content-type")
        .and_then(|header| header.split(';').next())
        .is_some_and(|content_type| content_type.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let body = request.content().ok_or(StatusCode::BAD_REQUEST)?;
    if body.len() > MAX_JSON_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)
}

fn reply<T>(status: StatusCode, value: T) -> ApiResult<T> {
    Ok((status, [(CACHE_CONTROL, "no-store")], Json(value)))
}

async fn health(request: Request, token: Arc<[u8; 32]>) -> ApiResult<Health> {
    authorize(&request, &token)?;
    let store = store::connection().map_err(database_error)?;
    if !store::is_ready(&store).await.map_err(database_error)? {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    reply(
        StatusCode::OK,
        Health {
            service: "clueless-desktop",
            status: "ok",
        },
    )
}

async fn create_conversation(
    request: Request,
    token: Arc<[u8; 32]>,
) -> ApiResult<store::Conversation> {
    authorize(&request, &token)?;
    let body: serde_json::Map<String, serde_json::Value> = request_json(&request)?;
    if !body.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let store = store::connection().map_err(database_error)?;
    let conversation = store::create_conversation(&store)
        .await
        .map_err(database_error)?;
    reply(StatusCode::CREATED, conversation)
}

async fn conversations(
    request: Request,
    token: Arc<[u8; 32]>,
) -> ApiResult<Vec<store::Conversation>> {
    authorize(&request, &token)?;
    let store = store::connection().map_err(database_error)?;
    let conversations = store::conversations(&store).await.map_err(database_error)?;
    reply(StatusCode::OK, conversations)
}

async fn finish_conversation(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<()> {
    authorize(&request, &token)?;
    let body: FinishInput = request_json(&request)?;
    let store = store::connection().map_err(database_error)?;
    if !store::finish_conversation(&store, id, body.interrupted)
        .await
        .map_err(database_error)?
    {
        return Err(StatusCode::NOT_FOUND);
    }
    reply(StatusCode::OK, ())
}

async fn turns(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Vec<store::Turn>> {
    authorize(&request, &token)?;
    let store = store::connection().map_err(database_error)?;
    let turns = store::turns(&store, id)
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    reply(StatusCode::OK, turns)
}

async fn append_turn(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<store::Turn> {
    authorize(&request, &token)?;
    let body: TurnInput = request_json(&request)?;
    let item_id = body.item_id.trim();
    let text = body.text.trim();
    if item_id.is_empty() || item_id.len() > 255 || text.is_empty() || text.len() > 50_000 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let store = store::connection().map_err(database_error)?;
    if body
        .speaker
        .as_ref()
        .is_some_and(|name| name.chars().count() > 500)
        || body
            .participant_id
            .as_ref()
            .is_some_and(|id| id.len() > 128)
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let (turn, inserted) = store::append_turn(
        &store,
        id,
        body.source.as_str(),
        item_id,
        text,
        body.speaker.as_deref(),
        body.participant_id.as_deref(),
    )
    .await
    .map_err(database_error)?
    .ok_or(StatusCode::NOT_FOUND)?;
    reply(
        if inserted {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        turn,
    )
}

fn database_error(_error: laravel::Error) -> StatusCode {
    eprintln!("The desktop SQLite operation failed");
    StatusCode::SERVICE_UNAVAILABLE
}
