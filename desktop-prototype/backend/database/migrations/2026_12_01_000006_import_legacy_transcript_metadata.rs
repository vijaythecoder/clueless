use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for statement in [
        "ALTER TABLE transcript_turns ADD COLUMN speaker TEXT",
        "ALTER TABLE transcript_turns ADD COLUMN spoken_at TEXT",
        "ALTER TABLE transcript_turns ADD COLUMN provider TEXT",
        "ALTER TABLE transcript_turns ADD COLUMN metadata TEXT",
        "ALTER TABLE transcript_turns ADD COLUMN started_offset_ms INTEGER",
        "ALTER TABLE transcript_turns ADD COLUMN ended_offset_ms INTEGER",
    ] {
        tx.query(statement).statement().await?;
    }
    Ok(())
}
