use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE transcript_turns ADD COLUMN participant_id TEXT")
        .statement()
        .await?;
    tx.query("ALTER TABLE conversations ADD COLUMN salesperson_participant_id TEXT")
        .statement()
        .await?;
    tx.query(
        "CREATE INDEX transcript_turns_conversation_participant
         ON transcript_turns(conversation_id, participant_id) WHERE participant_id IS NOT NULL",
    )
    .statement()
    .await?;
    Ok(())
}
