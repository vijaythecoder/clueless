//! `clueless-desktop-backend mcp`: an MCP server over stdin and stdout, so Claude can
//! prepare meeting briefs and read past calls. It opens the same database as the
//! app, needs no network port, and works while the app is closed.

use std::io::{BufRead, Write};

use laravel::{console::clap, db::sqlx::Row};
use serde_json::{Value, json};

use crate::{briefs, store};

const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const NOT_READY: &str =
    "Clueless hasn't set up its database yet. Open the Clueless app once, then try again.";

const INSTRUCTIONS: &str = "Clueless is a live meeting coach on this Mac. It joins or records a call, \
transcribes it, and suggests what to say next. Before a meeting, save a meeting brief so the coach knows what \
the meeting is really for; without one it falls back to a generic playbook.

To prepare a meeting:
1. Find the meeting: title, start time, join link and attendees, from the calendar or the CRM.
2. Gather what is known about the people and companies from every connected source since the first contact: \
CRM contacts, deals, notes, emails, calls, texts and tasks, project docs, and past Clueless calls (list_calls, \
then get_call).
3. Work out what kind of meeting it really is from that history. Don't assume a sales discovery call; name the \
type plainly, such as \"Partnership and deal structure, second call\" or \"Renewal with pricing pushback\".
4. Call save_meeting_brief. Pass meeting_url exactly as it appears in the invite, so Clueless can match the brief \
when it joins by link. Questions, topics, close and cautions are glanced at during a live call: keep each item \
to one short line. Put the history, numbers and anything the coach may need to answer questions in background. \
List the records you used in sources. In people, include the user and teammates joining with side \"us\", \
and everyone else with side \"them\", using the names they'll show with in the meeting.
5. Tell the user what you saved and what you couldn't find.

Calling save_meeting_brief again for the same meeting link updates the unused brief instead of adding another.";

const PREPARE_PROMPT: &str = "Prepare Clueless for {meeting}. Follow the Clueless server's instructions: find the \
meeting, gather the full history with these people and their company from every connected source and from past \
Clueless calls, work out what kind of meeting it really is, and save a meeting brief with save_meeting_brief. \
Then summarize the brief for me in a few lines and say what you couldn't find.";

/// Serve Clueless's tools to Claude over MCP (stdin and stdout).
#[derive(clap::Parser)]
#[command(name = "mcp")]
pub struct ServeMcp;

#[laravel::console::command]
impl ServeMcp {
    async fn handle(self) -> laravel::Result<()> {
        serve().await
    }
}

async fn serve() -> laravel::Result<()> {
    let (lines, mut incoming) = tokio::sync::mpsc::channel::<String>(16);
    std::thread::Builder::new()
        .name("mcp-stdin".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if lines.blocking_send(line).is_err() {
                    break;
                }
            }
        })?;
    while let Some(line) = incoming.recv().await {
        if line.trim().is_empty() {
            continue;
        }
        let Some(response) = respond(&line).await else {
            continue;
        };
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{response}")?;
        stdout.flush()?;
    }
    Ok(())
}

/// One JSON-RPC message in, at most one out. Notifications get no reply.
async fn respond(line: &str) -> Option<Value> {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Some(error(Value::Null, -32700, "Parse error"));
    };
    let id = message.get("id").cloned()?;
    let method = message["method"].as_str().unwrap_or_default();
    let params = &message["params"];
    Some(match method {
        "initialize" => {
            let requested = params["protocolVersion"].as_str().unwrap_or_default();
            let version = PROTOCOL_VERSIONS
                .into_iter()
                .find(|version| *version == requested)
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            success(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}, "prompts": {"listChanged": false}},
                    "serverInfo": {"name": "clueless", "title": "Clueless", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => success(id, json!({})),
        "tools/list" => success(id, json!({"tools": tools()})),
        "prompts/list" => success(id, json!({"prompts": [prompt()]})),
        "prompts/get" if params["name"] == "prepare_meetings" => {
            let meeting = params["arguments"]["meeting"]
                .as_str()
                .map(str::trim)
                .filter(|meeting| !meeting.is_empty())
                .unwrap_or("my meetings today");
            success(
                id,
                json!({
                    "description": "Prepare Clueless for upcoming meetings",
                    "messages": [{"role": "user", "content": {"type": "text",
                        "text": PREPARE_PROMPT.replace("{meeting}", meeting)}}],
                }),
            )
        }
        "prompts/get" => error(id, -32602, "Unknown prompt"),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call(name, arguments).await {
                Some(Ok(value)) => success(id, tool_result(&value, false)),
                Some(Err(message)) => success(id, tool_result(&json!(message), true)),
                None => error(id, -32602, &format!("Unknown tool: {name}")),
            }
        }
        _ => error(id, -32601, "Method not found"),
    })
}

