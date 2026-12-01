use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Mutex;

use crate::{Desktop, backend::Api};

const KEYCHAIN_SERVICE: &str = "com.clueless.local-rust-prototype.sales-tools";
const KEYCHAIN_ITEM_NOT_FOUND: i32 = -25300;
static CONFIG_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Deserialize, Serialize)]
struct Credential {
    generation: String,
    token: String,
}

#[derive(Deserialize)]
struct Configs {
    configs: Vec<Config>,
}

#[derive(Deserialize)]
struct Config {
    config_id: String,
    name: String,
    server_label: String,
    server_url: String,
    server_description: Option<String>,
    allowed_tools: Vec<String>,
    is_enabled: bool,
}

#[derive(Deserialize)]
struct Claim {
    execute: bool,
    context: Option<Value>,
    tool: Option<Value>,
}

#[tauri::command]
pub async fn sales_tools(
    request: Value,
    state: State<'_, Desktop>,
    app: AppHandle,
) -> Result<Value, String> {
    let api = &state.backend.api;
    match request["action"].as_str() {
        Some("approvals") => api.local_action("sales-tools", &request).await,
        Some(action @ ("discover" | "test")) => {
            inspect_server(api, &request["server_label"], action == "test").await
        }
        Some("list" | "save" | "delete" | "save_token" | "clear_token") => {
            let _configuration = CONFIG_LOCK.lock().await;
            match request["action"].as_str() {
                Some("save") => {
                    if let Some(config) =
                        find_config(api, &request["config"]["server_label"]).await?
                    {
                        let new_url = request["config"]["server_url"]
                            .as_str()
                            .and_then(|value| reqwest::Url::parse(value.trim()).ok());
                        if new_url.as_ref().map(reqwest::Url::as_str)
                            != Some(config.server_url.as_str())
                            && read_token(&config).await?.is_some()
                        {
                            return Err("Clear this server’s token before changing its URL".into());
                        }
                    }
                    api.local_action::<Value>("sales-tools", &request).await?;
                }
                Some("delete") => {
                    if let Some(config) = find_config(api, &request["server_label"]).await?
                        && read_token(&config).await?.is_some()
                    {
                        return Err("Clear this server’s token before deleting the server".into());
                    }
                    api.local_action::<Value>("sales-tools", &request).await?;
                }
                Some("save_token") => {
                    let config = find_config(api, &request["server_label"])
                        .await?
                        .ok_or("Save the server first")?;
                    let token = request["token"]
                        .as_str()
                        .map(str::trim)
                        .filter(|token| valid_token(token))
                        .ok_or("Enter a bearer token without the Bearer prefix")?;
                    write_token(&config, token.to_owned()).await?;
                }
                Some("clear_token") => {
                    let config = find_config(api, &request["server_label"])
                        .await?
                        .ok_or("Save the server first")?;
                    clear_token(&config).await?;
                }
                _ => {}
            }
            public_configs(api).await
        }
        Some("decide") => {
            let conversation_id = request["conversation_id"]
                .as_i64()
                .filter(|id| *id > 0)
                .ok_or("Select a conversation for this approval")?;
            let request_id = request["request_id"]
                .as_str()
                .filter(|id| id.starts_with("mcpr_") && id.len() <= 128)
                .ok_or("This approval has an invalid ID")?;
            let approve = request["approve"]
                .as_bool()
                .ok_or("Choose Approve or Deny")?;
            let result = decide(&app, api, conversation_id, request_id, approve).await;
            notify(&app, conversation_id);
            result
        }
        _ => Err("Unknown Sales Tools action".into()),
    }
}

pub async fn provider_tools(api: &Api) -> Result<Vec<Value>, String> {
    let _configuration = CONFIG_LOCK.lock().await;
    let mut tools = Vec::new();
    for config in configs(api)
        .await?
        .into_iter()
        .filter(|config| config.is_enabled)
    {
        let credential = read_token(&config).await?;
        let mut tool = config.provider_tool(Some(&config.allowed_tools));
        if let Some(credential) = credential {
            tool["authorization"] = Value::String(credential.token);
        }
        tools.push(tool);
    }
    Ok(tools)
}

