use std::sync::Arc;

use laravel::{db::sqlx::Row, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiResult, authorize, database_error, reply, request_json, store};

#[derive(Deserialize)]
struct Run {
    through_turn_id: i64,
    template_id: String,
    body: Value,
}

pub async fn list(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let db = store::connection().map_err(database_error)?;
    let rows = db
        .query(
            "SELECT id, through_turn_id, template_id, body FROM coach_runs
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
            let body: String = row.get("body");
            json!({"id":id, "through_turn_id":through_turn_id, "template_id":template_id,
               "body":serde_json::from_str::<Value>(&body).unwrap_or(Value::Null)})
        })
        .collect::<Vec<_>>();
    reply(StatusCode::OK, json!(runs))
}

pub async fn input(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let db = store::connection().map_err(database_error)?;
    let rows = db
        .query(
            "SELECT id, source, substr(text, 1, 2400) AS text FROM transcript_turns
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
            json!({"id":id, "source":source, "text":text})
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
        || !run.body.is_object()
        || body.len() > 32_768
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let db = store::connection().map_err(database_error)?;
    let mut tx = db.begin().await.map_err(database_error)?;
    tx.query(
        "INSERT INTO coach_runs (conversation_id, through_turn_id, template_id, body)
              SELECT ?, id, ?, ? FROM transcript_turns WHERE id = ? AND conversation_id = ?
              ON CONFLICT(conversation_id, through_turn_id, template_id) DO NOTHING",
    )
    .bind(id)
    .bind(run.template_id.clone())
    .bind(body)
    .bind(run.through_turn_id)
    .bind(id)
    .statement()
    .await
    .map_err(database_error)?;
    let row = tx
        .query(
            "SELECT id, body FROM coach_runs WHERE conversation_id = ?
                        AND through_turn_id = ? AND template_id = ?",
        )
        .bind(id)
        .bind(run.through_turn_id)
        .bind(run.template_id.clone())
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
        "template_id":run.template_id, "body":serde_json::from_str::<Value>(&saved_body).unwrap_or(Value::Null)}),
    )
}
