use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE teams_capture_links (
        conversation_id INTEGER PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
        origin TEXT NOT NULL,
        remote_id TEXT NOT NULL,
        UNIQUE(origin, remote_id)
    )").statement().await?;
    Ok(())
}