pub async fn observe_response(
    app: &AppHandle,
    api: &Api,
    conversation_id: i64,
    body: &Value,
    response: &Value,
) -> Result<bool, String> {
    let Some(output) = response["output"].as_array() else {
        return Ok(false);
    };
    let mut requests = output
        .iter()
        .filter(|item| item["type"] == "mcp_approval_request");
    let Some(approval) = requests.next() else {
        return Ok(false);
    };
    if requests.next().is_some() {
        return Err(
            "OpenAI returned multiple tool approvals in one response. No tool was approved.".into(),
        );
    }
    let tool = body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|tool| {
            tool["type"] == "mcp"
                && tool["server_label"] == approval["server_label"]
                && tool["require_approval"] == "always"
        })
        .ok_or("The requested tool was outside the enabled Sales Tools configuration")?;

    // Replay only the local input and the current approval item. Never store provider
    // tool results, tool definitions, headers, or authorization values in the approval.
    let mut input = match &body["input"] {
        Value::String(text) => vec![json!({"role":"user","content":text})],
        Value::Array(items) => items
            .iter()
            .filter(|item| item["role"] == "user")
            .cloned()
            .collect(),
        _ => return Err("The original coaching input is unavailable for tool review".into()),
    };
    input.extend(
        output
            .iter()
            .filter(|item| item["type"] == "reasoning" && item["encrypted_content"].is_string())
            .cloned(),
    );
    input.push(approval.clone());
    let _configuration = CONFIG_LOCK.lock().await;
    let config = find_config(api, &approval["server_label"])
        .await?
        .filter(|config| tool["server_url"] == config.server_url && config.is_enabled)
        .ok_or("The Sales Tools connection changed before this approval could be saved")?;
    let credential = read_token(&config).await?;
    if tool["authorization"].as_str()
        != credential
            .as_ref()
            .map(|credential| credential.token.as_str())
    {
        return Err("The Sales Tools token changed before this approval could be saved".into());
    }
    let request = json!({
        "action": "observe",
        "conversation_id": conversation_id,
        "approval": {"id":approval["id"], "server_label":approval["server_label"], "name":approval["name"], "arguments":approval["arguments"]},
        "binding": {"server_url":tool["server_url"], "allowed_tools":tool["allowed_tools"], "credential_generation":credential.as_ref().map(|credential| &credential.generation)},
        "context": {"model":body["model"], "instructions":body["instructions"], "input":input,
            "max_output_tokens":body["max_output_tokens"], "text":body["text"]},
    });
    if credential
        .as_ref()
        .is_some_and(|credential| request.to_string().contains(&credential.token))
    {
        return Err("The tool approval included a credential and was discarded".into());
    }
    let result: Value = api.local_action("sales-tools", &request).await?;
    if result["pending"] == true {
        notify(app, conversation_id);
        return Ok(true);
    }
    Ok(false)
}

async fn decide(
    app: &AppHandle,
    api: &Api,
    conversation_id: i64,
    request_id: &str,
    approve: bool,
) -> Result<Value, String> {
    // Acquire local prerequisites before claiming. A claim makes the decision non-retryable.
    let client = provider_client()?;
    let key = crate::openai_api_key().await?;
    let (claim, credential) = {
        let _configuration = CONFIG_LOCK.lock().await;
        let approvals: Value = api
            .local_action(
                "sales-tools",
                &json!({
                    "action":"approvals", "conversation_id":conversation_id,
                }),
            )
            .await?;
        let approval = approvals["approvals"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|approval| approval["request_id"] == request_id)
            .ok_or("This tool request is unavailable")?;
        let credential = match find_config(api, &approval["server_label"]).await? {
            Some(config) if approval["server_url"] == config.server_url && config.is_enabled => {
                read_token(&config).await?
            }
            _ => None,
        };
        let claim: Claim = api.local_action("sales-tools", &json!({
            "action":"claim", "conversation_id": conversation_id, "request_id": request_id, "approve": approve,
            "credential_generation":credential.as_ref().map(|credential| &credential.generation),
        })).await?;
        (claim, credential)
    };
    if !claim.execute {
        return api
            .local_action(
                "sales-tools",
                &json!({"action":"approvals", "conversation_id":conversation_id}),
            )
            .await;
    }
    notify(app, conversation_id);
    let response = continue_once(&client, &key, claim, request_id, approve, credential).await;
    let result = api.local_action("sales-tools", &json!({
        "action":"finish", "conversation_id":conversation_id, "request_id":request_id, "outcome_known":response.is_ok(),
    })).await;
    let (body, response) = response?;
    let result = result?;
    let _ = observe_response(app, api, conversation_id, &body, &response).await;
    Ok(result)
}

