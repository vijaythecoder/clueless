//! Storage for the live coach and the post-call review: the transcript window the
//! live coach reads, one live state document per call, one review per call, call
//! to-dos, and the "What Clueless should know" setting.

use std::sync::Arc;

use laravel::{db::sqlx::Row, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiResult, authorize, database_error, participants, reply, request_json, store};

const MAX_DOCUMENT_BYTES: usize = 128 * 1024;
const MAX_CONTEXT_BYTES: usize = 32 * 1024;

pub fn routes(route: &mut Router, credentials: Arc<[u8; 32]>) {
    let token = credentials.clone();
    route.get(
        "/conversations/{id}/coach/input",
        move |Params(id): Params<i64>, request: Request| input(id, request, token.clone()),
    );
    for kind in [Document::Live, Document::Review] {
        let read = credentials.clone();
        route.get(
            kind.path(),
            move |Params(id): Params<i64>, request: Request| {
                read_document(kind, id, request, read.clone())
            },
        );
        let write = credentials.clone();
        route.post(
            kind.path(),
            move |Params(id): Params<i64>, request: Request| {
                write_document(kind, id, request, write.clone())
            },
        );
    }
    let token = credentials.clone();
    route.post("/todos", move |request: Request| {
        todos(request, token.clone())
    });
    route.post("/settings", move |request: Request| {
        settings(request, credentials.clone())
    });
}

/// The last turns of a call, oldest first, for the live coach.
async fn input(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let db = store::connection().map_err(database_error)?;
    let salesperson_id = participants::salesperson_id(&db, id)
        .await
        .map_err(database_error)?;
    let rows = db
        .query(
            "SELECT id, source, speaker, participant_id, substr(text, 1, 2400) AS text FROM transcript_turns
                         WHERE conversation_id = ? ORDER BY id DESC LIMIT 60",
        )
        .bind(id)
        .select()
        .await
        .map_err(database_error)?;
    let turns = rows
        .iter()
        .rev()
        .map(|row| {
            let id: i64 = row.get("id");
            let source: String = row.get("source");
            let text: String = row.get("text");
            let speaker: Option<String> = row.get("speaker");
            let participant_id: Option<String> = row.get("participant_id");
            let role =
                participants::sales_role(participant_id.as_deref(), salesperson_id.as_deref());
            json!({"id":id, "source":source, "text":text, "speaker":speaker, "sales_role":role})
        })
        .collect::<Vec<_>>();
    reply(StatusCode::OK, json!(turns))
}

#[derive(Clone, Copy)]
enum Document {
    Live,
    Review,
}

impl Document {
    fn path(self) -> &'static str {
        match self {
            Self::Live => "/conversations/{id}/live",
            Self::Review => "/conversations/{id}/review",
        }
    }
}

async fn read_document(
    kind: Document,
    id: i64,
    request: Request,
    token: Arc<[u8; 32]>,
) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let db = store::connection().map_err(database_error)?;
    let row = db
        .query(match kind {
            Document::Live => "SELECT body FROM live_states WHERE conversation_id = ?",
            Document::Review => "SELECT body FROM call_reviews WHERE conversation_id = ?",
        })
        .bind(id)
        .select_one()
        .await
        .map_err(database_error)?;
    let body = row
        .map(|row| row.get::<String, _>("body"))
        .and_then(|body| serde_json::from_str(&body).ok())
        .unwrap_or(Value::Null);
    reply(StatusCode::OK, body)
}

