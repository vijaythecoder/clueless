use serde_json::Value;
use tauri::{AppHandle, State};

use crate::{Desktop, templates::export_document};

#[tauri::command]
pub async fn variables(
    request: Value,
    state: State<'_, Desktop>,
    app: AppHandle,
) -> Result<Value, String> {
    let result = state
        .backend
        .api
        .local_action("variables", &request)
        .await?;
    if request["action"] == "export" {
        return export_document(app, "clueless-variables", result).await;
    }
    Ok(result)
}
