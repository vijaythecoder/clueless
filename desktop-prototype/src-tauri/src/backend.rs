use std::{
    io,
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub struct Conversation {
    pub id: i64,
    pub created_at: String,
    pub status: String,
    pub title: Option<String>,
    pub is_teams: bool,
    pub ended_at: Option<String>,
    pub playbook_id: Option<String>,
    pub who: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Turn {
    pub id: i64,
    pub source: String,
    pub item_id: String,
    pub text: String,
    pub speaker: Option<String>,
    pub spoken_at: Option<String>,
    pub created_at: String,
}

pub struct Backend {
    pub api: Api,
    child: Child,
}

#[derive(Clone)]
pub struct Api {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Backend {
    pub fn start(directory: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(directory).map_err(|_| "Couldn't create the app data directory")?;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "Couldn't protect the app data directory")?;

        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|_| "Couldn't allocate a local backend port")?;
        let port = listener
            .local_addr()
            .map_err(|_| "Couldn't identify the local backend port")?
            .port();
        let token = Uuid::new_v4().simple().to_string();
        let executable = sibling("clueless-desktop-backend")
            .map_err(|_| "Couldn't locate the Laravel Rust backend")?;
        let database = directory.join("transcripts.sqlite");
        let command = || {
            let mut child = Command::new(&executable);
            child
                .current_dir(directory)
                .env_remove("OPENAI_API_KEY")
                .env("DESKTOP_DB_PATH", &database)
                .env("DESKTOP_API_TOKEN", &token)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            child
        };
        let migration = command()
            .args(["migrate", "--force"])
            .stdin(Stdio::null())
            .status()
            .map_err(|_| "Couldn't launch the Laravel Rust migration")?;
        if !migration.success() {
            return Err("The Laravel Rust migration failed".into());
        }
        drop(listener);
        let child = command()
            .args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()])
            .env("DESKTOP_PARENT_PIPE", "1")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|_| "Couldn't launch the Laravel Rust service")?;
        let mut backend = Self {
            api: Api {
                base: format!("http://127.0.0.1:{port}/api"),
                token,
                http: reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(5))
                    .build()
                    .map_err(|_| "Couldn't initialize the local service client")?,
            },
            child,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if backend
                .child
                .try_wait()
                .map_err(|_| "Couldn't check the backend process")?
                .is_some()
            {
                break;
            }
            if backend.health(port) {
                return Ok(backend);
            }
            thread::sleep(Duration::from_millis(40));
        }
        Err("The authenticated Laravel Rust backend did not become ready".into())
    }

    fn health(&self, port: u16) -> bool {
        use std::io::{Read, Write};

        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let timeout = Duration::from_millis(300);
        let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, timeout) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let request = format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
            self.api.token
        );
        let mut response = String::new();
        stream.write_all(request.as_bytes()).is_ok()
            && stream.take(8192).read_to_string(&mut response).is_ok()
            && response.starts_with("HTTP/1.1 200 ")
            && response.contains("\"service\":\"clueless-desktop\"")
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Api {
    pub async fn resource<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, String> {
        let mut request = self.http.request(
            method,
            format!("{}/{}", self.base, path.trim_start_matches('/')),
        );
        if path == "/history/import" {
            request = request.timeout(Duration::from_secs(120));
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        self.request(request).await
    }

    pub async fn local_action<T: DeserializeOwned>(
        &self,
        resource: &str,
        body: &serde_json::Value,
    ) -> Result<T, String> {
        self.request(
            self.http
                .post(format!("{}/{resource}", self.base))
                .json(body),
        )
        .await
    }

    pub async fn local_get<T: DeserializeOwned>(&self, resource: &str) -> Result<T, String> {
        self.request(self.http.get(format!("{}/{resource}", self.base)))
            .await
    }

    pub async fn start_conversation(&self) -> Result<Conversation, String> {
        self.request(
            self.http
                .post(format!("{}/conversations", self.base))
                .json(&serde_json::json!({})),
        )
        .await
    }

    pub async fn finish_conversation(
        &self,
        conversation_id: i64,
        interrupted: bool,
    ) -> Result<(), String> {
        self.request(
            self.http
                .post(format!(
                    "{}/conversations/{conversation_id}/finish",
                    self.base
                ))
                .json(&serde_json::json!({"interrupted": interrupted})),
        )
        .await
    }

    pub async fn list_conversations(&self) -> Result<Vec<Conversation>, String> {
        self.request(self.http.get(format!("{}/conversations", self.base)))
            .await
    }

    pub async fn list_turns(&self, conversation_id: i64) -> Result<Vec<Turn>, String> {
        self.request(self.http.get(format!(
            "{}/conversations/{conversation_id}/turns",
            self.base
        )))
        .await
    }

    pub async fn save(
        &self,
        conversation_id: i64,
        source: &str,
        item_id: &str,
        text: &str,
    ) -> Result<Turn, String> {
        let path = format!("{}/conversations/{conversation_id}/turns", self.base);
        let data = serde_json::json!({ "source": source, "item_id": item_id, "text": text });
        let mut result = self.request(self.http.post(&path).json(&data)).await;
        for _ in 0..2 {
            if result.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            result = self.request(self.http.post(&path).json(&data)).await;
        }
        result
    }

    async fn request<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, String> {
        request
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| "Couldn't contact the local Laravel Rust backend".to_owned())?
            .error_for_status()
            .map_err(|error| {
                format!(
                    "Local Laravel backend HTTP {}",
                    error.status().map_or(0, |status| status.as_u16())
                )
            })?
            .json()
            .await
            .map_err(|_| "The local Laravel backend returned an invalid response".to_owned())
    }
}

pub fn sibling(name: &str) -> io::Result<PathBuf> {
    std::env::current_exe().map(|executable| executable.with_file_name(name))
}
