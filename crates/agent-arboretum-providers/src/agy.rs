//! Antigravity CLI (`agy`) conversation reader.
//!
//! `agy` stores one SQLite database per conversation under
//! `~/.gemini/antigravity-cli/conversations/`.  The searchable user/agent
//! text and conversation metadata live in the adjacent
//! `conversation_summaries.db`.  We deliberately build the graph from that
//! current-state index: rewinding/editing a conversation replaces its linear
//! history instead of manufacturing a fork that the user never created.

use crate::common::{append_capped, truncate, SEARCHABLE_CAP, TITLE_LEN, USER_PROMPT_CAP};
use crate::transcript::TranscriptEvent;
use agent_arboretum_core::{
    Edge, EdgeKind, Node, NodeId, NodeKind, Provider, SessionMeta, ToolSummary,
};
use anyhow::{Context, Result};
use chrono::DateTime;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct AgyParseOutput {
    pub session: Option<SessionMeta>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyLineage {
    pub parent_session_id: String,
    pub fork_step: u64,
}

#[derive(Debug)]
struct AgySummary {
    title: String,
    step_count: u64,
    last_modified: i64,
    last_user_input: i64,
    workspace_uris: String,
    parent_conversation_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone)]
struct Message {
    step: u64,
    role: Role,
    text: String,
    ts_ms: i64,
}

#[derive(Debug)]
struct Turn {
    user: Message,
    assistant: Vec<Message>,
    end_step: u64,
}

/// Parse one `conversations/<uuid>.db` into the same turn graph used by the
/// JSONL providers.  Empty placeholder conversations are intentionally
/// skipped: they have neither a transcript nor a useful title.
pub fn parse_agy_file(path: &Path) -> Result<AgyParseOutput> {
    let session_id = conversation_id(path)?;
    let summary_path = summary_db_for(path)?;
    let summary_conn = open_readonly(&summary_path)?;
    let Some(summary) = load_summary(&summary_conn, &session_id)? else {
        return Ok(AgyParseOutput::default());
    };
    let mut messages = load_messages(&summary_conn, &session_id)?;
    fill_missing_user_text(path, &mut messages).ok();
    messages.retain(|message| !message.text.trim().is_empty());
    if messages.is_empty() {
        return Ok(AgyParseOutput::default());
    }

    let timestamps = load_step_timestamps(path).unwrap_or_default();
    for message in &mut messages {
        message.ts_ms = timestamps.get(&message.step).copied().unwrap_or(0);
    }
    let lineage = agy_lineage(path).unwrap_or_default();
    let mut turns = build_turns(messages, summary.step_count);
    if let Some(lineage) = lineage.as_ref() {
        // The child database contains a physical copy of all parent steps.
        // Its first real turn starts strictly after the recorded parent
        // checkpoint, so keep only that suffix in the child session graph.
        turns.retain(|turn| turn.user.step > lineage.fork_step);
    }
    if turns.is_empty() {
        return Ok(AgyParseOutput::default());
    }

    let file_path = path.to_string_lossy().into_owned();
    let cwd = first_workspace_path(&summary.workspace_uris);
    let last_prompt = turns
        .last()
        .map(|turn| truncate(turn.user.text.trim(), USER_PROMPT_CAP));
    let first_ts = turns
        .iter()
        .map(|turn| turn.user.ts_ms)
        .find(|ts| *ts > 0)
        .or_else(|| nonzero(summary.last_user_input));
    let last_ts = turns
        .iter()
        .flat_map(|turn| {
            std::iter::once(turn.user.ts_ms).chain(turn.assistant.iter().map(|m| m.ts_ms))
        })
        .filter(|ts| *ts > 0)
        .max()
        .or_else(|| nonzero(summary.last_modified));

    let mut nodes = Vec::with_capacity(turns.len());
    let mut edges = Vec::with_capacity(turns.len().saturating_sub(1));
    let mut parent: Option<NodeId> = None;
    for (seq, turn) in turns.iter().enumerate() {
        let id = NodeId::new(Provider::Agy, &session_id, seq as u32);
        let mut searchable = String::new();
        append_capped(&mut searchable, &turn.user.text, SEARCHABLE_CAP);
        for message in &turn.assistant {
            append_capped(&mut searchable, &message.text, SEARCHABLE_CAP);
        }
        let ended_at = turn
            .assistant
            .iter()
            .map(|message| message.ts_ms)
            .filter(|ts| *ts > 0)
            .max()
            .unwrap_or(turn.user.ts_ms);
        nodes.push(Node {
            id: id.clone(),
            provider: Provider::Agy,
            session_id: session_id.clone(),
            seq: seq as u32,
            parent: parent.clone(),
            kind: NodeKind::Turn,
            title: truncate(turn.user.text.trim(), TITLE_LEN),
            user_prompt: Some(truncate(turn.user.text.trim(), USER_PROMPT_CAP)),
            started_at: turn.user.ts_ms,
            ended_at,
            cwd: cwd.clone(),
            model: None,
            effort: None,
            is_sidechain: false,
            interrupted: false,
            is_live: seq + 1 == turns.len(),
            file_path: file_path.clone(),
            // For agy these fields hold an exclusive step-index range rather
            // than a byte range.  The provider-specific transcript reader
            // interprets them accordingly.
            byte_start: turn.user.step,
            byte_end: turn.end_step,
            tool_summary: ToolSummary::default(),
            token_usage: None,
            searchable_text: searchable,
        });
        if let Some(from) = parent.as_ref() {
            edges.push(Edge {
                from: from.clone(),
                to: id.clone(),
                kind: EdgeKind::Sequential,
                metadata: serde_json::Value::Null,
            });
        }
        parent = Some(id);
    }

    let ai_title = nonempty(summary.title);
    let forked_from_session = nonempty(summary.parent_conversation_id).or_else(|| {
        lineage
            .as_ref()
            .map(|lineage| lineage.parent_session_id.clone())
    });
    Ok(AgyParseOutput {
        session: Some(SessionMeta {
            session_id,
            provider: Provider::Agy,
            file_path,
            cwd,
            forked_from_session,
            ai_title,
            last_prompt,
            first_ts,
            last_ts,
            thread_source: Some("user".into()),
            parent_thread_id: None,
            agent_path: None,
            agent_nickname: None,
            agent_depth: None,
            agent_task: None,
            model: None,
            effort: None,
            task_status: None,
            task_duration_ms: None,
            time_to_first_token_ms: None,
            last_agent_message: None,
        }),
        nodes,
        edges,
    })
}

