//! Whether Clueless shows up when the user shares their screen. Hidden by default, so
//! only the user sees their coaching; shown when they want to present Clueless itself.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::Desktop;

static VISIBLE: AtomicBool = AtomicBool::new(false);
/// Held while a choice is saved or restored, so an older change can't land after a
/// newer one and show windows the user just hid.
static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whether new windows should be hidden from screen sharing.
pub fn protected() -> bool {
    !VISIBLE.load(Ordering::Relaxed)
}

fn apply(app: &AppHandle, visible: bool) {
    VISIBLE.store(visible, Ordering::Relaxed);
    for window in app.webview_windows().values() {
        let _ = window.set_content_protected(!visible);
    }
    let _ = app.emit("screen-share", json!({"visible": visible}));
}

/// Apply the saved choice once the backend is up. Windows start hidden.
pub fn restore(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _changing = CHANGING.lock().await;
        let saved = app
            .state::<Desktop>()
            .backend
            .api
            .local_action::<Value>("settings", &json!({"action":"get"}))
            .await;
        if let Ok(settings) = saved {
            apply(&app, settings["screen_share_visible"] == true);
        }
    });
}

#[tauri::command]
pub fn screen_share() -> Value {
    json!({"visible": !protected()})
}

#[tauri::command]
pub async fn set_screen_share(
    app: AppHandle,
    visible: bool,
    state: State<'_, Desktop>,
) -> Result<Value, String> {
    let _changing = CHANGING.lock().await;
    state
        .backend
        .api
        .local_action::<Value>(
            "settings",
            &json!({"action":"screen_share","visible":visible}),
        )
        .await?;
    apply(&app, visible);
    Ok(json!({"visible": visible}))
}
