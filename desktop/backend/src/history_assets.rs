use laravel::db::sqlx::{self, AssertSqlSafe, Row, SqliteConnection};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{ImportResult, columns, parse_optional_json, projection};
use crate::store::Store;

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
    if template_columns.is_none() {
        return Ok(false);
    }

    let mut destination = store.begin().await?;
    let mut templates = 0;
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
            let discover = parse_optional_json(&row, "talking_points")?
                .and_then(as_talking_points)
                .unwrap_or_default();
            let document = json!({
                "name": name,
                "prompt": prompt,
                "description": row.try_get::<Option<String>, _>("description")?,
                "discover": discover,
                "always": [],
                "close": [],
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

    destination.commit().await?;
    result.templates += templates;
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
