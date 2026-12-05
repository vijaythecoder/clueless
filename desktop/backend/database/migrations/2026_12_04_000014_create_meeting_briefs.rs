use laravel::db::AnyTransaction;

/// Meeting briefs: what Clueless should know about one meeting, prepared before it
/// starts. A brief is matched to a call by its meeting link and linked once used.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for sql in [
        "CREATE TABLE meeting_briefs (
            id INTEGER PRIMARY KEY,
            meeting_key TEXT CHECK (meeting_key IS NULL OR length(meeting_key) BETWEEN 1 AND 600),
            starts_at TEXT,
            document TEXT NOT NULL CHECK (json_valid(document)),
            conversation_id INTEGER REFERENCES conversations(id) ON DELETE SET NULL,
            created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
            updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        )",
        "CREATE INDEX meeting_briefs_by_key ON meeting_briefs (meeting_key, conversation_id)",
        "CREATE UNIQUE INDEX meeting_briefs_by_conversation ON meeting_briefs (conversation_id)
         WHERE conversation_id IS NOT NULL",
    ] {
        tx.query(sql).statement().await?;
    }
    Ok(())
}
