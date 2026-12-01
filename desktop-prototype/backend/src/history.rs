use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use laravel::{
    db::sqlx::{
        self, Connection, Row, SqliteConnection,
        sqlite::{SqliteConnectOptions, SqliteRow},
    },
    prelude::{Params, Request, Router, StatusCode},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{ApiResult, authorize, database_error, reply, request_json, store};

#[path = "history_assets.rs"]
mod assets;

#[derive(Serialize)]
struct ConversationDetails {
    title: Option<String>,
    notes: Option<String>,
    ended_at: Option<String>,
    imported: bool,
    legacy_metadata: Option<Value>,
    insights: Vec<Insight>,
}

#[derive(Serialize)]
struct Insight {
    id: i64,
    kind: String,
    data: Value,
    captured_at: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConversationEdits {
    title: String,
    notes: String,
}

#[derive(Default, Serialize)]
struct ImportResult {
    sources: usize,
    conversations: u64,
    turns: u64,
    insights: u64,
    templates: u64,
    variables: u64,
}

pub fn routes(route: &mut Router, credentials: Arc<[u8; 32]>) {
    let read = credentials.clone();
    route.get(
        "/conversations/{id}/details",
        move |Params(id): Params<i64>, request: Request| details(id, request, read.clone()),
    );
    let update = credentials.clone();
    route.patch(
        "/conversations/{id}",
        move |Params(id): Params<i64>, request: Request| {
            update_conversation(id, request, update.clone())
        },
    );
    let delete = credentials.clone();
    route.delete(
        "/conversations/{id}",
        move |Params(id): Params<i64>, request: Request| {
            delete_conversation(id, request, delete.clone())
        },
    );
    route.post("/history/import", move |request: Request| {
        import_legacy_history(request, credentials.clone())
    });
}

async fn details(
    id: i64,
    request: Request,
    token: Arc<[u8; 32]>,
) -> ApiResult<ConversationDetails> {
    authorize(&request, &token)?;
    let store = store::connection().map_err(database_error)?;
    let result = load_details(&store, id)
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    reply(StatusCode::OK, result)
}

async fn load_details(
    store: &store::Store,
    id: i64,
) -> laravel::Result<Option<ConversationDetails>> {
    let conversation = store
        .query(
            "SELECT title, notes, ended_at, legacy_key IS NOT NULL AS imported, legacy_metadata
                FROM conversations WHERE id = ?",
        )
        .bind(id)
        .select_one()
        .await?;
    let Some(conversation) = conversation else {
        return Ok(None);
    };
    let insights = store
        .query("SELECT id, kind, data, captured_at FROM conversation_insights WHERE conversation_id = ? ORDER BY id")
        .bind(id)
        .select()
        .await?
        .into_iter()
        .map(|row| -> laravel::Result<Insight> {
            let data: String = row.try_get("data")?;
            Ok(Insight {
                id: row.try_get("id")?,
                kind: row.try_get("kind")?,
                data: serde_json::from_str(&data).unwrap_or(Value::String(data)),
                captured_at: row.try_get("captured_at")?,
            })
        })
        .collect::<laravel::Result<_>>()?;
    let legacy_metadata: Option<String> = conversation.try_get("legacy_metadata")?;
    Ok(Some(ConversationDetails {
        title: conversation.try_get("title")?,
        notes: conversation.try_get("notes")?,
        ended_at: conversation.try_get("ended_at")?,
        imported: conversation.try_get("imported")?,
        legacy_metadata: legacy_metadata.and_then(|value| serde_json::from_str(&value).ok()),
        insights,
    }))
}

async fn update_conversation(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<()> {
    authorize(&request, &token)?;
    let edits: ConversationEdits = request_json(&request)?;
    let title = edits.title.trim();
    if title.chars().count() > 255 || edits.notes.len() > 65_536 {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let store = store::connection().map_err(database_error)?;
    let result = store
        .query("UPDATE conversations SET title = NULLIF(?, ''), notes = NULLIF(?, '') WHERE id = ?")
        .bind(title.to_owned())
        .bind(edits.notes)
        .bind(id)
        .statement()
        .await
        .map_err(database_error)?;
    if result.rows_affected() == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    reply(StatusCode::OK, ())
}

async fn delete_conversation(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<()> {
    authorize(&request, &token)?;
    let store = store::connection().map_err(database_error)?;
    let mut tx = store.begin().await.map_err(database_error)?;
    tx.query(
        "DELETE FROM transcript_turns WHERE conversation_id = ? AND EXISTS
            (SELECT 1 FROM conversations WHERE id = ? AND status != 'recording')",
    )
    .bind(id)
    .bind(id)
    .statement()
    .await
    .map_err(database_error)?;
    let deleted = tx
        .query("DELETE FROM conversations WHERE id = ? AND status != 'recording'")
        .bind(id)
        .statement()
        .await
        .map_err(database_error)?;
    if deleted.rows_affected() == 0 {
        let existing = tx
            .query("SELECT id FROM conversations WHERE id = ?")
            .bind(id)
            .select_one()
            .await
            .map_err(database_error)?;
        return Err(if existing.is_some() {
            StatusCode::CONFLICT
        } else {
            StatusCode::NOT_FOUND
        });
    }
    tx.commit().await.map_err(database_error)?;
    reply(StatusCode::OK, ())
}

async fn import_legacy_history(request: Request, token: Arc<[u8; 32]>) -> ApiResult<ImportResult> {
    authorize(&request, &token)?;
    let _: Option<()> = request_json(&request)?;
    let store = store::connection().map_err(database_error)?;
    let mut result = ImportResult::default();
    let mut paths = HashSet::new();
    for path in legacy_paths()
        .into_iter()
        .filter_map(|path| path.canonicalize().ok())
    {
        if path.is_file() && paths.insert(path.clone()) {
            import_database(&store, &path, &mut result)
                .await
                .map_err(database_error)?;
        }
    }
    reply(StatusCode::OK, result)
}

fn legacy_paths() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let support = PathBuf::from(home).join("Library/Application Support");
    ["Clueless", "clueless", "clueless-dev", "com.clueless.app"]
        .into_iter()
        .flat_map(|name| {
            [
                "storage/nativephp.sqlite",
                "database/database.sqlite",
                "database.sqlite",
            ]
            .map(|path| support.join(name).join(path))
        })
        .collect()
}

async fn import_database(
    store: &store::Store,
    path: &Path,
    result: &mut ImportResult,
) -> laravel::Result<()> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .create_if_missing(false)
        .busy_timeout(Duration::from_secs(2))
        .pragma("query_only", "ON")
        .pragma("trusted_schema", "OFF");
    let mut connection = SqliteConnection::connect_with(&options).await?;
    let mut source = connection.begin().await?;
    let has_assets = assets::import(store, &mut source, result).await?;
    let Some(session_fields) = columns(&mut source, "conversation_sessions").await? else {
        if has_assets {
            result.sources += 1;
        }
        return Ok(());
    };
    let transcript_fields = columns(&mut source, "conversation_transcripts").await?;
    let insight_fields = columns(&mut source, "conversation_insights").await?;
    let session_fields = projection(
        &session_fields,
        &[
            "ended_at",
            "title",
            "user_notes",
            "customer_name",
            "customer_company",
            "template_used",
            "duration_seconds",
            "final_intent",
            "final_buying_stage",
            "final_engagement_level",
            "final_sentiment",
            "ai_summary",
        ],
    );
    // Projections interpolate fixed column names only. All row values are bound.
    let sessions = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT id, started_at, {session_fields} FROM conversation_sessions ORDER BY started_at, id",
    )))
    .fetch_all(&mut *source)
    .await?;
    result.sources += 1;
    for row in sessions {
        let legacy_id: i64 = row.try_get("id")?;
        let started_at: String = row.try_get("started_at")?;
        let ended_at: Option<String> = row.try_get("ended_at")?;
        let status = if ended_at.is_some() {
            "completed"
        } else {
            "interrupted"
        };
        let key = format!(
            "legacy:{:x}",
            Sha256::digest(format!("{legacy_id}\0{started_at}"))
        );
        let metadata = json!({
            "customer_name": row.try_get::<Option<String>, _>("customer_name")?,
            "customer_company": row.try_get::<Option<String>, _>("customer_company")?,
            "template_used": row.try_get::<Option<String>, _>("template_used")?,
            "duration_seconds": row.try_get::<Option<i64>, _>("duration_seconds")?,
            "final_intent": row.try_get::<Option<String>, _>("final_intent")?,
            "final_buying_stage": row.try_get::<Option<String>, _>("final_buying_stage")?,
            "final_engagement_level": row.try_get::<Option<i64>, _>("final_engagement_level")?,
            "final_sentiment": row.try_get::<Option<String>, _>("final_sentiment")?,
            "ai_summary": row.try_get::<Option<String>, _>("ai_summary")?,
        });
        let mut destination = store.begin().await?;
        let inserted = destination.query(
            "INSERT INTO conversations (created_at, ended_at, status, title, notes, legacy_key, legacy_metadata)
             VALUES (COALESCE(strftime('%Y-%m-%dT%H:%M:%fZ', ?1), ?1),
                     COALESCE(strftime('%Y-%m-%dT%H:%M:%fZ', ?2), ?2), ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (legacy_key) DO NOTHING",
        )
        .bind(started_at)
        .bind(ended_at)
        .bind(status)
        .bind(row.try_get::<Option<String>, _>("title")?)
        .bind(row.try_get::<Option<String>, _>("user_notes")?)
        .bind(key.clone())
        .bind(metadata.to_string())
        .statement()
        .await?;
        let conversation = destination
            .query("SELECT id FROM conversations WHERE legacy_key = ?")
            .bind(key)
            .select_one()
            .await?
            .ok_or_else(|| {
                std::io::Error::other("Legacy conversation insert did not return a row")
            })?;
        let conversation_id = conversation.try_get::<i64, _>("id")?;
        let mut turns = 0;
        let mut insights = 0;
        if let Some(fields) = &transcript_fields {
            let fields = projection(
                fields,
                &[
                    "spoken_at",
                    "source_stream",
                    "openai_item_id",
                    "provider",
                    "provider_item_id",
                    "metadata",
                    "started_offset_ms",
                    "ended_offset_ms",
                    "status",
                    "group_id",
                    "system_category",
                ],
            );
            let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT id, speaker, text, {fields} FROM conversation_transcripts WHERE session_id = ? ORDER BY order_index, id",
            )))
            .bind(legacy_id)
            .fetch_all(&mut *source)
            .await?;
            for turn in rows {
                let text: String = turn.try_get("text")?;
                let state: Option<String> = turn.try_get("status")?;
                if text.trim().is_empty() || state.as_deref().is_some_and(|state| state != "final")
                {
                    continue;
                }
                let speaker: String = turn.try_get("speaker")?;
                let stream: Option<String> = turn.try_get("source_stream")?;
                let channel = match stream.as_deref().unwrap_or(&speaker) {
                    "salesperson" | "mic" => "mic",
                    _ => "system",
                };
                let turn_metadata = json!({
                    "source_stream": stream,
                    "openai_item_id": turn.try_get::<Option<String>, _>("openai_item_id")?,
                    "provider_item_id": turn.try_get::<Option<String>, _>("provider_item_id")?,
                    "group_id": turn.try_get::<Option<String>, _>("group_id")?,
                    "system_category": turn.try_get::<Option<String>, _>("system_category")?,
                    "metadata": parse_optional_json(&turn, "metadata")?,
                });
                for (part, text) in chunks(&text, 50_000).enumerate() {
                    let id = format!("legacy:{}:{part}", turn.try_get::<i64, _>("id")?);
                    turns += destination.query(
                        "INSERT INTO transcript_turns
                         (conversation_id, source, item_id, text, speaker, spoken_at, provider, metadata, started_offset_ms, ended_offset_ms)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                         ON CONFLICT (conversation_id, source, item_id) DO NOTHING",
                    )
                    .bind(conversation_id)
                    .bind(channel)
                    .bind(id)
                    .bind(text.to_owned())
                    .bind(speaker.clone())
                    .bind(turn.try_get::<Option<String>, _>("spoken_at")?)
                    .bind(turn.try_get::<Option<String>, _>("provider")?)
                    .bind(turn_metadata.to_string())
                    .bind(turn.try_get::<Option<i64>, _>("started_offset_ms")?)
                    .bind(turn.try_get::<Option<i64>, _>("ended_offset_ms")?)
                    .statement()
                    .await?
                    .rows_affected();
                }
            }
        }
        if let Some(fields) = &insight_fields {
            let fields = projection(
                fields,
                &[
                    "tool_call_id",
                    "card_type",
                    "approval_status",
                    "metadata",
                    "semantic_key",
                ],
            );
            let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT id, insight_type, data, captured_at, {fields} FROM conversation_insights WHERE session_id = ? ORDER BY captured_at, id",
            )))
            .bind(legacy_id)
            .fetch_all(&mut *source)
            .await?;
            for insight in rows {
                let data = json!({
                    "content": parse_optional_json(&insight, "data")?,
                    "tool_call_id": insight.try_get::<Option<String>, _>("tool_call_id")?,
                    "card_type": insight.try_get::<Option<String>, _>("card_type")?,
                    "approval_status": insight.try_get::<Option<String>, _>("approval_status")?,
                    "metadata": parse_optional_json(&insight, "metadata")?,
                    "semantic_key": insight.try_get::<Option<String>, _>("semantic_key")?,
                });
                insights += destination.query(
                    "INSERT INTO conversation_insights (conversation_id, kind, item_key, data, captured_at)
                     VALUES (?, ?, ?, ?, ?) ON CONFLICT (conversation_id, item_key) DO NOTHING",
                )
                .bind(conversation_id)
                .bind(insight.try_get::<String, _>("insight_type")?)
                .bind(format!("legacy:{}", insight.try_get::<i64, _>("id")?))
                .bind(data.to_string())
                .bind(insight.try_get::<String, _>("captured_at")?)
                .statement()
                .await?
                .rows_affected();
            }
        }
        destination.commit().await?;
        result.conversations += inserted.rows_affected();
        result.turns += turns;
        result.insights += insights;
    }
    Ok(())
}

async fn columns(
    source: &mut SqliteConnection,
    table: &str,
) -> laravel::Result<Option<HashSet<String>>> {
    let rows = sqlx::query("SELECT name FROM pragma_table_info(?) WHERE EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?)")
        .bind(table)
        .bind(table)
        .fetch_all(source)
        .await?;
    let names = rows
        .into_iter()
        .map(|row| row.try_get("name"))
        .collect::<Result<HashSet<_>, _>>()?;
    Ok((!names.is_empty()).then_some(names))
}

fn projection(columns: &HashSet<String>, names: &[&str]) -> String {
    names
        .iter()
        .map(|name| {
            if columns.contains(*name) {
                (*name).to_owned()
            } else {
                format!("NULL AS {name}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn parse_optional_json(row: &SqliteRow, column: &str) -> laravel::Result<Option<Value>> {
    let raw: Option<String> = row.try_get(column)?;
    Ok(raw.map(|raw| serde_json::from_str(&raw).unwrap_or(Value::String(raw))))
}

fn chunks(mut text: &str, limit: usize) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let boundary = text
            .char_indices()
            .nth(limit)
            .map_or(text.len(), |(index, _)| index);
        let (part, rest) = text.split_at(boundary);
        text = rest;
        Some(part)
    })
}
