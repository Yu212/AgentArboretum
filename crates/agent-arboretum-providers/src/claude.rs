use crate::common::{
    append_capped, stream_jsonl_lines, truncate, ts_ms, SEARCHABLE_CAP, TITLE_LEN, USER_PROMPT_CAP,
};
use agent_arboretum_core::{
    Edge, EdgeKind, Node, NodeId, NodeKind, Provider, SessionMeta, TokenUsage, ToolSummary,
};
use anyhow::Result;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::path::Path;

/// Result of parsing a single Claude JSONL file. `pending_edges` are
/// cross-file fork/parent references that the post-parse resolver will turn
/// into real edges once every file has been indexed.
#[derive(Debug, Default)]
pub struct ClaudeParseOutput {
    pub session: Option<SessionMeta>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub pending_edges: Vec<PendingEdge>,
    /// (uuid, node_id) — every uuid seen in this file mapped to its turn.
    pub uuid_index: Vec<(String, NodeId)>,
    pub last_offset: u64,
    pub lines_seen: u64,
    pub node_count: u64,
}

#[derive(Debug, Clone)]
pub struct PendingEdge {
    /// The new turn whose parent we have not yet resolved.
    pub to_node: NodeId,
    /// The uuid of the line that should be the parent. We look it up in the
    /// global uuid_index after every file is parsed.
    pub from_uuid: String,
    pub kind: EdgeKind,
}

pub fn parse_claude_file(path: &Path, start_offset: u64) -> Result<ClaudeParseOutput> {
    let file_path = path.to_string_lossy().into_owned();
    let mut state = ClaudeState::new(file_path);
    let last_offset = stream_jsonl_lines(path, start_offset, |line_start, line_end, slice| {
        state.lines_seen += 1;
        let ev: ClaudeRawEvent<'_> = match serde_json::from_slice(slice) {
            Ok(v) => v,
            Err(_) => return,
        };
        state.feed(ev, line_start, line_end);
    })?;
    state.finalize();

    Ok(ClaudeParseOutput {
        session: state.session,
        nodes: state.nodes,
        edges: state.edges,
        pending_edges: state.pending_edges,
        uuid_index: state.uuid_index,
        last_offset,
        lines_seen: state.lines_seen,
        node_count: state.node_count,
    })
}

#[derive(Debug, Deserialize)]
struct ClaudeRawEvent<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<&'a str>,
    #[serde(default, borrow)]
    uuid: Option<&'a str>,
    #[serde(default, rename = "parentUuid", borrow)]
    parent_uuid: Option<&'a str>,
    #[serde(default, rename = "sessionId", borrow)]
    session_id: Option<&'a str>,
    #[serde(default, borrow)]
    cwd: Option<&'a str>,
    #[serde(default, borrow)]
    timestamp: Option<&'a str>,
    #[serde(default, rename = "isSidechain")]
    is_sidechain: bool,
    #[serde(default, rename = "isCompactSummary")]
    is_compact_summary: bool,
    #[serde(default, borrow)]
    message: Option<&'a RawValue>,
    #[serde(default, rename = "forkedFrom", borrow)]
    forked_from: Option<&'a RawValue>,
    #[serde(default, rename = "sourceToolAssistantUUID", borrow)]
    source_tool_assistant_uuid: Option<&'a str>,
    /// `toolUseResult.interrupted: true` rides on user lines that report a
    /// cancelled tool call (user hit Esc).
    #[serde(default, rename = "toolUseResult", borrow)]
    tool_use_result: Option<&'a RawValue>,
    // Session-level metadata rows:
    #[serde(default, rename = "lastPrompt", borrow)]
    last_prompt: Option<&'a str>,
    #[serde(default, rename = "customTitle", borrow)]
    custom_title: Option<&'a str>,
    #[serde(default, rename = "aiTitle", borrow)]
    ai_title: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct ToolUseResultPeek {
    #[serde(default)]
    interrupted: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct ForkedFromPayload<'a> {
    #[serde(default, rename = "sessionId", borrow)]
    session_id: Option<&'a str>,
    #[serde(default, rename = "messageUuid", borrow)]
    message_uuid: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct MessageRaw<'a> {
    #[serde(default, borrow)]
    content: Option<&'a RawValue>,
}

#[derive(Debug, Deserialize)]
struct ContentItem<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Option<&'a str>,
    #[serde(default, borrow)]
    text: Option<&'a str>,
    #[serde(default, borrow)]
    name: Option<&'a str>,
}

