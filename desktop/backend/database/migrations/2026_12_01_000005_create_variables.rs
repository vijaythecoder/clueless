use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE desktop_variables (
            key TEXT PRIMARY KEY NOT NULL,
            document TEXT NOT NULL CHECK (json_valid(document)),
            is_system INTEGER NOT NULL DEFAULT 0 CHECK (is_system IN (0, 1))
        )",
    )
    .statement()
    .await?;

    for (key, value, category, description) in [
        (
            "product_name",
            "Your Product",
            "product",
            "The name of your product or service",
        ),
        (
            "product_description",
            "Product description here",
            "product",
            "A brief description of your product",
        ),
        (
            "company_name",
            "Your Company",
            "company",
            "Your company name",
        ),
        (
            "pricing_starter",
            "$99/month",
            "pricing",
            "Starter tier pricing",
        ),
        (
            "pricing_pro",
            "$299/month",
            "pricing",
            "Professional tier pricing",
        ),
        (
            "pricing_enterprise",
            "Custom",
            "pricing",
            "Enterprise tier pricing",
        ),
        (
            "key_features",
            "Feature 1, Feature 2, Feature 3",
            "product",
            "A list of key features",
        ),
        (
            "support_email",
            "support@company.com",
            "support",
            "Support email address",
        ),
        (
            "support_phone",
            "1-800-XXX-XXXX",
            "support",
            "Support phone number",
        ),
    ] {
        let document = serde_json::json!({
            "value": value, "type": "text", "category": category, "description": description,
            "validation_rules": if key == "support_email" { Some(["email"]) } else { None },
        });
        tx.query("INSERT INTO desktop_variables (key, document, is_system) VALUES (?, ?, 1)")
            .bind(key)
            .bind(document.to_string())
            .statement()
            .await?;
    }
    Ok(())
}
