//! Synthesises a "fork from arbitrary node" by writing a fresh JSONL file
//! that contains the parent session's history up to a chosen node, with a
//! new session id stamped through it. The CLI then resumes the new session
//! and lands exactly at the chosen point — no in-TUI rewind needed, no
//! keystroke racing against the agent's startup screens.
use agent_arboretum_core::{NodeLocation, Store};
use agent_arboretum_providers::read_byte_range;
use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use std::fs;
use std::path::{Path, PathBuf};

pub struct ForkResult {
    pub new_session_id: String,
    pub new_file_path: PathBuf,
}

pub async fn fork_at_node(store: &Store, node_id: &str) -> Result<ForkResult> {
    let loc = store
        .node_location(node_id)
        .await?
        .ok_or_else(|| anyhow!("node not found: {node_id}"))?;
    // The parent's history up to (and including) the target node.
    let bytes = read_byte_range(Path::new(&loc.file_path), 0, loc.byte_end)?;
    let new_id = uuid::Uuid::new_v4().to_string();
    match loc.provider.as_str() {
        "claude" => synth_claude(&bytes, &loc, &new_id),
        "codex" => synth_codex(&bytes, &loc, &new_id),
        other => Err(anyhow!("unknown provider for fork: {other}")),
    }
}

/// Write the synthesised fork content into a new file next to its source
/// (same provider directory) and build the result.
fn write_fork(
    source_file: &str,
    file_name: String,
    contents: impl AsRef<[u8]>,
    new_id: &str,
) -> Result<ForkResult> {
    let dir = Path::new(source_file)
        .parent()
        .ok_or_else(|| anyhow!("source file has no parent dir: {source_file}"))?;
    let new_path = dir.join(file_name);
    fs::write(&new_path, contents)
        .with_context(|| format!("writing forked session to {}", new_path.display()))?;
    Ok(ForkResult {
        new_session_id: new_id.into(),
        new_file_path: new_path,
    })
}

/// Claude: every event line carries its own `sessionId`. Real `--fork-session`
/// output additionally stamps each line with `forkedFrom: {sessionId,
/// messageUuid}` where `messageUuid` equals the line's own uuid — that's the
/// signal both Claude and our own indexer use to recognise the file as a
/// fork of the parent. We rewrite `sessionId` and inject `forkedFrom` on
/// every line, mirroring that native shape.
fn synth_claude(bytes: &[u8], loc: &NodeLocation, new_id: &str) -> Result<ForkResult> {
    let text = std::str::from_utf8(bytes).context("claude session JSONL is not utf-8")?;
    let parent_sid = loc.session_id.clone();
    let mut out = String::with_capacity(text.len() + 64);
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let mut v: serde_json::Value = serde_json::from_str(line)
            .with_context(|| format!("parsing line: {}", &line[..line.len().min(120)]))?;
        let own_uuid = v
            .get("uuid")
            .and_then(|u| u.as_str())
            .map(|s| s.to_string());
        if let Some(obj) = v.as_object_mut() {
            obj.insert("sessionId".into(), serde_json::Value::String(new_id.into()));
            if let Some(uuid) = own_uuid {
                obj.insert(
                    "forkedFrom".into(),
                    serde_json::json!({
                        "sessionId": parent_sid,
                        "messageUuid": uuid,
                    }),
                );
            }
        }
        out.push_str(&serde_json::to_string(&v)?);
        out.push('\n');
    }
    write_fork(&loc.file_path, format!("{new_id}.jsonl"), out, new_id)
}

/// Codex: history events are addressed only by timestamp, not session id, so
/// we just prepend a new `session_meta` carrying the new id and
/// `forked_from_id` pointing back at the parent, then copy the parent's
/// bytes verbatim. The indexer already treats the *first* session_meta as
/// canonical, mirroring how the official `codex fork` writes its files.
fn synth_codex(bytes: &[u8], loc: &NodeLocation, new_id: &str) -> Result<ForkResult> {
    let now = Utc::now();
    let iso = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let parent_id = parent_codex_session_id(bytes)
        .ok_or_else(|| anyhow!("no session_meta found in source codex file"))?;
    let cwd = loc.cwd.clone().unwrap_or_else(|| "/".into());
    let meta = serde_json::json!({
        "timestamp": iso,
        "type": "session_meta",
        "payload": {
            "id": new_id,
            "forked_from_id": parent_id,
            "timestamp": iso,
            "cwd": cwd,
            "originator": "agent-arboretum",
            "source": "fork",
        }
    });
    let mut out = Vec::with_capacity(bytes.len() + 256);
    out.extend_from_slice(serde_json::to_string(&meta)?.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(bytes);
    if !bytes.ends_with(b"\n") {
        out.push(b'\n');
    }
    // ~/.codex/sessions/YYYY/MM/DD/rollout-<ts>-<id>.jsonl is the layout
    // codex uses; matching it keeps `codex resume` happy when it scans.
    let stamp = now.format("%Y-%m-%dT%H-%M-%S").to_string();
    write_fork(
        &loc.file_path,
        format!("rollout-{stamp}-{new_id}.jsonl"),
        out,
        new_id,
    )
}

fn parent_codex_session_id(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    for line in text.lines() {
        let v: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("type").and_then(|t| t.as_str()) != Some("session_meta") {
            continue;
        }
        let id = v
            .get("payload")
            .and_then(|p| p.get("id"))
            .and_then(|i| i.as_str())?;
        return Some(id.to_string());
    }
    None
}
