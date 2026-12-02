use laravel::db::AnyTransaction;

/// Clueless v2: playbooks replace templates and variables, the live coach keeps one
/// state document per call, and each finished call gets a review and to-dos.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    for sql in [
        "CREATE TABLE desktop_settings (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL
        )",
        "CREATE TABLE live_states (
            conversation_id INTEGER PRIMARY KEY NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
            body TEXT NOT NULL CHECK (json_valid(body)),
            updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        )",
        "CREATE TABLE call_reviews (
            conversation_id INTEGER PRIMARY KEY NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
            body TEXT NOT NULL CHECK (json_valid(body)),
            created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        )",
        "CREATE TABLE call_todos (
            id INTEGER PRIMARY KEY,
            conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
            text TEXT NOT NULL CHECK (length(text) BETWEEN 1 AND 1000),
            done INTEGER NOT NULL DEFAULT 0 CHECK (done IN (0, 1)),
            generated INTEGER NOT NULL DEFAULT 0 CHECK (generated IN (0, 1)),
            tool TEXT CHECK (tool IS NULL OR json_valid(tool)),
            created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        )",
        "CREATE INDEX call_todos_open ON call_todos (done, conversation_id)",
        "ALTER TABLE desktop_sales_tools ADD COLUMN read_only_tools TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(read_only_tools))",
        // Existing turns get a clock so reviews can point at moments.
        "UPDATE transcript_turns SET spoken_at = (SELECT created_at FROM conversations WHERE id = transcript_turns.conversation_id)
         WHERE spoken_at IS NULL",
        // Live cards are replaced by the live state; variables are gone.
        "DROP TABLE coach_runs",
        "DROP TABLE desktop_variables",
        // Templates become playbooks: talking points seed the Discover steps.
        "UPDATE desktop_templates SET document = json_remove(json_set(document,
            '$.discover', json(coalesce(json_extract(document, '$.talking_points'), '[]')),
            '$.always', json('[]'),
            '$.close', json('[]')),
            '$.talking_points', '$.variables', '$.additional_info', '$.shortcut', '$.icon', '$.category')",
        "UPDATE desktop_templates SET document = json_set(document,
            '$.name', 'Sales discovery',
            '$.description', 'First call with a new prospect',
            '$.prompt', 'Run a discovery call. Find the prospect''s pains and put a cost on each before showing anything. Turn each pain into one thing to show. Keep suggestions short enough to say out loud, and never invent pricing or commitments.',
            '$.discover', json('[\"Team size and who is involved\",\"How it works today\",\"Deadlines or renewal dates\",\"Who signs off on budget\"]'),
            '$.close', json('[\"Review with the budget owner\",\"Agree a date for next steps\"]'))
         WHERE id = 'sales'",
    ] {
        tx.query(sql).statement().await?;
    }
    Ok(())
}