fn success(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tool_result(value: &Value, is_error: bool) -> Value {
    let text = match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn prompt() -> Value {
    json!({
        "name": "prepare_meetings",
        "title": "Prepare meetings for Clueless",
        "description": "Gather context on upcoming meetings and save a meeting brief for each.",
        "arguments": [{"name": "meeting", "required": false,
            "description": "Which meeting to prepare, such as \"my next call\" or a person's name. Leave empty for today's meetings."}],
    })
}

fn tools() -> Value {
    let strings = |description: &str| json!({"type": "array", "items": {"type": "string"}, "description": description});
    let id = json!({"type": "integer", "description": "The brief's id."});
    json!([
        {
            "name": "save_meeting_brief",
            "title": "Save meeting brief",
            "description": "Save what Clueless should know about one upcoming meeting. The live coach uses the brief in place of a generic playbook. Pass id to update a brief; without id, an unused brief for the same meeting link is updated.",
            "inputSchema": {
                "type": "object", "additionalProperties": false,
                "required": ["title", "meeting_type", "goal"],
                "properties": {
                    "id": id,
                    "title": {"type": "string", "description": "The meeting's title, as on the calendar."},
                    "starts_at": {"type": "string", "description": "Start time in ISO 8601 with a time zone, such as 2026-12-04T11:00:00-08:00."},
                    "meeting_url": {"type": "string", "description": "The join link exactly as in the invite (Zoom, Google Meet, Teams, Webex or GoTo)."},
                    "meeting_type": {"type": "string", "description": "What kind of meeting this really is, in plain words, such as \"Partnership and deal structure, second call\"."},
                    "goal": {"type": "string", "description": "What the user wants from this meeting, in one or two sentences."},
                    "outcome": {"type": "string", "description": "The concrete result that would make the meeting a success, such as an agreed next step."},
                    "people": {"type": "array", "description": "Everyone attending: the other side, the user and the user's teammates. Set side on each, so the coach knows whose words are whose.", "items": {
                        "type": "object", "additionalProperties": false, "required": ["name"],
                        "properties": {
                            "name": {"type": "string"},
                            "role": {"type": "string"},
                            "company": {"type": "string"},
                            "notes": {"type": "string", "description": "What they care about, how they decide, anything to know before talking to them."},
                            "side": {"type": "string", "enum": ["us", "them"], "description": "us for the user and their teammates, them for everyone else."}
                        }
                    }},
                    "background": {"type": "string", "description": "The history so far and facts the coach may need: past calls, what was promised, numbers, competitors, timeline."},
                    "questions": strings("Up to 12 questions the user should get answered, one short line each."),
                    "topics": strings("Up to 12 things to cover or show, one short line each."),
                    "close": strings("Up to 6 ways to end the meeting, such as the next step to agree."),
                    "cautions": strings("Up to 12 things to be careful about: claims to verify, things not to promise or say, sensitivities."),
                    "sources": strings("The records used, such as \"HubSpot contact Michael Weydemuller\" or a document link.")
                }
            }
        },
        {
            "name": "list_meeting_briefs",
            "title": "List meeting briefs",
            "description": "List saved meeting briefs. By default only upcoming ones that haven't been used for a call yet.",
            "inputSchema": {"type": "object", "additionalProperties": false, "properties": {
                "include_used": {"type": "boolean", "description": "Also list briefs already used for calls, newest first."}
            }},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "get_meeting_brief",
            "title": "Get meeting brief",
            "description": "Read one meeting brief in full.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["id"], "properties": {"id": id}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "delete_meeting_brief",
            "title": "Delete meeting brief",
            "description": "Delete a meeting brief. Calls that used it keep their transcript and review.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["id"], "properties": {"id": id}},
            "annotations": {"destructiveHint": true}
        },
        {
            "name": "list_calls",
            "title": "List calls",
            "description": "List calls Clueless recorded, newest first, with title, main contact and meeting type.",
            "inputSchema": {"type": "object", "additionalProperties": false, "properties": {
                "query": {"type": "string", "description": "Only calls whose title, contact or brief mentions this text."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "description": "Default 20."}
            }},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "get_call",
            "title": "Get call",
            "description": "Read one call: its brief, review, to-dos and transcript. Long transcripts are paged: pass next_offset as offset to continue.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["id"], "properties": {
                "id": {"type": "integer", "description": "The call's id from list_calls."},
                "offset": {"type": "integer", "minimum": 0, "description": "First transcript line to return. Default 0."},
                "max_chars": {"type": "integer", "minimum": 2000, "maximum": 100000, "description": "Most transcript characters to return. Default 40000."}
            }},
            "annotations": {"readOnlyHint": true}
        }
    ])
}

