//! Claude-side transcript / compaction reader. Walks `message.content` arrays
//! and pairs `tool_result` user lines with the `toolUseResult` sidecar that
//! carries stdout/stderr/exit/interrupted.
use super::{
    CompactionDetail, SegmentLine, TranscriptEvent, TOOL_OUTPUT_CAP,
};
use crate::common::{truncate, ts_ms};
use serde::Deserialize;
use serde_json::value::RawValue;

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

pub(super) fn events(lines: &[SegmentLine]) -> Vec<TranscriptEvent> {
    let mut out: Vec<TranscriptEvent> = Vec::new();
    for line in lines {
        let Ok(ev) = serde_json::from_slice::<ClaudeEv<'_>>(&line.bytes) else {
            continue;
        };
        let ts = ts_ms(ev.timestamp);
        match ev.ty.unwrap_or("") {
            "user" => on_user_line(&ev, ts, line.offset, &mut out),
            "assistant" => on_assistant_line(&ev, ts, line.offset, &mut out),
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

pub(super) fn compaction(lines: &[SegmentLine]) -> CompactionDetail {
    for line in lines {
        let Ok(ev) = serde_json::from_slice::<ClaudeEv<'_>>(&line.bytes) else {
            continue;
        };
        if ev.ty != Some("user") || !ev.is_compact_summary {
            continue;
        }
        let summary = string_content(ev.message);
        if !summary.is_empty() {
            return CompactionDetail {
                summary,
                before_messages: Vec::new(),
            };
        }
        // Could still be array-with-text shape.
        let s = parse_content(ev.message)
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

fn on_user_line(ev: &ClaudeEv<'_>, ts: i64, offset: u64, out: &mut Vec<TranscriptEvent>) {
    let user_kind = if ev.is_compact_summary {
        "compact_summary"
    } else {
        "user"
    };
    let items = parse_content(ev.message);
    // The very first user prompt is usually a bare string, in which case the
    // array parse above returns empty. Fall back to a plain string read so we
    // still surface USER / COMPACT.
    if items.is_empty() {
        let s = string_content(ev.message);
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
                    match (s.media_type.as_deref(), s.data.as_deref()) {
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
                let (text, exit, interrupted) = tool_result_bits(&item, ev.tool_use_result);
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

fn on_assistant_line(ev: &ClaudeEv<'_>, ts: i64, offset: u64, out: &mut Vec<TranscriptEvent>) {
    for item in parse_content(ev.message) {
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

/// Pull (text, exit_code, interrupted) out of a `tool_result` content item.
/// Prefers the structured `toolUseResult` sidecar (stdout/stderr/exit) over
/// the inline `content` string, falling back to the content when no sidecar
/// is present (read-style tools).
fn tool_result_bits(
    item: &ClaudeContentItem,
    sidecar: Option<&RawValue>,
) -> (String, Option<i64>, bool) {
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
    if let Some(raw) = sidecar {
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
    (text, exit, interrupted)
}

fn parse_content(msg: Option<&RawValue>) -> Vec<ClaudeContentItem> {
    let Some(raw) = msg else { return Vec::new() };
    let Ok(m) = serde_json::from_str::<ClaudeMessage<'_>>(raw.get()) else {
        return Vec::new();
    };
    let Some(content) = m.content else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<ClaudeContentItem>>(content.get()).unwrap_or_default()
}

fn string_content(msg: Option<&RawValue>) -> String {
    let Some(raw) = msg else { return String::new() };
    let Ok(m) = serde_json::from_str::<ClaudeMessage<'_>>(raw.get()) else {
        return String::new();
    };
    let Some(content) = m.content else {
        return String::new();
    };
    serde_json::from_str::<String>(content.get()).unwrap_or_default()
}