async fn write_document(
    kind: Document,
    id: i64,
    request: Request,
    token: Arc<[u8; 32]>,
) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let body: Value = request_json(&request)?;
    let encoded = body.to_string();
    if !body.is_object() || encoded.len() > MAX_DOCUMENT_BYTES {
        return Err(StatusCode::BAD_REQUEST);
    }
    let db = store::connection().map_err(database_error)?;
    let mut tx = db.begin().await.map_err(database_error)?;
    let saved = tx
        .query(match kind {
            Document::Live => {
                "INSERT INTO live_states (conversation_id, body) SELECT id, ? FROM conversations WHERE id = ?
                 ON CONFLICT (conversation_id) DO UPDATE SET body = excluded.body,
                   updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')"
            }
            Document::Review => {
                "INSERT INTO call_reviews (conversation_id, body) SELECT id, ? FROM conversations WHERE id = ?
                 ON CONFLICT (conversation_id) DO UPDATE SET body = excluded.body"
            }
        })
        .bind(encoded)
        .bind(id)
        .statement()
        .await
        .map_err(database_error)?;
    if saved.rows_affected() == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    if let Document::Review = kind
        && let Some(title) = body["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty() && title.chars().count() <= 200)
    {
        tx.query(
            "UPDATE conversations SET title = ? WHERE id = ? AND (title IS NULL OR title = '')",
        )
        .bind(title.to_owned())
        .bind(id)
        .statement()
        .await
        .map_err(database_error)?;
    }
    tx.commit().await.map_err(database_error)?;
    reply(StatusCode::OK, body)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum TodoAction {
    List {
        conversation_id: Option<i64>,
    },
    Get {
        id: i64,
    },
    Add {
        conversation_id: i64,
        text: String,
    },
    Toggle {
        id: i64,
        done: bool,
        conversation_id: Option<i64>,
    },
    Delete {
        id: i64,
        conversation_id: Option<i64>,
    },
    /// Replace the generated, still-open to-dos of a call with a new set.
    Generated {
        conversation_id: i64,
        items: Vec<GeneratedTodo>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GeneratedTodo {
    text: String,
    tool: Option<Value>,
}

fn todo_text(text: &str) -> Result<String, StatusCode> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 1000 {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(text.to_owned())
}

async fn todos(request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let action: TodoAction = request_json(&request)?;
    let db = store::connection().map_err(database_error)?;
    let filter = match action {
        TodoAction::List { conversation_id } => conversation_id,
        TodoAction::Get { id } => {
            let item = list_todos(&db, None, Some(id))
                .await?
                .into_iter()
                .next()
                .ok_or(StatusCode::NOT_FOUND)?;
            return reply(StatusCode::OK, item);
        }
        TodoAction::Add {
            conversation_id,
            text,
        } => {
            let inserted = db
                .query(
                    "INSERT INTO call_todos (conversation_id, text)
                     SELECT id, ? FROM conversations WHERE id = ?",
                )
                .bind(todo_text(&text)?)
                .bind(conversation_id)
                .statement()
                .await
                .map_err(database_error)?;
            if inserted.rows_affected() == 0 {
                return Err(StatusCode::NOT_FOUND);
            }
            Some(conversation_id)
        }
        TodoAction::Toggle {
            id,
            done,
            conversation_id,
        } => {
            db.query("UPDATE call_todos SET done = ? WHERE id = ?")
                .bind(done)
                .bind(id)
                .statement()
                .await
                .map_err(database_error)?;
            conversation_id
        }
        TodoAction::Delete {
            id,
            conversation_id,
        } => {
            db.query("DELETE FROM call_todos WHERE id = ?")
                .bind(id)
                .statement()
                .await
                .map_err(database_error)?;
            conversation_id
        }
        TodoAction::Generated {
            conversation_id,
            items,
        } => {
            if items.len() > 20 {
                return Err(StatusCode::UNPROCESSABLE_ENTITY);
            }
            let mut tx = db.begin().await.map_err(database_error)?;
            tx.query(
                "DELETE FROM call_todos WHERE conversation_id = ? AND generated = 1 AND done = 0",
            )
            .bind(conversation_id)
            .statement()
            .await
            .map_err(database_error)?;
            for item in items {
                let tool = item
                    .tool
                    .filter(|tool| {
                        tool["server_label"].is_string()
                            && tool["name"].is_string()
                            && tool.to_string().len() < 1024
                    })
                    .map(|tool| tool.to_string());
                tx.query(
                    "INSERT INTO call_todos (conversation_id, text, generated, tool)
                     SELECT id, ?, 1, ? FROM conversations WHERE id = ?",
                )
                .bind(todo_text(&item.text)?)
                .bind(tool)
                .bind(conversation_id)
                .statement()
                .await
                .map_err(database_error)?;
            }
            tx.commit().await.map_err(database_error)?;
            Some(conversation_id)
        }
    };
    reply(
        StatusCode::OK,
        json!({"todos": list_todos(&db, filter, None).await?}),
    )
}

async fn list_todos(
    db: &store::Store,
    conversation_id: Option<i64>,
    id: Option<i64>,
) -> Result<Vec<Value>, StatusCode> {
    let rows = db
        .query(
            "SELECT call_todos.id, call_todos.conversation_id, call_todos.text, call_todos.done, call_todos.tool,
                    conversations.title AS conversation_title
             FROM call_todos JOIN conversations ON conversations.id = call_todos.conversation_id
             WHERE (?1 IS NULL OR call_todos.conversation_id = ?1) AND (?2 IS NULL OR call_todos.id = ?2)
               AND (?1 IS NOT NULL OR ?2 IS NOT NULL OR call_todos.done = 0)
             ORDER BY call_todos.conversation_id DESC, call_todos.id
             LIMIT 200",
        )
        .bind(conversation_id)
        .bind(id)
        .select()
        .await
        .map_err(database_error)?;
    Ok(rows
        .iter()
        .map(|row| {
            let tool: Option<String> = row.get("tool");
            json!({
                "id": row.get::<i64, _>("id"),
                "conversation_id": row.get::<i64, _>("conversation_id"),
                "conversation_title": row.get::<Option<String>, _>("conversation_title"),
                "text": row.get::<String, _>("text"),
                "done": row.get::<bool, _>("done"),
                "tool": tool.and_then(|tool| serde_json::from_str::<Value>(&tool).ok()),
            })
        })
        .collect())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum SettingsAction {
    Get,
    Save {
        context: String,
    },
    /// Whether Clueless windows show up when the user shares their screen.
    ScreenShare {
        visible: bool,
    },
}

async fn settings(request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let action: SettingsAction = request_json(&request)?;
    let db = store::connection().map_err(database_error)?;
    let change = match action {
        SettingsAction::Get => None,
        SettingsAction::Save { context } => {
            if context.len() > MAX_CONTEXT_BYTES {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            Some(("context", context))
        }
        SettingsAction::ScreenShare { visible } => Some((
            "screen_share_visible",
            if visible { "1" } else { "0" }.to_owned(),
        )),
    };
    if let Some((key, value)) = change {
        db.query(
            "INSERT INTO desktop_settings (key, value) VALUES (?, ?)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .statement()
        .await
        .map_err(database_error)?;
    }
    let value = |key: &'static str| {
        let db = &db;
        async move {
            db.query("SELECT value FROM desktop_settings WHERE key = ?")
                .bind(key)
                .select_one()
                .await
                .map(|row| {
                    row.map(|row| row.get::<String, _>("value"))
                        .unwrap_or_default()
                })
        }
    };
    let context = value("context").await.map_err(database_error)?;
    let visible = value("screen_share_visible")
        .await
        .map_err(database_error)?
        == "1";
    reply(
        StatusCode::OK,
        json!({"context": context, "screen_share_visible": visible}),
    )
}
