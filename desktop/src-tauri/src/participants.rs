use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::State;

use crate::Desktop;

#[derive(Deserialize, Serialize)]
struct Participant {
    id: String,
    name: String,
}

#[derive(Deserialize, Serialize)]
pub struct Participants {
    salesperson_id: Option<String>,
    participants: Vec<Participant>,
}

#[tauri::command]
pub async fn list_participants(
    conversation_id: i64,
    state: State<'_, Desktop>,
) -> Result<Participants, String> {
    state
        .backend
        .api
        .resource(
            Method::GET,
            &format!("/conversations/{conversation_id}/participants"),
            None,
        )
        .await
}

#[tauri::command]
pub async fn assign_salesperson(
    conversation_id: i64,
    participant_id: Option<String>,
    state: State<'_, Desktop>,
) -> Result<Participants, String> {
    state
        .backend
        .api
        .resource(
            Method::PATCH,
            &format!("/conversations/{conversation_id}/participants"),
            Some(json!({ "participant_id": participant_id })),
        )
        .await
}
