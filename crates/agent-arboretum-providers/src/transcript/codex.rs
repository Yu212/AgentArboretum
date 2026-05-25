//! Codex-side transcript / compaction reader. Same JSONL layout that the
//! indexer's `codex` parser feeds on, but here we project to the UI-facing
//! `TranscriptEvent` shape instead of building graph nodes.
use super::{
    CompactBeforeMessage, CompactionDetail, SegmentLine, TranscriptEvent, COMPACT_MSG_CAP,
    TOOL_OUTPUT_CAP,
};
use crate::common::{truncate, ts_ms};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Deserialize)]
struct CodexEv<'a> {
    #[serde(default, borrow)]
    timestamp: Option<&'a str>,
    #[serde(rename = "type", borrow)]
    ty: &'a str,
    #[serde(default, borrow)]
    payload: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct PayloadHead<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<&'a str>,
    #[serde(default, borrow)]
    role: Option<&'a str>,
    #[serde(default, borrow)]
    name: Option<&'a str>,
    #[serde(default, borrow)]
    call_id: Option<&'a str>,
}

#[derive(Deserialize)]
struct MsgText {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct ContentItem<'a> {
    #[serde(default, borrow)]
    text: Option<&'a str>,
}

/// Codex user message shape used solely to extract `input_image` items.
/// `event_msg.user_message` is canonical for the *text* prompt, but only the
/// `response_item.message` records carry the actual base64 image payload.
#[derive(Deserialize)]
struct CodexUserContent<'a> {
    #[serde(default, borrow)]
    content: Vec<CodexUserItem<'a>>,
}
#[derive(Deserialize)]
struct CodexUserItem<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<&'a str>,
    #[serde(default, borrow)]
    image_url: Option<&'a str>,
}

#[derive(Deserialize)]
struct FunctionCall {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    call_id: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct FunctionCallOutput {
    #[serde(default)]
    call_id: Option<String>,
    #[serde(default)]
    output: Option<String>,
}

#[derive(Deserialize)]
struct ReasoningPayload<'a> {
    #[serde(default, borrow)]
    summary: Vec<ContentItem<'a>>,
}

#[derive(Deserialize)]
struct ExecCommandEndPayload {
    #[serde(default)]
    call_id: Option<String>,
    #[serde(default)]
    exit_code: Option<i64>,
    #[serde(default)]
    duration: Option<DurationField>,
    #[serde(default)]
    stdout: Option<String>,
    #[serde(default)]
    stderr: Option<String>,
}

/// Codex serializes duration as either {secs, nanos} or as bare seconds (f64).
/// We tolerate both shapes.
#[derive(Deserialize)]
#[serde(untagged)]
enum DurationField {
    Object {
        #[serde(default)]
        secs: i64,
        #[serde(default)]
        nanos: i64,
    },
    Number(f64),
}

impl DurationField {
    fn to_ms(&self) -> i64 {
        match self {
            DurationField::Object { secs, nanos } => secs * 1000 + nanos / 1_000_000,
            DurationField::Number(s) => (s * 1000.0) as i64,
        }
    }
}

#[derive(Deserialize)]
struct CompactedPayload<'a> {
    #[serde(default)]
    message: Option<String>,
    #[serde(default, borrow)]
    replacement_history: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
struct ReplayMessage<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<&'a str>,
    #[serde(default, borrow)]
    role: Option<&'a str>,
    #[serde(default, borrow)]
    content: Vec<ContentItem<'a>>,
}

pub(super) fn events(lines: &[SegmentLine]) -> Vec<TranscriptEvent> {
    let mut out: Vec<TranscriptEvent> = Vec::new();
    for line in lines {
        let Ok(ev) = serde_json::from_slice::<CodexEv<'_>>(&line.bytes) else {
            continue;
        };
        let ts = ts_ms(ev.timestamp);
        let Some(payload) = ev.payload else { continue };
        match ev.ty {
            "response_item" => on_response_item(payload, ts, line.offset, &mut out),
            "event_msg" => on_event_msg(payload, ts, line.offset, &mut out),
            "compacted" => {
                let summary = serde_json::from_str::<MsgText>(payload.get())
                    .ok()
                    .and_then(|m| m.message);
                out.push(TranscriptEvent {
                    kind: "compact_summary".into(),
                    ts_ms: ts,
                    text: summary,
                    raw_offset: line.offset,
                    ..Default::default()
                });
            }
            _ => {}
        }
    }
    out
}

pub(super) fn compaction(lines: &[SegmentLine]) -> CompactionDetail {
    for line in lines {
        let Ok(ev) = serde_json::from_slice::<CodexEv<'_>>(&line.bytes) else {
            continue;
        };
        if ev.ty != "compacted" {
            continue;
        }
        let Some(payload) = ev.payload else { continue };
        let Ok(p) = serde_json::from_str::<CompactedPayload<'_>>(payload.get()) else {
            continue;
        };
        let mut before = Vec::new();
        for raw in p.replacement_history {
            let Ok(msg) = serde_json::from_str::<ReplayMessage<'_>>(raw.get()) else {
                continue;
            };
            if msg.ty != Some("message") {
                continue;
            }
            let text: String = msg
                .content
                .iter()
                .filter_map(|c| c.text.map(str::to_string))
                .collect::<Vec<_>>()
                .join("\n");
            if text.is_empty() {
                continue;
            }
            before.push(CompactBeforeMessage {
                role: msg.role.unwrap_or("?").to_string(),
                text: truncate(&text, COMPACT_MSG_CAP),
            });
        }
        return CompactionDetail {
            summary: p.message.unwrap_or_default(),
            before_messages: before,
        };
    }
    CompactionDetail::default()
}