/// Return the nearest external conversation referenced by agy's checkpoint
/// chain. Checkpoints later switch to the current conversation id, so the
/// last non-self reference is the direct parent and its step is the exact
/// branch anchor.
pub fn agy_lineage(path: &Path) -> Result<Option<AgyLineage>> {
    let session_id = conversation_id(path)?;
    let conn = open_readonly(path)?;
    let mut stmt = conn.prepare("SELECT data FROM parent_references ORDER BY idx")?;
    let rows = stmt.query_map([], |row| row.get::<_, Option<Vec<u8>>>(0))?;
    let mut lineage = None;
    for row in rows {
        let Some(data) = row? else {
            continue;
        };
        let Some((parent_session_id, fork_step)) = decode_parent_reference(&data) else {
            continue;
        };
        if parent_session_id != session_id {
            lineage = Some(AgyLineage {
                parent_session_id,
                fork_step,
            });
        }
    }
    Ok(lineage)
}

/// Read the user/assistant messages belonging to an indexed agy node.
pub fn read_agy_transcript(
    path: &Path,
    step_start: u64,
    step_end: u64,
) -> Result<Vec<TranscriptEvent>> {
    let session_id = conversation_id(path)?;
    let summary_path = summary_db_for(path)?;
    let conn = open_readonly(&summary_path)?;
    let mut messages = load_messages(&conn, &session_id)?;
    fill_missing_user_text(path, &mut messages).ok();
    messages.retain(|message| !message.text.trim().is_empty());
    let wanted_steps: HashSet<u64> = messages
        .iter()
        .filter(|message| message.step >= step_start && message.step < step_end)
        .map(|message| message.step)
        .collect();
    let timestamps = load_step_timestamps_for(path, &wanted_steps).unwrap_or_default();
    messages.retain(|message| message.step >= step_start && message.step < step_end);
    messages.sort_by_key(|message| (message.step, message.role));
    Ok(messages
        .into_iter()
        .map(|message| TranscriptEvent {
            kind: match message.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            }
            .into(),
            ts_ms: timestamps.get(&message.step).copied().unwrap_or(0),
            text: Some(message.text),
            raw_offset: message.step,
            ..Default::default()
        })
        .collect())
}

fn open_readonly(path: &Path) -> Result<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("opening agy sqlite at {}", path.display()))
}

fn conversation_id(path: &Path) -> Result<String> {
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .with_context(|| format!("agy conversation id missing from {}", path.display()))
}

fn summary_db_for(path: &Path) -> Result<PathBuf> {
    let root = path
        .parent()
        .and_then(Path::parent)
        .with_context(|| format!("unexpected agy path: {}", path.display()))?;
    Ok(root.join("conversation_summaries.db"))
}

