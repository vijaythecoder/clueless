use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE transcript_turns ADD COLUMN participant_id BIGINT")
        .statement()
        .await?;
    Ok(())
}
