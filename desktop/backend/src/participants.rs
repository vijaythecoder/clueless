use std::sync::Arc;

use laravel::{
    db::sqlx::Row,
    prelude::{Params, Request, Router, StatusCode},
};
use serde::{Deserialize, Serialize};

use crate::{ApiResult, authorize, database_error, reply, request_json, store};

#[derive(Serialize)]
struct Participant {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct Participants {
    salesperson_id: Option<String>,
    participants: Vec<Participant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    participant_id: Option<String>,
}

pub fn routes(route: &mut Router, credentials: Arc<[u8; 32]>) {
    let read = credentials.clone();
    route.get(
        "/conversations/{id}/participants",
        move |Params(id): Params<i64>, request: Request| list(id, request, read.clone()),
    );
    route.patch(
        "/conversations/{id}/participants",
        move |Params(id): Params<i64>, request: Request| assign(id, request, credentials.clone()),
    );
}

async fn list(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Participants> {
    authorize(&request, &token)?;
    let store = store::connection().map_err(database_error)?;
    let details = load(&store, id)
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    reply(StatusCode::OK, details)
}

async fn assign(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Participants> {
    authorize(&request, &token)?;
    let Assignment { participant_id } = request_json(&request)?;
    if participant_id
        .as_deref()
        .is_some_and(|part| part.trim().is_empty() || part.len() > 255)
    {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let store = store::connection().map_err(database_error)?;
    let update = store
        .query(
            "UPDATE conversations SET salesperson_participant_id = ?1
         WHERE id = ?2 AND (?1 IS NULL OR EXISTS (
             SELECT 1 FROM transcript_turns WHERE conversation_id = ?2 AND participant_id = ?1
         ))",
        )
        .bind(participant_id)
        .bind(id)
        .statement()
        .await
        .map_err(database_error)?;
    let details = load(&store, id)
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if update.rows_affected() == 0 {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    reply(StatusCode::OK, details)
}

async fn load(store: &store::Store, conversation_id: i64) -> laravel::Result<Option<Participants>> {
    let Some(settings) = store
        .query("SELECT salesperson_participant_id FROM conversations WHERE id = ?")
        .bind(conversation_id)
        .select_one()
        .await?
    else {
        return Ok(None);
    };
    let participants = store
        .query(
            "WITH participants AS (
                SELECT participant_id, min(id) AS first_seen,
                       coalesce(max(CASE WHEN trim(speaker) != '' THEN id END), max(id)) AS label_turn_id
                FROM transcript_turns
                WHERE conversation_id = ? AND participant_id IS NOT NULL
                GROUP BY participant_id
             )
             SELECT participants.participant_id, transcript_turns.speaker
             FROM participants JOIN transcript_turns ON transcript_turns.id = participants.label_turn_id
             ORDER BY participants.first_seen",
        )
        .bind(conversation_id)
        .select()
        .await?
        .into_iter()
        .enumerate()
        .map(|(index, row)| -> laravel::Result<Participant> {
            let name: Option<String> = row.try_get("speaker")?;
            Ok(Participant {
                id: row.try_get("participant_id")?,
                name: name.filter(|name| !name.trim().is_empty()).unwrap_or_else(|| format!("Participant {}", index + 1)),
            })
        })
        .collect::<laravel::Result<_>>()?;
    Ok(Some(Participants {
        salesperson_id: settings.try_get("salesperson_participant_id")?,
        participants,
    }))
}

pub async fn salesperson_id(
    store: &store::Store,
    conversation_id: i64,
) -> laravel::Result<Option<String>> {
    let row = store
        .query("SELECT salesperson_participant_id FROM conversations WHERE id = ?")
        .bind(conversation_id)
        .select_one()
        .await?;
    match row {
        Some(row) => Ok(row.try_get("salesperson_participant_id")?),
        None => Ok(None),
    }
}

pub fn sales_role(
    participant_id: Option<&str>,
    salesperson_id: Option<&str>,
) -> Option<&'static str> {
    let participant = participant_id?;
    let salesperson = salesperson_id?;
    Some(if participant == salesperson {
        "salesperson"
    } else {
        "customer"
    })
}
