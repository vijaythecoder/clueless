use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "ALTER TABLE conversations ADD COLUMN status TEXT NOT NULL DEFAULT 'completed'
         CHECK (status IN ('recording', 'completed', 'interrupted'))",
    )
    .statement()
    .await?;
    Ok(())
}
