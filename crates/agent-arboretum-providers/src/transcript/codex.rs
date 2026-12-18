//! Codex-side transcript / compaction reader. Same JSONL layout that the
//! indexer's `codex` parser feeds on, but here we project to the UI-facing
//! `TranscriptEvent` shape instead of building graph nodes.
use super::{
    CompactBeforeMessage, CompactionDetail, SegmentLine, TranscriptEvent, COMPACT_MSG_CAP,
    TOOL_OUTPUT_CAP,
};
use crate::common::{is_synthetic_user_context, truncate, ts_ms};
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
struct ContentItem {
    #[serde(default)]
    text: Option<String>,
}

/// Codex message shape. Newer logs keep user/assistant text only in these
/// response items; older logs also emit event_msg mirrors. Images have always
/// lived only here.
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
    #[serde(default)]
    text: Option<String>,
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
struct CustomToolCallOutput<'a> {
    #[serde(default, borrow)]
    output: Vec<CustomToolOutputItem<'a>>,
}

#[derive(Deserialize)]
struct CustomToolOutputItem<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<&'a str>,
    #[serde(default, borrow)]
    image_url: Option<&'a str>,
}

#[derive(Deserialize)]
struct ReasoningPayload {
    #[serde(default)]
    summary: Vec<ContentItem>,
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

#[derive(Deserialize)]
struct SubAgentActivityPayload {
    #[serde(default)]
    agent_thread_id: Option<String>,
    #[serde(default)]
    agent_path: Option<String>,
    #[serde(default)]
    kind: Option<String>,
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
    #[serde(default)]
    retained_context: Option<RetainedContextPayload>,
}

#[derive(Deserialize)]
struct RetainedContextPayload {
    #[serde(default)]
    assistant_messages_incomplete: bool,
}

#[derive(Deserialize)]
struct ReplayMessage {
    #[serde(rename = "type", default)]
    ty: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    content: Vec<ContentItem>,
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
                let compacted = serde_json::from_str::<CompactedPayload<'_>>(payload.get()).ok();
                let response_continues = compacted
                    .as_ref()
                    .and_then(|p| p.retained_context.as_ref())
                    .is_some_and(|ctx| ctx.assistant_messages_incomplete);
                let summary = compacted
                    .and_then(|p| p.message)
                    .filter(|message| !message.is_empty())
                    .or_else(|| {
                        response_continues
                            .then(|| "context compacted; response continues".to_string())
                    });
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
            let Ok(msg) = serde_json::from_str::<ReplayMessage>(raw.get()) else {
                continue;
            };
            if msg.ty.as_deref() != Some("message") {
                continue;
            }
            let text: String = msg
                .content
                .iter()
                .filter_map(|c| c.text.clone())
                .collect::<Vec<_>>()
                .join("\n");
            if text.is_empty() {
                continue;
            }
            before.push(CompactBeforeMessage {
                role: msg.role.unwrap_or_else(|| "?".to_string()),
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
            let Ok(msg) = serde_json::from_str::<CodexUserContent<'_>>(payload.get()) else {
                return;
            };
            let text = msg
                .content
                .iter()
                .filter_map(|item| item.text.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            match head.role {
                Some("user") => {
                    if !text.is_empty() && !is_synthetic_user_context(&text) {
                        push_text_event(out, "user", ts, text, offset);
                    }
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
                Some("assistant") if !text.is_empty() => {
                    push_text_event(out, "assistant", ts, text, offset);
                }
                _ => {}
            }
        }
        "reasoning" => {
            if let Ok(r) = serde_json::from_str::<ReasoningPayload>(payload.get()) {
                let text = r
                    .summary
                    .iter()
                    .filter_map(|c| c.text.clone())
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
        "custom_tool_call_output" => {
            let Ok(output) = serde_json::from_str::<CustomToolCallOutput<'_>>(payload.get()) else {
                return;
            };
            for item in output.output {
                if item.ty != Some("input_image") {
                    continue;
                }
                let Some(url) = item.image_url.filter(|url| is_renderable_image_url(url)) else {
                    continue;
                };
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

fn is_renderable_image_url(url: &str) -> bool {
    url.starts_with("data:image/") || url.starts_with("https://") || url.starts_with("http://")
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
            if let Some(msg) = msg {
                push_text_event(out, "user", ts, msg, offset);
            }
        }
        "agent_message" => {
            let msg = serde_json::from_str::<MsgText>(payload.get())
                .ok()
                .and_then(|m| m.message);
            if let Some(msg) = msg {
                push_text_event(out, "assistant", ts, msg, offset);
            }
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
        "sub_agent_activity" => {
            if let Ok(p) = serde_json::from_str::<SubAgentActivityPayload>(payload.get()) {
                let kind = p.kind.unwrap_or_else(|| "activity".into());
                let path = p.agent_path.clone().unwrap_or_else(|| "agent".into());
                out.push(TranscriptEvent {
                    kind: "agent_activity".into(),
                    ts_ms: ts,
                    text: Some(format!("{kind}: {path}")),
                    agent_thread_id: p.agent_thread_id,
                    agent_path: p.agent_path,
                    agent_activity_kind: Some(kind),
                    raw_offset: offset,
                    ..Default::default()
                });
            }
        }
        _ => {}
    }
}

fn push_text_event(out: &mut Vec<TranscriptEvent>, kind: &str, ts: i64, text: String, offset: u64) {
    // Codex versions before the response-only log format write the same
    // message twice: once as response_item and once as event_msg. The pair is
    // adjacent in transcript space and has the same timestamp (allowing a
    // small serialization skew), so coalesce it without hiding legitimate
    // repeated messages later in the turn.
    let duplicate = out.last().is_some_and(|last| {
        last.kind == kind
            && last.text.as_deref() == Some(text.as_str())
            && (last.ts_ms == 0 || ts == 0 || (last.ts_ms - ts).abs() <= 1_000)
    });
    if duplicate {
        return;
    }
    out.push(TranscriptEvent {
        kind: kind.into(),
        ts_ms: ts,
        text: Some(text),
        raw_offset: offset,
        ..Default::default()
    });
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lines(rows: &[serde_json::Value]) -> Vec<SegmentLine> {
        rows.iter()
            .enumerate()
            .map(|(i, row)| SegmentLine {
                offset: i as u64,
                bytes: row.to_string().into_bytes(),
            })
            .collect()
    }

    #[test]
    fn reads_new_response_only_messages_and_skips_context() {
        let input = lines(&[
            json!({"timestamp":"2026-08-30T00:00:00Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>generated</environment_context>"}]}}),
            json!({"timestamp":"2026-08-30T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"multi-line\nquestion"}]}}),
            json!({"timestamp":"2026-08-30T00:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}}),
        ]);
        let out = events(&input);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].kind, "user");
        assert_eq!(out[0].text.as_deref(), Some("multi-line\nquestion"));
        assert_eq!(out[1].kind, "assistant");
        assert_eq!(out[1].text.as_deref(), Some("answer"));
    }

    #[test]
    fn coalesces_old_dual_message_records() {
        let input = lines(&[
            json!({"timestamp":"2026-08-12T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"question"}]}}),
            json!({"timestamp":"2026-08-12T00:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"question"}}),
            json!({"timestamp":"2026-08-12T00:00:02Z","type":"event_msg","payload":{"type":"agent_message","message":"answer"}}),
            json!({"timestamp":"2026-08-12T00:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}}),
        ]);
        let out = events(&input);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text.as_deref(), Some("question"));
        assert_eq!(out[1].text.as_deref(), Some("answer"));
    }

    #[test]
    fn reads_images_from_custom_tool_call_output() {
        let input = lines(&[json!({
            "timestamp":"2026-12-18T10:25:58Z",
            "type":"response_item",
            "payload":{
                "type":"custom_tool_call_output",
                "call_id":"call_1",
                "output":[
                    {"type":"input_text","text":"Script completed"},
                    {"type":"input_image","image_url":"data:image/png;base64,aGVsbG8=","detail":"original"}
                ]
            }
        })]);
        let out = events(&input);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "image");
        assert_eq!(
            out[0].image_data_url.as_deref(),
            Some("data:image/png;base64,aGVsbG8=")
        );
    }

    #[test]
    fn labels_mid_response_compaction_as_continuing() {
        let input = lines(&[json!({
            "timestamp":"2026-12-12T13:00:03Z",
            "type":"compacted",
            "payload":{
                "message":"",
                "replacement_history":[],
                "retained_context":{"assistant_messages_incomplete":true}
            }
        })]);
        let out = events(&input);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, "compact_summary");
        assert_eq!(
            out[0].text.as_deref(),
            Some("context compacted; response continues")
        );
    }
}