/// Content shape used only by the search-text collector path.
#[derive(Debug, Deserialize)]
struct ContentItemFull {
    #[serde(rename = "type", default)]
    ty: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

/// Assistant message shape for pulling out `model` + `usage`.
#[derive(Debug, Deserialize)]
struct MessageMeta {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    usage: Option<UsageRaw>,
}

#[derive(Debug, Default, Deserialize)]
struct UsageRaw {
    #[serde(default)]
    input_tokens: u32,
    #[serde(default)]
    cache_creation_input_tokens: u32,
    #[serde(default)]
    cache_read_input_tokens: u32,
    #[serde(default)]
    output_tokens: u32,
}

struct ClaudeState {
    file_path: String,
    session: Option<SessionMeta>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    pending_edges: Vec<PendingEdge>,
    uuid_index: Vec<(String, NodeId)>,
    lines_seen: u64,
    node_count: u64,

    cur_seq: u32,
    cur: Option<TurnBuilder>,
    last_main_parent: Option<NodeId>,
    /// uuid → node_id for everything seen in this file. Used to attach
    /// later assistant/tool_result lines to the right turn within the same
    /// file.
    uuid_to_turn: HashMap<String, NodeId>,
    /// Set once we see any `forkedFrom`-tagged (copied) line. The first real
    /// turn after the copies is the fork's branch-off point, so its parent
    /// edge must be a `Fork` rather than a plain `Sequential` continuation.
    is_fork_file: bool,
}

struct TurnBuilder {
    node_id: NodeId,
    seq: u32,
    kind: NodeKind,
    started_at: i64,
    ended_at: i64,
    byte_start: u64,
    byte_end: u64,
    user_prompt: Option<String>,
    searchable_text: String,
    tool_summary: ToolSummary,
    cwd: Option<String>,
    model: Option<String>,
    is_sidechain: bool,
    interrupted: bool,
    primary_uuid: String,
    /// Parent picked from `parent_uuid` resolution. Authoritative for the
    /// node's `parent_id` column; ignores `last_main_parent` so rewind /
    /// sibling user turns don't get glued into a fake chain.
    resolved_parent: Option<NodeId>,
    /// Accumulated token usage from this turn's assistant message(s).
    token_usage: Option<TokenUsage>,
}

impl ClaudeState {
    fn new(file_path: String) -> Self {
        Self {
            file_path,
            session: None,
            nodes: Vec::new(),
            edges: Vec::new(),
            pending_edges: Vec::new(),
            uuid_index: Vec::new(),
            lines_seen: 0,
            node_count: 0,
            cur_seq: 0,
            cur: None,
            last_main_parent: None,
            uuid_to_turn: HashMap::new(),
            is_fork_file: false,
        }
    }

    fn ensure_session(&mut self, ev: &ClaudeRawEvent<'_>, ts: i64) {
        let Some(sid) = ev.session_id.filter(|s| !s.is_empty()) else {
            return;
        };
        let s = self.session.get_or_insert_with(|| SessionMeta {
            session_id: sid.to_string(),
            provider: Provider::Claude,
            file_path: self.file_path.clone(),
            cwd: ev.cwd.map(str::to_string),
            forked_from_session: None,
            ai_title: None,
            last_prompt: None,
            first_ts: if ts != 0 { Some(ts) } else { None },
            last_ts: if ts != 0 { Some(ts) } else { None },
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
        });
        if s.cwd.is_none() {
            s.cwd = ev.cwd.map(str::to_string);
        }
        if ts != 0 {
            s.first_ts = Some(s.first_ts.map_or(ts, |t| t.min(ts)));
            s.last_ts = Some(s.last_ts.map_or(ts, |t| t.max(ts)));
        }
    }