fn load_summary(conn: &Connection, session_id: &str) -> Result<Option<AgySummary>> {
    conn.query_row(
        "SELECT title, step_count, last_modified_time, last_user_input_time, \
                workspace_uris, parent_conversation_id \
         FROM conversation_summaries WHERE conversation_id = ?1",
        [session_id],
        |row| {
            let last_modified: String = row.get(2)?;
            let last_user_input: String = row.get(3)?;
            Ok(AgySummary {
                title: row.get(0)?,
                step_count: row.get::<_, i64>(1)?.max(0) as u64,
                last_modified: parse_datetime(&last_modified),
                last_user_input: parse_datetime(&last_user_input),
                workspace_uris: row.get(4)?,
                parent_conversation_id: row.get(5)?,
            })
        },
    )
    .optional()
    .context("reading agy conversation summary")
}

fn load_messages(conn: &Connection, session_id: &str) -> Result<Vec<Message>> {
    let mut stmt = conn.prepare(
        "SELECT CAST(user_step_byte_offsets AS TEXT), user_body, \
                CAST(agent_step_byte_offsets AS TEXT), agent_body \
         FROM conversations_fts \
         WHERE conversation_id = ?1 AND chunk_index >= 0 \
         ORDER BY chunk_index",
    )?;
    let mut rows = stmt.query([session_id])?;
    let mut messages = Vec::new();
    while let Some(row) = rows.next()? {
        let user_offsets: Option<String> = row.get(0)?;
        let user_body: Option<String> = row.get(1)?;
        let agent_offsets: Option<String> = row.get(2)?;
        let agent_body: Option<String> = row.get(3)?;
        if let (Some(offsets), Some(body)) = (user_offsets, user_body) {
            split_messages(&mut messages, Role::User, &body, &offsets);
        }
        if let (Some(offsets), Some(body)) = (agent_offsets, agent_body) {
            split_messages(&mut messages, Role::Assistant, &body, &offsets);
        }
    }
    messages.sort_by_key(|message| (message.step, message.role));
    messages.dedup_by(|a, b| a.step == b.step && a.role == b.role && a.text == b.text);
    Ok(messages)
}

fn split_messages(out: &mut Vec<Message>, role: Role, body: &str, offsets_json: &str) {
    let Ok(offsets) = serde_json::from_str::<Vec<(u64, usize)>>(offsets_json) else {
        return;
    };
    for (idx, &(step, start)) in offsets.iter().enumerate() {
        let end = offsets
            .get(idx + 1)
            .map(|(_, offset)| *offset)
            .unwrap_or(body.len());
        if start > end
            || end > body.len()
            || !body.is_char_boundary(start)
            || !body.is_char_boundary(end)
        {
            continue;
        }
        let text = body[start..end].trim();
        if text.is_empty() && role != Role::User {
            continue;
        }
        out.push(Message {
            step,
            role,
            text: text.to_owned(),
            ts_ms: 0,
        });
    }
}

/// Copied history in a resumed agy conversation keeps user prompts in the
/// per-conversation step payload but intentionally leaves their FTS body
/// blank.  Recover only those missing prompts from protobuf string leaves;
/// non-empty FTS text remains the source of truth.
fn fill_missing_user_text(path: &Path, messages: &mut [Message]) -> Result<()> {
    let wanted: HashSet<u64> = messages
        .iter()
        .filter(|message| message.role == Role::User && message.text.trim().is_empty())
        .map(|message| message.step)
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let conn = open_readonly(path)?;
    let mut stmt =
        conn.prepare("SELECT idx, step_payload FROM steps WHERE step_type = 14 ORDER BY idx")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, Option<Vec<u8>>>(1)?))
    })?;
    let mut recovered = HashMap::new();
    for row in rows {
        let (idx, payload) = row?;
        let idx = idx.max(0) as u64;
        if !wanted.contains(&idx) {
            continue;
        }
        if let Some(text) = payload.as_deref().and_then(best_human_string) {
            recovered.insert(idx, text);
        }
    }
    for message in messages {
        if message.role == Role::User && message.text.trim().is_empty() {
            if let Some(text) = recovered.remove(&message.step) {
                message.text = text;
            }
        }
    }
    Ok(())
}

fn best_human_string(payload: &[u8]) -> Option<String> {
    let mut candidates = Vec::new();
    collect_string_leaves(payload, 0, &mut candidates);
    candidates
        .into_iter()
        .filter(|(_, candidate)| !looks_like_metadata(candidate))
        .max_by_key(|(depth, candidate)| {
            (
                *depth,
                candidate.chars().any(|c| !c.is_ascii()),
                candidate.chars().count(),
            )
        })
        .map(|(_, candidate)| candidate.to_owned())
}

