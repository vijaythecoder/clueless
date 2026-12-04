use laravel::db::{
    self,
    sqlx::{Postgres, Row},
};
use serde::Serialize;

use crate::recall::FinalTurn;

pub type TranscriptStore = db::Connection<Postgres>;
pub const PAGE_SIZE: usize = 100;

#[derive(Serialize)]
pub struct Turn {
    pub id: i64,
    pub participant: String,
    pub participant_id: Option<i64>,
    pub text: String,
}

pub fn connection() -> laravel::Result<TranscriptStore> {
    db::default_connection_for::<Postgres>()
}

pub async fn ingest(
    store: &TranscriptStore,
    meeting_id: &str,
    bot_id: &str,
    delivery_id: &str,
    turn: FinalTurn,
) -> laravel::Result<bool> {
    let mut tx = store.begin().await?;
    tx.query(
        "INSERT INTO hosted_meetings (id, recall_bot_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(meeting_id.to_owned())
    .bind(bot_id.to_owned())
    .statement()
    .await?;
    // Serialize writes for this meeting so a reader never advances past an uncommitted lower ID.
    let meeting = tx
        .query("SELECT id FROM hosted_meetings WHERE id = $1 AND recall_bot_id = $2 FOR UPDATE")
        .bind(meeting_id.to_owned())
        .bind(bot_id.to_owned())
        .select_one()
        .await?;
    if meeting.is_none() {
        tx.rollback().await?;
        return Ok(false);
    }

    let delivery = tx
        .query("INSERT INTO recall_deliveries (webhook_id, meeting_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(delivery_id.to_owned())
        .bind(meeting_id.to_owned())
        .statement()
        .await?;
    if delivery.rows_affected() == 1 {
        tx.query(
            "INSERT INTO transcript_turns (meeting_id, utterance_key, participant, text, participant_id)
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT (meeting_id, utterance_key) DO NOTHING",
        )
        .bind(meeting_id.to_owned())
        .bind(turn.utterance_key.to_vec())
        .bind(turn.participant)
        .bind(turn.text)
        .bind(turn.participant_id)
        .statement()
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

pub async fn page(
    store: &TranscriptStore,
    meeting_id: &str,
    after: i64,
) -> laravel::Result<Vec<Turn>> {
    let rows = store
        .query(
            "SELECT id, participant, text, participant_id FROM transcript_turns
             WHERE meeting_id = $1 AND id > $2 ORDER BY id LIMIT $3",
        )
        .bind(meeting_id.to_owned())
        .bind(after)
        .bind(PAGE_SIZE as i64)
        .select()
        .await?;

    rows.into_iter()
        .map(|row| {
            Ok(Turn {
                id: row.try_get("id")?,
                participant: row.try_get("participant")?,
                participant_id: row.try_get("participant_id")?,
                text: row.try_get("text")?,
            })
        })
        .collect()
}