async fn continue_once(
    client: &reqwest::Client,
    key: &str,
    claim: Claim,
    request_id: &str,
    approve: bool,
    credential: Option<Credential>,
) -> Result<(Value, Value), String> {
    let unknown =
        "OpenAI did not confirm the tool decision outcome. This approval cannot be retried.";
    let mut body = claim.context.ok_or(unknown)?;
    let mut tool = claim.tool.ok_or(unknown)?;
    if let Some(credential) = credential {
        tool["authorization"] = Value::String(credential.token);
    }
    let input = body["input"].as_array_mut().ok_or(unknown)?;
    input.push(
        json!({"type":"mcp_approval_response","approval_request_id":request_id,"approve":approve}),
    );
    body["store"] = json!(false);
    body["parallel_tool_calls"] = json!(false);
    body["include"] = json!(["reasoning.encrypted_content"]);
    body["tools"] = json!([tool]);
    if let Some(fields) = body.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
    let response: Value = client
        .post("https://api.openai.com/v1/responses")
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .map_err(|_| unknown)?
        .error_for_status()
        .map_err(|_| unknown)?
        .json()
        .await
        .map_err(|_| unknown)?;
    let stable = if approve {
        response["output"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|item| {
                item["type"] == "mcp_call"
                    && item["approval_request_id"] == request_id
                    && item["error"].is_null()
                    && (item["status"] == "completed" || item["output"].is_string())
            })
    } else {
        response["status"] == "completed" || response["status"] == "incomplete"
    };
    if !stable {
        return Err(unknown.into());
    }
    Ok((body, response))
}

fn notify(app: &AppHandle, conversation_id: i64) {
    let _ = app.emit(
        "desktop-sales-tools",
        json!({ "conversation_id": conversation_id }),
    );
}

fn provider_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(22))
        .build()
        .map_err(|_| "Could not initialize the OpenAI MCP connection".into())
}

