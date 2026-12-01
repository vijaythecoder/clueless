use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::State;

use crate::Desktop;

#[derive(Deserialize, Serialize)]
pub struct ConversationDetails {
    title: Option<String>,
    notes: Option<String>,
    ended_at: Option<String>,
    imported: bool,
    legacy_metadata: Option<Value>,
    insights: Vec<Insight>,
}

#[derive(Deserialize, Serialize)]
struct Insight {
    id: i64,
    kind: String,
    data: Value,
    captured_at: String,
}

#[derive(Deserialize, Serialize)]
pub struct ImportResult {
    sources: usize,
    conversations: usize,
    turns: usize,
    insights: usize,
    templates: usize,
    variables: usize,
}

#[tauri::command]
pub async fn conversation_details(
    conversation_id: i64,
    state: State<'_, Desktop>,
) -> Result<ConversationDetails, String> {
    state
        .backend
        .api
        .resource(
            Method::GET,
            &format!("/conversations/{conversation_id}/details"),
            None,
        )
        .await
}

#[tauri::command]
pub async fn update_conversation(
    conversation_id: i64,
    title: String,
    notes: String,
    state: State<'_, Desktop>,
) -> Result<(), String> {
    state
        .backend
        .api
        .resource(
            Method::PATCH,
            &format!("/conversations/{conversation_id}"),
            Some(json!({"title": title, "notes": notes})),
        )
        .await
}

#[tauri::command]
pub async fn delete_conversation(
    conversation_id: i64,
    state: State<'_, Desktop>,
) -> Result<(), String> {
    state
        .backend
        .api
        .resource(
            Method::DELETE,
            &format!("/conversations/{conversation_id}"),
            None,
        )
        .await
}

#[tauri::command]
pub async fn import_legacy_history(state: State<'_, Desktop>) -> Result<ImportResult, String> {
    let call = state.call.lock().await;
    if call.as_ref().is_some_and(|call| !call.task.is_finished()) {
        return Err("Stop the current recording before importing history".into());
    }
    state
        .backend
        .api
        .resource(Method::POST, "/history/import", Some(Value::Null))
        .await
}
