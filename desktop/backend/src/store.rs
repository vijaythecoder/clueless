use laravel::db::{
    self,
    sqlx::{Row, Sqlite, sqlite::SqliteRow},
};
use serde::Serialize;

pub type Store = db::Connection<Sqlite>;

#[derive(Serialize)]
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

/// Extra conversation columns every query that builds a `Conversation` selects.
pub const CONVERSATION_EXTRAS: &str = "conversations.ended_at,
    (SELECT json_extract(body, '$.playbook_id') FROM live_states WHERE conversation_id = conversations.id) AS playbook_id,
    (SELECT json_extract(body, '$.who') FROM call_reviews WHERE conversation_id = conversations.id) AS who";

impl Conversation {
    pub(crate) fn from_row(row: SqliteRow) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            created_at: row.try_get("created_at")?,
            status: row.try_get("status")?,
            title: row.try_get("title")?,
            is_teams: row.try_get("is_teams")?,
            ended_at: row.try_get("ended_at")?,
            playbook_id: row.try_get("playbook_id")?,
            who: row.try_get("who")?,
        })
    }
}

#[derive(Serialize)]
pub struct Turn {
    pub id: i64,
    pub source: String,
    pub item_id: String,
    pub text: String,
    pub speaker: Option<String>,
    pub spoken_at: Option<String>,
    pub created_at: String,
}

impl Turn {
    fn from_row(row: SqliteRow) -> laravel::Result<Self> {
        Ok(Self {
            id: row.try_get("id")?,
            source: row.try_get("source")?,
            item_id: row.try_get("item_id")?,
            text: row.try_get("text")?,
            speaker: row.try_get("speaker")?,
            spoken_at: row.try_get("spoken_at")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

pub fn connection() -> laravel::Result<Store> {
    db::default_connection_for::<Sqlite>()
}

pub async fn is_ready(store: &Store) -> laravel::Result<bool> {
    let schema = store
        .query(
            "SELECT count(*) AS present FROM sqlite_master
                WHERE type = 'table' AND name IN ('conversations', 'transcript_turns')",
        )
        .select_one()
        .await?;
    Ok(schema
        .map(|row| row.try_get::<i64, _>("present"))
        .transpose()?
        == Some(2))
}

pub async fn create_conversation(store: &Store) -> laravel::Result<Conversation> {
    // Complete the write and commit before a caller can use the conversation ID.
    let mut tx = store.begin().await?;
    let row = tx
        .query("INSERT INTO conversations (status) VALUES ('recording') RETURNING id, created_at, status, title, 0 AS is_teams,
            NULL AS ended_at, NULL AS playbook_id, NULL AS who")
        .select_one()
        .await?
        .ok_or_else(|| std::io::Error::other("conversation insert did not return a row"))?;
    let conversation = Conversation::from_row(row)?;
    tx.commit().await?;
    Ok(conversation)
}

pub async fn conversations(store: &Store) -> laravel::Result<Vec<Conversation>> {
    store
        .query(laravel::db::sqlx::AssertSqlSafe(format!(
            "SELECT id, created_at, status, title, {CONVERSATION_EXTRAS},
            EXISTS(SELECT 1 FROM teams_capture_links WHERE conversation_id = conversations.id) AS is_teams
            FROM conversations ORDER BY created_at DESC, id DESC"
        )))
        .select()
        .await?
        .into_iter()
        .map(Conversation::from_row)
        .collect()
}

pub async fn recover_interrupted_conversations(store: &Store) -> laravel::Result<()> {
    store
        .query("UPDATE conversations SET status = 'interrupted' WHERE status = 'recording'")
        .statement()
        .await?;
    Ok(())
}

pub async fn finish_conversation(
    store: &Store,
    id: i64,
    interrupted: bool,
) -> laravel::Result<bool> {
    let status = if interrupted {
        "interrupted"
    } else {
        "completed"
    };
    let result = store
        .query(
            "UPDATE conversations
             SET status = CASE WHEN status = 'recording' THEN ? ELSE status END,
                 ended_at = CASE WHEN status = 'recording' THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') ELSE ended_at END
             WHERE id = ?",
        )
        .bind(status)
        .bind(id)
        .statement()
        .await?;
    Ok(result.rows_affected() != 0)
}

pub async fn append_turn(
    store: &Store,
    conversation_id: i64,
    source: &str,
    item_id: &str,
    text: &str,
    speaker: Option<&str>,
    participant_id: Option<&str>,
) -> laravel::Result<Option<(Turn, bool)>> {
    let mut tx = store.begin().await?;
    let inserted = tx
        .query(
            "INSERT INTO transcript_turns (conversation_id, source, item_id, text, speaker, participant_id, provider, spoken_at)
             SELECT ?, ?, ?, ?, ?, ?, ?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE EXISTS (SELECT 1 FROM conversations WHERE id = ?)
             ON CONFLICT (conversation_id, source, item_id) DO NOTHING",
        )
        .bind(conversation_id)
        .bind(source.to_owned())
        .bind(item_id.to_owned())
        .bind(text.to_owned())
        .bind(speaker.map(str::to_owned))
        .bind(participant_id.map(str::to_owned))
        .bind(item_id.starts_with("hosted:").then_some("teams"))
        .bind(conversation_id)
        .statement()
        .await?;
    let turn = tx
        .query(
            "SELECT id, source, item_id, text, speaker, spoken_at,
             COALESCE(spoken_at, (SELECT created_at FROM conversations WHERE id = transcript_turns.conversation_id)) AS created_at FROM transcript_turns
             WHERE conversation_id = ? AND source = ? AND item_id = ?",
        )
        .bind(conversation_id)
        .bind(source.to_owned())
        .bind(item_id.to_owned())
        .select_one()
        .await?
        .map(Turn::from_row)
        .transpose()?;
    tx.commit().await?;
    Ok(turn.map(|turn| (turn, inserted.rows_affected() == 1)))
}

pub async fn turns(store: &Store, conversation_id: i64) -> laravel::Result<Option<Vec<Turn>>> {
    let conversation = store
        .query("SELECT id FROM conversations WHERE id = ?")
        .bind(conversation_id)
        .select_one()
        .await?;
    if conversation.is_none() {
        return Ok(None);
    }
    let turns = store
        .query(
            "SELECT id, source, item_id, text, speaker, spoken_at,
             COALESCE(spoken_at, (SELECT created_at FROM conversations WHERE id = transcript_turns.conversation_id)) AS created_at FROM transcript_turns
             WHERE conversation_id = ? ORDER BY id",
        )
        .bind(conversation_id)
        .select()
        .await?
        .into_iter()
        .map(Turn::from_row)
        .collect::<laravel::Result<_>>()?;
    Ok(Some(turns))
}
