use laravel::db::sqlx::{self, AssertSqlSafe, Row, SqliteConnection};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{ImportResult, columns, parse_optional_json, projection};
use crate::{store::Store, variables::valid_key};

pub(super) async fn import(
    store: &Store,
    source: &mut SqliteConnection,
    result: &mut ImportResult,
) -> laravel::Result<bool> {
    let template_columns = columns(source, "templates").await?.filter(|columns| {
        ["id", "name", "prompt"]
            .into_iter()
            .all(|column| columns.contains(column))
    });
    let variable_columns = columns(source, "variables").await?.filter(|columns| {
        ["key", "value"]
            .into_iter()
            .all(|column| columns.contains(column))
    });
    if template_columns.is_none() && variable_columns.is_none() {
        return Ok(false);
    }

    let mut destination = store.begin().await?;
    let mut templates = 0;
    let mut variables = 0;
    if let Some(columns) = template_columns {
        let fields = projection(
            &columns,
            &[
                "description",
                "category",
                "icon",
                "talking_points",
                "additional_info",
                "variables",
                "shortcut",
                "usage_count",
                "is_system",
                "created_at",
            ],
        );
        // The projection interpolates only the fixed field names above.
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT * FROM (SELECT CAST(id AS TEXT) AS legacy_id, name, prompt, {fields} FROM templates)
             WHERE coalesce(is_system, 0) = 0 ORDER BY created_at, legacy_id",
        )))
        .fetch_all(&mut *source)
        .await?;
        for row in rows {
            let name: String = row.try_get("name")?;
            let prompt: String = row.try_get("prompt")?;
            if name.trim().is_empty() || prompt.trim().is_empty() {
                continue;
            }
            let raw_id: String = row.try_get("legacy_id")?;
            let created_at: Option<String> = row.try_get("created_at")?;
            let id = template_id(&raw_id, created_at.as_deref());
            let overrides = match parse_optional_json(&row, "variables")? {
                Some(Value::Object(mut values)) => {
                    values.retain(|key, _| valid_key(key) && !credential_key(key));
                    Some(without_credentials(Value::Object(values)))
                }
                _ => None,
            };
            let talking_points =
                parse_optional_json(&row, "talking_points")?.and_then(as_talking_points);
            let document = json!({
                "name": name,
                "prompt": prompt,
                "description": row.try_get::<Option<String>, _>("description")?,
                "category": row.try_get::<Option<String>, _>("category")?,
                "icon": row.try_get::<Option<String>, _>("icon")?,
                "talking_points": talking_points,
                "additional_info": parse_optional_json(&row, "additional_info")?.map(without_credentials),
                "variables": overrides,
                "shortcut": row.try_get::<Option<String>, _>("shortcut")?,
                "is_system": false,
            });
            templates += destination
                .query(
                    "INSERT INTO desktop_templates (id, document, usage_count) VALUES (?, ?, ?)
                 ON CONFLICT (id) DO NOTHING",
                )
                .bind(id)
                .bind(document.to_string())
                .bind(
                    row.try_get::<Option<i64>, _>("usage_count")?
                        .unwrap_or_default()
                        .max(0),
                )
                .statement()
                .await?
                .rows_affected();
        }
    }

    if let Some(columns) = variable_columns {
        let fields = projection(
            &columns,
            &[
                "type",
                "category",
                "description",
                "validation_rules",
                "is_system",
            ],
        );
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT * FROM (SELECT key, CAST(value AS TEXT) AS value, {fields} FROM variables)
             WHERE coalesce(is_system, 0) = 0 ORDER BY key",
        )))
        .fetch_all(&mut *source)
        .await?;
        for row in rows {
            let key: String = row.try_get("key")?;
            if !valid_key(&key) || credential_key(&key) {
                continue;
            }
            let proposed_kind: Option<String> = row.try_get("type")?;
            let value: String = row.try_get("value")?;
            let (kind, value) = variable_value(proposed_kind.as_deref(), value);
            let document = json!({
                "value": value,
                "type": kind,
                "category": row.try_get::<Option<String>, _>("category")?.filter(|value| !value.trim().is_empty()).unwrap_or_else(|| "general".into()),
                "description": row.try_get::<Option<String>, _>("description")?,
                "validation_rules": parse_optional_json(&row, "validation_rules")?.map(without_credentials),
            });
            variables += destination
                .query(
                    "INSERT INTO desktop_variables (key, document, is_system) VALUES (?, ?, 0)
                 ON CONFLICT (key) DO NOTHING",
                )
                .bind(key)
                .bind(document.to_string())
                .statement()
                .await?
                .rows_affected();
        }
    }
    destination.commit().await?;
    result.templates += templates;
    result.variables += variables;
    Ok(true)
}

fn template_id(id: &str, created_at: Option<&str>) -> String {
    let parts = id.split('-').map(str::len);
    if parts.eq([8, 4, 4, 4, 12])
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return id.to_ascii_lowercase();
    }
    let identity = format!("template\0{id}\0{}", created_at.unwrap_or_default());
    format!("legacy-{:x}", Sha256::digest(identity))
}

fn as_talking_points(value: Value) -> Option<Vec<String>> {
    let values = match value {
        Value::Array(items) => items,
        Value::Object(items) => items.into_iter().map(|(_, value)| value).collect(),
        _ => return None,
    };
    Some(
        values
            .into_iter()
            .filter_map(|value| match value {
                Value::String(text) => Some(text),
                _ => None,
            })
            .collect(),
    )
}

fn variable_value(kind: Option<&str>, value: String) -> (&'static str, String) {
    match kind {
        Some("boolean") => {
            let normalized = matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "true" | "1" | "yes" | "on"
            );
            ("boolean", normalized.to_string())
        }
        Some("number") if value.trim().parse::<f64>().is_ok_and(f64::is_finite) => {
            ("number", value)
        }
        Some("json") => match serde_json::from_str::<Value>(&value) {
            Ok(value) => ("json", without_credentials(value).to_string()),
            Err(_) => ("text", value),
        },
        _ => ("text", value),
    }
}

fn credential_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let compact: String = key.chars().filter(char::is_ascii_alphanumeric).collect();
    [
        "apikey",
        "accesstoken",
        "refreshtoken",
        "bearertoken",
        "mcptoken",
        "authtoken",
        "privatekey",
        "clientsecret",
    ]
    .iter()
    .any(|part| compact.contains(*part))
        || key
            .split(|character: char| !character.is_ascii_alphanumeric())
            .any(|part| {
                matches!(
                    part,
                    "password"
                        | "passwd"
                        | "secret"
                        | "secrets"
                        | "credential"
                        | "credentials"
                        | "authorization"
                )
            })
        || compact == "token"
}

fn without_credentials(value: Value) -> Value {
    match value {
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .filter(|(key, _)| !credential_key(key))
                .map(|(key, value)| (key, without_credentials(value)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.into_iter().map(without_credentials).collect()),
        scalar => scalar,
    }
}
