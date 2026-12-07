//! Release builds check GitHub for a newer signed version once at launch, install
//! it in the background and offer a restart. Debug builds never update.

use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;

use crate::Desktop;

/// The version that has been installed and is waiting for a restart.
#[derive(Default)]
pub struct Ready(Mutex<Option<String>>);

pub fn spawn(app: &AppHandle) {
    if cfg!(debug_assertions) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = install(&app).await {
            eprintln!("Clueless couldn't check for updates: {error}");
        }
    });
}

async fn install(app: &AppHandle) -> tauri_plugin_updater::Result<()> {
    let Some(update) = app.updater()?.check().await? else {
        return Ok(());
    };
    update.download_and_install(|_, _| {}, || {}).await?;
    let version = update.version.clone();
    *app
        .state::<Ready>()
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(version.clone());
    let _ = app.emit("desktop-update-ready", version);
    Ok(())
}

#[tauri::command]
pub fn update_ready(ready: State<'_, Ready>) -> Option<String> {
    ready
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

#[tauri::command]
pub async fn restart_to_update(app: AppHandle, state: State<'_, Desktop>) -> Result<(), String> {
    if state
        .call
        .lock()
        .await
        .as_ref()
        .is_some_and(|call| !call.task.is_finished())
    {
        return Err("End the call before restarting".into());
    }
    app.restart()
}
