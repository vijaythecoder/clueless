//! Meeting briefs. A brief is what Clueless should know about one meeting before it
//! starts: what kind of meeting it is, the goal, who is coming, the history so far,
//! what to ask and cover, and what to be careful about. Claude writes briefs through
//! the MCP server (`mcp.rs`); the app reads them and the live coach uses the brief in
//! place of a playbook.

use std::sync::Arc;

use laravel::{
    db::sqlx::{Row, sqlite::SqliteRow},
    prelude::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{ApiResult, authorize, database_error, reply, request_json, store};

const MAX_ITEMS: usize = 12;
const MAX_PEOPLE: usize = 20;
const MAX_SOURCES: usize = 20;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// "us" for the user and their teammates, "them" for everyone else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    #[serde(default)]
    pub id: Option<i64>,
    pub title: String,
    #[serde(default)]
    pub starts_at: Option<String>,
    #[serde(default)]
    pub meeting_url: Option<String>,
    pub meeting_type: String,
    pub goal: String,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub people: Vec<Person>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default)]
    pub topics: Vec<String>,
    #[serde(default)]
    pub close: Vec<String>,
    #[serde(default)]
    pub cautions: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    /// Set by Clueless: the call this brief was used for.
    #[serde(default)]
    pub conversation_id: Option<i64>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List {
        #[serde(default)]
        upcoming: bool,
    },
    Get {
        id: i64,
    },
    Save {
        brief: Box<Brief>,
    },
    Delete {
        id: i64,
    },
    Match {
        meeting_url: String,
    },
    Link {
        id: i64,
        conversation_id: i64,
    },
    ForConversation {
        conversation_id: i64,
    },
}

pub async fn handle(request: Request, token: Arc<[u8; 32]>) -> ApiResult<Value> {
    authorize(&request, &token)?;
    let action = request_json(&request)?;
    let store = store::connection().map_err(database_error)?;
    let result = match action {
        Action::List { upcoming } => {
            json!({"briefs": list(&store, upcoming, 50).await.map_err(database_error)?})
        }
        Action::Get { id } => json!(
            get(&store, id)
                .await
                .map_err(database_error)?
                .ok_or(StatusCode::NOT_FOUND)?
        ),
        Action::Save { brief } => {
            let brief = clean(*brief).map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
            let (brief, _) = save(&store, brief).await.map_err(|error| match error {
                SaveError::NotFound => StatusCode::NOT_FOUND,
                SaveError::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
                SaveError::Database(error) => database_error(error),
            })?;
            json!(brief)
        }
        Action::Delete { id } => {
            if !delete(&store, id).await.map_err(database_error)? {
                return Err(StatusCode::NOT_FOUND);
            }
            json!({"ok": true})
        }
        Action::Match { meeting_url } => json!({
            "brief": find_for_link(&store, &meeting_url).await.map_err(database_error)?
        }),
        Action::Link {
            id,
            conversation_id,
        } => {
            if !link(&store, id, conversation_id)
                .await
                .map_err(database_error)?
            {
                return Err(StatusCode::CONFLICT);
            }
            json!(get(&store, id).await.map_err(database_error)?)
        }
        Action::ForConversation { conversation_id } => json!({
            "brief": for_conversation(&store, conversation_id).await.map_err(database_error)?
        }),
    };
    reply(StatusCode::OK, result)
}

/// The part of a meeting link that stays the same for one meeting: host and path,
/// without the passcode or tracking query. Zoom's regional hosts count as one.
/// Webex and GoTo can name the meeting in the query, so that value is kept.
pub fn meeting_key(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    let query = rest[end..]
        .strip_prefix('?')
        .map(|query| query.split('#').next().unwrap_or_default())
        .unwrap_or_default();
    let param = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, value)| key.eq_ignore_ascii_case(name) && !value.is_empty())
            .map(|(_, value)| value.to_owned())
    };
    let (host, path) = match rest[..end].split_once('/') {
        Some((host, path)) => (host, path.trim_end_matches('/')),
        None => (&rest[..end], ""),
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty() || host.contains(['@', ' ']) {
        return None;
    }
    let host = if host.ends_with(".zoom.us") {
        "zoom.us".to_owned()
    } else {
        host.trim_start_matches("www.").to_owned()
    };
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    let meeting = if under("webex.com") {
        param("MTID").map(|id| format!("?MTID={id}"))
    } else if host == "meet.goto.com" || under("gotomeeting.com") || host == "gotomeet.me" {
        param("meetingId").map(|id| format!("?meetingId={id}"))
    } else {
        None
    };
    let key = if path.is_empty() {
        host.clone()
    } else {
        format!("{host}/{path}")
    };
    Some(format!("{key}{}", meeting.unwrap_or_default()))
}