fn on_response_item(payload: &RawValue, ts: i64, offset: u64, out: &mut Vec<TranscriptEvent>) {
    let Ok(head) = serde_json::from_str::<PayloadHead<'_>>(payload.get()) else {
        return;
    };
    match head.ty.unwrap_or("") {
        "message" => {
            // Text comes from event_msg.user_message / event_msg.agent_message
            // — those are canonical and produce cleaner records. Here we *only*
            // scan user messages for image content (input_image), which
            // event_msg doesn't carry.
            if head.role != Some("user") {
                return;
            }
            let Ok(msg) = serde_json::from_str::<CodexUserContent<'_>>(payload.get()) else {
                return;
            };
            for item in &msg.content {
                if item.ty != Some("input_image") {
                    continue;
                }
                if let Some(url) = item.image_url {
                    out.push(TranscriptEvent {
                        kind: "image".into(),
                        ts_ms: ts,
                        text: Some("(image)".into()),
                        image_data_url: Some(url.to_string()),
                        raw_offset: offset,
                        ..Default::default()
                    });
                }
            }
        }
        "reasoning" => {
            if let Ok(r) = serde_json::from_str::<ReasoningPayload<'_>>(payload.get()) {
                let text = r
                    .summary
                    .iter()
                    .filter_map(|c| c.text.map(str::to_string))
                    .collect::<Vec<_>>()
                    .join("\n");
                out.push(TranscriptEvent {
                    kind: "reasoning".into(),
                    ts_ms: ts,
                    text: if text.is_empty() { None } else { Some(text) },
                    raw_offset: offset,
                    ..Default::default()
                });
            }
        }
        "function_call" => {
            if let Ok(fc) = serde_json::from_str::<FunctionCall>(payload.get()) {
                let args = fc
                    .arguments
                    .as_deref()
                    .map(|s| serde_json::from_str(s).unwrap_or(serde_json::json!({ "raw": s })))
                    .unwrap_or(serde_json::Value::Null);
                out.push(TranscriptEvent {
                    kind: "tool_use".into(),
                    ts_ms: ts,
                    tool_name: fc.name,
                    tool_call_id: fc.call_id,
                    tool_args: Some(args),
                    raw_offset: offset,
                    ..Default::default()
                });
            }
        }
        "function_call_output" => {
            if let Ok(fco) = serde_json::from_str::<FunctionCallOutput>(payload.get()) {
                let (text, exit) = parse_function_output(fco.output.as_deref());
                out.push(TranscriptEvent {
                    kind: "tool_result".into(),
                    ts_ms: ts,
                    tool_call_id: fco.call_id,
                    tool_output: text,
                    tool_exit: exit,
                    raw_offset: offset,
                    ..Default::default()
                });
            }
        }
        "custom_tool_call" | "web_search_call" => {
            out.push(TranscriptEvent {
                kind: "tool_use".into(),
                ts_ms: ts,
                tool_name: head.name.map(str::to_string),
                tool_call_id: head.call_id.map(str::to_string),
                tool_args: serde_json::from_str(payload.get()).ok(),
                raw_offset: offset,
                ..Default::default()
            });
        }
        _ => {}
    }
}

fn on_event_msg(payload: &RawValue, ts: i64, offset: u64, out: &mut Vec<TranscriptEvent>) {
    let Ok(head) = serde_json::from_str::<PayloadHead<'_>>(payload.get()) else {
        return;
    };
    match head.ty.unwrap_or("") {
        "user_message" => {
            let msg = serde_json::from_str::<MsgText>(payload.get())
                .ok()
                .and_then(|m| m.message);
            out.push(TranscriptEvent {
                kind: "user".into(),
                ts_ms: ts,
                text: msg,
                raw_offset: offset,
                ..Default::default()
            });
        }
        "agent_message" => {
            let msg = serde_json::from_str::<MsgText>(payload.get())
                .ok()
                .and_then(|m| m.message);
            out.push(TranscriptEvent {
                kind: "assistant".into(),
                ts_ms: ts,
                text: msg,
                raw_offset: offset,
                ..Default::default()
            });
        }
        "exec_command_end" => {
            if let Ok(p) = serde_json::from_str::<ExecCommandEndPayload>(payload.get()) {
                let mut text = String::new();
                if let Some(o) = p.stdout.as_deref() {
                    text.push_str(o);
                }
                if let Some(e) = p.stderr.as_deref() {
                    if !e.is_empty() {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str("--- stderr ---\n");
                        text.push_str(e);
                    }
                }
                let text = truncate(&text, TOOL_OUTPUT_CAP);
                out.push(TranscriptEvent {
                    kind: "tool_result".into(),
                    ts_ms: ts,
                    tool_call_id: p.call_id,
                    tool_output: Some(text),
                    tool_exit: p.exit_code,
                    tool_duration_ms: p.duration.map(|d| d.to_ms()),
                    raw_offset: offset,
                    ..Default::default()
                });
            }
        }
        _ => {}
    }
}

fn parse_function_output(raw: Option<&str>) -> (Option<String>, Option<i64>) {
    let Some(raw) = raw else {
        return (None, None);
    };
    // Codex emits a JSON string like
    // {"output":"...","metadata":{"exit_code":0,"duration_seconds":0.0}}.
    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) {
        let exit = parsed
            .get("metadata")
            .and_then(|m| m.get("exit_code"))
            .and_then(|v| v.as_i64());
        let out_text = parsed
            .get("output")
            .and_then(|v| v.as_str())
            .map(|s| truncate(s, TOOL_OUTPUT_CAP))
            .or_else(|| Some(truncate(raw, TOOL_OUTPUT_CAP)));
        return (out_text, exit);
    }
    (Some(truncate(raw, TOOL_OUTPUT_CAP)), None)
}
