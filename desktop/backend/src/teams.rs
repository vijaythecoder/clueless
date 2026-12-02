use std::sync::Arc;

use laravel::{db::sqlx::Row, prelude::*};
use serde::{Deserialize, Serialize};

use crate::{ApiResult, authorize, database_error, reply, request_json, store};

#[derive(Deserialize, Serialize)]
struct Link {
    origin: String,
    remote_id: String,
}

pub fn routes(route: &mut Router, token: Arc<[u8; 32]>) {
    let create_token = token.clone();
    route.post("/teams/link", move |request: Request| {
        link(request, create_token.clone())
    });
    route.get(
        "/conversations/{id}/teams",
        move |Params(id): Params<i64>, request: Request| lookup(id, request, token.clone()),
    );
}

async fn link(request: Request, token: Arc<[u8; 32]>) -> ApiResult<store::Conversation> {
    authorize(&request, &token)?;
    let link: Link = request_json(&request)?;
    if link.origin.is_empty()
        || link.origin.len() > 2048
        || link.remote_id.is_empty()
        || link.remote_id.len() > 128
    {
        return Err(StatusCode::BAD_REQUEST);
    }

    let database = store::connection().map_err(database_error)?;
    let mut tx = database.begin().await.map_err(database_error)?;
    let existing = tx.query("UPDATE conversations SET status = 'recording', ended_at = NULL
        WHERE id = (SELECT conversation_id FROM teams_capture_links WHERE origin = ? AND remote_id = ?)
        RETURNING id, created_at, title, status, 1 AS is_teams, ended_at, NULL AS playbook_id, NULL AS who")
        .bind(link.origin.clone()).bind(link.remote_id.clone()).select_one().await.map_err(database_error)?;
    let row = if let Some(row) = existing {
        row
    } else {
        let row = tx
            .query(
                "INSERT INTO conversations (status) VALUES ('recording')
            RETURNING id, created_at, title, status, 1 AS is_teams, NULL AS ended_at, NULL AS playbook_id, NULL AS who",
            )
            .select_one()
            .await
            .map_err(database_error)?
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        let id: i64 = row.get("id");
        tx.query(
            "INSERT INTO teams_capture_links (conversation_id, origin, remote_id) VALUES (?, ?, ?)",
        )
        .bind(id)
        .bind(link.origin)
        .bind(link.remote_id)
        .statement()
        .await
        .map_err(database_error)?;
        row
    };
    let conversation = store::Conversation::from_row(row).map_err(database_error)?;
    tx.commit().await.map_err(database_error)?;
    reply(StatusCode::OK, conversation)
}

async fn lookup(id: i64, request: Request, token: Arc<[u8; 32]>) -> ApiResult<Link> {
    authorize(&request, &token)?;
    let database = store::connection().map_err(database_error)?;
    let link = database
        .query("SELECT origin, remote_id FROM teams_capture_links WHERE conversation_id = ?")
        .bind(id)
        .select_one()
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::NOT_FOUND)?;
    reply(
        StatusCode::OK,
        Link {
            origin: link.get("origin"),
            remote_id: link.get("remote_id"),
        },
    )
}