    fn feed(&mut self, ev: ClaudeRawEvent<'_>, line_start: u64, line_end: u64) {
        let ts = ts_ms(ev.timestamp);
        self.ensure_session(&ev, ts);

        let ty = ev.ty.unwrap_or("");
        let maybe_uuid = ev.uuid.map(str::to_string);
        // A line tagged with `forkedFrom` is a *copy* of a message in the
        // parent session — its uuid identifies the parent's node, not this
        // one. Re-registering it under this session would silently steal the
        // uuid from the parent's `uuid_index` row and break cross-file
        // parent/fork edges. Skip uuid recording for those lines on every
        // path (both the trailing `record_uuid` here and the per-turn
        // bookkeeping inside `on_user`).
        let is_fork_copy = ev.forked_from.is_some();

        match ty {
            "user" => self.on_user(ev, ts, line_start, line_end, is_fork_copy),
            "assistant" => self.on_assistant(ev, ts, line_end, is_fork_copy),
            "system" | "attachment" => self.attach_to_current(ts, line_end),
            "file-history-snapshot"
            | "queue-operation"
            | "permission-mode"
            | "progress"
            | "agent-name" => {
                // no-op for graph; we don't even index uuid for these.
                return;
            }
            "custom-title" => {
                if let (Some(s), Some(t)) = (self.session.as_mut(), ev.custom_title) {
                    s.ai_title.get_or_insert_with(|| t.to_string());
                }
                return;
            }
            "ai-title" => {
                if let (Some(s), Some(t)) = (self.session.as_mut(), ev.ai_title) {
                    s.ai_title = Some(t.to_string());
                }
                return;
            }
            "last-prompt" => {
                if let (Some(s), Some(t)) = (self.session.as_mut(), ev.last_prompt) {
                    s.last_prompt = Some(t.to_string());
                }
                return;
            }
            _ => self.attach_to_current(ts, line_end),
        }

        if let Some(uuid) = maybe_uuid {
            self.record_uuid(uuid, is_fork_copy);
        }
    }

    /// Two-store split: `uuid_to_turn` is the intra-file lookup that lets a
    /// later line in *this* file find its parent turn — we always populate it,
    /// even for fork-copies, otherwise new lines added after a fork point
    /// can't resolve their parent_uuid and end up disconnected. `uuid_index`
    /// is the cross-file table SQLite stores; for fork-copies it would
    /// clobber the parent session's mapping, so we skip it there.
    fn record_uuid(&mut self, uuid: String, is_fork_copy: bool) {
        let target = self
            .cur
            .as_ref()
            .map(|b| b.node_id.clone())
            .or_else(|| self.last_main_parent.clone());
        if let Some(node_id) = target {
            self.uuid_to_turn.insert(uuid.clone(), node_id.clone());
            if !is_fork_copy {
                self.uuid_index.push((uuid, node_id));
            }
        }
    }

    fn attach_to_current(&mut self, ts: i64, line_end: u64) {
        if let Some(b) = self.cur.as_mut() {
            if ts != 0 {
                b.ended_at = ts;
            }
            b.byte_end = line_end;
        }
    }

