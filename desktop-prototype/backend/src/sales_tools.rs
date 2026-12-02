use std::{net::Ipv4Addr, sync::Arc};

use laravel::{
    axum::http::Uri,
    db::sqlx::{Row, sqlite::SqliteRow},
    prelude::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{ApiResult, authorize, database_error, reply, request_json, store};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List,
    Save {
        config: Config,
    },
    Delete {
        server_label: String,
    },
    Approvals {
        conversation_id: i64,
    },
    Observe {
        conversation_id: i64,
        approval: ProviderApproval,
        binding: Binding,
        context: ApprovalContext,
    },
    Claim {
        conversation_id: i64,
        request_id: String,
        approve: bool,
        credential_generation: Option<String>,
    },
    Finish {
        conversation_id: i64,
        request_id: String,
        outcome_known: bool,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(skip_deserializing)]
    config_id: String,
    server_label: String,
    name: String,
    server_url: String,
    server_description: Option<String>,
    allowed_tools: Vec<String>,
    /// Tools the server marks read-only. Only these run during a live call.
    #[serde(default)]
    read_only_tools: Vec<String>,
    #[serde(default)]
    is_enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderApproval {
    id: String,
    server_label: String,
    name: String,
    arguments: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    server_url: String,
    allowed_tools: Vec<String>,
    credential_generation: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ApprovalContext {
    model: String,
    instructions: Option<String>,
    max_output_tokens: Option<i64>,
    text: Option<Value>,
    input: Vec<Value>,
}

pub async fn handle(request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let action = request_json(&request)?;
    let store = store::connection().map_err(database_error)?;
    let result = match action {
        Action::List => json!({"configs": configs(&store).await?}),
        Action::Save { mut config } => {
            validate(&mut config)?;
            store.query(
                "INSERT INTO desktop_sales_tools (server_label, name, server_url, server_description, allowed_tools, is_enabled, read_only_tools)
                 VALUES (?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT (server_label) DO UPDATE SET name = excluded.name, server_url = excluded.server_url,
                   server_description = excluded.server_description, allowed_tools = excluded.allowed_tools,
                   read_only_tools = excluded.read_only_tools,
                   is_enabled = excluded.is_enabled, revision = desktop_sales_tools.revision + 1",
            )
            .bind(config.server_label).bind(config.name).bind(config.server_url).bind(config.server_description)
            .bind(json!(config.allowed_tools).to_string()).bind(config.is_enabled)
            .bind(json!(config.read_only_tools).to_string())
            .statement().await.map_err(database_error)?;
            json!({"configs": configs(&store).await?})
        }
        Action::Delete { server_label } => {
            store
                .query("DELETE FROM desktop_sales_tools WHERE server_label = ?")
                .bind(server_label)
                .statement()
                .await
                .map_err(database_error)?;
            json!({"configs": configs(&store).await?})
        }
        Action::Approvals { conversation_id } => {
            json!({"approvals": approvals(&store, conversation_id).await?})
        }
        Action::Observe {
            conversation_id,
            approval,
            binding,
            context,
        } => observe(&store, conversation_id, approval, binding, context).await?,
        Action::Claim {
            conversation_id,
            request_id,
            approve,
            credential_generation,
        } => {
            claim(
                &store,
                conversation_id,
                &request_id,
                approve,
                credential_generation,
            )
            .await?
        }
        Action::Finish {
            conversation_id,
            request_id,
            outcome_known,
        } => {
            let result = store.query(
                "UPDATE desktop_mcp_approvals SET status = CASE
                    WHEN NOT ? THEN 'outcome_unknown' WHEN decision THEN 'approved' ELSE 'denied' END,
                    context = NULL WHERE conversation_id = ? AND request_id = ? AND status = 'processing'",
            )
            .bind(outcome_known).bind(conversation_id).bind(request_id)
            .statement().await.map_err(database_error)?;
            if result.rows_affected() != 1 {
                return Err(StatusCode::CONFLICT);
            }
            json!({"approvals": approvals(&store, conversation_id).await?})
        }
    };
    reply(StatusCode::OK, result)
}

pub async fn recover_interrupted(store: &store::Store) -> laravel::Result<()> {
    store.query("UPDATE desktop_mcp_approvals SET status = 'outcome_unknown', context = NULL WHERE status = 'processing'")
        .statement().await?;
    Ok(())
}

fn validate(config: &mut Config) -> Result<(), StatusCode> {
    config.name = config.name.trim().to_owned();
    config.server_url =
        normalized_url(config.server_url.trim()).ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
    config.allowed_tools.sort_unstable();
    config.allowed_tools.dedup();
    config
        .read_only_tools
        .retain(|tool| config.allowed_tools.contains(tool));
    config.read_only_tools.sort_unstable();
    config.read_only_tools.dedup();
    if config.name.is_empty()
        || config.name.len() > 255
        || !valid_label(&config.server_label)
        || (config.is_enabled && config.allowed_tools.is_empty())
        || config.allowed_tools.len() > 100
        || !config.allowed_tools.iter().all(|tool| valid_tool(tool))
        || config
            .server_description
            .as_ref()
            .is_some_and(|value| value.len() > 2048)
    {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(())
}

fn valid_label(label: &str) -> bool {
    (1..=64).contains(&label.len())
        && label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn valid_tool(tool: &str) -> bool {
    (1..=255).contains(&tool.len())
        && tool
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
}

fn normalized_url(url: &str) -> Option<String> {
    if url.len() > 2048 || url.contains(['#', '\\', '@']) {
        return None;
    }
    let uri = url.parse::<Uri>().ok()?;
    let host = uri.host()?.to_ascii_lowercase();
    let denied = [
        "localhost",
        "local",
        "lan",
        "internal",
        "test",
        "invalid",
        "example",
        "onion",
        "home",
        "corp",
    ];
    let (_, suffix) = host.rsplit_once('.')?;
    let valid = uri.scheme_str() == Some("https")
        && uri.query().is_none()
        && uri.port_u16().is_none_or(|port| port == 443)
        && !suffix.is_empty()
        && suffix.bytes().any(|byte| byte.is_ascii_alphabetic())
        && !denied.contains(&suffix)
        && host.parse::<Ipv4Addr>().is_err()
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    valid.then(|| format!("https://{host}{}", uri.path()))
}

async fn configs(store: &store::Store) -> Result<Vec<Config>, StatusCode> {
    store
        .query("SELECT * FROM desktop_sales_tools ORDER BY LOWER(name), server_label")
        .select()
        .await
        .map_err(database_error)?
        .iter()
        .map(config_from_row)
        .collect()
}

fn config_from_row(row: &SqliteRow) -> Result<Config, StatusCode> {
    let database_failure = |_| StatusCode::INTERNAL_SERVER_ERROR;
    let allowed_tools: String = row.try_get("allowed_tools").map_err(database_failure)?;
    let read_only_tools: String = row.try_get("read_only_tools").map_err(database_failure)?;
    Ok(Config {
        config_id: row.try_get("config_id").map_err(database_failure)?,
        server_label: row.try_get("server_label").map_err(database_failure)?,
        name: row.try_get("name").map_err(database_failure)?,
        server_url: row.try_get("server_url").map_err(database_failure)?,
        server_description: row
            .try_get("server_description")
            .map_err(database_failure)?,
        allowed_tools: serde_json::from_str(&allowed_tools)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        read_only_tools: serde_json::from_str(&read_only_tools)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        is_enabled: row.try_get("is_enabled").map_err(database_failure)?,
    })
}

async fn approvals(store: &store::Store, conversation_id: i64) -> Result<Vec<Value>, StatusCode> {
    let rows = store.query(
        "SELECT request_id, server_label, server_url, tool_name, arguments, status, decision, created_at
         FROM desktop_mcp_approvals WHERE conversation_id = ? ORDER BY created_at DESC, request_id",
    )
    .bind(conversation_id).select().await.map_err(database_error)?;
    rows.iter().map(|row| {
        let failure = |_| StatusCode::INTERNAL_SERVER_ERROR;
        let args: &str = row.try_get("arguments").map_err(failure)?;
        Ok(json!({
            "request_id": row.try_get::<&str, _>("request_id").map_err(failure)?,
            "server_label": row.try_get::<&str, _>("server_label").map_err(failure)?,
            "server_url": row.try_get::<&str, _>("server_url").map_err(failure)?,
            "tool_name": row.try_get::<&str, _>("tool_name").map_err(failure)?,
            "arguments": serde_json::from_str::<Value>(args).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
            "status": row.try_get::<&str, _>("status").map_err(failure)?,
            "decision": row.try_get::<Option<bool>, _>("decision").map_err(failure)?,
            "created_at": row.try_get::<&str, _>("created_at").map_err(failure)?,
        }))
    }).collect()
}

async fn observe(
    store: &store::Store,
    conversation_id: i64,
    approval: ProviderApproval,
    binding: Binding,
    context: ApprovalContext,
) -> Result<Value, StatusCode> {
    if !approval.id.starts_with("mcpr_")
        || approval.id.len() > 128
        || !valid_label(&approval.server_label)
        || !valid_tool(&approval.name)
        || approval.arguments.len() > 64 * 1024
        || context.input.is_empty()
        || !valid_generation(binding.credential_generation.as_deref())
    {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let arguments: Value =
        serde_json::from_str(&approval.arguments).map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    if !arguments.is_object() {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let arguments = arguments.to_string();
    let fingerprint = format!(
        "{:x}",
        Sha256::digest(json!([binding.server_url, approval.name, arguments]).to_string())
    );
    let mut tx = store.begin().await.map_err(database_error)?;
    let row = tx
        .query("SELECT * FROM desktop_sales_tools WHERE server_label = ? AND is_enabled = 1")
        .bind(approval.server_label.clone())
        .select_one()
        .await
        .map_err(database_error)?
        .ok_or(StatusCode::CONFLICT)?;
    let config = config_from_row(&row)?;
    if config.server_url != binding.server_url
        || !binding.allowed_tools.contains(&approval.name)
        || !binding
            .allowed_tools
            .iter()
            .all(|tool| config.allowed_tools.contains(tool))
    {
        return Err(StatusCode::CONFLICT);
    }
    let config_id: String = row
        .try_get("config_id")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let revision: i64 = row
        .try_get("revision")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let context = json!(context).to_string();
    tx.query(
        "INSERT INTO desktop_mcp_approvals
            (conversation_id, request_id, server_label, server_url, config_id, revision, tool_name, arguments, fingerprint, status, context, credential_generation)
         SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?
         WHERE NOT EXISTS (
             SELECT 1 FROM desktop_mcp_approvals WHERE fingerprint = ?
               AND (status IN ('processing', 'outcome_unknown') OR (conversation_id = ? AND status = 'pending'))
         )
         ON CONFLICT (conversation_id, request_id) DO NOTHING",
    )
    .bind(conversation_id).bind(approval.id.clone()).bind(approval.server_label).bind(config.server_url)
    .bind(config_id).bind(revision).bind(approval.name).bind(arguments).bind(fingerprint.clone()).bind(context).bind(binding.credential_generation).bind(fingerprint.clone()).bind(conversation_id)
    .statement().await.map_err(database_error)?;
    let result = tx.query(
        "SELECT EXISTS(
            SELECT 1 FROM desktop_mcp_approvals WHERE conversation_id = ? AND fingerprint = ? AND status = 'pending'
        ) AS pending",
    )
    .bind(conversation_id).bind(fingerprint).select_one().await.map_err(database_error)?;
    tx.commit().await.map_err(database_error)?;
    let result = result.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    let pending: bool = result
        .try_get("pending")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(json!({"pending": pending}))
}

async fn claim(
    store: &store::Store,
    conversation_id: i64,
    request_id: &str,
    approve: bool,
    credential_generation: Option<String>,
) -> Result<Value, StatusCode> {
    if !valid_generation(credential_generation.as_deref()) {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let mut tx = store.begin().await.map_err(database_error)?;
    let updated = tx.query(
        "UPDATE desktop_mcp_approvals AS target SET status = 'processing', decision = ?
         WHERE conversation_id = ? AND request_id = ? AND status = 'pending'
           AND credential_generation IS ?
           AND EXISTS (SELECT 1 FROM desktop_sales_tools AS config WHERE config.server_label = target.server_label
                       AND config.config_id = target.config_id AND config.revision = target.revision AND config.is_enabled = 1)
           AND NOT EXISTS (SELECT 1 FROM desktop_mcp_approvals AS other
                           WHERE other.fingerprint = target.fingerprint AND other.status IN ('processing', 'outcome_unknown'))
         RETURNING context, server_label, server_url, tool_name",
    )
    .bind(approve).bind(conversation_id).bind(request_id.to_owned()).bind(credential_generation).select_one().await.map_err(database_error)?;
    let Some(row) = updated else {
        let terminal = tx.query("SELECT status, decision FROM desktop_mcp_approvals WHERE conversation_id = ? AND request_id = ?")
            .bind(conversation_id).bind(request_id.to_owned()).select_one().await.map_err(database_error)?
            .ok_or(StatusCode::NOT_FOUND)?;
        let status: &str = terminal
            .try_get("status")
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let decision: Option<bool> = terminal
            .try_get("decision")
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if matches!(status, "approved" | "denied") && decision == Some(approve) {
            return Ok(json!({"execute": false}));
        }
        if status == "pending" {
            tx.query("UPDATE desktop_mcp_approvals SET status = 'failed', context = NULL WHERE conversation_id = ? AND request_id = ? AND status = 'pending'")
                .bind(conversation_id).bind(request_id.to_owned()).statement().await.map_err(database_error)?;
            tx.commit().await.map_err(database_error)?;
        }
        return Err(StatusCode::CONFLICT);
    };
    let failure = |_| StatusCode::INTERNAL_SERVER_ERROR;
    let context: String = row.try_get("context").map_err(failure)?;
    let context: ApprovalContext =
        serde_json::from_str(&context).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let tool = json!({
        "type": "mcp",
        "server_label": row.try_get::<&str, _>("server_label").map_err(failure)?,
        "server_url": row.try_get::<&str, _>("server_url").map_err(failure)?,
        "allowed_tools": [row.try_get::<&str, _>("tool_name").map_err(failure)?],
        "require_approval": "always",
    });
    tx.commit().await.map_err(database_error)?;
    Ok(json!({"execute": true, "context": context, "tool": tool}))
}

fn valid_generation(value: Option<&str>) -> bool {
    value
        .is_none_or(|value| value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
}