async fn inspect_server(api: &Api, label: &Value, test: bool) -> Result<Value, String> {
    let (config, credential) = {
        let _configuration = CONFIG_LOCK.lock().await;
        let config = find_config(api, label)
            .await?
            .ok_or("Save the server before checking its connection")?;
        let credential = read_token(&config).await?;
        (config, credential)
    };
    let model = std::env::var("OPENAI_MCP_DISCOVERY_MODEL")
        .or_else(|_| std::env::var("OPENAI_RECALL_ANALYSIS_MODEL"))
        .unwrap_or_else(|_| "gpt-5.6-luna".into());
    let checked_tools =
        (test && !config.allowed_tools.is_empty()).then_some(config.allowed_tools.as_slice());
    let mut tool = config.provider_tool(checked_tools);
    if let Some(credential) = &credential {
        tool["authorization"] = json!(credential.token);
    }
    // Discovery imports the available tool names. The model never has permission
    // to call a tool, and this path never processes or submits an approval item.
    let body = json!({
        "model": model,
        "input": "List the server capabilities for a connection check. Reply with OK.",
        "tool_choice": "none",
        "parallel_tool_calls": false,
        "tools": [tool],
        "store": false,
        "max_output_tokens": 64,
    });
    let key = crate::openai_api_key().await?;
    let response = provider_client()?
        .post("https://api.openai.com/v1/responses")
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .map_err(|_| "Could not connect to OpenAI for the server check")?;
    if !response.status().is_success() {
        return Err(format!(
            "OpenAI could not check the MCP server (HTTP {})",
            response.status().as_u16()
        ));
    }
    let response: Value = response
        .json()
        .await
        .map_err(|_| "OpenAI returned an invalid server check")?;
    let items = response["output"]
        .as_array()
        .ok_or("OpenAI returned no server capability list")?;
    if items.iter().any(|item| {
        matches!(
            item["type"].as_str(),
            Some("mcp_approval_request" | "mcp_call")
        )
    }) {
        return Err("OpenAI returned an unexpected tool item during the server check".into());
    }
    let list = items
        .iter()
        .find(|item| {
            item["type"] == "mcp_list_tools" && item["server_label"] == config.server_label
        })
        .ok_or("OpenAI returned no server capability list")?;
    if !list["error"].is_null() {
        return Err("OpenAI could not list tools from this MCP server".into());
    }
    let mut names: Vec<&str> = list["tools"]
        .as_array()
        .ok_or("The MCP server returned an invalid tool list")?
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .filter(|name| {
            (1..=255).contains(&name.len())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
                && credential
                    .as_ref()
                    .is_none_or(|credential| !name.contains(&credential.token))
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    let missing: Vec<&str> = checked_tools
        .into_iter()
        .flatten()
        .map(String::as_str)
        .filter(|name| !names.contains(name))
        .collect();
    Ok(json!({"tools":names, "missing":missing}))
}

async fn configs(api: &Api) -> Result<Vec<Config>, String> {
    let result: Configs = api
        .local_action("sales-tools", &json!({"action":"list"}))
        .await?;
    Ok(result.configs)
}

async fn find_config(api: &Api, label: &Value) -> Result<Option<Config>, String> {
    let label = label.as_str().ok_or("Select a Sales Tools server")?;
    Ok(configs(api)
        .await?
        .into_iter()
        .find(|config| config.server_label == label))
}

async fn public_configs(api: &Api) -> Result<Value, String> {
    let mut items = Vec::new();
    for config in configs(api).await? {
        let has_authorization = read_token(&config).await?.is_some();
        items.push(json!({
            "name":config.name, "server_label":config.server_label, "server_url":config.server_url,
            "server_description":config.server_description, "allowed_tools":config.allowed_tools,
            "is_enabled":config.is_enabled, "has_authorization":has_authorization,
        }));
    }
    Ok(json!({"configs":items}))
}

impl Config {
    fn credential_account(&self) -> String {
        format!("{}:{}", self.config_id, self.server_url)
    }

    fn provider_tool(&self, allowed_tools: Option<&[String]>) -> Value {
        let mut tool = json!({
            "type":"mcp", "server_label":self.server_label, "server_url":self.server_url,
            "require_approval":"always",
        });
        if let Some(description) = &self.server_description {
            tool["server_description"] = json!(description);
        }
        if let Some(allowed_tools) = allowed_tools {
            tool["allowed_tools"] = json!(allowed_tools);
        }
        tool
    }
}

fn valid_token(token: &str) -> bool {
    (1..=4096).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
}

async fn read_token(config: &Config) -> Result<Option<Credential>, String> {
    let account = config.credential_account();
    tauri::async_runtime::spawn_blocking(move || {
        match security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, &account) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| "The saved Sales Tools token is invalid".into()),
            Err(error) if error.code() == KEYCHAIN_ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err("Could not read the Sales Tools token from macOS Keychain".into()),
        }
    })
    .await
    .map_err(|_| "The macOS Keychain request did not complete")?
}

async fn write_token(config: &Config, token: String) -> Result<(), String> {
    let account = config.credential_account();
    let secret = Credential {
        generation: uuid::Uuid::new_v4().simple().to_string(),
        token,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let bytes =
            serde_json::to_vec(&secret).map_err(|_| "Could not prepare the Sales Tools token")?;
        security_framework::passwords::set_generic_password(KEYCHAIN_SERVICE, &account, &bytes)
            .map_err(|_| "Could not save the Sales Tools token to macOS Keychain".into())
    })
    .await
    .map_err(|_| "The macOS Keychain request did not complete")?
}

async fn clear_token(config: &Config) -> Result<(), String> {
    let account = config.credential_account();
    tauri::async_runtime::spawn_blocking(move || {
        match security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, &account) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == KEYCHAIN_ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err("Could not clear the Sales Tools token from macOS Keychain".into()),
        }
    })
    .await
    .map_err(|_| "The macOS Keychain request did not complete")?
}