fn collect_string_leaves<'a>(bytes: &'a [u8], depth: usize, out: &mut Vec<(usize, &'a str)>) {
    if depth > 8 {
        return;
    }
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(key) = read_varint(bytes, &mut pos) else {
            return;
        };
        let wire = key & 7;
        if wire != 2 {
            if skip_wire(bytes, &mut pos, wire).is_none() {
                return;
            }
            continue;
        }
        let Some(len) = read_varint(bytes, &mut pos).and_then(|len| usize::try_from(len).ok())
        else {
            return;
        };
        let Some(end) = pos.checked_add(len) else {
            return;
        };
        if end > bytes.len() {
            return;
        }
        let value = &bytes[pos..end];
        if let Ok(text) = std::str::from_utf8(value) {
            let text = text.trim();
            if !text.is_empty()
                && text
                    .chars()
                    .all(|c| !c.is_control() || c == '\n' || c == '\r' || c == '\t')
            {
                out.push((depth + 1, text));
            }
        }
        collect_string_leaves(value, depth + 1, out);
        pos = end;
    }
}

fn looks_like_metadata(value: &str) -> bool {
    let compact = value.trim();
    if matches!(compact, "sessionID" | "conversationID" | "trajectoryID") {
        return true;
    }
    if compact.strip_prefix("bot-").is_some_and(looks_like_uuid) || looks_like_uuid(compact) {
        return true;
    }
    if compact.len() >= 16 && compact.bytes().all(|b| b.is_ascii_hexdigit()) {
        return true;
    }
    compact
        .strip_prefix('-')
        .unwrap_or(compact)
        .bytes()
        .all(|b| b.is_ascii_digit())
}

fn looks_like_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(idx, byte)| match idx {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn build_turns(messages: Vec<Message>, step_count: u64) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for message in messages {
        match message.role {
            Role::User => {
                if let Some(previous) = turns.last_mut() {
                    previous.end_step = message.step;
                }
                turns.push(Turn {
                    end_step: step_count.max(message.step + 1),
                    user: message,
                    assistant: Vec::new(),
                });
            }
            Role::Assistant => {
                if let Some(turn) = turns.last_mut() {
                    turn.assistant.push(message);
                }
            }
        }
    }
    turns
}

fn load_step_timestamps(path: &Path) -> Result<HashMap<u64, i64>> {
    load_step_timestamps_for(path, &HashSet::new())
}

fn load_step_timestamps_for(path: &Path, wanted: &HashSet<u64>) -> Result<HashMap<u64, i64>> {
    let conn = open_readonly(path)?;
    let mut stmt = conn.prepare("SELECT idx, metadata FROM steps ORDER BY idx")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, Option<Vec<u8>>>(1)?))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (idx, metadata) = row?;
        let idx = idx.max(0) as u64;
        if !wanted.is_empty() && !wanted.contains(&idx) {
            continue;
        }
        if let Some(ts) = metadata.as_deref().and_then(protobuf_created_at_ms) {
            out.insert(idx, ts);
        }
    }
    Ok(out)
}

/// `steps.metadata` starts with a protobuf Timestamp in field 1.  Decode just
/// that stable prefix without depending on Antigravity's private protobuf
/// definitions.
fn protobuf_created_at_ms(bytes: &[u8]) -> Option<i64> {
    let mut pos = 0usize;
    while pos < bytes.len() {
        let key = read_varint(bytes, &mut pos)?;
        let field = key >> 3;
        let wire = key & 7;
        if field == 1 && wire == 2 {
            let len = read_varint(bytes, &mut pos)? as usize;
            let end = pos.checked_add(len)?;
            if end > bytes.len() {
                return None;
            }
            return decode_timestamp(&bytes[pos..end]);
        }
        skip_wire(bytes, &mut pos, wire)?;
    }
    None
}

fn decode_parent_reference(bytes: &[u8]) -> Option<(String, u64)> {
    let mut pos = 0usize;
    let mut fork_step = None;
    let mut parent_session_id = None;
    while pos < bytes.len() {
        let key = read_varint(bytes, &mut pos)?;
        let field = key >> 3;
        let wire = key & 7;
        match (field, wire) {
            (2, 0) => fork_step = Some(read_varint(bytes, &mut pos)?),
            (6, 2) => {
                let len = read_varint(bytes, &mut pos)? as usize;
                let end = pos.checked_add(len)?;
                let value = std::str::from_utf8(bytes.get(pos..end)?).ok()?;
                parent_session_id = Some(value.to_owned());
                pos = end;
            }
            (_, wire) => skip_wire(bytes, &mut pos, wire)?,
        }
    }
    Some((parent_session_id?, fork_step?))
}

