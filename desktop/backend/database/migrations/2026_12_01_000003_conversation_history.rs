use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for statement in [
        "ALTER TABLE conversations ADD COLUMN title TEXT",
        "ALTER TABLE conversations ADD COLUMN notes TEXT",
        "ALTER TABLE conversations ADD COLUMN ended_at TEXT",
        "ALTER TABLE conversations ADD COLUMN legacy_key TEXT",
        "ALTER TABLE conversations ADD COLUMN legacy_metadata TEXT",
    ] {
        tx.query(statement).statement().await?;
    }
    tx.query("CREATE UNIQUE INDEX conversations_legacy_key ON conversations (legacy_key)")
        .statement()
        .await?;
    tx.query(
        "CREATE TABLE conversation_insights (
            id INTEGER PRIMARY KEY,
            conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
            kind TEXT NOT NULL,
            item_key TEXT NOT NULL,
            data TEXT NOT NULL,
            captured_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
            UNIQUE (conversation_id, item_key)
        )",
    )
    .statement()
    .await?;
    Ok(())
}
