use crate::common::{
    append_capped, stream_jsonl_lines, truncate, ts_ms, SEARCHABLE_CAP, TITLE_LEN,
    USER_PROMPT_CAP,
};
use agent_arboretum_core::{
    Edge, EdgeKind, Node, NodeId, NodeKind, Provider, SessionMeta, TokenUsage, ToolSummary,
};
use anyhow::Result;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::path::Path;

#[derive(Debug, Default)]
pub struct CodexParseOutput {
    pub session: Option<SessionMeta>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub last_offset: u64,
    pub lines_seen: u64,
    pub node_count: u64,
}

/// Parse a Codex rollout JSONL file starting at `start_offset`.
/// Streaming: each line is read individually, never buffering more than one line.
pub fn parse_codex_file(path: &Path, start_offset: u64) -> Result<CodexParseOutput> {
    let file_path = path.to_string_lossy().into_owned();
    let mut state = TurnState::new(file_path);
    let last_offset = stream_jsonl_lines(path, start_offset, |line_start, line_end, slice| {
        state.lines_seen += 1;
        // Discriminator-only decode; we re-touch the payload via specialized
        // structs lazily so we never build a full serde_json::Value tree.
        let ev: RawEvent<'_> = match serde_json::from_slice(slice) {
            Ok(v) => v,
            Err(_) => return,
        };
        state.feed(ev, line_start, line_end);
    })?;
    state.finalize();

    Ok(CodexParseOutput {
        session: state.session,
        nodes: state.nodes,
        edges: state.edges,
        last_offset,
        lines_seen: state.lines_seen,
        node_count: state.node_count,
    })
}

#[derive(Debug, Deserialize)]
struct RawEvent<'a> {
    #[serde(default, borrow)]
    timestamp: Option<&'a str>,
    #[serde(rename = "type", borrow)]
    ty: &'a str,
    #[serde(default, borrow)]
    payload: Option<&'a RawValue>,
}

