use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE hosted_recall_captures (
            id TEXT PRIMARY KEY,
            meeting_key BYTEA NOT NULL,
            provider_key TEXT NOT NULL UNIQUE DEFAULT gen_random_uuid()::text,
            bot_id TEXT UNIQUE,
            status TEXT NOT NULL CHECK (status IN ('starting', 'active', 'uncertain', 'stopping', 'stopped', 'failed')),
            created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
            probed_at TIMESTAMPTZ
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE UNIQUE INDEX hosted_recall_one_open_capture
         ON hosted_recall_captures (meeting_key)
         WHERE status IN ('starting', 'active', 'uncertain', 'stopping')",
    )
    .statement()
    .await?;
    Ok(())
}
