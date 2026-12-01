use std::time::Duration;

use reqwest::{
    StatusCode,
    header::{AUTHORIZATION, HeaderValue},
};
use serde::Serialize;

const OPENAI_ACCOUNT: &str = "openai-api-key";
const KEYCHAIN_SERVICE: &str = "com.clueless.local-rust-prototype";
const KEYCHAIN_ITEM_NOT_FOUND: i32 = -25300;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeySource {
    Keychain,
    Environment,
    Missing,
}

#[derive(Serialize)]
pub struct KeyStatus {
    source: KeySource,
}

#[tauri::command]
pub async fn openai_key_status() -> Result<KeyStatus, String> {
    let source = if read_credential(OPENAI_ACCOUNT).await?.is_some() {
        KeySource::Keychain
    } else {
        environment_status()
    };
    Ok(KeyStatus { source })
}

#[tauri::command]
pub async fn save_openai_key(key: String) -> Result<KeyStatus, String> {
    let key = key.trim();
    if !(20..=4096).contains(&key.len()) || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("Enter a valid OpenAI API key".into());
    }

    let mut authorization = HeaderValue::from_str(&format!("Bearer {key}"))
        .map_err(|_| "Enter a valid OpenAI API key")?;
    authorization.set_sensitive(true);
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "Could not prepare the OpenAI API connection")?;
    let response = client
        .get("https://api.openai.com/v1/models")
        .header(AUTHORIZATION, authorization)
        .send()
        .await
        .map_err(|_| "Could not reach OpenAI to verify the key")?;

    match response.status() {
        status if status.is_success() => {
            write_credential(OPENAI_ACCOUNT, key.to_owned()).await?;
            Ok(KeyStatus {
                source: KeySource::Keychain,
            })
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            Err("OpenAI rejected the key or its permission to list models".into())
        }
        _ => Err("OpenAI could not verify the key. Try again shortly.".into()),
    }
}

#[tauri::command]
pub async fn remove_openai_key() -> Result<KeyStatus, String> {
    remove_credential(OPENAI_ACCOUNT).await?;
    Ok(KeyStatus {
        source: environment_status(),
    })
}

pub(crate) async fn openai_api_key() -> Result<String, String> {
    match read_credential(OPENAI_ACCOUNT).await? {
        Some(key) => Ok(key),
        None => environment_key()
            .ok_or_else(|| "Add an OpenAI API key in Settings to start a call".into()),
    }
}

fn environment_status() -> KeySource {
    if environment_key().is_some() {
        KeySource::Environment
    } else {
        KeySource::Missing
    }
}

fn environment_key() -> Option<String> {
    std::env::var("OPENAI_API_KEY")
        .ok()
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty())
}

pub(crate) async fn read_credential(account: &'static str) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        match security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, account) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| "The saved macOS Keychain entry is invalid".into()),
            Err(error) if error.code() == KEYCHAIN_ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err("Could not read from macOS Keychain".into()),
        }
    })
    .await
    .map_err(|_| "The macOS Keychain request did not complete")?
}

pub(crate) async fn write_credential(account: &'static str, value: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        security_framework::passwords::set_generic_password(
            KEYCHAIN_SERVICE,
            account,
            value.as_bytes(),
        )
        .map_err(|_| "Could not save to macOS Keychain".to_owned())
    })
    .await
    .map_err(|_| "The macOS Keychain request did not complete")?
}

async fn remove_credential(account: &'static str) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        match security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, account) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == KEYCHAIN_ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err("Could not remove the key from macOS Keychain".into()),
        }
    })
    .await
    .map_err(|_| "The macOS Keychain request did not complete")?
}
