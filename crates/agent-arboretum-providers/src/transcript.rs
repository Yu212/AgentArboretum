//! Re-reads a turn's byte range from the original JSONL and produces a
//! provider-agnostic ordered event list (transcript) plus a paired tool
//! trace. Heavy lifting only happens on demand, when the user actually
//! clicks a turn — the index keeps just (file_path, byte_start, byte_end).
use crate::common::{truncate, ts_ms};
use agent_arboretum_core::Provider;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranscriptEvent {
    /// "user" | "assistant" | "reasoning" | "tool_use" | "tool_result"
    /// | "system" | "thinking" | "image" | "compact_summary" | "other"
    pub kind: String,
    pub ts_ms: i64,
    pub text: Option<String>,
    pub tool_name: Option<String>,
    pub tool_call_id: Option<String>,
    pub tool_args: Option<serde_json::Value>,
    /// Truncated to a sensible cap; full output lives in raw segments.
    pub tool_output: Option<String>,
    pub tool_exit: Option<i64>,
    pub tool_duration_ms: Option<i64>,
    /// Claude's `toolUseResult.interrupted` — the user hit Esc mid-tool.
    pub tool_interrupted: bool,
    /// base64 data URL for image content items, populated for Claude
    /// `{type:"image"}` content. Lets the UI render a thumbnail without
    /// re-reading the raw JSONL.
    pub image_data_url: Option<String>,
    pub raw_offset: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolEvent {
    pub call_id: String,
    pub name: String,
    pub started_at: i64,
    pub duration_ms: Option<i64>,
    pub args: serde_json::Value,
    pub output: String,
    pub exit_code: Option<i64>,
    /// User hit Esc and Claude reported the call as interrupted.
    pub interrupted: bool,
    /// "ok" (paired with output), "pending" (no matching output found),
    /// "error" (tool reported failure), "interrupted".
    pub status: String,
}

const TOOL_OUTPUT_CAP: usize = 16 * 1024;
const COMPACT_MSG_CAP: usize = 8 * 1024;

/// One message that lived in the conversation *before* compaction. For Codex
/// these are pulled from the `compacted.replacement_history` array; for Claude
/// we only get the summary itself, so the list will be empty.
#[derive(Debug, Clone, Serialize)]
pub struct CompactBeforeMessage {
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CompactionDetail {
    pub summary: String,
    pub before_messages: Vec<CompactBeforeMessage>,
}

/// Reads the byte range that owns a CompactBoundary node and produces the
/// summary text and (Codex only) the pre-compact conversation history.
pub fn read_compaction(
    path: &Path,
    provider: Provider,
    byte_start: u64,
    byte_end: u64,
) -> Result<CompactionDetail> {
    let lines = read_segment_lines(path, byte_start, byte_end)?;
    Ok(match provider {
        Provider::Codex => codex_compaction(&lines),
        Provider::Claude => claude_compaction(&lines),
    })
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

fn codex_compaction(lines: &[SegmentLine]) -> CompactionDetail {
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

fn claude_compaction(lines: &[SegmentLine]) -> CompactionDetail {
    for line in lines {
        let Ok(ev) = serde_json::from_slice::<ClaudeEv<'_>>(&line.bytes) else {
            continue;
        };
        if ev.ty != Some("user") || !ev.is_compact_summary {
            continue;
        }
        let summary = claude_string_content(ev.message);
        if !summary.is_empty() {
            return CompactionDetail {
                summary,
                before_messages: Vec::new(),
            };
        }
        // Could still be array-with-text shape.
        let s = parse_claude_content(ev.message)
            .into_iter()
            .filter_map(|i| i.text)
            .collect::<Vec<_>>()
            .join("\n");
        return CompactionDetail {
            summary: s,
            before_messages: Vec::new(),
        };
    }
    CompactionDetail::default()
}

pub fn read_transcript(
    path: &Path,
    provider: Provider,
    byte_start: u64,
    byte_end: u64,
) -> Result<Vec<TranscriptEvent>> {
    let lines = read_segment_lines(path, byte_start, byte_end)?;
    Ok(match provider {
        Provider::Codex => codex_events(&lines),
        Provider::Claude => claude_events(&lines),
    })
}

pub fn build_tool_trace(events: &[TranscriptEvent]) -> Vec<ToolEvent> {
    let mut builders: HashMap<String, ToolBuilder> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for ev in events {
        let Some(call_id) = ev.tool_call_id.as_deref() else {
            continue;
        };
        match ev.kind.as_str() {
            "tool_use" => {
                let b = builders.entry(call_id.to_string()).or_insert_with(|| {
                    order.push(call_id.to_string());
                    ToolBuilder::new(call_id)
                });
                b.name = ev.tool_name.clone().unwrap_or_else(|| "tool".into());
                b.args = ev.tool_args.clone().unwrap_or(serde_json::Value::Null);
                if ev.ts_ms != 0 {
                    b.started_at = ev.ts_ms;
                }
            }
            "tool_result" => {
                let b = builders.entry(call_id.to_string()).or_insert_with(|| {
                    order.push(call_id.to_string());
                    ToolBuilder::new(call_id)
                });
                if let Some(t) = ev.tool_output.as_deref() {
                    b.output = t.to_string();
                }
                b.exit_code = ev.tool_exit;
                if ev.tool_interrupted {
                    b.interrupted = true;
                }
                if b.started_at > 0 && ev.ts_ms > b.started_at {
                    b.duration_ms = Some(ev.ts_ms - b.started_at);
                }
                b.has_output = true;
            }
            _ => {}
        }
    }
    order
        .into_iter()
        .map(|cid| builders.remove(&cid).unwrap().finish())
        .collect()
}

struct ToolBuilder {
    call_id: String,
    name: String,
    started_at: i64,
    duration_ms: Option<i64>,
    args: serde_json::Value,
    output: String,
    exit_code: Option<i64>,
    interrupted: bool,
    has_output: bool,
}

impl ToolBuilder {
    fn new(call_id: &str) -> Self {
        Self {
            call_id: call_id.to_string(),
            name: String::new(),
            started_at: 0,
            duration_ms: None,
            args: serde_json::Value::Null,
            output: String::new(),
            exit_code: None,
            interrupted: false,
            has_output: false,
        }
    }
    fn finish(self) -> ToolEvent {
        let status = if self.interrupted {
            "interrupted"
        } else if !self.has_output {
            "pending"
        } else if self.exit_code.is_some_and(|c| c != 0) {
            "error"
        } else {
            "ok"
        }
        .to_string();
        ToolEvent {
            call_id: self.call_id,
            name: self.name,
            started_at: self.started_at,
            duration_ms: self.duration_ms,
            args: self.args,
            output: self.output,
            exit_code: self.exit_code,
            interrupted: self.interrupted,
            status,
        }
    }
}

#[derive(Debug)]
struct SegmentLine {
    offset: u64,
    bytes: Vec<u8>,
}

fn read_segment_lines(path: &Path, byte_start: u64, byte_end: u64) -> Result<Vec<SegmentLine>> {
    let mut f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    f.seek(SeekFrom::Start(byte_start))?;
    let len = byte_end.saturating_sub(byte_start) as usize;
    let mut buf = vec![0u8; len];
    let read = f.read(&mut buf)?;
    buf.truncate(read);

    let mut out = Vec::new();
    let mut line_start_in_seg = 0usize;
    for (i, &b) in buf.iter().enumerate() {
        if b == b'\n' {
            let slice = &buf[line_start_in_seg..i];
            out.push(SegmentLine {
                offset: byte_start + line_start_in_seg as u64,
                bytes: slice.to_vec(),
            });
            line_start_in_seg = i + 1;
        }
    }
    if line_start_in_seg < buf.len() {
        out.push(SegmentLine {
            offset: byte_start + line_start_in_seg as u64,
            bytes: buf[line_start_in_seg..].to_vec(),
        });
    }
    Ok(out)
}

// =============================================================================
// Codex
// =============================================================================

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

fn codex_events(lines: &[SegmentLine]) -> Vec<TranscriptEvent> {
    let mut out: Vec<TranscriptEvent> = Vec::new();
    for line in lines {
        let Ok(ev) = serde_json::from_slice::<CodexEv<'_>>(&line.bytes) else {
            continue;
        };
        let ts = ts_ms(ev.timestamp);
        let Some(payload) = ev.payload else { continue };
        match ev.ty {
            "response_item" => codex_response_item(payload, ts, line.offset, &mut out),
            "event_msg" => codex_event_msg(payload, ts, line.offset, &mut out),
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

fn codex_response_item(
    payload: &RawValue,
    ts: i64,
    offset: u64,
    out: &mut Vec<TranscriptEvent>,
) {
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
                let (text, exit) = parse_codex_function_output(fco.output.as_deref());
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

fn codex_event_msg(payload: &RawValue, ts: i64, offset: u64, out: &mut Vec<TranscriptEvent>) {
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

fn parse_codex_function_output(raw: Option<&str>) -> (Option<String>, Option<i64>) {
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

// =============================================================================
// Claude
// =============================================================================

#[derive(Deserialize)]
struct ClaudeEv<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<&'a str>,
    #[serde(default, borrow)]
    timestamp: Option<&'a str>,
    #[serde(default, rename = "isCompactSummary")]
    is_compact_summary: bool,
    #[serde(default, borrow)]
    message: Option<&'a RawValue>,
    #[serde(default, rename = "toolUseResult", borrow)]
    tool_use_result: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct ClaudeMessage<'a> {
    #[serde(default, borrow)]
    content: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct ClaudeContentItem {
    #[serde(rename = "type", default)]
    ty: Option<String>,
    #[serde(default)]
    text: Option<String>,
    // tool_use
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    input: Option<serde_json::Value>,
    // tool_result
    #[serde(default)]
    tool_use_id: Option<String>,
    #[serde(default)]
    content: Option<serde_json::Value>,
    // thinking
    #[serde(default)]
    thinking: Option<String>,
    // image (base64)
    #[serde(default)]
    source: Option<ClaudeImageSource>,
}

#[derive(Deserialize)]
struct ClaudeImageSource {
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    data: Option<String>,
}

#[derive(Deserialize)]
struct ClaudeToolUseResult {
    #[serde(default)]
    stdout: Option<String>,
    #[serde(default)]
    stderr: Option<String>,
    #[serde(default)]
    exit_code: Option<i64>,
    #[serde(default)]
    interrupted: Option<bool>,
}

fn claude_events(lines: &[SegmentLine]) -> Vec<TranscriptEvent> {
    let mut out: Vec<TranscriptEvent> = Vec::new();
    for line in lines {
        let Ok(ev) = serde_json::from_slice::<ClaudeEv<'_>>(&line.bytes) else {
            continue;
        };
        let ts = ts_ms(ev.timestamp);
        match ev.ty.unwrap_or("") {
            "user" => claude_user_line(&ev, ts, line.offset, &mut out),
            "assistant" => claude_assistant_line(&ev, ts, line.offset, &mut out),
            "system" => out.push(TranscriptEvent {
                kind: "system".into(),
                ts_ms: ts,
                raw_offset: line.offset,
                ..Default::default()
            }),
            _ => {}
        }
    }
    out
}

fn claude_user_line(
    ev: &ClaudeEv<'_>,
    ts: i64,
    offset: u64,
    out: &mut Vec<TranscriptEvent>,
) {
    let user_kind = if ev.is_compact_summary {
        "compact_summary"
    } else {
        "user"
    };
    let items = parse_claude_content(ev.message);
    // The very first user prompt is usually a bare string, in which case the
    // array parse above returns empty. Fall back to a plain string read so we
    // still surface USER / COMPACT.
    if items.is_empty() {
        let s = claude_string_content(ev.message);
        if !s.is_empty() {
            out.push(TranscriptEvent {
                kind: user_kind.into(),
                ts_ms: ts,
                text: Some(s),
                raw_offset: offset,
                ..Default::default()
            });
        }
        return;
    }
    for item in items {
        match item.ty.as_deref() {
            Some("text") => out.push(TranscriptEvent {
                kind: user_kind.into(),
                ts_ms: ts,
                text: item.text,
                raw_offset: offset,
                ..Default::default()
            }),
            Some("image") => {
                let image_data_url = item.source.as_ref().and_then(|s| {
                    let (mt, d) = (s.media_type.as_deref(), s.data.as_deref());
                    match (mt, d) {
                        (Some(mt), Some(d)) => Some(format!("data:{mt};base64,{d}")),
                        _ => None,
                    }
                });
                out.push(TranscriptEvent {
                    kind: "image".into(),
                    ts_ms: ts,
                    text: Some("(image)".into()),
                    image_data_url,
                    raw_offset: offset,
                    ..Default::default()
                });
            }
            Some("tool_result") => {
                let mut text = item
                    .content
                    .as_ref()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| v.to_string())
                    })
                    .unwrap_or_default();
                let mut exit = None;
                let mut interrupted = false;
                if let Some(raw) = ev.tool_use_result {
                    if let Ok(t) = serde_json::from_str::<ClaudeToolUseResult>(raw.get()) {
                        let mut combined = String::new();
                        if let Some(s) = t.stdout.as_deref() {
                            combined.push_str(s);
                        }
                        if let Some(e) = t.stderr.as_deref() {
                            if !e.is_empty() {
                                if !combined.is_empty() {
                                    combined.push('\n');
                                }
                                combined.push_str("--- stderr ---\n");
                                combined.push_str(e);
                            }
                        }
                        if !combined.is_empty() {
                            text = combined;
                        }
                        exit = t.exit_code;
                        interrupted = t.interrupted.unwrap_or(false);
                    }
                }
                out.push(TranscriptEvent {
                    kind: "tool_result".into(),
                    ts_ms: ts,
                    tool_call_id: item.tool_use_id,
                    tool_output: Some(truncate(&text, TOOL_OUTPUT_CAP)),
                    tool_exit: exit,
                    tool_interrupted: interrupted,
                    raw_offset: offset,
                    ..Default::default()
                });
            }
            _ => {}
        }
    }
}

fn claude_assistant_line(
    ev: &ClaudeEv<'_>,
    ts: i64,
    offset: u64,
    out: &mut Vec<TranscriptEvent>,
) {
    for item in parse_claude_content(ev.message) {
        match item.ty.as_deref() {
            Some("text") => out.push(TranscriptEvent {
                kind: "assistant".into(),
                ts_ms: ts,
                text: item.text,
                raw_offset: offset,
                ..Default::default()
            }),
            Some("thinking") => out.push(TranscriptEvent {
                kind: "thinking".into(),
                ts_ms: ts,
                text: item.thinking,
                raw_offset: offset,
                ..Default::default()
            }),
            Some("tool_use") => out.push(TranscriptEvent {
                kind: "tool_use".into(),
                ts_ms: ts,
                tool_name: item.name,
                tool_call_id: item.id,
                tool_args: item.input,
                raw_offset: offset,
                ..Default::default()
            }),
            _ => {}
        }
    }
}

fn parse_claude_content(msg: Option<&RawValue>) -> Vec<ClaudeContentItem> {
    let Some(raw) = msg else { return Vec::new() };
    let Ok(m) = serde_json::from_str::<ClaudeMessage<'_>>(raw.get()) else {
        return Vec::new();
    };
    let Some(content) = m.content else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<ClaudeContentItem>>(content.get()).unwrap_or_default()
}

fn claude_string_content(msg: Option<&RawValue>) -> String {
    let Some(raw) = msg else { return String::new() };
    let Ok(m) = serde_json::from_str::<ClaudeMessage<'_>>(raw.get()) else {
        return String::new();
    };
    let Some(content) = m.content else {
        return String::new();
    };
    serde_json::from_str::<String>(content.get()).unwrap_or_default()
}