fn text(value: &str, field: &str, max: usize) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("{field} is required"));
    }
    if value.chars().count() > max {
        return Err(format!("{field} can be up to {max} characters"));
    }
    Ok(value.to_owned())
}

fn optional(value: Option<String>, field: &str, max: usize) -> Result<Option<String>, String> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(|value| text(&value, field, max))
        .transpose()
}

fn items(
    values: Vec<String>,
    field: &str,
    count: usize,
    max: usize,
) -> Result<Vec<String>, String> {
    let values: Vec<String> = values
        .into_iter()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect();
    if values.len() > count {
        return Err(format!("{field} can have up to {count} items"));
    }
    if values.iter().any(|value| value.chars().count() > max) {
        return Err(format!(
            "Each item in {field} can be up to {max} characters"
        ));
    }
    Ok(values)
}

/// Trims and checks a brief before it is saved. The error says what to fix.
pub fn clean(brief: Brief) -> Result<Brief, String> {
    let meeting_url = optional(brief.meeting_url, "meeting_url", 2000)?;
    if meeting_url
        .as_deref()
        .is_some_and(|url| meeting_key(url).is_none())
    {
        return Err("meeting_url must be an https link to the meeting".into());
    }
    let people = brief
        .people
        .into_iter()
        .map(|person| {
            Ok(Person {
                name: text(&person.name, "Each person's name", 120)?,
                role: optional(person.role, "role", 200)?,
                company: optional(person.company, "company", 200)?,
                notes: optional(person.notes, "notes", 2000)?,
                side: match person.side.as_deref().map(str::trim) {
                    None | Some("") => None,
                    Some(side @ ("us" | "them")) => Some(side.to_owned()),
                    Some(_) => return Err("side must be \"us\" or \"them\"".into()),
                },
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    if people.len() > MAX_PEOPLE {
        return Err(format!("people can have up to {MAX_PEOPLE} entries"));
    }
    Ok(Brief {
        id: brief.id,
        title: text(&brief.title, "title", 200)?,
        starts_at: optional(brief.starts_at, "starts_at", 40)?,
        meeting_url,
        meeting_type: text(&brief.meeting_type, "meeting_type", 120)?,
        goal: text(&brief.goal, "goal", 2000)?,
        outcome: optional(brief.outcome, "outcome", 1000)?,
        people,
        background: optional(brief.background, "background", 20_000)?,
        questions: items(brief.questions, "questions", MAX_ITEMS, 300)?,
        topics: items(brief.topics, "topics", MAX_ITEMS, 300)?,
        close: items(brief.close, "close", 6, 300)?,
        cautions: items(brief.cautions, "cautions", MAX_ITEMS, 400)?,
        sources: items(brief.sources, "sources", MAX_SOURCES, 500)?,
        conversation_id: None,
        updated_at: None,
    })
}

pub enum SaveError {
    NotFound,
    Invalid(String),
    Database(laravel::Error),
}

impl From<laravel::Error> for SaveError {
    fn from(error: laravel::Error) -> Self {
        Self::Database(error)
    }
}

/// Saves a cleaned brief. Without an id, an unused brief for the same meeting link
/// and the same start time (or both without one) is updated rather than duplicated. Returns the brief and whether it is new.
pub async fn save(store: &store::Store, brief: Brief) -> Result<(Brief, bool), SaveError> {
    let starts_at = match &brief.starts_at {
        Some(value) => Some(utc(store, value).await?.ok_or_else(|| {
            SaveError::Invalid(
                "starts_at must be an ISO 8601 date and time, such as 2026-12-04T19:00:00Z".into(),
            )
        })?),
        None => None,
    };
    let key = brief.meeting_url.as_deref().and_then(meeting_key);
    let existing = match brief.id {
        Some(id) => Some(id),
        None => match &key {
            Some(key) => store
                .query(
                    "SELECT id FROM meeting_briefs WHERE meeting_key = ? AND conversation_id IS NULL
                     AND starts_at IS ?
                     ORDER BY updated_at DESC LIMIT 1",
                )
                .bind(key.clone())
                .bind(starts_at.clone())
                .select_one()
                .await?
                .map(|row| row.try_get::<i64, _>("id"))
                .transpose()
                .map_err(laravel::Error::from)?,
            None => None,
        },
    };
    let mut document = brief;
    document.starts_at = starts_at.clone();
    let encoded = encode(&document);
    let id = match existing {
        Some(id) => {
            let updated = store
                .query(
                    "UPDATE meeting_briefs SET meeting_key = ?, starts_at = ?, document = ?,
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?",
                )
                .bind(key)
                .bind(starts_at)
                .bind(encoded)
                .bind(id)
                .statement()
                .await?;
            if updated.rows_affected() == 0 {
                return Err(SaveError::NotFound);
            }
            id
        }
        None => store
            .query(
                "INSERT INTO meeting_briefs (meeting_key, starts_at, document) VALUES (?, ?, ?) RETURNING id",
            )
            .bind(key)
            .bind(starts_at)
            .bind(encoded)
            .select_one()
            .await?
            .ok_or_else(|| laravel::Error::from(std::io::Error::other("brief insert returned no row")))?
            .try_get::<i64, _>("id")
            .map_err(laravel::Error::from)?,
    };
    let saved = get(store, id).await?.ok_or(SaveError::NotFound)?;
    Ok((saved, existing.is_none()))
}

/// Normalizes a date and time to UTC with SQLite's own parser; None when invalid.
async fn utc(store: &store::Store, value: &str) -> laravel::Result<Option<String>> {
    let row = store
        .query("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?) AS utc")
        .bind(value.trim().to_owned())
        .select_one()
        .await?;
    Ok(row
        .map(|row| row.try_get::<Option<String>, _>("utc"))
        .transpose()?
        .flatten())
}

fn encode(brief: &Brief) -> String {
    let mut value = serde_json::to_value(brief).unwrap_or_else(|_| json!({}));
    if let Value::Object(fields) = &mut value {
        for field in ["id", "conversation_id", "updated_at"] {
            fields.remove(field);
        }
    }
    value.to_string()
}

const COLUMNS: &str = "id, starts_at, document, conversation_id, updated_at";

fn from_row(row: SqliteRow) -> laravel::Result<Brief> {
    let document: String = row.try_get("document")?;
    let mut brief: Brief = serde_json::from_str(&document)
        .map_err(|_| std::io::Error::other("a saved meeting brief is invalid"))?;
    brief.id = Some(row.try_get("id")?);
    brief.starts_at = row.try_get("starts_at")?;
    brief.conversation_id = row.try_get("conversation_id")?;
    brief.updated_at = row.try_get("updated_at")?;
    Ok(brief)
}

pub async fn get(store: &store::Store, id: i64) -> laravel::Result<Option<Brief>> {
    store
        .query(laravel::db::sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM meeting_briefs WHERE id = ?"
        )))
        .bind(id)
        .select_one()
        .await?
        .map(from_row)
        .transpose()
}

/// Upcoming briefs are the unused ones for meetings that haven't long passed, soonest
/// first. Otherwise every brief, newest meeting first.
pub async fn list(store: &store::Store, upcoming: bool, limit: i64) -> laravel::Result<Vec<Brief>> {
    let sql = if upcoming {
        format!(
            "SELECT {COLUMNS} FROM meeting_briefs WHERE conversation_id IS NULL
             AND (starts_at IS NULL OR starts_at >= strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-12 hours'))
             ORDER BY starts_at IS NULL, starts_at, id DESC LIMIT ?"
        )
    } else {
        format!(
            "SELECT {COLUMNS} FROM meeting_briefs
             ORDER BY COALESCE(starts_at, created_at) DESC, id DESC LIMIT ?"
        )
    };
    store
        .query(laravel::db::sqlx::AssertSqlSafe(sql))
        .bind(limit.clamp(1, 200))
        .select()
        .await?
        .into_iter()
        .map(from_row)
        .collect()
}

pub async fn delete(store: &store::Store, id: i64) -> laravel::Result<bool> {
    let result = store
        .query("DELETE FROM meeting_briefs WHERE id = ?")
        .bind(id)
        .statement()
        .await?;
    Ok(result.rows_affected() != 0)
}

/// The unused brief for this meeting link, the one nearest to now when there are several.
/// Briefs for meetings that started more than 12 hours ago are left out, as on Home.
pub async fn find_for_link(store: &store::Store, url: &str) -> laravel::Result<Option<Brief>> {
    let Some(key) = meeting_key(url) else {
        return Ok(None);
    };
    store
        .query(laravel::db::sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM meeting_briefs WHERE meeting_key = ? AND conversation_id IS NULL
             AND (starts_at IS NULL OR starts_at >= strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-12 hours'))
             ORDER BY starts_at IS NULL, abs(julianday(starts_at) - julianday('now')), id DESC LIMIT 1"
        )))
        .bind(key)
        .select_one()
        .await?
        .map(from_row)
        .transpose()
}

pub async fn for_conversation(
    store: &store::Store,
    conversation_id: i64,
) -> laravel::Result<Option<Brief>> {
    store
        .query(laravel::db::sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM meeting_briefs WHERE conversation_id = ?"
        )))
        .bind(conversation_id)
        .select_one()
        .await?
        .map(from_row)
        .transpose()
}

