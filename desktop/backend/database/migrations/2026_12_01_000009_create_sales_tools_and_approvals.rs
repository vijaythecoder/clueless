use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE desktop_sales_tools (
            server_label TEXT PRIMARY KEY NOT NULL,
            config_id TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
            revision INTEGER NOT NULL DEFAULT 1,
            name TEXT NOT NULL,
            server_url TEXT NOT NULL,
            server_description TEXT,
            allowed_tools TEXT NOT NULL CHECK (json_valid(allowed_tools)),
            is_enabled INTEGER NOT NULL DEFAULT 0 CHECK (is_enabled IN (0, 1))
        )",
    )
    .statement()
    .await?;
    tx.query(
        "CREATE TABLE desktop_mcp_approvals (
            conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
            request_id TEXT NOT NULL,
            server_label TEXT NOT NULL,
            server_url TEXT NOT NULL,
            config_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            tool_name TEXT NOT NULL,
            arguments TEXT NOT NULL CHECK (json_valid(arguments)),
            fingerprint TEXT NOT NULL,
            status TEXT NOT NULL CHECK (status IN ('pending', 'processing', 'approved', 'denied', 'failed', 'outcome_unknown')),
            decision INTEGER CHECK (decision IN (0, 1)),
            context TEXT CHECK (context IS NULL OR json_valid(context)),
            created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
            PRIMARY KEY(conversation_id, request_id)
        )",
    )
    .statement()
    .await?;
    tx.query("CREATE INDEX desktop_mcp_fingerprint ON desktop_mcp_approvals (fingerprint, status)")
        .statement()
        .await?;
    Ok(())
}
