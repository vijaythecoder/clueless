use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE hosted_meetings (
            id TEXT PRIMARY KEY,
            recall_bot_id TEXT NOT NULL UNIQUE
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE recall_deliveries (
            webhook_id TEXT PRIMARY KEY,
            meeting_id TEXT NOT NULL REFERENCES hosted_meetings(id)
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE transcript_turns (
            id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
            meeting_id TEXT NOT NULL REFERENCES hosted_meetings(id),
            utterance_key BYTEA NOT NULL,
            participant TEXT NOT NULL,
            text TEXT NOT NULL,
            UNIQUE (meeting_id, utterance_key)
        )",
    )
    .statement()
    .await?;
    tx.query("CREATE INDEX transcript_turns_cursor ON transcript_turns (meeting_id, id)")
        .statement()
        .await?;
    Ok(())
}
