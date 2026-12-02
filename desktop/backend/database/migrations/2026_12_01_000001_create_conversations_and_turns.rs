use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE conversations (
            id INTEGER PRIMARY KEY,
            created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE transcript_turns (
            id INTEGER PRIMARY KEY,
            conversation_id INTEGER NOT NULL REFERENCES conversations(id),
            source TEXT NOT NULL CHECK (source IN ('mic', 'system')),
            item_id TEXT NOT NULL CHECK (length(item_id) BETWEEN 1 AND 255),
            text TEXT NOT NULL CHECK (length(text) BETWEEN 1 AND 50000),
            UNIQUE (conversation_id, source, item_id)
        )",
    )
    .statement()
    .await?;
    tx.query("CREATE INDEX transcript_turns_by_conversation ON transcript_turns (conversation_id, id)")
        .statement()
        .await?;
    Ok(())
}