    fn message_content_kind(msg: Option<&RawValue>) -> (ContentKind, Option<String>, ToolSummary) {
        let mut summary = ToolSummary::default();
        let Some(raw) = msg else {
            return (ContentKind::Empty, None, summary);
        };
        let Ok(MessageRaw { content }) = serde_json::from_str::<MessageRaw<'_>>(raw.get()) else {
            return (ContentKind::Empty, None, summary);
        };
        let Some(content) = content else {
            return (ContentKind::Empty, None, summary);
        };
        // Try the easy case first: string content.
        if let Ok(s) = serde_json::from_str::<String>(content.get()) {
            return (ContentKind::Text, Some(s), summary);
        }
        // Array of content items.
        let Ok(items) = serde_json::from_str::<Vec<ContentItem<'_>>>(content.get()) else {
            return (ContentKind::Empty, None, summary);
        };
        let mut has_tool_result = false;
        let mut has_user_input = false;
        let mut has_thinking = false;
        let mut text_buf = String::new();
        for item in &items {
            match item.ty.unwrap_or("") {
                "tool_result" => has_tool_result = true,
                "text" => {
                    has_user_input = true;
                    if let Some(t) = item.text {
                        if !text_buf.is_empty() {
                            text_buf.push('\n');
                        }
                        text_buf.push_str(t);
                    }
                }
                "image" => has_user_input = true,
                "tool_use" => {
                    summary.bump(item.name.unwrap_or("tool_use"));
                }
                "thinking" => has_thinking = true,
                _ => {}
            }
        }
        // Classify the user-message shape:
        //   - tool_result only          → tool-result continuation of the
        //                                  current assistant turn
        //   - text present               → real new user turn
        //   - image only (no text)       → ALSO tool-result continuation
        //                                  (e.g. PDF pages Claude returns
        //                                  inline alongside a Read result —
        //                                  it isn't a new user prompt)
        //   - nothing meaningful         → Empty
        let kind = if has_tool_result && !has_user_input {
            ContentKind::ToolResult
        } else if !text_buf.is_empty() {
            ContentKind::Text
        } else if has_user_input {
            ContentKind::ToolResult
        } else if has_thinking || summary.total() > 0 {
            ContentKind::Text
        } else {
            ContentKind::Empty
        };
        let text = if text_buf.is_empty() {
            None
        } else {
            Some(text_buf)
        };
        (kind, text, summary)
    }

    fn on_user(
        &mut self,
        ev: ClaudeRawEvent<'_>,
        ts: i64,
        line_start: u64,
        line_end: u64,
        is_fork_copy: bool,
    ) {
        let uuid = ev.uuid.map(str::to_string);
        let parent_uuid = ev.parent_uuid.map(str::to_string);
        let is_sidechain = ev.is_sidechain;
        let is_compact_summary = ev.is_compact_summary;
        let forked_from = ev.forked_from.and_then(parse_forked_from);
        let (kind, text, _) = Self::message_content_kind(ev.message);

        // agent-arboretum injects its own `<task-notification>...` text into the user
        // role when a background task it spawned finishes. This isn't a real
        // user prompt — treat it as continuation of the current turn so it
        // doesn't litter the graph with one-off branches.
        let looks_like_task_notification = text
            .as_deref()
            .map(|t| t.trim_start().starts_with("<task-notification>"))
            .unwrap_or(false);

        if matches!(kind, ContentKind::ToolResult) || looks_like_task_notification {
            self.attach_to_current(ts, line_end);
            // Surface tool-result interruption (Esc mid-call) onto the current
            // turn so the node can render an INTERRUPTED badge.
            if let Some(raw) = ev.tool_use_result {
                if let Ok(p) = serde_json::from_str::<ToolUseResultPeek>(raw.get()) {
                    if p.interrupted.unwrap_or(false) {
                        if let Some(b) = self.cur.as_mut() {
                            b.interrupted = true;
                        }
                    }
                }
            }
            if let Some(u) = uuid {
                self.record_uuid(u, is_fork_copy);
            }
            return;
        }

        // Fork-copy user prompts are duplicates of the parent's nodes. Don't
        // create a separate node for them — the parent already owns that
        // turn. We only need the side-effect of recording the cross-session
        // link, which we extract from `forkedFrom`. Later real (non-copy)
        // turns in this file will resolve their `parent_uuid` through the
        // cross-file `uuid_index` and land on the parent's node directly.
        if is_fork_copy {
            self.is_fork_file = true;
            if let Some((src_session, _)) = forked_from {
                if let Some(s) = self.session.as_mut() {
                    s.forked_from_session.get_or_insert(src_session);
                }
            }
            return;
        }

        // Real user prompt — boundary. Flush whatever is in progress.
        self.flush_turn();

        let node_id = NodeId::new(Provider::Claude, &self.require_session_id(), self.cur_seq);
        let user_prompt = text.map(|s| truncate(&s, USER_PROMPT_CAP));
        let kind_node = if is_compact_summary {
            NodeKind::CompactBoundary
        } else {
            NodeKind::Turn
        };
        let primary_uuid = uuid.clone().unwrap_or_default();

        let initial_search = collect_search_text(ev.message);
        self.cur = Some(TurnBuilder {
            node_id: node_id.clone(),
            seq: self.cur_seq,
            kind: kind_node,
            started_at: ts,
            ended_at: ts,
            byte_start: line_start,
            byte_end: line_end,
            user_prompt,
            searchable_text: initial_search,
            tool_summary: ToolSummary::default(),
            cwd: ev.cwd.map(str::to_string),
            model: None,
            is_sidechain,
            interrupted: false,
            primary_uuid: primary_uuid.clone(),
            resolved_parent: None,
            token_usage: None,
        });

        // Edge resolution. parent_uuid is the ONLY source of truth: if it's
        // absent the turn is a true root (Claude rewind creates these — two
        // user prompts in the same session that share no ancestor). We must
        // not fall back to "last turn we saw" because that fabricates a
        // parent-child link where none exists.
        let is_first_turn = self.cur_seq == 0;
        let mut resolved_parent: Option<NodeId> = None;
        if let Some((src_session, src_uuid)) = forked_from.filter(|_| is_first_turn) {
            if let Some(s) = self.session.as_mut() {
                s.forked_from_session.get_or_insert(src_session);
            }
            self.pending_edges.push(PendingEdge {
                to_node: node_id.clone(),
                from_uuid: src_uuid,
                kind: EdgeKind::Fork,
            });
        } else if is_sidechain {
            let from = ev
                .source_tool_assistant_uuid
                .or(parent_uuid.as_deref())
                .map(str::to_string);
            if let Some(from_uuid) = from {
                if let Some(parent_node) = self.uuid_to_turn.get(&from_uuid).cloned() {
                    self.edges.push(Edge {
                        from: parent_node.clone(),
                        to: node_id.clone(),
                        kind: EdgeKind::Sidechain,
                        metadata: serde_json::Value::Null,
                    });
                    resolved_parent = Some(parent_node);
                } else {
                    self.pending_edges.push(PendingEdge {
                        to_node: node_id.clone(),
                        from_uuid,
                        kind: EdgeKind::Sidechain,
                    });
                }
            }
        } else if let Some(p) = parent_uuid.as_deref() {
            // The first real turn in a fork file branches off the parent
            // session — that's a Fork. Every other parent_uuid link is a
            // plain Sequential continuation.
            let kind = if self.is_fork_file && is_first_turn {
                EdgeKind::Fork
            } else {
                EdgeKind::Sequential
            };
            if let Some(parent_node) = self.uuid_to_turn.get(p).cloned() {
                self.edges.push(Edge {
                    from: parent_node.clone(),
                    to: node_id.clone(),
                    kind,
                    metadata: serde_json::Value::Null,
                });
                resolved_parent = Some(parent_node);
            } else {
                self.pending_edges.push(PendingEdge {
                    to_node: node_id.clone(),
                    from_uuid: p.to_string(),
                    kind,
                });
            }
        }
        if let Some(b) = self.cur.as_mut() {
            b.resolved_parent = resolved_parent;
        }

        if let Some(u) = uuid {
            self.uuid_to_turn.insert(u.clone(), node_id.clone());
            if !is_fork_copy {
                self.uuid_index.push((u, node_id.clone()));
            }
        }
    }

    fn on_assistant(&mut self, ev: ClaudeRawEvent<'_>, ts: i64, line_end: u64, is_fork_copy: bool) {
        let (_kind, _text, summary) = Self::message_content_kind(ev.message);
        let model = parse_assistant_model(ev.message);
        let usage = parse_assistant_usage(ev.message);
        if let Some(b) = self.cur.as_mut() {
            let extra = collect_search_text(ev.message);
            if !extra.is_empty() {
                append_capped(&mut b.searchable_text, &extra, SEARCHABLE_CAP);
            }
            for (name, count) in &summary.counts {
                for _ in 0..*count {
                    b.tool_summary.bump(name);
                }
            }
            // A turn can have several assistant messages (tool loops). Sum the
            // output across them; take input/cached/context from the latest
            // since its prompt reflects the full context at that point.
            if let Some(u) = usage {
                let acc = b.token_usage.get_or_insert_with(TokenUsage::default);
                let prev_output = acc.output;
                *acc = u;
                acc.output += prev_output;
            }
            if model.is_some() {
                b.model = model.clone();
            }
            if ts != 0 {
                b.ended_at = ts;
            }
            b.byte_end = line_end;
        }
        if model.is_some() {
            if let Some(session) = self.session.as_mut() {
                session.model = model;
            }
        }
        if let Some(u) = ev.uuid.map(str::to_string) {
            self.record_uuid(u, is_fork_copy);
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
        let node = Node {
            id: b.node_id.clone(),
            provider: Provider::Claude,
            session_id: session_id.clone(),
            seq: b.seq,
            parent: b.resolved_parent.clone().filter(|_| !b.is_sidechain),
            kind: b.kind,
            title,
            user_prompt: b.user_prompt,
            started_at: b.started_at,
            ended_at: b.ended_at,
            cwd: b
                .cwd
                .or_else(|| self.session.as_ref().and_then(|s| s.cwd.clone())),
            model: b.model,
            effort: None,
            is_sidechain: b.is_sidechain,
            interrupted: b.interrupted,
            is_live: false,
            file_path: self.file_path.clone(),
            byte_start: b.byte_start,
            byte_end: b.byte_end,
            tool_summary: b.tool_summary,
            token_usage: b.token_usage,
            searchable_text: b.searchable_text,
        };
        if !b.is_sidechain {
            self.last_main_parent = Some(b.node_id.clone());
        }
        if !b.primary_uuid.is_empty() {
            self.uuid_to_turn
                .insert(b.primary_uuid.clone(), b.node_id.clone());
        }
        self.cur_seq = self.cur_seq.saturating_add(1);
        if let Some(s) = self.session.as_mut() {
            if node.started_at != 0 {
                s.first_ts = Some(
                    s.first_ts
                        .map_or(node.started_at, |t| t.min(node.started_at)),
                );
                s.last_ts = Some(s.last_ts.map_or(node.ended_at, |t| t.max(node.ended_at)));
            }
        }
        self.nodes.push(node);
        self.node_count += 1;
    }

    fn require_session_id(&self) -> String {
        self.session
            .as_ref()
            .map(|s| s.session_id.clone())
            .unwrap_or_else(|| "unknown".into())
    }

    fn finalize(&mut self) {
        self.flush_turn();
        // The chronologically-last *main-chain Turn* (not a sidechain branch,
        // not a CompactBoundary) is the tip the CLI's `claude --resume` will
        // land on. Mark it so dead leaves from rewind become visually
        // distinguishable.
        if let Some(n) = self
            .nodes
            .iter_mut()
            .rev()
            .find(|n| matches!(n.kind, NodeKind::Turn) && !n.is_sidechain)
        {
            n.is_live = true;
        }
        // Promote the last meaningful user_prompt into the session if missing.
        if let Some(s) = self.session.as_mut() {
            if s.last_prompt.is_none() {
                if let Some(n) = self.nodes.iter().rev().find(|n| n.user_prompt.is_some()) {
                    s.last_prompt = n.user_prompt.clone();
                }
            }
        }
        // NOTE: Claude's JSONL records no context window (and the model id
        // doesn't distinguish the 200k vs 1M variants), so `context_window`
        // stays 0 and the UI shows the absolute context size rather than a
        // misleading percentage.
    }
}

