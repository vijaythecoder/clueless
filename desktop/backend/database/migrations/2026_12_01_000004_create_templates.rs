use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE desktop_templates (
            id TEXT PRIMARY KEY NOT NULL,
            document TEXT NOT NULL CHECK (json_valid(document)),
            usage_count INTEGER NOT NULL DEFAULT 0 CHECK (usage_count >= 0)
        )",
    )
    .statement()
    .await?;

    for (id, name, category, prompt, talking_points) in [
        (
            "standup",
            "Team Standup Analysis",
            "team_meeting",
            "Summarize each participant's progress, next work, and blockers. Identify dependencies and propose specific follow-ups. Include owners and dates only when stated.",
            [
                "What is blocked?",
                "Who can unblock it?",
                "What needs follow-up?",
            ],
        ),
        (
            "sales",
            "Sales Discovery Call",
            "sales_coach",
            "Identify the prospect's goals, pain points, decision criteria, decision process, and objections. Suggest timely questions and capture agreed next steps. Do not infer pricing or commitments that were not stated.",
            [
                "How does the current process work?",
                "Who makes the decision?",
                "What happens next?",
            ],
        ),
        (
            "customer-success",
            "Customer Success Check-in",
            "customer_success",
            "Summarize adoption, outcomes, concerns, risks, and opportunities. Suggest practical follow-ups and capture agreed action items, owners, and dates when stated.",
            [
                "What is working well?",
                "What limits adoption?",
                "What follow-up was agreed?",
            ],
        ),
        (
            "product-demo",
            "Product Demo Meeting",
            "sales_coach",
            "Summarize the use cases, audience reactions, feature questions, objections, and agreed follow-ups. Keep demonstrated capabilities separate from requested changes.",
            ["What did they respond to?", "Which requirements are open?", "What should the follow-up show?"],
        ),
        (
            "pricing-negotiation",
            "Pricing Negotiation",
            "sales_coach",
            "Capture stated budget, pricing, terms, disagreements, tradeoffs, approvals, and ownership. Clearly distinguish suggestions from commitments.",
            ["What was explicitly agreed?", "Who can approve the remaining terms?", "What is the next decision?"],
        ),
        (
            "technical-integration",
            "Technical Integration Call",
            "technical",
            "Summarize systems, data flows, required access, implementation dependencies, risks, and ownership. Keep unknowns and assumptions visible.",
            ["What systems should connect?", "Which requirements are unresolved?", "Who owns validation?"],
        ),
        (
            "executive-briefing",
            "Executive Briefing",
            "executive",
            "Capture strategic outcomes, decisions asked of leadership, risks, decision rationale and required follow-up. Use the metrics stated in the meeting.",
            ["What decision is needed?", "What impact was discussed?", "Which risks require escalation?"],
        ),
        (
            "support-troubleshooting",
            "Support Troubleshooting",
            "support",
            "Capture the issue, affected users or workflows, observed evidence, steps tried, current workaround and owner of the next action.",
            ["How can the issue be reproduced?", "What was tried?", "What is the next diagnostic step?"],
        ),
        (
            "partnership",
            "Partnership Discussion",
            "business_development",
            "Capture each party’s objectives, contributions, open terms, dependencies, potential conflicts, and agreed next steps.",
            ["What does each party need?", "Which terms remain open?", "Who follows up?"],
        ),
        (
            "quarterly-review",
            "Quarterly Business Review",
            "strategic",
            "Summarize performance against stated targets, wins, gaps, strategic priorities, key decisions, and next-quarter owners or risks.",
            ["How did actual results compare?", "What needs to change?", "What are the next commitments?"],
        ),
    ] {
        let document = serde_json::json!({
            "name": name, "category": category, "prompt": prompt,
            "talking_points": talking_points, "is_system": true,
        });
        tx.query("INSERT INTO desktop_templates (id, document) VALUES (?, ?)")
            .bind(id)
            .bind(document.to_string())
            .statement()
            .await?;
    }
    Ok(())
}
