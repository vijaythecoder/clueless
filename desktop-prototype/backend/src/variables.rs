use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use laravel::{db::sqlx::Row, prelude::*};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{ApiResult, authorize, database_error, reply, request_json, store};

pub const MAX_RESOLVED_BYTES: usize = 128 * 1024;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List,
    Save {
        variable: Variable,
    },
    Delete {
        key: String,
    },
    Import {
        document: Transfer,
    },
    Export,
    Preview {
        text: String,
        #[serde(default)]
        overrides: BTreeMap<String, Value>,
    },
}

#[derive(Deserialize, Serialize)]
struct Transfer {
    version: String,
    variables: Vec<Variable>,
}

#[derive(Deserialize, Serialize)]
struct Variable {
    #[serde(default)]
    key: String,
    value: Value,
    #[serde(rename = "type")]
    kind: Kind,
    description: Option<String>,
    category: String,
    #[serde(default)]
    is_system: bool,
    validation_rules: Option<Value>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Text,
    Number,
    Boolean,
    Json,
}

#[derive(Serialize)]
pub struct Preview {
    pub resolved: String,
    pub variables_used: BTreeSet<String>,
    pub missing: BTreeSet<String>,
}

pub async fn handle(request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let action = request_json(&request)?;
    let store = store::connection().map_err(database_error)?;

    let result = match action {
        Action::List => json!({"variables": list(&store).await?}),
        Action::Export => json!(Transfer {
            version: "1.0".into(),
            variables: list(&store).await?,
        }),
        Action::Save { variable } => {
            let mut tx = store.begin().await.map_err(database_error)?;
            upsert(&mut tx, variable, false).await?;
            tx.commit().await.map_err(database_error)?;
            json!({"variables": list(&store).await?})
        }
        Action::Delete { key } => {
            let deleted = store
                .query("DELETE FROM desktop_variables WHERE key = ? AND is_system = 0")
                .bind(key)
                .statement()
                .await
                .map_err(database_error)?;
            if deleted.rows_affected() == 0 {
                return Err(StatusCode::CONFLICT);
            }
            json!({"variables": list(&store).await?})
        }
        Action::Import { document } => {
            if document.version.trim().is_empty() || document.variables.len() > 500 {
                return Err(StatusCode::UNPROCESSABLE_ENTITY);
            }
            let mut tx = store.begin().await.map_err(database_error)?;
            for variable in document.variables {
                let only_existing_system = variable.is_system;
                upsert(&mut tx, variable, only_existing_system).await?;
            }
            tx.commit().await.map_err(database_error)?;
            json!({"variables": list(&store).await?})
        }
        Action::Preview { text, overrides } => {
            let mut available = values(&store).await?;
            available.extend(overrides);
            json!(render(&text, &available)?)
        }
    };
    reply(StatusCode::OK, result)
}

pub fn valid_key(key: &str) -> bool {
    !key.trim().is_empty()
        && key.chars().count() <= 255
        && !key.contains(['{', '}'])
        && !key.chars().any(char::is_control)
}

impl Variable {
    fn typed_value(&self) -> Option<Value> {
        let string = self.value.as_str();
        match self.kind {
            Kind::Text => string.map(|value| Value::String(value.to_owned())),
            Kind::Number => {
                if self.value.is_number() {
                    Some(self.value.clone())
                } else {
                    let string = string?.trim();
                    if let Ok(value) = string.parse::<i64>() {
                        return Some(json!(value));
                    }
                    if let Ok(value) = string.parse::<u64>() {
                        return Some(json!(value));
                    }
                    string
                        .parse::<f64>()
                        .ok()
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                }
            }
            Kind::Boolean => {
                if let Some(value) = self.value.as_bool() {
                    return Some(Value::Bool(value));
                }
                match self.value.as_i64() {
                    Some(0) => return Some(Value::Bool(false)),
                    Some(1) => return Some(Value::Bool(true)),
                    _ => {}
                }
                match string?.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" | "on" => Some(Value::Bool(true)),
                    "false" | "0" | "no" | "off" => Some(Value::Bool(false)),
                    _ => None,
                }
            }
            Kind::Json => match string {
                Some(value) => serde_json::from_str(value).ok(),
                None => Some(self.value.clone()),
            },
        }
    }
}

async fn upsert(
    tx: &mut laravel::db::Transaction<'_, laravel::db::sqlx::Sqlite>,
    variable: Variable,
    only_existing_system: bool,
) -> Result<(), StatusCode> {
    if !valid_key(&variable.key)
        || variable.category.trim().is_empty()
        || variable.category.chars().count() > 255
        || variable.typed_value().is_none()
    {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let mut document =
        serde_json::to_value(&variable).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if let Value::Object(fields) = &mut document {
        fields.remove("key");
        fields.remove("is_system");
    }
    tx.query(
        "INSERT INTO desktop_variables (key, document)
         SELECT ?, ? WHERE NOT ? OR EXISTS (SELECT 1 FROM desktop_variables WHERE key = ? AND is_system = 1)
         ON CONFLICT (key) DO UPDATE SET document = excluded.document",
    )
    .bind(variable.key.clone())
    .bind(document.to_string())
    .bind(only_existing_system)
    .bind(variable.key)
    .statement()
    .await
    .map_err(database_error)?;
    Ok(())
}

async fn list(store: &store::Store) -> Result<Vec<Variable>, StatusCode> {
    let rows = store
        .query("SELECT key, document, is_system FROM desktop_variables ORDER BY LOWER(json_extract(document, '$.category')), LOWER(key), key")
        .select()
        .await
        .map_err(database_error)?;
    rows.into_iter()
        .map(|row| {
            let stored: &str = row
                .try_get("document")
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            let mut variable: Variable =
                serde_json::from_str(stored).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            variable.key = row
                .try_get("key")
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            variable.is_system = row
                .try_get("is_system")
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            Ok(variable)
        })
        .collect()
}

pub async fn values(store: &store::Store) -> Result<BTreeMap<String, Value>, StatusCode> {
    list(store).await.map(|variables| {
        variables
            .into_iter()
            .filter_map(|variable| {
                let value = variable.typed_value()?;
                Some((variable.key, value))
            })
            .collect()
    })
}

pub fn render(text: &str, values: &BTreeMap<String, Value>) -> Result<Preview, StatusCode> {
    let mut result = Preview {
        resolved: String::new(),
        variables_used: BTreeSet::new(),
        missing: BTreeSet::new(),
    };
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        result.resolved.push_str(&rest[..open]);
        rest = &rest[open + 1..];
        if let Some(close) = rest.find(['{', '}'])
            && rest.as_bytes()[close] == b'}'
            && valid_key(&rest[..close])
        {
            let key = &rest[..close];
            if let Some(value) = values.get(key) {
                match value {
                    Value::Null => {}
                    Value::String(value) => result.resolved.push_str(value),
                    Value::Number(number) if number.is_f64() => {
                        if let Some(value) = number.as_f64() {
                            result.resolved.push_str(&value.to_string());
                        }
                    }
                    value => result.resolved.push_str(&value.to_string()),
                }
                result.variables_used.insert(key.to_owned());
            } else {
                result.resolved.push('{');
                result.resolved.push_str(&rest[..=close]);
                if is_identifier(key) {
                    result.missing.insert(key.to_owned());
                }
            }
            rest = &rest[close + 1..];
        } else {
            result.resolved.push('{');
        }
        if result.resolved.len() > MAX_RESOLVED_BYTES {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
    }
    if result.resolved.len() + rest.len() > MAX_RESOLVED_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    result.resolved.push_str(rest);
    Ok(result)
}

fn is_identifier(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