async fn call(name: &str, arguments: Value) -> Option<Result<Value, String>> {
    let handler = match name {
        "save_meeting_brief" => save_brief(arguments).await,
        "list_meeting_briefs" => list_briefs(arguments).await,
        "get_meeting_brief" => get_brief(arguments).await,
        "delete_meeting_brief" => delete_brief(arguments).await,
        "list_calls" => list_calls(arguments).await,
        "get_call" => get_call(arguments).await,
        _ => return None,
    };
    Some(handler)
}

async fn ready() -> Result<store::Store, String> {
    let store = store::connection().map_err(|_| NOT_READY)?;
    let present = store
        .query("SELECT count(*) AS present FROM sqlite_master WHERE type = 'table' AND name = 'meeting_briefs'")
        .select_one()
        .await
        .ok()
        .flatten()
        .and_then(|row| row.try_get::<i64, _>("present").ok());
    if present != Some(1) {
        return Err(NOT_READY.into());
    }
    Ok(store)
}

fn failed(_: laravel::Error) -> String {
    "Clueless couldn't read or write its database. Try again in a moment.".into()
}

fn brief_id(arguments: &Value) -> Result<i64, String> {
    arguments["id"]
        .as_i64()
        .ok_or_else(|| "id must be a brief id".to_owned())
}

async fn save_brief(arguments: Value) -> Result<Value, String> {
    let brief: briefs::Brief = serde_json::from_value(arguments)
        .map_err(|error| format!("The brief isn't valid: {error}"))?;
    let brief = briefs::clean(brief)?;
    let store = ready().await?;
    let (saved, created) = briefs::save(&store, brief)
        .await
        .map_err(|error| match error {
            briefs::SaveError::NotFound => "There's no brief with that id".to_owned(),
            briefs::SaveError::Invalid(message) => message,
            briefs::SaveError::Database(error) => failed(error),
        })?;
    let matched = if saved.meeting_url.is_some() {
        "Clueless will use it when it joins that meeting link, and it's listed on the Home screen."
    } else {
        "It's listed on the Home screen. Add meeting_url so Clueless picks it automatically when joining by link."
    };
    Ok(json!({
        "status": if created { "created" } else { "updated" },
        "note": matched,
        "brief": saved,
    }))
}

async fn list_briefs(arguments: Value) -> Result<Value, String> {
    let store = ready().await?;
    let upcoming = arguments["include_used"].as_bool() != Some(true);
    let briefs = briefs::list(&store, upcoming, 50).await.map_err(failed)?;
    let rows: Vec<Value> = briefs
        .iter()
        .map(|brief| {
            json!({
                "id": brief.id, "title": brief.title, "starts_at": brief.starts_at,
                "meeting_type": brief.meeting_type, "meeting_url": brief.meeting_url,
                "used_for_call": brief.conversation_id,
            })
        })
        .collect();
    Ok(json!({"briefs": rows}))
}

async fn get_brief(arguments: Value) -> Result<Value, String> {
    let id = brief_id(&arguments)?;
    let store = ready().await?;
    briefs::get(&store, id)
        .await
        .map_err(failed)?
        .map(|brief| json!(brief))
        .ok_or_else(|| "There's no brief with that id".into())
}

async fn delete_brief(arguments: Value) -> Result<Value, String> {
    let id = brief_id(&arguments)?;
    let store = ready().await?;
    if briefs::delete(&store, id).await.map_err(failed)? {
        Ok(json!({"deleted": id}))
    } else {
        Err("There's no brief with that id".into())
    }
}

