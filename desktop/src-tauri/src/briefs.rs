//! Meeting briefs, prepared before a meeting by Claude through the Clueless MCP
//! server. Home lists the upcoming ones, joining by link picks the brief for that
//! link, and the live coach, review and follow-up use the brief in place of a playbook.

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::State;

use crate::{Desktop, backend::Api, live::Playbook};

#[derive(Clone, Debug, Deserialize)]
pub struct Brief {
    pub id: i64,
    pub meeting_type: String,
    pub goal: String,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default)]
    pub topics: Vec<String>,
    #[serde(default)]
    pub close: Vec<String>,
}

impl Brief {
    /// The call plan comes from the brief: questions to ask, topics to cover, how to close.
    pub fn playbook(&self) -> Playbook {
        let mut prompt = format!(
            "This meeting has a brief prepared from the rep's records. Goal: {}",
            self.goal
        );
        if let Some(outcome) = &self.outcome {
            prompt.push_str(&format!("\nA good outcome: {outcome}"));
        }
        Playbook {
            id: None,
            name: self.meeting_type.clone(),
            prompt,
            discover: self.questions.clone(),
            always: self.topics.clone(),
            close: self.close.clone(),
        }
    }
}

/// What the coach reads: the brief without app bookkeeping.
pub fn for_coach(brief: &Value) -> Value {
    let mut brief = brief.clone();
    if let Value::Object(fields) = &mut brief {
        for field in [
            "id",
            "conversation_id",
            "updated_at",
            "meeting_url",
            "sources",
        ] {
            fields.remove(field);
        }
    }
    brief
}

/// The names of the user and their teammates in a brief's people.
pub fn our_side(brief: &Value) -> Vec<String> {
    brief["people"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|person| person["side"] == "us")
        .filter_map(|person| person["name"].as_str().map(str::to_owned))
        .collect()
}

/// The brief for a call: the one chosen when it started (linked to the call now),
/// or the one already linked to it. None when the call has no brief.
pub async fn for_call(
    api: &Api,
    conversation_id: i64,
    chosen: Option<i64>,
) -> Option<(Brief, Value)> {
    let linked = match chosen {
        Some(id) => api
            .local_action::<Value>(
                "briefs",
                &json!({"action":"link","id":id,"conversation_id":conversation_id}),
            )
            .await
            .ok(),
        None => None,
    };
    let raw = match linked {
        Some(brief) => brief,
        None => linked_to(api, conversation_id).await?,
    };
    let brief = serde_json::from_value(raw.clone()).ok()?;
    Some((brief, raw))
}

pub async fn linked_to(api: &Api, conversation_id: i64) -> Option<Value> {
    api.local_action::<Value>(
        "briefs",
        &json!({"action":"for_conversation","conversation_id":conversation_id}),
    )
    .await
    .ok()
    .map(|found| found["brief"].clone())
    .filter(|brief| !brief.is_null())
}

/// The unused brief prepared for this meeting link, if any.
pub async fn matching(api: &Api, meeting_url: &str) -> Option<i64> {
    api.local_action::<Value>(
        "briefs",
        &json!({"action":"match","meeting_url":meeting_url}),
    )
    .await
    .ok()
    .and_then(|found| found["brief"]["id"].as_i64())
}

/// Where Claude finds the Clueless MCP server: the backend program in this app.
#[tauri::command]
pub fn mcp_server_path() -> Result<String, String> {
    crate::backend::sibling("clueless-desktop-backend")
        .map(|path| path.display().to_string())
        .map_err(|_| "Couldn't locate the Clueless MCP server".into())
}

#[tauri::command]
pub async fn list_briefs(state: State<'_, Desktop>) -> Result<Value, String> {
    state
        .backend
        .api
        .local_action("briefs", &json!({"action":"list","upcoming":true}))
        .await
}

#[tauri::command]
pub async fn match_brief(meeting_url: String, state: State<'_, Desktop>) -> Result<Value, String> {
    state
        .backend
        .api
        .local_action(
            "briefs",
            &json!({"action":"match","meeting_url":meeting_url}),
        )
        .await
}

#[tauri::command]
pub async fn delete_brief(id: i64, state: State<'_, Desktop>) -> Result<Value, String> {
    state
        .backend
        .api
        .local_action("briefs", &json!({"action":"delete","id":id}))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brief_becomes_the_call_plan() {
        let brief: Brief = serde_json::from_value(json!({
            "id": 4, "title": "Call 2", "meeting_type": "Partnership, second call",
            "goal": "Understand the SPV", "outcome": "A written structure to review",
            "questions": ["Who owns the customers?"], "topics": ["Pilot at a quiet practice"],
            "close": ["Book the call with Dr. Argüello"], "people": [{"name": "Mike"}]
        }))
        .unwrap();
        let playbook = brief.playbook();
        assert_eq!(playbook.name, "Partnership, second call");
        assert!(playbook.prompt.contains("Understand the SPV"));
        assert!(playbook.prompt.contains("A written structure to review"));
        assert_eq!(playbook.discover, ["Who owns the customers?"]);
        assert_eq!(playbook.always, ["Pilot at a quiet practice"]);
        assert_eq!(playbook.close, ["Book the call with Dr. Argüello"]);
    }

    #[test]
    fn our_side_is_the_people_marked_us() {
        let brief = json!({"people": [
            {"name": "Diana Molta", "side": "them"},
            {"name": "Lucas Muniz", "side": "us"},
            {"name": "Vijay Tupakula", "side": "us"},
            {"name": "Dr. Moore"}
        ]});
        assert_eq!(our_side(&brief), ["Lucas Muniz", "Vijay Tupakula"]);
    }

    #[test]
    fn the_coach_doesnt_see_bookkeeping() {
        let coach = for_coach(&json!({"id": 1, "goal": "g", "sources": ["HubSpot"],
            "meeting_url": "https://x", "conversation_id": 2, "cautions": ["c"]}));
        assert_eq!(coach, json!({"goal": "g", "cautions": ["c"]}));
    }
}
