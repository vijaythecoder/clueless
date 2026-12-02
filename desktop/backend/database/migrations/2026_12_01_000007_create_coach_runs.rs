use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE coach_runs (
        id INTEGER PRIMARY KEY,
        conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        through_turn_id INTEGER NOT NULL REFERENCES transcript_turns(id) ON DELETE CASCADE,
        template_id TEXT NOT NULL,
        body TEXT NOT NULL,
        UNIQUE(conversation_id, through_turn_id, template_id)
    )").statement().await?;
    Ok(())
}