#[derive(Debug, Deserialize)]
struct PayloadHead<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<&'a str>,
    #[serde(default, borrow)]
    role: Option<&'a str>,
    #[serde(default, borrow)]
    name: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct SessionMetaPayload<'a> {
    #[serde(default, borrow)]
    id: Option<&'a str>,
    #[serde(default, borrow)]
    cwd: Option<&'a str>,
    #[serde(default, borrow)]
    forked_from_id: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct TurnContextPayload<'a> {
    #[serde(default, borrow)]
    cwd: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct RolledBackPayload {
    #[serde(default)]
    num_turns: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct TokenCountPayload {
    #[serde(default)]
    info: Option<TokenCountInfo>,
}

#[derive(Debug, Deserialize)]
struct TokenCountInfo {
    #[serde(default)]
    last_token_usage: Option<TokenUsageRaw>,
    #[serde(default)]
    model_context_window: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
struct TokenUsageRaw {
    #[serde(default)]
    input_tokens: u32,
    #[serde(default)]
    cached_input_tokens: u32,
    #[serde(default)]
    output_tokens: u32,
}

#[derive(Debug, Deserialize)]
struct MessageWithText {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResponseMessagePayload<'a> {
    #[serde(default, borrow)]
    content: Vec<ContentItem<'a>>,
}
#[derive(Debug, Deserialize)]
struct ContentItem<'a> {
    #[serde(default, borrow)]
    text: Option<&'a str>,
}

struct TurnState {
    file_path: String,
    session: Option<SessionMeta>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    lines_seen: u64,
    node_count: u64,

    cur_seq: u32,
    cur: Option<TurnBuilder>,
    pending_user_prompt: Option<String>,
    last_parent: Option<NodeId>,
    next_edge_kind: EdgeKind,
    /// Only contains real `Turn` nodes, in emission order. Used by
    /// `thread_rolled_back` to rewind `last_parent` by `num_turns` so the next
    /// user turn branches off the rolled-back-to ancestor.
    turn_chain: Vec<NodeId>,
}

struct TurnBuilder {
    seq: u32,
    kind: NodeKind,
    started_at: i64,
    ended_at: i64,
    byte_start: u64,
    byte_end: u64,
    user_prompt: Option<String>,
    searchable_text: String,
    tool_summary: ToolSummary,
    interrupted: bool,
    /// Latest token_count seen during this turn (the closest to turn end wins).
    token_usage: Option<TokenUsage>,
}

impl TurnState {
    fn new(file_path: String) -> Self {
        Self {
            file_path,
            session: None,
            nodes: Vec::new(),
            edges: Vec::new(),
            lines_seen: 0,
            node_count: 0,
            cur_seq: 0,
            cur: None,
            pending_user_prompt: None,
            last_parent: None,
            next_edge_kind: EdgeKind::Sequential,
            turn_chain: Vec::new(),
        }
    }

    fn payload_type(payload: &RawValue) -> Option<String> {
        let head: PayloadHead<'_> = serde_json::from_str(payload.get()).ok()?;
        head.ty.map(str::to_string)
    }

    fn feed(&mut self, ev: RawEvent<'_>, line_start: u64, line_end: u64) {
        let ts = ts_ms(ev.timestamp);
        let Some(payload) = ev.payload else { return };
        match ev.ty {
            "session_meta" => self.on_session_meta(payload, ts),
            "turn_context" => self.on_turn_context(payload),
            "response_item" => self.on_response_item(payload, ts, line_end),
            "event_msg" => self.on_event_msg(payload, ts, line_start, line_end),
            "compacted" => self.on_compacted(payload, ts, line_start, line_end),
            _ => {}
        }
    }

    fn on_session_meta(&mut self, payload: &RawValue, ts: i64) {
        // Codex fork rollouts inline the parent session's history under a
        // second session_meta header further down the file. We treat the
        // *first* session_meta we see as canonical — every turn in this file
        // gets attributed to that session (this matches how the user opened
        // the file: as the forked session) and the parent is reachable via
        // the fork edge derived from `forked_from_id`.
        if self.session.is_some() {
            return;
        }
        let Ok(p): Result<SessionMetaPayload<'_>, _> = serde_json::from_str(payload.get()) else {
            return;
        };
        let Some(id) = p.id.filter(|s| !s.is_empty()) else {
            return;
        };
        let first_ts = if ts != 0 { Some(ts) } else { None };
        self.session = Some(SessionMeta {
            session_id: id.to_string(),
            provider: Provider::Codex,
            file_path: self.file_path.clone(),
            cwd: p.cwd.map(str::to_string),
            forked_from_session: p.forked_from_id.map(str::to_string),
            ai_title: None,
            last_prompt: None,
            first_ts,
            last_ts: first_ts,
        });
    }

    fn on_turn_context(&mut self, payload: &RawValue) {
        // turn_context can carry cwd updates mid-session.
        let Ok(p): Result<TurnContextPayload<'_>, _> = serde_json::from_str(payload.get()) else {
            return;
        };
        if let (Some(s), Some(cwd)) = (self.session.as_mut(), p.cwd) {
            s.cwd = Some(cwd.to_string());
        }
    }

    fn on_response_item(&mut self, payload: &RawValue, ts: i64, line_end: u64) {
        let Some(head): Option<PayloadHead<'_>> = serde_json::from_str(payload.get()).ok() else {
            return;
        };
        match head.ty.unwrap_or("") {
            "message" => {
                if head.role == Some("user") {
                    let Ok(msg): Result<ResponseMessagePayload<'_>, _> =
                        serde_json::from_str(payload.get())
                    else {
                        return;
                    };
                    let text = concat_text(&msg.content);
                    if text.is_empty() || text.trim_start().starts_with("<environment_context>") {
                        return;
                    }
                    self.pending_user_prompt = Some(truncate(&text, USER_PROMPT_CAP));
                }
                // assistant role is skipped; agent_message is canonical.
            }
            "function_call" => {
                let name = head.name.unwrap_or("function_call");
                self.bump_tool(name, ts, line_end);
            }
            "custom_tool_call" => {
                let name = head.name.unwrap_or("custom_tool");
                self.bump_tool(name, ts, line_end);
            }
            "web_search_call" => {
                self.bump_tool("web_search", ts, line_end);
            }
            "reasoning" => {
                if let Some(b) = self.cur.as_mut() {
                    b.byte_end = line_end;
                    if ts != 0 {
                        b.ended_at = ts;
                    }
                }
            }
            _ => {
                if let Some(b) = self.cur.as_mut() {
                    b.byte_end = line_end;
                }
            }
        }
    }

    fn on_event_msg(&mut self, payload: &RawValue, ts: i64, line_start: u64, line_end: u64) {
        let Some(pt) = Self::payload_type(payload) else {
            return;
        };
        match pt.as_str() {
            "user_message" => {
                let msg: Option<String> = serde_json::from_str::<MessageWithText>(payload.get())
                    .ok()
                    .and_then(|m| m.message)
                    .or_else(|| self.pending_user_prompt.take());
                self.flush_turn();
                self.start_turn(NodeKind::Turn, ts, line_start, line_end, msg.clone());
                self.pending_user_prompt = None;
                if let (Some(b), Some(s)) = (self.cur.as_mut(), msg.as_deref()) {
                    append_capped(&mut b.searchable_text, s, SEARCHABLE_CAP);
                }
            }
            "agent_message" => {
                if let Some(b) = self.cur.as_mut() {
                    if let Ok(m) = serde_json::from_str::<MessageWithText>(payload.get()) {
                        if let Some(s) = m.message.as_deref() {
                            append_capped(&mut b.searchable_text, s, SEARCHABLE_CAP);
                        }
                    }
                    if ts != 0 {
                        b.ended_at = ts;
                    }
                    b.byte_end = line_end;
                }
            }
            "turn_aborted" => {
                if let Some(b) = self.cur.as_mut() {
                    b.interrupted = true;
                    if ts != 0 {
                        b.ended_at = ts;
                    }
                    b.byte_end = line_end;
                }
            }
            "token_count" => {
                self.on_token_count(payload);
                if let Some(b) = self.cur.as_mut() {
                    if ts != 0 {
                        b.ended_at = ts;
                    }
                    b.byte_end = line_end;
                }
            }
            "task_complete" | "agent_reasoning" | "exec_command_end"
            | "patch_apply_end" | "web_search_end" | "mcp_tool_call_end"
            | "view_image_tool_call" | "error" => {
                if let Some(b) = self.cur.as_mut() {
                    if ts != 0 {
                        b.ended_at = ts;
                    }
                    b.byte_end = line_end;
                }
            }
            "thread_rolled_back" => {
                // Flush whatever turn is in progress, then emit a RollbackMarker
                // pinned to the dead tip (current last_parent). After emitting
                // the marker we rewind `last_parent` by `num_turns` real Turn
                // nodes so the *next* user_message turn forks off the
                // rolled-back-to ancestor — that's what makes the rollback
                // visible as a branch in the graph rather than a chain.
                let num_turns = serde_json::from_str::<RolledBackPayload>(payload.get())
                    .ok()
                    .and_then(|p| p.num_turns)
                    .unwrap_or(0);
                self.flush_turn();
                let id = self.next_node_id();
                let node = Node {
                    id,
                    provider: Provider::Codex,
                    session_id: self.require_session_id(),
                    seq: self.cur_seq,
                    parent: self.last_parent.clone(),
                    kind: NodeKind::RollbackMarker,
                    title: format!("rollback ×{num_turns}"),
                    // Stash the count here so `get_rollback` can read it back
                    // without re-parsing the JSONL.
                    user_prompt: Some(num_turns.to_string()),
                    started_at: ts,
                    ended_at: ts,
                    cwd: self.session.as_ref().and_then(|s| s.cwd.clone()),
                    is_sidechain: false,
                    interrupted: false,
                    is_live: false,
                    file_path: self.file_path.clone(),
                    byte_start: line_start,
                    byte_end: line_end,
                    tool_summary: ToolSummary::default(),
                    token_usage: None,
                    searchable_text: String::new(),
                };
                self.emit_node(node);
                for _ in 0..num_turns as usize {
                    self.turn_chain.pop();
                }
                self.last_parent = self.turn_chain.last().cloned();
            }
            "context_compacted" => {
                // Dedup with the top-level `compacted` event; the latter carries
                // replacement_history and is canonical, so we ignore this one.
            }
            _ => {
                if let Some(b) = self.cur.as_mut() {
                    b.byte_end = line_end;
                }
            }
        }
    }

    /// Codex emits `token_count` events repeatedly through a turn. `info` may
    /// be null (early events); when present we take `last_token_usage` for the
    /// per-turn split and `total_token_usage.total_tokens` for the cumulative
    /// context fill. The last non-null event in the turn wins.
    fn on_token_count(&mut self, payload: &RawValue) {
        let Ok(p) = serde_json::from_str::<TokenCountPayload>(payload.get()) else {
            return;
        };
        let Some(info) = p.info else { return };
        let Some(b) = self.cur.as_mut() else { return };
        // `last_token_usage` is the most recent API call's usage; its
        // `input_tokens` is the full prompt that call sent (cached + fresh).
        // `total_token_usage` is cumulative over the whole session (a billing
        // sum) and would blow past the window after a few turns, so it's wrong
        // for a context-fill gauge. `output_tokens` already includes reasoning
        // tokens (total = input + output), so context at *turn end* —
        // matching Codex's own "X used" figure — is `input + output`.
        let last = info.last_token_usage.unwrap_or_default();
        b.token_usage = Some(TokenUsage {
            input: last.input_tokens.saturating_sub(last.cached_input_tokens),
            cached: last.cached_input_tokens,
            output: last.output_tokens,
            context_used: last.input_tokens + last.output_tokens,
            context_window: info.model_context_window.unwrap_or(0),
        });
    }

    fn on_compacted(&mut self, payload: &RawValue, ts: i64, line_start: u64, line_end: u64) {
        self.flush_turn();
        let summary: String = serde_json::from_str::<MessageWithText>(payload.get())
            .ok()
            .and_then(|m| m.message)
            .unwrap_or_default();
        let title = if summary.is_empty() {
            "compact".to_string()
        } else {
            format!("compact: {}", truncate(&summary, TITLE_LEN))
        };
        let id = self.next_node_id();
        let node = Node {
            id,
            provider: Provider::Codex,
            session_id: self.require_session_id(),
            seq: self.cur_seq,
            parent: self.last_parent.clone(),
            kind: NodeKind::CompactBoundary,
            title,
            user_prompt: Some(truncate(&summary, USER_PROMPT_CAP)),
            started_at: ts,
            ended_at: ts,
            cwd: self.session.as_ref().and_then(|s| s.cwd.clone()),
            is_sidechain: false,
            interrupted: false,
            is_live: false,
            file_path: self.file_path.clone(),
            byte_start: line_start,
            byte_end: line_end,
            tool_summary: ToolSummary::default(),
            token_usage: None,
            searchable_text: truncate(&summary, SEARCHABLE_CAP),
        };
        self.emit_node(node);
        // Subsequent turn attaches to this CompactBoundary via a CompactContinuation edge.
        self.next_edge_kind = EdgeKind::CompactContinuation;
    }

    fn start_turn(
        &mut self,
        kind: NodeKind,
        ts: i64,
        line_start: u64,
        line_end: u64,
        user_prompt: Option<String>,
    ) {
        self.cur = Some(TurnBuilder {
            seq: self.cur_seq,
            kind,
            started_at: ts,
            ended_at: ts,
            byte_start: line_start,
            byte_end: line_end,
            user_prompt,
            searchable_text: String::new(),
            tool_summary: ToolSummary::default(),
            interrupted: false,
            token_usage: None,
        });
    }

    fn bump_tool(&mut self, name: &str, ts: i64, line_end: u64) {
        if let Some(b) = self.cur.as_mut() {
            b.tool_summary.bump(name);
            if ts != 0 {
                b.ended_at = ts;
            }
            b.byte_end = line_end;
        }
    }

    fn flush_turn(&mut self) {
        let Some(b) = self.cur.take() else {
            return;
        };
        let session_id = self.require_session_id();
        let title = b
            .user_prompt
            .as_deref()
            .map(|s| truncate(s, TITLE_LEN))
            .unwrap_or_else(|| format!("turn {}", b.seq));
        let id = NodeId::new(Provider::Codex, &session_id, b.seq);
        let node = Node {
            id,
            provider: Provider::Codex,
            session_id: session_id.clone(),
            seq: b.seq,
            parent: self.last_parent.clone(),
            kind: b.kind,
            title,
            user_prompt: b.user_prompt,
            started_at: b.started_at,
            ended_at: b.ended_at,
            cwd: self.session.as_ref().and_then(|s| s.cwd.clone()),
            is_sidechain: false,
            interrupted: b.interrupted,
            is_live: false,
            file_path: self.file_path.clone(),
            byte_start: b.byte_start,
            byte_end: b.byte_end,
            tool_summary: b.tool_summary,
            token_usage: b.token_usage,
            searchable_text: b.searchable_text,
        };
        self.emit_node(node);
        self.node_count += 1;
    }

    fn emit_node(&mut self, node: Node) {
        let id = node.id.clone();
        let started_at = node.started_at;
        if let Some(parent) = self.last_parent.clone() {
            self.edges.push(Edge {
                from: parent,
                to: id.clone(),
                kind: self.next_edge_kind,
                metadata: serde_json::Value::Null,
            });
        }
        self.next_edge_kind = EdgeKind::Sequential;
        if matches!(node.kind, NodeKind::Turn) {
            self.turn_chain.push(id.clone());
        }
        self.last_parent = Some(id);
        self.cur_seq = self.cur_seq.saturating_add(1);
        if let Some(s) = self.session.as_mut() {
            if let Some(prev) = s.last_ts {
                s.last_ts = Some(prev.max(started_at));
            } else if started_at != 0 {
                s.last_ts = Some(started_at);
            }
            if started_at != 0
                && (s.first_ts.is_none() || s.first_ts.is_some_and(|t| started_at < t))
            {
                s.first_ts = Some(started_at);
            }
        }
        self.nodes.push(node);
    }

    fn next_node_id(&self) -> NodeId {
        NodeId::new(
            Provider::Codex,
            &self.require_session_id(),
            self.cur_seq,
        )
    }

    fn require_session_id(&self) -> String {
        self.session
            .as_ref()
            .map(|s| s.session_id.clone())
            .unwrap_or_else(|| "unknown".into())
    }

    fn finalize(&mut self) {
        self.flush_turn();
        // The chronologically-last *Turn* (not Compact / Rollback marker) is
        // the active tip that the CLI's `codex resume` will land on. Mark it
        // so the UI can distinguish live tips from dead leaves.
        if let Some(n) = self
            .nodes
            .iter_mut()
            .rev()
            .find(|n| matches!(n.kind, NodeKind::Turn))
        {
            n.is_live = true;
        }
        // Promote first turn's user_prompt as the session's last_prompt if missing.
        if let Some(s) = self.session.as_mut() {
            if s.last_prompt.is_none() {
                if let Some(n) = self.nodes.iter().rev().find(|n| n.user_prompt.is_some()) {
                    s.last_prompt = n.user_prompt.clone();
                }
            }
        }
    }
}

fn concat_text(items: &[ContentItem<'_>]) -> String {
    let mut out = String::new();
    for item in items {
        if let Some(t) = item.text {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(t);
        }
    }
    out
}
