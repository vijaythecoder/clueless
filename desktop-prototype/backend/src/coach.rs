use std::sync::Arc;

use laravel::{db::sqlx::Row, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiResult, authorize, database_error, participants, reply, request_json, store};

#[derive(Deserialize)]
struct Run {
    through_turn_id: i64,
    template_id: String,
    revision: String,
    body: Value,
}

pub async fn list(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let db = store::connection().map_err(database_error)?;
    let rows = db
        .query(
            "SELECT id, through_turn_id, template_id, revision, body FROM coach_runs
                         WHERE conversation_id = ? ORDER BY id DESC LIMIT 30",
        )
        .bind(id)
        .select()
        .await
        .map_err(database_error)?;
    let runs = rows
        .iter()
        .map(|row| {
            let id: i64 = row.get("id");
            let through_turn_id: i64 = row.get("through_turn_id");
            let template_id: String = row.get("template_id");
            let revision: String = row.get("revision");
            let body: String = row.get("body");
            json!({"id":id, "through_turn_id":through_turn_id, "template_id":template_id, "revision":revision,
               "body":serde_json::from_str::<Value>(&body).unwrap_or(Value::Null)})
        })
        .collect::<Vec<_>>();
    reply(StatusCode::OK, json!(runs))
}

pub async fn input(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let db = store::connection().map_err(database_error)?;
    let salesperson_id = participants::salesperson_id(&db, id)
        .await
        .map_err(database_error)?;
    let rows = db
        .query(
            "SELECT id, source, speaker, participant_id, substr(text, 1, 2400) AS text FROM transcript_turns
                         WHERE conversation_id = ? ORDER BY id DESC LIMIT 24",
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

pub async fn save(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let run: Run = request_json(&request)?;
    let body = run.body.to_string();
    if run.template_id.is_empty()
        || run.template_id.len() > 128
        || run.revision.len() != 64
        || !run.revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !run.body.is_object()
        || body.len() > 32_768
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let db = store::connection().map_err(database_error)?;
    let mut tx = db.begin().await.map_err(database_error)?;
    tx.query(
        "INSERT INTO coach_runs (conversation_id, through_turn_id, template_id, revision, body)
              SELECT ?, id, ?, ?, ? FROM transcript_turns WHERE id = ? AND conversation_id = ?
              ON CONFLICT(conversation_id, through_turn_id, template_id, revision) DO NOTHING",
    )
    .bind(id)
    .bind(run.template_id.clone())
    .bind(run.revision.clone())
    .bind(body)
    .bind(run.through_turn_id)
    .bind(id)
    .statement()
    .await
    .map_err(database_error)?;
    let row = tx
        .query(
            "SELECT id, body FROM coach_runs WHERE conversation_id = ?
                        AND through_turn_id = ? AND template_id = ? AND revision = ?",
        )
        .bind(id)
        .bind(run.through_turn_id)
        .bind(run.template_id.clone())
        .bind(run.revision.clone())
        .select_one()
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let saved_id: i64 = row.get("id");
    let saved_body: String = row.get("body");
    tx.commit().await.map_err(database_error)?;
    reply(
        StatusCode::OK,
        json!({"id":saved_id, "through_turn_id":run.through_turn_id,
        "template_id":run.template_id, "revision":run.revision, "body":serde_json::from_str::<Value>(&saved_body).unwrap_or(Value::Null)}),
    )
}
