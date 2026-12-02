//! Playbooks (stored in `desktop_templates`). A playbook tells the live coach how to
//! help and seeds the call plan: Discover and Close steps, plus Show steps that are
//! always included. The remaining Show steps are built live from the customer's pains.

use std::sync::Arc;

use laravel::{db::sqlx::Row, prelude::*};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{ApiResult, authorize, database_error, reply, request_json, store};

const MAX_STEPS: usize = 12;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List,
    Get { id: String },
    Save { playbook: Playbook },
    Delete { id: String },
    Use { id: String },
}

#[derive(Deserialize, Serialize)]
pub struct Playbook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: String,
    #[serde(default)]
    description: Option<String>,
    prompt: String,
    #[serde(default)]
    discover: Vec<String>,
    #[serde(default)]
    always: Vec<String>,
    #[serde(default)]
    close: Vec<String>,
    #[serde(default)]
    is_system: bool,
    #[serde(default)]
    usage_count: i64,
}

pub async fn handle(request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let action = request_json(&request)?;
    let store = store::connection().map_err(database_error)?;

    let result = match action {
        Action::List => json!({"playbooks": list(&store).await?}),
        Action::Get { id } => json!(get(&store, &id).await?.ok_or(StatusCode::NOT_FOUND)?),
        Action::Save { playbook } => {
            let mut playbook = clean(playbook)?;
            let existing = match &playbook.id {
                Some(id) => get(&store, id).await?,
                None => None,
            };
            playbook.is_system = existing.as_ref().is_some_and(|saved| saved.is_system);
            playbook.usage_count = existing.map_or(0, |saved| saved.usage_count);
            let id = save(&store, playbook).await?;
            json!({"playbooks": list(&store).await?, "saved_id": id})
        }
        Action::Delete { id } => {
            let result = store
                .query("DELETE FROM desktop_templates WHERE id = ? AND (SELECT count(*) FROM desktop_templates) > 1")
                .bind(id)
                .statement()
                .await
                .map_err(database_error)?;
            if result.rows_affected() == 0 {
                return Err(StatusCode::CONFLICT);
            }
            json!({"playbooks": list(&store).await?})
        }
        Action::Use { id } => {
            let updated = store
                .query("UPDATE desktop_templates SET usage_count = usage_count + 1 WHERE id = ?")
                .bind(id)
                .statement()
                .await
                .map_err(database_error)?;
            if updated.rows_affected() == 0 {
                return Err(StatusCode::NOT_FOUND);
            }
            json!({"ok": true})
        }
    };
    reply(StatusCode::OK, result)
}

fn steps(values: Vec<String>) -> Result<Vec<String>, StatusCode> {
    let steps: Vec<String> = values
        .into_iter()
        .map(|step| step.trim().to_owned())
        .filter(|step| !step.is_empty())
        .collect();
    if steps.len() > MAX_STEPS || steps.iter().any(|step| step.chars().count() > 200) {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(steps)
}

fn clean(mut playbook: Playbook) -> Result<Playbook, StatusCode> {
    let valid_id = playbook.id.as_ref().is_none_or(|id| {
        (1..=80).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    playbook.name = playbook.name.trim().to_owned();
    playbook.prompt = playbook.prompt.trim().to_owned();
    playbook.description = playbook
        .description
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    if !valid_id
        || playbook.name.is_empty()
        || playbook.name.chars().count() > 120
        || playbook.prompt.is_empty()
        || playbook.prompt.len() > 16 * 1024
        || playbook
            .description
            .as_ref()
            .is_some_and(|text| text.chars().count() > 200)
    {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    playbook.discover = steps(playbook.discover)?;
    playbook.always = steps(playbook.always)?;
    playbook.close = steps(playbook.close)?;
    Ok(playbook)
}

async fn save(store: &store::Store, playbook: Playbook) -> Result<String, StatusCode> {
    let row = store
        .query(
            "INSERT INTO desktop_templates (id, document, usage_count)
             VALUES (COALESCE(?, lower(hex(randomblob(16)))), ?, ?)
             ON CONFLICT (id) DO UPDATE SET document = excluded.document RETURNING id",
        )
        .bind(playbook.id.clone())
        .bind(encode(&playbook)?)
        .bind(playbook.usage_count)
        .select_one()
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    row.try_get("id")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn encode(playbook: &Playbook) -> Result<String, StatusCode> {
    let mut value =
        serde_json::to_value(playbook).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if let Value::Object(fields) = &mut value {
        fields.remove("id");
        fields.remove("usage_count");
    }
    Ok(value.to_string())
}

async fn get(store: &store::Store, id: &str) -> Result<Option<Playbook>, StatusCode> {
    store
        .query("SELECT id, document, usage_count FROM desktop_templates WHERE id = ?")
        .bind(id.to_owned())
        .select_one()
        .await
        .map_err(database_error)?
        .map(from_row)
        .transpose()
}

async fn list(store: &store::Store) -> Result<Vec<Playbook>, StatusCode> {
    let rows = store
        .query("SELECT id, document, usage_count FROM desktop_templates ORDER BY usage_count DESC, LOWER(json_extract(document, '$.name')), id")
        .select()
        .await
        .map_err(database_error)?;
    rows.into_iter().map(from_row).collect()
}

fn from_row(row: laravel::db::sqlx::sqlite::SqliteRow) -> Result<Playbook, StatusCode> {
    let stored: &str = row
        .try_get("document")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut playbook: Playbook =
        serde_json::from_str(stored).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    playbook.id = row
        .try_get("id")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    playbook.usage_count = row
        .try_get("usage_count")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(playbook)
}
