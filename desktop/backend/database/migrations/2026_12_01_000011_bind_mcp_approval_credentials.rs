use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("ALTER TABLE desktop_mcp_approvals ADD COLUMN credential_generation TEXT")
        .statement()
        .await?;
    Ok(())
}
