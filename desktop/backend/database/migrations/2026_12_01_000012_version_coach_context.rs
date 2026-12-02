use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for sql in [
        "ALTER TABLE coach_runs RENAME TO coach_runs_previous",
        "CREATE TABLE coach_runs (
            id INTEGER PRIMARY KEY,
            conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
            through_turn_id INTEGER NOT NULL REFERENCES transcript_turns(id) ON DELETE CASCADE,
            template_id TEXT NOT NULL,
            revision TEXT NOT NULL,
            body TEXT NOT NULL,
            UNIQUE(conversation_id, through_turn_id, template_id, revision)
        )",
        "INSERT INTO coach_runs SELECT id, conversation_id, through_turn_id, template_id, 'legacy', body FROM coach_runs_previous",
        "DROP TABLE coach_runs_previous",
    ] {
        tx.query(sql).statement().await?;
    }
    Ok(())
}
