use std::{collections::BTreeMap, sync::Arc};

use laravel::{db::sqlx::Row, prelude::*};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{ApiResult, authorize, database_error, reply, request_json, store, variables};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List,
    Save { template: Template },
    Delete { id: String },
    Import { document: Transfer },
    Export,
    Resolve { id: String },
    Use { id: String },
}

#[derive(Deserialize, Serialize)]
struct Transfer {
    version: String,
    templates: Vec<Template>,
}

#[derive(Deserialize, Serialize)]
struct Template {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: String,
    prompt: String,
    description: Option<String>,
    category: Option<String>,
    icon: Option<String>,
    talking_points: Option<Vec<String>>,
    additional_info: Option<Value>,
    variables: Option<Value>,
    shortcut: Option<String>,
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
        Action::List => json!({"templates": list(&store).await?}),
        Action::Export => json!(Transfer {
            version: "1.0".into(),
            templates: list(&store).await?,
        }),
        Action::Save { template } => {
            validate(&template)?;
            let mut tx = store.begin().await.map_err(database_error)?;
            let mut template = template;
            if template.id.is_none() {
                template.is_system = false;
                template.usage_count = 0;
            }
            let id = save(&mut tx, template).await?;
            tx.commit().await.map_err(database_error)?;
            json!({"templates": list(&store).await?, "saved_id": id})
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
            json!({"templates": list(&store).await?})
        }
        Action::Import { document } => {
            if document.version != "1.0" || document.templates.len() > 250 {
                return Err(StatusCode::UNPROCESSABLE_ENTITY);
            }
            for template in &document.templates {
                validate(template)?;
            }
            let mut tx = store.begin().await.map_err(database_error)?;
            for template in document.templates {
                save(&mut tx, template).await?;
            }
            tx.commit().await.map_err(database_error)?;
            json!({"templates": list(&store).await?})
        }
        Action::Resolve { id } => {
            let row = store
                .query("SELECT id, document, usage_count FROM desktop_templates WHERE id = ?")
                .bind(id)
                .select_one()
                .await
                .map_err(database_error)?
                .ok_or(StatusCode::NOT_FOUND)?;
            let template = from_row(row)?;
            let mut values = variables::values(&store).await?;
            if let Some(Value::Object(overrides)) = template.variables {
                values.extend(overrides);
            }
            let prompt = variables::render(&template.prompt, &values)?;
            let mut missing = BTreeMap::<String, ()>::new();
            missing.extend(prompt.missing.into_iter().map(|key| (key, ())));
            let mut talking_points = Vec::new();
            let mut total = prompt.resolved.len();
            for point in template.talking_points.unwrap_or_default() {
                let rendered = variables::render(&point, &values)?;
                total += rendered.resolved.len();
                if total > variables::MAX_RESOLVED_BYTES {
                    return Err(StatusCode::PAYLOAD_TOO_LARGE);
                }
                talking_points.push(rendered.resolved);
                missing.extend(rendered.missing.into_iter().map(|key| (key, ())));
            }
            json!({"prompt": prompt.resolved, "talking_points": talking_points, "missing": missing.into_keys().collect::<Vec<_>>()})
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

fn validate(template: &Template) -> Result<(), StatusCode> {
    let valid_id = template.id.as_ref().is_none_or(|id| {
        (1..=80).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    let valid_variables = template.variables.as_ref().is_none_or(|values| {
        values
            .as_object()
            .is_some_and(|values| values.keys().all(|key| variables::valid_key(key)))
            || values.as_array().is_some_and(Vec::is_empty)
    });
    if !valid_id
        || !valid_variables
        || template.name.trim().is_empty()
        || template.name.chars().count() > 255
        || template.prompt.trim().is_empty()
        || template.prompt.len() > 64 * 1024
        || template
            .category
            .as_ref()
            .is_some_and(|category| category.chars().count() > 50)
        || template
            .icon
            .as_ref()
            .is_some_and(|icon| icon.chars().count() > 50)
        || template.usage_count < 0
    {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(())
}

async fn save(
    tx: &mut laravel::db::Transaction<'_, laravel::db::sqlx::Sqlite>,
    template: Template,
) -> Result<String, StatusCode> {
    let document = encode(&template)?;
    let row = tx
        .query(
            "INSERT INTO desktop_templates (id, document, usage_count)
         VALUES (COALESCE(?, lower(hex(randomblob(16)))), ?, ?)
         ON CONFLICT (id) DO UPDATE SET document = excluded.document RETURNING id",
        )
        .bind(template.id)
        .bind(document)
        .bind(template.usage_count)
        .select_one()
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    row.try_get("id")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn encode(template: &Template) -> Result<String, StatusCode> {
    let mut value =
        serde_json::to_value(template).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if let Value::Object(fields) = &mut value {
        fields.remove("id");
        fields.remove("usage_count");
    }
    Ok(value.to_string())
}

async fn list(store: &store::Store) -> Result<Vec<Template>, StatusCode> {
    let rows = store
        .query("SELECT id, document, usage_count FROM desktop_templates ORDER BY usage_count DESC, LOWER(json_extract(document, '$.name')), id")
        .select()
        .await
        .map_err(database_error)?;
    rows.into_iter().map(from_row).collect()
}

fn from_row(row: laravel::db::sqlx::sqlite::SqliteRow) -> Result<Template, StatusCode> {
    let stored: &str = row
        .try_get("document")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut template: Template =
        serde_json::from_str(stored).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    template.id = row
        .try_get("id")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    template.usage_count = row
        .try_get("usage_count")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(template)
}