async fn list_calls(arguments: Value) -> Result<Value, String> {
    let store = ready().await?;
    let limit = arguments["limit"].as_i64().unwrap_or(20).clamp(1, 100);
    let query = arguments["query"]
        .as_str()
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(|query| format!("%{}%", query.replace(['%', '_'], "")));
    let rows = store
        .query(
            "SELECT c.id, c.title, c.created_at, c.ended_at, c.status,
                json_extract(r.body, '$.who') AS who,
                COALESCE(json_extract(b.document, '$.meeting_type'), json_extract(l.body, '$.playbook_name')) AS meeting_type,
                b.id AS brief_id,
                (SELECT count(*) FROM transcript_turns t WHERE t.conversation_id = c.id) AS turns
             FROM conversations c
             LEFT JOIN call_reviews r ON r.conversation_id = c.id
             LEFT JOIN live_states l ON l.conversation_id = c.id
             LEFT JOIN meeting_briefs b ON b.conversation_id = c.id
             WHERE EXISTS (SELECT 1 FROM transcript_turns t WHERE t.conversation_id = c.id)
                AND (? IS NULL OR c.title LIKE ? OR json_extract(r.body, '$.who') LIKE ?
                OR json_extract(r.body, '$.summary') LIKE ? OR b.document LIKE ?)
             ORDER BY c.created_at DESC, c.id DESC LIMIT ?",
        )
        .bind(query.clone())
        .bind(query.clone())
        .bind(query.clone())
        .bind(query.clone())
        .bind(query)
        .bind(limit)
        .select()
        .await
        .map_err(failed)?;
    let calls = rows
        .into_iter()
        .filter_map(|row| {
            Some(json!({
                "id": row.try_get::<i64, _>("id").ok()?,
                "title": row.try_get::<Option<String>, _>("title").ok()?,
                "started_at": row.try_get::<String, _>("created_at").ok()?,
                "ended_at": row.try_get::<Option<String>, _>("ended_at").ok()?,
                "status": row.try_get::<String, _>("status").ok()?,
                "who": row.try_get::<Option<String>, _>("who").ok()?,
                "meeting_type": row.try_get::<Option<String>, _>("meeting_type").ok()?,
                "brief_id": row.try_get::<Option<i64>, _>("brief_id").ok()?,
                "turns": row.try_get::<i64, _>("turns").ok()?,
            }))
        })
        .collect::<Vec<_>>();
    Ok(json!({"calls": calls}))
}

async fn get_call(arguments: Value) -> Result<Value, String> {
    let id = arguments["id"]
        .as_i64()
        .ok_or("id must be a call id from list_calls")?;
    let offset = arguments["offset"].as_u64().unwrap_or(0) as usize;
    let max_chars = arguments["max_chars"]
        .as_u64()
        .unwrap_or(40_000)
        .clamp(2_000, 100_000) as usize;
    let store = ready().await?;
    let row = store
        .query(
            "SELECT c.id, c.title, c.created_at, c.ended_at, c.status, c.notes, r.body AS review
             FROM conversations c LEFT JOIN call_reviews r ON r.conversation_id = c.id WHERE c.id = ?",
        )
        .bind(id)
        .select_one()
        .await
        .map_err(failed)?
        .ok_or("There's no call with that id")?;
    let read = |column: &str| row.try_get::<Option<String>, _>(column).ok().flatten();
    let review = read("review").and_then(|body| serde_json::from_str::<Value>(&body).ok());
    let todos: Vec<Value> = store
        .query("SELECT text, done FROM call_todos WHERE conversation_id = ? ORDER BY id")
        .bind(id)
        .select()
        .await
        .map_err(failed)?
        .into_iter()
        .filter_map(|todo| {
            Some(json!({
                "text": todo.try_get::<String, _>("text").ok()?,
                "done": todo.try_get::<bool, _>("done").ok()?,
            }))
        })
        .collect();
    let lines: Vec<String> = store
        .query("SELECT source, speaker, text FROM transcript_turns WHERE conversation_id = ? ORDER BY id")
        .bind(id)
        .select()
        .await
        .map_err(failed)?
        .into_iter()
        .filter_map(|turn| {
            let source = turn.try_get::<String, _>("source").ok()?;
            let speaker = turn
                .try_get::<Option<String>, _>("speaker")
                .ok()?
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| if source == "mic" { "You" } else { "Other side" }.into());
            Some(format!("{speaker}: {}", turn.try_get::<String, _>("text").ok()?))
        })
        .collect();
    let mut transcript = String::new();
    let mut next = offset;
    for line in lines.iter().skip(offset) {
        if !transcript.is_empty() && transcript.len() + line.len() + 1 > max_chars {
            break;
        }
        transcript.push_str(line);
        transcript.push('\n');
        next += 1;
    }
    Ok(json!({
        "id": id,
        "title": read("title"),
        "started_at": read("created_at"),
        "ended_at": read("ended_at"),
        "status": read("status"),
        "your_notes": read("notes"),
        "brief": briefs::for_conversation(&store, id).await.map_err(failed)?,
        "review": review,
        "todos": todos,
        "transcript_lines": lines.len(),
        "offset": offset,
        "next_offset": (next < lines.len()).then_some(next),
        "transcript": transcript,
    }))
}