#[derive(Debug, Clone, Copy)]
enum ContentKind {
    Empty,
    Text,
    ToolResult,
}

/// Normalise a Claude assistant `message.usage` into our provider-agnostic
/// `TokenUsage`. The Messages API is stateless, so each call re-sends the
/// whole conversation: `input_tokens + cache_creation + cache_read` is the
/// full prompt, and `cache_read` is the portion served cheaply from cache.
/// `context_used` is the turn-end occupancy (prompt + this call's output).
fn parse_assistant_usage(msg: Option<&RawValue>) -> Option<TokenUsage> {
    let raw = msg?;
    let meta: MessageMeta = serde_json::from_str(raw.get()).ok()?;
    let u = meta.usage?;
    let input = u.input_tokens + u.cache_creation_input_tokens;
    let cached = u.cache_read_input_tokens;
    Some(TokenUsage {
        input,
        cached,
        output: u.output_tokens,
        context_used: input + cached + u.output_tokens,
        context_window: claude_context_window(meta.model.as_deref()),
    })
}

fn parse_assistant_model(msg: Option<&RawValue>) -> Option<String> {
    let raw = msg?;
    serde_json::from_str::<MessageMeta>(raw.get()).ok()?.model
}

/// Claude's JSONL doesn't record the context window and the model id doesn't
/// distinguish the 200k vs 1M variants (1M is a request-time beta). Haiku is
/// always 200k; everything else we assume 1M.
fn claude_context_window(model: Option<&str>) -> u32 {
    match model {
        Some(m) if m.contains("haiku") => 200_000,
        _ => 1_000_000,
    }
}

/// Pulls user/assistant prose out of a Claude message — `text` content items
/// and bare string content. Tool calls and tool results are intentionally
/// excluded so search matches conversation, not shell noise.
fn collect_search_text(msg: Option<&RawValue>) -> String {
    let Some(raw) = msg else { return String::new() };
    let Ok(m) = serde_json::from_str::<MessageRaw<'_>>(raw.get()) else {
        return String::new();
    };
    let Some(content) = m.content else {
        return String::new();
    };
    if let Ok(items) = serde_json::from_str::<Vec<ContentItemFull>>(content.get()) {
        let mut out = String::new();
        for item in items {
            if item.ty.as_deref() == Some("text") {
                if let Some(t) = item.text {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&t);
                }
            }
        }
        return out;
    }
    // Bare string content (typical for a user's first prompt).
    serde_json::from_str::<String>(content.get()).unwrap_or_default()
}

fn parse_forked_from(raw: &RawValue) -> Option<(String, String)> {
    let p: ForkedFromPayload<'_> = serde_json::from_str(raw.get()).ok()?;
    Some((p.session_id?.to_string(), p.message_uuid?.to_string()))
}