/// Marks the brief as used for a call and names the call after the meeting. A brief
/// already used for another call, or a call that already has a brief, is refused.
pub async fn link(store: &store::Store, id: i64, conversation_id: i64) -> laravel::Result<bool> {
    let mut tx = store.begin().await?;
    let linked = tx
        .query(
            "UPDATE meeting_briefs SET conversation_id = ?
             WHERE id = ? AND (conversation_id IS NULL OR conversation_id = ?)
             AND EXISTS (SELECT 1 FROM conversations WHERE id = ?)
             AND NOT EXISTS (SELECT 1 FROM meeting_briefs WHERE conversation_id = ? AND id != ?)",
        )
        .bind(conversation_id)
        .bind(id)
        .bind(conversation_id)
        .bind(conversation_id)
        .bind(conversation_id)
        .bind(id)
        .statement()
        .await?
        .rows_affected()
        == 1;
    if linked {
        tx.query(
            "UPDATE conversations SET title = (SELECT json_extract(document, '$.title') FROM meeting_briefs WHERE id = ?)
             WHERE id = ? AND (title IS NULL OR title = '')",
        )
        .bind(id)
        .bind(conversation_id)
        .statement()
        .await?;
    }
    tx.commit().await?;
    Ok(linked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meeting_keys_ignore_passcodes_and_zoom_regions() {
        assert_eq!(
            meeting_key("https://teams.microsoft.com/meet/2653705134221198?p=5dIo").as_deref(),
            Some("teams.microsoft.com/meet/2653705134221198")
        );
        assert_eq!(
            meeting_key("https://us06web.zoom.us/j/8123456789?pwd=abc").as_deref(),
            meeting_key("https://zoom.us/j/8123456789/").as_deref()
        );
        assert_eq!(
            meeting_key("https://meet.google.com/abc-defg-hij#x").as_deref(),
            Some("meet.google.com/abc-defg-hij")
        );
        assert_eq!(meeting_key("not a link"), None);
    }

    #[test]
    fn meeting_keys_keep_webex_and_goto_meeting_ids() {
        let first = meeting_key("https://acme.webex.com/acme/j.php?MTID=m111&pwd=x");
        let second = meeting_key("https://acme.webex.com/acme/j.php?MTID=m222");
        assert_eq!(
            first.as_deref(),
            Some("acme.webex.com/acme/j.php?MTID=m111")
        );
        assert_ne!(first, second);
        assert_eq!(
            meeting_key("https://acme.webex.com/meet/pat?launchApp=true").as_deref(),
            Some("acme.webex.com/meet/pat")
        );
        assert_eq!(
            meeting_key("https://meet.goto.com/join?meetingId=123456789#x").as_deref(),
            Some("meet.goto.com/join?meetingId=123456789")
        );
    }

    fn minimal() -> Brief {
        Brief {
            title: " Call 2 ".into(),
            meeting_type: "Partnership".into(),
            goal: "Understand the structure".into(),
            ..Brief::default()
        }
    }

    #[test]
    fn clean_trims_and_drops_blank_items() {
        let mut brief = minimal();
        brief.questions = vec![" Who owns the customers? ".into(), "  ".into()];
        brief.outcome = Some("   ".into());
        let brief = clean(brief).unwrap();
        assert_eq!(brief.title, "Call 2");
        assert_eq!(brief.questions, ["Who owns the customers?"]);
        assert_eq!(brief.outcome, None);
    }

    #[test]
    fn clean_explains_what_is_wrong() {
        let mut brief = minimal();
        brief.goal = " ".into();
        assert_eq!(clean(brief).unwrap_err(), "goal is required");
        let mut brief = minimal();
        brief.questions = vec!["q".into(); 13];
        assert_eq!(
            clean(brief).unwrap_err(),
            "questions can have up to 12 items"
        );
        let mut brief = minimal();
        brief.meeting_url = Some("teams meeting".into());
        assert!(clean(brief).unwrap_err().starts_with("meeting_url"));
        let mut brief = minimal();
        brief.people = vec![Person {
            name: "Lucas".into(),
            side: Some("ours".into()),
            ..Person::default()
        }];
        assert_eq!(clean(brief).unwrap_err(), "side must be \"us\" or \"them\"");
    }
}
