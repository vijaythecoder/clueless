use std::{
    fs::OpenOptions,
    io::{ErrorKind, Write},
    path::Path,
};

use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State};

use crate::Desktop;

#[tauri::command]
pub async fn templates(
    request: Value,
    state: State<'_, Desktop>,
    app: AppHandle,
) -> Result<Value, String> {
    let result = state
        .backend
        .api
        .local_action("templates", &request)
        .await?;
    if request["action"] == "export" {
        return export_document(app, "clueless-templates", result).await;
    }
    Ok(result)
}

pub async fn export_document(
    app: AppHandle,
    stem: &'static str,
    document: Value,
) -> Result<Value, String> {
    let directory = app
        .path()
        .download_dir()
        .map_err(|_| "Downloads is unavailable")?;
    let mut bytes =
        serde_json::to_vec_pretty(&document).map_err(|_| "Couldn't create the JSON export")?;
    bytes.push(b'\n');
    let filename =
        tauri::async_runtime::spawn_blocking(move || write_export(&directory, stem, &bytes))
            .await
            .map_err(|_| "Couldn't save the JSON export")??;
    Ok(json!({"filename": filename}))
}

fn write_export(directory: &Path, stem: &str, bytes: &[u8]) -> Result<String, String> {
    for number in 0..1000 {
        let filename = if number == 0 {
            format!("{stem}.json")
        } else {
            format!("{stem}-{number}.json")
        };
        let path = directory.join(&filename);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                if file
                    .write_all(bytes)
                    .and_then(|()| file.sync_all())
                    .is_err()
                {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                    return Err("Couldn't write the JSON export to Downloads".into());
                }
                return Ok(filename);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("Couldn't create a JSON file in Downloads".into()),
        }
    }
    Err("Too many matching JSON exports in Downloads".into())
}
