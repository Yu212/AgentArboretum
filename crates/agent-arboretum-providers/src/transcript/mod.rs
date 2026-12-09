//! Re-reads a turn's byte range from the original JSONL and produces a
//! provider-agnostic ordered event list (transcript) plus a paired tool
//! trace. Heavy lifting only happens on demand, when the user actually
//! clicks a turn — the index keeps just (file_path, byte_start, byte_end).
use crate::common::read_byte_range;
use agent_arboretum_core::Provider;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

mod claude;
mod codex;

const TOOL_OUTPUT_CAP: usize = 16 * 1024;
const COMPACT_MSG_CAP: usize = 8 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranscriptEvent {
    /// "user" | "assistant" | "reasoning" | "tool_use" | "tool_result"
    /// | "system" | "thinking" | "image" | "compact_summary"
    /// | "agent_activity" | "other"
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
    pub agent_thread_id: Option<String>,
    pub agent_path: Option<String>,
    pub agent_activity_kind: Option<String>,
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

/// One line carved out of a byte range, retaining its absolute file offset.
#[derive(Debug)]
pub(crate) struct SegmentLine {
    pub(crate) offset: u64,
    pub(crate) bytes: Vec<u8>,
}

pub fn read_transcript(
    path: &Path,
    provider: Provider,
    byte_start: u64,
    byte_end: u64,
) -> Result<Vec<TranscriptEvent>> {
    if provider == Provider::Agy {
        return crate::agy::read_agy_transcript(path, byte_start, byte_end);
    }
    let lines = read_segment_lines(path, byte_start, byte_end)?;
    Ok(match provider {
        Provider::Codex => codex::events(&lines),
        Provider::Claude => claude::events(&lines),
        Provider::Agy => unreachable!(),
    })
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
        Provider::Codex => codex::compaction(&lines),
        Provider::Claude => claude::compaction(&lines),
        Provider::Agy => CompactionDetail::default(),
    })
}

pub fn build_tool_trace(events: &[TranscriptEvent]) -> Vec<ToolEvent> {
    let mut builders: HashMap<String, ToolBuilder> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for ev in events {
        let Some(call_id) = ev.tool_call_id.as_deref() else {
            continue;
        };
        let b = builders.entry(call_id.to_string()).or_insert_with(|| {
            order.push(call_id.to_string());
            ToolBuilder::new(call_id)
        });
        match ev.kind.as_str() {
            "tool_use" => {
                b.name = ev.tool_name.clone().unwrap_or_else(|| "tool".into());
                b.args = ev.tool_args.clone().unwrap_or(serde_json::Value::Null);
                if ev.ts_ms != 0 {
                    b.started_at = ev.ts_ms;
                }
            }
            "tool_result" => {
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

/// Slice the byte range into one entry per JSONL line. Each entry keeps its
/// absolute file offset so callers can record `raw_offset` for downstream
/// "jump to source" features.
fn read_segment_lines(path: &Path, byte_start: u64, byte_end: u64) -> Result<Vec<SegmentLine>> {
    let buf = read_byte_range(path, byte_start, byte_end).with_context(|| {
        format!(
            "reading segment {byte_start}..{byte_end} of {}",
            path.display()
        )
    })?;
    let mut out = Vec::new();
    let mut line_start_in_seg = 0usize;
    for (i, &b) in buf.iter().enumerate() {
        if b == b'\n' {
            out.push(SegmentLine {
                offset: byte_start + line_start_in_seg as u64,
                bytes: buf[line_start_in_seg..i].to_vec(),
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