fn decode_timestamp(bytes: &[u8]) -> Option<i64> {
    let mut pos = 0usize;
    let mut seconds = None;
    let mut nanos = 0u64;
    while pos < bytes.len() {
        let key = read_varint(bytes, &mut pos)?;
        match (key >> 3, key & 7) {
            (1, 0) => seconds = Some(read_varint(bytes, &mut pos)?),
            (2, 0) => nanos = read_varint(bytes, &mut pos)?,
            (_, wire) => skip_wire(bytes, &mut pos, wire)?,
        }
    }
    let millis = seconds?.checked_mul(1000)?.checked_add(nanos / 1_000_000)?;
    i64::try_from(millis).ok()
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*pos)?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn skip_wire(bytes: &[u8], pos: &mut usize, wire: u64) -> Option<()> {
    match wire {
        0 => {
            read_varint(bytes, pos)?;
        }
        1 => *pos = pos.checked_add(8)?,
        2 => {
            let len = read_varint(bytes, pos)? as usize;
            *pos = pos.checked_add(len)?;
        }
        5 => *pos = pos.checked_add(4)?,
        _ => return None,
    }
    (*pos <= bytes.len()).then_some(())
}

fn first_workspace_path(json: &str) -> Option<String> {
    let uri = serde_json::from_str::<Vec<String>>(json)
        .ok()?
        .into_iter()
        .next()?;
    let path = uri.strip_prefix("file://").unwrap_or(&uri);
    Some(percent_decode(path))
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_datetime(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

fn nonzero(value: i64) -> Option<i64> {
    (value > 0).then_some(value)
}

fn nonempty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::{
        best_human_string, build_turns, decode_parent_reference, decode_timestamp, percent_decode,
        split_messages, Message, Role,
    };

    #[test]
    fn splits_offset_indexed_messages_and_drops_empty_updates() {
        let mut out = Vec::new();
        split_messages(
            &mut out,
            Role::Assistant,
            "\nfirst\n\nsecond",
            "[[1,0],[2,1],[3,7],[4,8]]",
        );
        assert_eq!(
            out.iter()
                .map(|m| (m.step, m.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(2, "first"), (4, "second")]
        );
    }

    #[test]
    fn turn_ranges_end_at_the_next_user_step() {
        let messages = vec![
            Message {
                step: 2,
                role: Role::User,
                text: "u1".into(),
                ts_ms: 0,
            },
            Message {
                step: 5,
                role: Role::Assistant,
                text: "a1".into(),
                ts_ms: 0,
            },
            Message {
                step: 9,
                role: Role::User,
                text: "u2".into(),
                ts_ms: 0,
            },
        ];
        let turns = build_turns(messages, 12);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].end_step, 9);
        assert_eq!(turns[1].end_step, 12);
    }

    #[test]
    fn decodes_protobuf_timestamp_body() {
        // seconds=1_700_000_000, nanos=123_000_000
        let body = [
            0x08, 0x80, 0xe2, 0xcf, 0xaa, 0x06, 0x10, 0xc0, 0xa9, 0xd3, 0x3a,
        ];
        assert_eq!(decode_timestamp(&body), Some(1_700_000_000_123));
    }

    #[test]
    fn decodes_file_uri_path() {
        assert_eq!(percent_decode("/tmp/a%20b"), "/tmp/a b");
    }

    #[test]
    fn selects_prompt_instead_of_protobuf_ids() {
        let uuid = b"985ff006-b19c-4ca1-a7fc-72742bcfec27";
        let prompt = "履歴を見せて".as_bytes();
        let mut payload = vec![0x0a, uuid.len() as u8];
        payload.extend_from_slice(uuid);
        payload.extend_from_slice(&[0x1a, prompt.len() as u8]);
        payload.extend_from_slice(prompt);
        assert_eq!(best_human_string(&payload).as_deref(), Some("履歴を見せて"));
    }

    #[test]
    fn decodes_agy_parent_reference() {
        let parent = b"b5359769-36c8-44ba-9b92-d4d35ab05f43";
        let mut payload = vec![0x10, 0xd7, 0x0f, 0x32, parent.len() as u8];
        payload.extend_from_slice(parent);
        assert_eq!(
            decode_parent_reference(&payload),
            Some(("b5359769-36c8-44ba-9b92-d4d35ab05f43".into(), 2007,))
        );
    }
}
