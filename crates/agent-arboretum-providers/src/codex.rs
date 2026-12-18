use crate::common::{
    append_capped, is_synthetic_user_context, stream_jsonl_lines, truncate, ts_ms, SEARCHABLE_CAP,
    TITLE_LEN, USER_PROMPT_CAP,
};
use agent_arboretum_core::{
    AgentActivity, CodexNodeOrigin, CodexSegment, Edge, EdgeKind, Node, NodeId, NodeKind, Provider,
    SessionMeta, TokenUsage, ToolSummary,
};
use anyhow::Result;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Default)]
pub struct CodexParseOutput {
    pub session: Option<SessionMeta>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub agent_activities: Vec<AgentActivity>,
    pub last_offset: u64,
    pub lines_seen: u64,
    pub node_count: u64,
    pub segments: Vec<CodexSegment>,
    pub node_origins: Vec<CodexNodeOrigin>,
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
        agent_activities: state.agent_activities,
        last_offset,
        lines_seen: state.lines_seen,
        node_count: state.node_count,
        segments: state.segment.into_iter().collect(),
        node_origins: state.node_origins,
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
    #[serde(default)]
    ordinal: Option<u64>,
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
    #[serde(default, borrow)]
    thread_source: Option<&'a str>,
    #[serde(default, borrow)]
    parent_thread_id: Option<&'a str>,
    #[serde(default, borrow)]
    agent_path: Option<&'a str>,
    #[serde(default, borrow)]
    agent_nickname: Option<&'a str>,
    #[serde(default, borrow)]
    source: Option<&'a RawValue>,
    #[serde(default)]
    forked_from_ordinal_exclusive: Option<u64>,
    #[serde(default)]
    history_base: Option<HistoryBasePayload<'a>>,
}

#[derive(Debug, Deserialize)]
struct HistoryBasePayload<'a> {
    #[serde(default, borrow)]
    thread_id: Option<&'a str>,
    #[serde(default)]
    end_ordinal_exclusive: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct TurnContextPayload<'a> {
    #[serde(default, borrow)]
    cwd: Option<&'a str>,
    #[serde(default, borrow)]
    model: Option<&'a str>,
    #[serde(default, borrow)]
    effort: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct ThreadSettingsAppliedPayload {
    #[serde(default)]
    thread_settings: Option<ThreadSettingsPayload>,
}

#[derive(Debug, Deserialize)]
struct ThreadSettingsPayload {
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default, alias = "effort")]
    reasoning_effort: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SessionSource {
    #[serde(default)]
    subagent: Option<SubagentSource>,
}

#[derive(Debug, Deserialize)]
struct SubagentSource {
    #[serde(default)]
    thread_spawn: Option<ThreadSpawnSource>,
}

#[derive(Debug, Deserialize)]
struct ThreadSpawnSource {
    #[serde(default)]
    depth: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct AgentActivityPayload<'a> {
    #[serde(default, borrow)]
    event_id: Option<&'a str>,
    #[serde(default)]
    occurred_at_ms: Option<i64>,
    #[serde(default, borrow)]
    agent_thread_id: Option<&'a str>,
    #[serde(default, borrow)]
    agent_path: Option<&'a str>,
    #[serde(default, borrow)]
    kind: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct InterAgentMetadata {
    #[serde(default)]
    trigger_turn: bool,
}

#[derive(Debug, Deserialize)]
struct AgentCommunicationPayload {
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    recipient: Option<String>,
    #[serde(default)]
    content: Vec<AgentCommunicationContent>,
}

#[derive(Debug, Deserialize)]
struct AgentCommunicationContent {
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TaskCompletePayload {
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    time_to_first_token_ms: Option<i64>,
    #[serde(default)]
    last_agent_message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TurnAbortedPayload {
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    reason: Option<String>,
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
struct CompactedPayload {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    retained_context: Option<RetainedContextPayload>,
}

#[derive(Debug, Deserialize)]
struct RetainedContextPayload {
    #[serde(default)]
    assistant_messages_incomplete: bool,
}

#[derive(Debug, Deserialize)]
struct ResponseMessagePayload {
    #[serde(default)]
    content: Vec<ContentItem>,
}
#[derive(Debug, Deserialize)]
struct ContentItem {
    #[serde(default)]
    text: Option<String>,
}

struct TurnState {
    file_path: String,
    session: Option<SessionMeta>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    agent_activities: Vec<AgentActivity>,
    lines_seen: u64,
    node_count: u64,

    cur_seq: u32,
    cur: Option<TurnBuilder>,
    /// Latest turn_context values. A TurnBuilder snapshots these when the
    /// user/delegated prompt establishes which task the turn belongs to.
    active_model: Option<String>,
    active_effort: Option<String>,
    pending_user_prompt: Option<String>,
    last_parent: Option<NodeId>,
    next_edge_kind: EdgeKind,
    /// Only contains real `Turn` nodes, in emission order. Used by
    /// `thread_rolled_back` to rewind `last_parent` by `num_turns` so the next
    /// user turn branches off the rolled-back-to ancestor.
    turn_chain: Vec<NodeId>,
    /// Child rollouts begin with a copy of the parent conversation. This
    /// flips at the first trigger_turn collaboration boundary; everything
    /// accumulated before then is discarded from the child session view.
    subagent_activated: bool,
    initial_agent_task_seen: bool,
    event_ordinal: Option<u64>,
    segment: Option<CodexSegment>,
    node_origins: Vec<CodexNodeOrigin>,
    /// Side-chat rollouts contain an injected boundary message before the
    /// real task starts. Its wording is not an API; `task_started` is the
    /// structural boundary between that prelude and the conversation.
    side_task_started: bool,
    /// Codex may compact between complete assistant messages while the same
    /// task is still running. In that case `assistant_messages_incomplete` is
    /// false even though the response continues after compaction. Track the
    /// task lifecycle separately so the compacted record stays inside the
    /// current user turn.
    task_in_progress: bool,
    /// `task_started` precedes the user message in current Codex rollouts.
    /// This prevents a compact in that short pre-user interval from being
    /// attached to the preceding turn merely because its builder is open.
    current_turn_belongs_to_task: bool,
}

struct TurnBuilder {
    seq: u32,
    kind: NodeKind,
    started_at: i64,
    ended_at: i64,
    byte_start: u64,
    byte_end: u64,
    cwd: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    user_prompt: Option<String>,
    searchable_text: String,
    tool_summary: ToolSummary,
    interrupted: bool,
    /// Latest token_count seen during this turn (the closest to turn end wins).
    token_usage: Option<TokenUsage>,
    ordinal_start: Option<u64>,
    ordinal_end: Option<u64>,
}

impl TurnState {
    fn new(file_path: String) -> Self {
        Self {
            file_path,
            session: None,
            nodes: Vec::new(),
            edges: Vec::new(),
            agent_activities: Vec::new(),
            lines_seen: 0,
            node_count: 0,
            cur_seq: 0,
            cur: None,
            active_model: None,
            active_effort: None,
            pending_user_prompt: None,
            last_parent: None,
            next_edge_kind: EdgeKind::Sequential,
            turn_chain: Vec::new(),
            subagent_activated: false,
            initial_agent_task_seen: false,
            event_ordinal: None,
            segment: None,
            node_origins: Vec::new(),
            side_task_started: false,
            task_in_progress: false,
            current_turn_belongs_to_task: false,
        }
    }

    fn payload_type(payload: &RawValue) -> Option<String> {
        let head: PayloadHead<'_> = serde_json::from_str(payload.get()).ok()?;
        head.ty.map(str::to_string)
    }

    fn feed(&mut self, ev: RawEvent<'_>, line_start: u64, line_end: u64) {
        self.event_ordinal = ev.ordinal;
        if let (Some(segment), Some(ordinal)) = (self.segment.as_mut(), ev.ordinal) {
            segment.end_ordinal = Some(segment.end_ordinal.map_or(ordinal, |end| end.max(ordinal)));
        }
        let ts = ts_ms(ev.timestamp);
        let Some(payload) = ev.payload else { return };
        match ev.ty {
            "session_meta" => self.on_session_meta(payload, ts, ev.ordinal),
            "turn_context" => self.on_turn_context(payload),
            "response_item" => self.on_response_item(payload, ts, line_start, line_end),
            "event_msg" => self.on_event_msg(payload, ts, line_start, line_end),
            "inter_agent_communication_metadata" => {
                self.on_inter_agent_metadata(payload, ts, line_start, line_end)
            }
            "compacted" => self.on_compacted(payload, ts, line_start, line_end),
            _ => {}
        }
        // Update after dispatch: a user message can flush the preceding turn
        // and start a new one, and its ordinal belongs to the new turn only.
        // Administrative records for the next turn (task_started,
        // turn_context, token counters) must not extend the previous turn's
        // history range or a resume-at-tip will look like a rewind.
        if event_extends_history_range(ev.ty, payload) {
            if let (Some(turn), Some(ordinal)) = (self.cur.as_mut(), ev.ordinal) {
                turn.ordinal_end = Some(turn.ordinal_end.map_or(ordinal, |end| end.max(ordinal)));
            }
        }
    }

    fn on_session_meta(&mut self, payload: &RawValue, ts: i64, ordinal: Option<u64>) {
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
        let thread_spawn = p
            .source
            .and_then(|raw| serde_json::from_str::<SessionSource>(raw.get()).ok())
            .and_then(|s| s.subagent)
            .and_then(|s| s.thread_spawn);
        let agent_depth = thread_spawn.as_ref().and_then(|s| s.depth);
        let thread_source = p
            .thread_source
            .map(str::to_string)
            .or_else(|| thread_spawn.as_ref().map(|_| "subagent".to_string()));
        let segment_id = segment_id_from_path(&self.file_path, id);
        self.segment = Some(CodexSegment {
            segment_id,
            session_id: id.to_string(),
            file_path: self.file_path.clone(),
            created_at: ts,
            start_ordinal: ordinal,
            end_ordinal: ordinal,
            history_base_segment_id: p
                .history_base
                .as_ref()
                .and_then(|base| base.thread_id)
                .map(str::to_string),
            history_base_end_ordinal: p
                .history_base
                .as_ref()
                .and_then(|base| base.end_ordinal_exclusive),
            forked_from_ordinal: p.forked_from_ordinal_exclusive,
        });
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
            thread_source,
            parent_thread_id: p.parent_thread_id.map(str::to_string),
            agent_path: p.agent_path.map(str::to_string),
            agent_nickname: p.agent_nickname.map(str::to_string),
            agent_depth,
            agent_task: None,
            model: None,
            effort: None,
            task_status: None,
            task_duration_ms: None,
            time_to_first_token_ms: None,
            last_agent_message: None,
        });
    }

    fn on_turn_context(&mut self, payload: &RawValue) {
        // turn_context can carry cwd updates mid-session.
        let Ok(p): Result<TurnContextPayload<'_>, _> = serde_json::from_str(payload.get()) else {
            return;
        };
        self.apply_runtime_context(p.cwd, p.model, p.effort);
    }

    fn apply_runtime_context(
        &mut self,
        cwd: Option<&str>,
        model: Option<&str>,
        effort: Option<&str>,
    ) {
        let model = model.map(str::to_string);
        let effort = effort.map(str::to_string);
        // Each runtime record describes one task. Missing values are not
        // inherited from the preceding task: an explicit default/null effort
        // is genuinely unknown in the log and must remain visible as such.
        self.active_model = model.clone();
        self.active_effort = effort.clone();
        if let Some(s) = self.session.as_mut() {
            if let Some(cwd) = cwd {
                s.cwd = Some(cwd.to_string());
            }
            if model.is_some() {
                s.model = model.clone();
            }
            if effort.is_some() {
                s.effort = effort.clone();
            }
        }
        // Subagent activation can create an empty builder before its first
        // turn_context arrives. Do not rewrite a completed previous turn that
        // is merely waiting to be flushed at the next user prompt.
        if let Some(turn) = self.cur.as_mut().filter(|turn| turn.user_prompt.is_none()) {
            turn.model = self.active_model.clone();
            turn.effort = self.active_effort.clone();
        }
    }

    fn on_response_item(&mut self, payload: &RawValue, ts: i64, line_start: u64, line_end: u64) {
        let Some(head): Option<PayloadHead<'_>> = serde_json::from_str(payload.get()).ok() else {
            return;
        };
        match head.ty.unwrap_or("") {
            "message" => {
                let msg: ResponseMessagePayload = match serde_json::from_str(payload.get()) {
                    Ok(msg) => msg,
                    Err(_) => return,
                };
                let text = concat_text(&msg.content);
                if text.is_empty() {
                    return;
                }
                match head.role {
                    Some("user")
                        if !is_synthetic_user_context(&text) && !self.is_side_prelude() =>
                    {
                        let prompt = truncate(&text, USER_PROMPT_CAP);
                        self.pending_user_prompt = Some(prompt.clone());
                        // Codex 0.16x+ stopped emitting event_msg.user_message;
                        // the response item is now the only turn boundary.
                        // Older logs contain both records, and
                        // `accept_user_prompt` coalesces the duplicate.
                        self.accept_user_prompt(prompt, ts, line_start, line_end);
                    }
                    Some("assistant") => {
                        if let Some(b) = self.cur.as_mut() {
                            append_capped(&mut b.searchable_text, &text, SEARCHABLE_CAP);
                        }
                        self.touch_turn(ts, line_end);
                    }
                    _ => {}
                }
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
            "agent_message" => {
                self.on_agent_communication(payload, ts, line_start, line_end);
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

    fn is_subagent(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.thread_source.as_deref() == Some("subagent"))
    }

    fn is_side_prelude(&self) -> bool {
        !self.side_task_started
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.thread_source.as_deref() == Some("tui_side_chat"))
    }

    fn on_inter_agent_metadata(
        &mut self,
        payload: &RawValue,
        ts: i64,
        line_start: u64,
        line_end: u64,
    ) {
        let Ok(meta) = serde_json::from_str::<InterAgentMetadata>(payload.get()) else {
            return;
        };
        if meta.trigger_turn && self.is_subagent() {
            self.start_subagent_turn(ts, line_start, line_end);
        }
    }

    fn start_subagent_turn(&mut self, ts: i64, line_start: u64, line_end: u64) {
        if self.subagent_activated {
            self.flush_turn();
        } else {
            // The child file's prelude is copied parent history, not work the
            // child performed. It may already have emitted several nodes and
            // nested-agent activities, so reset every graph accumulator at
            // the first true activation boundary.
            self.cur = None;
            self.nodes.clear();
            self.edges.clear();
            self.agent_activities.clear();
            self.cur_seq = 0;
            self.node_count = 0;
            self.pending_user_prompt = None;
            self.last_parent = None;
            self.next_edge_kind = EdgeKind::Sequential;
            self.turn_chain.clear();
            self.subagent_activated = true;
            self.initial_agent_task_seen = false;
            if let Some(s) = self.session.as_mut() {
                if ts != 0 {
                    s.first_ts = Some(ts);
                    s.last_ts = Some(ts);
                }
                s.last_prompt = None;
                s.task_status = Some("running".into());
                s.task_duration_ms = None;
                s.time_to_first_token_ms = None;
                s.last_agent_message = None;
            }
        }
        self.start_turn(NodeKind::Turn, ts, line_start, line_end, None);
    }

    fn on_agent_communication(
        &mut self,
        payload: &RawValue,
        ts: i64,
        line_start: u64,
        line_end: u64,
    ) {
        let msg = match serde_json::from_str::<AgentCommunicationPayload>(payload.get()) {
            Ok(msg) => msg,
            Err(_) => {
                self.touch_turn(ts, line_end);
                return;
            }
        };
        let text = msg
            .content
            .iter()
            .filter_map(|item| item.text.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        let is_task_message =
            text.contains("Message Type: NEW_TASK") || text.contains("Message Type: MESSAGE");
        if self.is_subagent() && is_task_message && !self.subagent_activated {
            // Compatibility fallback for logs that omit the separate
            // inter_agent_communication_metadata record.
            self.start_subagent_turn(ts, line_start, line_end);
        }
        let addressed_to_this_agent = self.session.as_ref().is_some_and(|s| {
            let path_matches = s
                .agent_path
                .as_deref()
                .is_some_and(|p| msg.recipient.as_deref() == Some(p));
            let parent_matches = s.parent_thread_id.as_deref().is_some_and(|p| {
                msg.author.as_deref() == Some(p) || msg.author.as_deref() == Some("/root")
            });
            path_matches || parent_matches
        });
        if addressed_to_this_agent && is_task_message {
            let is_new_task = text.contains("Message Type: NEW_TASK");
            let task = delegated_payload(&text);
            if is_new_task && !self.initial_agent_task_seen {
                self.initial_agent_task_seen = true;
                if let Some(task) = task.as_ref() {
                    if let Some(s) = self.session.as_mut() {
                        s.agent_task = Some(task.clone());
                    }
                }
            }
            if let Some(task) = task {
                if let Some(b) = self.cur.as_mut() {
                    if b.user_prompt.is_none() {
                        b.model = self.active_model.clone();
                        b.effort = self.active_effort.clone();
                        b.user_prompt = Some(task.clone());
                    }
                    append_capped(&mut b.searchable_text, &task, SEARCHABLE_CAP);
                }
            }
        }
        self.touch_turn(ts, line_end);
    }

    /// Start a turn from a user prompt, or merge the duplicate representation
    /// emitted by older Codex versions (`response_item.message` followed by
    /// `event_msg.user_message`).
    fn accept_user_prompt(&mut self, prompt: String, ts: i64, line_start: u64, line_end: u64) {
        if self.task_in_progress {
            self.current_turn_belongs_to_task = true;
        }
        if self.cur.as_ref().is_some_and(|b| {
            matches!(b.kind, NodeKind::Turn) && b.user_prompt.as_deref() == Some(prompt.as_str())
        }) {
            self.touch_turn(ts, line_end);
            return;
        }
        if self
            .cur
            .as_ref()
            .is_some_and(|b| matches!(b.kind, NodeKind::Turn) && b.user_prompt.is_none())
        {
            if let Some(b) = self.cur.as_mut() {
                b.model = self.active_model.clone();
                b.effort = self.active_effort.clone();
                b.user_prompt = Some(prompt.clone());
                append_capped(&mut b.searchable_text, &prompt, SEARCHABLE_CAP);
            }
            self.touch_turn(ts, line_end);
            return;
        }

        self.flush_turn();
        self.start_turn(
            NodeKind::Turn,
            ts,
            line_start,
            line_end,
            Some(prompt.clone()),
        );
        if let Some(b) = self.cur.as_mut() {
            append_capped(&mut b.searchable_text, &prompt, SEARCHABLE_CAP);
        }
    }

    fn on_event_msg(&mut self, payload: &RawValue, ts: i64, line_start: u64, line_end: u64) {
        let Some(pt) = Self::payload_type(payload) else {
            return;
        };
        match pt.as_str() {
            "user_message" => {
                if self.is_side_prelude() {
                    self.pending_user_prompt = None;
                    return;
                }
                let msg: Option<String> = serde_json::from_str::<MessageWithText>(payload.get())
                    .ok()
                    .and_then(|m| m.message)
                    .or_else(|| self.pending_user_prompt.take());
                self.pending_user_prompt = None;
                if let Some(msg) = msg {
                    self.accept_user_prompt(
                        truncate(&msg, USER_PROMPT_CAP),
                        ts,
                        line_start,
                        line_end,
                    );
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
                self.task_in_progress = false;
                self.current_turn_belongs_to_task = false;
                if let Some(s) = self.session.as_mut() {
                    s.task_status = Some("aborted".into());
                    if let Ok(p) = serde_json::from_str::<TurnAbortedPayload>(payload.get()) {
                        s.task_duration_ms = p.duration_ms;
                        if let Some(reason) = p.reason {
                            s.last_agent_message = Some(truncate(&reason, USER_PROMPT_CAP));
                        }
                    }
                }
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
            "thread_settings_applied" => {
                if let Ok(payload) =
                    serde_json::from_str::<ThreadSettingsAppliedPayload>(payload.get())
                {
                    if let Some(settings) = payload.thread_settings {
                        self.apply_runtime_context(
                            settings.cwd.as_deref(),
                            settings.model.as_deref(),
                            settings.reasoning_effort.as_deref(),
                        );
                    }
                }
            }
            "task_started" => {
                self.side_task_started = true;
                self.task_in_progress = true;
                self.current_turn_belongs_to_task = false;
                if let Some(s) = self.session.as_mut() {
                    s.task_status = Some("running".into());
                }
                self.touch_turn(ts, line_end);
            }
            "task_complete" => {
                self.task_in_progress = false;
                self.current_turn_belongs_to_task = false;
                if let Some(s) = self.session.as_mut() {
                    s.task_status = Some("completed".into());
                    if let Ok(p) = serde_json::from_str::<TaskCompletePayload>(payload.get()) {
                        s.task_duration_ms = p.duration_ms;
                        s.time_to_first_token_ms = p.time_to_first_token_ms;
                        s.last_agent_message =
                            p.last_agent_message.map(|m| truncate(&m, USER_PROMPT_CAP));
                    }
                }
                self.touch_turn(ts, line_end);
            }
            "sub_agent_activity" => {
                self.on_agent_activity(payload, ts, line_start, line_end);
            }
            "agent_reasoning"
            | "exec_command_end"
            | "patch_apply_end"
            | "web_search_end"
            | "mcp_tool_call_end"
            | "view_image_tool_call"
            | "error" => {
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
                    model: None,
                    effort: None,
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
                self.emit_node(node, self.event_ordinal, self.event_ordinal);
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

    fn touch_turn(&mut self, ts: i64, line_end: u64) {
        if let Some(b) = self.cur.as_mut() {
            if ts != 0 {
                b.ended_at = ts;
            }
            b.byte_end = line_end;
        }
        if ts != 0 {
            if let Some(s) = self.session.as_mut() {
                s.last_ts = Some(s.last_ts.map_or(ts, |prev| prev.max(ts)));
            }
        }
    }

    fn on_agent_activity(&mut self, payload: &RawValue, ts: i64, line_start: u64, line_end: u64) {
        let Ok(p) = serde_json::from_str::<AgentActivityPayload<'_>>(payload.get()) else {
            self.touch_turn(ts, line_end);
            return;
        };
        let (Some(agent_session_id), Some(kind), Some(cur)) =
            (p.agent_thread_id, p.kind, self.cur.as_ref())
        else {
            self.touch_turn(ts, line_end);
            return;
        };
        let parent_session_id = self.require_session_id();
        let parent_node_id = NodeId::new(Provider::Codex, &parent_session_id, cur.seq);
        let occurred_at = p.occurred_at_ms.unwrap_or(ts);
        let event_id = p.event_id.map(str::to_string).unwrap_or_else(|| {
            format!("{parent_session_id}:{agent_session_id}:{kind}:{line_start}")
        });
        self.agent_activities.push(AgentActivity {
            event_id,
            parent_session_id,
            parent_node_id,
            agent_session_id: agent_session_id.to_string(),
            agent_path: p.agent_path.map(str::to_string),
            kind: kind.to_string(),
            occurred_at,
        });
        self.touch_turn(ts, line_end);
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
        let compacted = serde_json::from_str::<CompactedPayload>(payload.get()).ok();
        let response_continues = compacted
            .as_ref()
            .and_then(|p| p.retained_context.as_ref())
            .is_some_and(|ctx| ctx.assistant_messages_incomplete)
            || (self.task_in_progress && self.current_turn_belongs_to_task);
        if response_continues && self.cur.is_some() {
            // Codex can compact while an assistant response is still in
            // progress. That is an implementation detail inside the current
            // user turn, not a conversation boundary. Keeping the builder
            // open gives the turn one contiguous byte range through the
            // eventual final answer; the transcript reader will still expose
            // the compacted record as an inline COMPACT marker.
            self.touch_turn(ts, line_end);
            return;
        }

        self.flush_turn();
        let summary = compacted.and_then(|p| p.message).unwrap_or_default();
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
            model: None,
            effort: None,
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
        self.emit_node(node, self.event_ordinal, self.event_ordinal);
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
            cwd: self.session.as_ref().and_then(|s| s.cwd.clone()),
            model: self.active_model.clone(),
            effort: self.active_effort.clone(),
            user_prompt,
            searchable_text: String::new(),
            tool_summary: ToolSummary::default(),
            interrupted: false,
            token_usage: None,
            ordinal_start: self.event_ordinal,
            ordinal_end: self.event_ordinal,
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
            .unwrap_or_else(|| {
                if self.is_subagent() && self.subagent_activated {
                    format!("agent turn {}", b.seq + 1)
                } else {
                    format!("turn {}", b.seq)
                }
            });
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
            cwd: b.cwd,
            model: b.model,
            effort: b.effort,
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
        self.emit_node(node, b.ordinal_start, b.ordinal_end);
        self.node_count += 1;
    }

    fn emit_node(&mut self, node: Node, ordinal_start: Option<u64>, ordinal_end: Option<u64>) {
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
        self.last_parent = Some(id.clone());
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
        if let Some(segment) = self.segment.as_ref() {
            self.node_origins.push(CodexNodeOrigin {
                node_id: id,
                segment_id: segment.segment_id.clone(),
                ordinal_start,
                ordinal_end,
            });
        }
        self.nodes.push(node);
    }

    fn next_node_id(&self) -> NodeId {
        NodeId::new(Provider::Codex, &self.require_session_id(), self.cur_seq)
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

fn concat_text(items: &[ContentItem]) -> String {
    let mut out = String::new();
    for item in items {
        if let Some(t) = item.text.as_deref() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(t);
        }
    }
    out
}

fn segment_id_from_path(file_path: &str, session_id: &str) -> String {
    let Some(stem) = Path::new(file_path).file_stem().and_then(|s| s.to_str()) else {
        return session_id.to_string();
    };
    let Some((_, suffix)) = stem.split_once(session_id) else {
        return session_id.to_string();
    };
    suffix
        .strip_prefix('_')
        .filter(|s| !s.is_empty())
        .unwrap_or(session_id)
        .to_string()
}

fn event_extends_history_range(event_type: &str, payload: &RawValue) -> bool {
    match event_type {
        "response_item" => serde_json::from_str::<PayloadHead<'_>>(payload.get())
            .ok()
            .and_then(|head| head.ty)
            .is_some_and(|ty| {
                matches!(
                    ty,
                    "message"
                        | "reasoning"
                        | "function_call"
                        | "custom_tool_call"
                        | "custom_tool_call_output"
                        | "function_call_output"
                        | "web_search_call"
                        | "agent_message"
                )
            }),
        "event_msg" => TurnState::payload_type(payload).is_some_and(|ty| {
            matches!(
                ty.as_str(),
                "user_message"
                    | "agent_message"
                    | "agent_reasoning"
                    | "exec_command_end"
                    | "patch_apply_end"
                    | "web_search_end"
                    | "mcp_tool_call_end"
                    | "view_image_tool_call"
                    | "error"
            )
        }),
        _ => false,
    }
}

#[derive(Clone)]
struct ActivePathNode {
    id: NodeId,
    kind: NodeKind,
    origin: Option<CodexNodeOrigin>,
}

/// Merge the physical rollout files written for one logical Codex session.
///
/// Since Codex 0.17x, every resume/rewind gets a fresh JSONL. The header's
/// `history_base` points at the exact ordinal prefix used for that segment.
/// A prefix at the current tip is a straight continuation; a shorter prefix
/// is a rewind and produces a rollback marker plus a real branch.
pub fn merge_codex_segments(mut parts: Vec<CodexParseOutput>) -> CodexParseOutput {
    parts.retain(|part| part.session.is_some() && !part.segments.is_empty());
    parts.sort_by(|a, b| {
        let a_segment = &a.segments[0];
        let b_segment = &b.segments[0];
        a_segment
            .created_at
            .cmp(&b_segment.created_at)
            .then_with(|| a_segment.file_path.cmp(&b_segment.file_path))
    });
    if parts.is_empty() {
        return CodexParseOutput::default();
    }

    let session_id = parts[0].session.as_ref().unwrap().session_id.clone();
    let mut session = parts[0].session.clone().unwrap();
    for part in parts.iter().skip(1) {
        let Some(next) = part.session.as_ref() else {
            continue;
        };
        session.file_path = next.file_path.clone();
        if next.cwd.is_some() {
            session.cwd = next.cwd.clone();
        }
        session.first_ts = match (session.first_ts, next.first_ts) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        session.last_ts = match (session.last_ts, next.last_ts) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        if next.model.is_some() {
            session.model = next.model.clone();
        }
        if next.effort.is_some() {
            session.effort = next.effort.clone();
        }
        if next.task_status.is_some() {
            session.task_status = next.task_status.clone();
        }
        if next.last_agent_message.is_some() {
            session.last_agent_message = next.last_agent_message.clone();
        }
    }

    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut activities = Vec::new();
    let mut origins = Vec::new();
    let mut segments = Vec::new();
    let mut paths_by_segment: HashMap<String, Vec<ActivePathNode>> = HashMap::new();
    let mut active_path: Vec<ActivePathNode> = Vec::new();
    let mut next_seq = 0u32;
    let mut lines_seen = 0u64;
    let mut last_offset = 0u64;

    for mut part in parts {
        lines_seen = lines_seen.saturating_add(part.lines_seen);
        last_offset = last_offset.max(part.last_offset);
        let segment = part.segments.remove(0);
        let mut base_path = match (
            segment.history_base_segment_id.as_deref(),
            segment.history_base_end_ordinal,
        ) {
            (Some(base_id), Some(cutoff)) => paths_by_segment
                .get(base_id)
                .map(|path| trim_path_at_ordinal(path, cutoff))
                .unwrap_or_default(),
            (Some(base_id), None) => paths_by_segment.get(base_id).cloned().unwrap_or_default(),
            (None, _) if !segments.is_empty() => active_path.clone(),
            _ => Vec::new(),
        };
        let previous_tip = active_path.last().map(|entry| entry.id.clone());
        let base_tip = base_path.last().map(|entry| entry.id.clone());
        let rewound = !segments.is_empty() && previous_tip != base_tip;

        if rewound {
            if let Some(parent) = previous_tip.clone() {
                let common = common_prefix_len(&active_path, &base_path);
                let removed_turns = active_path[common..]
                    .iter()
                    .filter(|entry| matches!(entry.kind, NodeKind::Turn))
                    .count();
                let id = NodeId::new(Provider::Codex, &session_id, next_seq);
                let marker = Node {
                    id: id.clone(),
                    provider: Provider::Codex,
                    session_id: session_id.clone(),
                    seq: next_seq,
                    parent: Some(parent.clone()),
                    kind: NodeKind::RollbackMarker,
                    title: format!("rewind ×{removed_turns}"),
                    user_prompt: Some(removed_turns.to_string()),
                    started_at: segment.created_at,
                    ended_at: segment.created_at,
                    cwd: session.cwd.clone(),
                    model: None,
                    effort: None,
                    is_sidechain: false,
                    interrupted: false,
                    is_live: false,
                    file_path: segment.file_path.clone(),
                    byte_start: 0,
                    byte_end: 0,
                    tool_summary: ToolSummary::default(),
                    token_usage: None,
                    searchable_text: String::new(),
                };
                edges.push(Edge {
                    from: parent,
                    to: id,
                    kind: EdgeKind::Sequential,
                    metadata: serde_json::json!({"history_base": segment.history_base_end_ordinal}),
                });
                nodes.push(marker);
                next_seq = next_seq.saturating_add(1);
            }
        }

        let origin_by_old: HashMap<String, CodexNodeOrigin> = part
            .node_origins
            .into_iter()
            .map(|origin| (origin.node_id.0.clone(), origin))
            .collect();
        let incoming_kind: HashMap<String, EdgeKind> = part
            .edges
            .iter()
            .map(|edge| (edge.to.0.clone(), edge.kind))
            .collect();
        let mut remap: HashMap<String, NodeId> = HashMap::new();
        let mut local_new_ids = Vec::new();
        let old_tip = part
            .nodes
            .iter()
            .max_by_key(|node| node.seq)
            .map(|node| node.id.0.clone());
        part.nodes.sort_by_key(|node| node.seq);
        for mut node in part.nodes {
            let old_id = node.id.0.clone();
            let old_parent = node.parent.as_ref().map(|id| id.0.clone());
            let parent = old_parent
                .as_ref()
                .and_then(|id| remap.get(id).cloned())
                .or_else(|| base_tip.clone());
            let new_id = NodeId::new(Provider::Codex, &session_id, next_seq);
            node.id = new_id.clone();
            node.seq = next_seq;
            node.parent = parent.clone();
            node.is_live = false;
            if let Some(parent) = parent {
                let kind = old_parent
                    .as_ref()
                    .and_then(|_| incoming_kind.get(&old_id).copied())
                    .unwrap_or(if rewound {
                        EdgeKind::Fork
                    } else {
                        EdgeKind::Sequential
                    });
                edges.push(Edge {
                    from: parent,
                    to: new_id.clone(),
                    kind,
                    metadata: serde_json::Value::Null,
                });
            }
            if let Some(mut origin) = origin_by_old.get(&old_id).cloned() {
                origin.node_id = new_id.clone();
                origins.push(origin);
            }
            remap.insert(old_id.clone(), new_id.clone());
            local_new_ids.push((old_id, new_id));
            nodes.push(node);
            next_seq = next_seq.saturating_add(1);
        }

        for mut activity in part.agent_activities {
            if let Some(new_parent) = remap.get(&activity.parent_node_id.0) {
                activity.parent_node_id = new_parent.clone();
                activities.push(activity);
            }
        }

        if let Some(tip_old) = old_tip {
            let new_by_id: HashMap<String, &Node> = nodes
                .iter()
                .filter(|node| node.session_id == session_id)
                .map(|node| (node.id.0.clone(), node))
                .collect();
            let local_ids: std::collections::HashSet<String> =
                local_new_ids.iter().map(|(_, id)| id.0.clone()).collect();
            let mut local_chain = Vec::new();
            let mut cursor = remap.get(&tip_old).cloned();
            while let Some(id) = cursor {
                if !local_ids.contains(&id.0) {
                    break;
                }
                let Some(node) = new_by_id.get(&id.0) else {
                    break;
                };
                if !matches!(node.kind, NodeKind::RollbackMarker) {
                    let origin = origins.iter().find(|origin| origin.node_id == id).cloned();
                    local_chain.push(ActivePathNode {
                        id: id.clone(),
                        kind: node.kind,
                        origin,
                    });
                }
                cursor = node.parent.clone();
            }
            local_chain.reverse();
            base_path.extend(local_chain);
        }
        active_path = base_path.clone();
        paths_by_segment.insert(segment.segment_id.clone(), base_path);
        segments.push(segment);
    }

    for node in &mut nodes {
        node.is_live = false;
    }
    if let Some(live) = active_path
        .iter()
        .rev()
        .find(|entry| matches!(entry.kind, NodeKind::Turn))
    {
        if let Some(node) = nodes.iter_mut().find(|node| node.id == live.id) {
            node.is_live = true;
            session.last_prompt = node.user_prompt.clone();
        }
    }
    let node_count = nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Turn))
        .count() as u64;

    CodexParseOutput {
        session: Some(session),
        nodes,
        edges,
        agent_activities: activities,
        last_offset,
        lines_seen,
        node_count,
        segments,
        node_origins: origins,
    }
}

fn trim_path_at_ordinal(path: &[ActivePathNode], cutoff: u64) -> Vec<ActivePathNode> {
    path.iter()
        .take_while(|entry| match entry.origin.as_ref() {
            Some(origin) => {
                let start = origin.ordinal_start.unwrap_or(0);
                let end = origin.ordinal_end.unwrap_or(start);
                start < cutoff && end < cutoff
            }
            None => true,
        })
        .cloned()
        .collect()
}

fn common_prefix_len(a: &[ActivePathNode], b: &[ActivePathNode]) -> usize {
    a.iter()
        .zip(b)
        .take_while(|(left, right)| left.id == right.id)
        .count()
}

fn delegated_payload(message: &str) -> Option<String> {
    let (_, payload) = message.split_once("Payload:")?;
    let task = payload.trim();
    if task.is_empty() {
        // Older rollouts place the real payload in a sibling
        // `encrypted_content` item. There is no plaintext to index locally.
        return None;
    }
    Some(truncate(task, USER_PROMPT_CAP))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn write_rollout(name: &str, rows: &[serde_json::Value]) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "agent-arboretum-{name}-{}.jsonl",
            std::process::id()
        ));
        let body = rows
            .iter()
            .map(serde_json::Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&path, body).unwrap();
        path
    }

    fn write_segment(
        session_id: &str,
        segment_id: Option<&str>,
        rows: &[serde_json::Value],
    ) -> PathBuf {
        let suffix = segment_id.map(|id| format!("_{id}")).unwrap_or_default();
        let path = std::env::temp_dir().join(format!(
            "rollout-2026-11-27T00-00-00-{session_id}{suffix}.jsonl"
        ));
        let body = rows
            .iter()
            .map(serde_json::Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn merges_resume_segments_and_branches_only_on_rewind() {
        let session_id = "00000000-0000-0000-0000-000000000001";
        let initial = write_segment(
            session_id,
            None,
            &[
                json!({"timestamp":"2026-11-27T00:00:00Z","ordinal":0,"type":"session_meta","payload":{"id":session_id,"cwd":"/work","thread_source":"user"}}),
                json!({"timestamp":"2026-11-27T00:00:01Z","ordinal":1,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"A"}]}}),
                json!({"timestamp":"2026-11-27T00:00:02Z","ordinal":2,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer A"}]}}),
                json!({"timestamp":"2026-11-27T00:00:03Z","ordinal":3,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"B"}]}}),
                json!({"timestamp":"2026-11-27T00:00:04Z","ordinal":4,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer B"}]}}),
            ],
        );
        let continued = write_segment(
            session_id,
            Some("00000000-0000-0000-0000-000000000002"),
            &[
                json!({"timestamp":"2026-11-27T00:01:00Z","ordinal":5,"type":"session_meta","payload":{"id":session_id,"cwd":"/work","thread_source":"user","history_base":{"thread_id":session_id,"end_ordinal_exclusive":5}}}),
                json!({"timestamp":"2026-11-27T00:01:01Z","ordinal":6,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"C"}]}}),
                json!({"timestamp":"2026-11-27T00:01:02Z","ordinal":7,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer C"}]}}),
            ],
        );
        let rewound = write_segment(
            session_id,
            Some("00000000-0000-0000-0000-000000000003"),
            &[
                json!({"timestamp":"2026-11-27T00:02:00Z","ordinal":3,"type":"session_meta","payload":{"id":session_id,"cwd":"/work","thread_source":"user","history_base":{"thread_id":session_id,"end_ordinal_exclusive":3}}}),
                json!({"timestamp":"2026-11-27T00:02:01Z","ordinal":4,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"B edited"}]}}),
                json!({"timestamp":"2026-11-27T00:02:02Z","ordinal":5,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"edited answer"}]}}),
            ],
        );
        let parts = [&initial, &continued, &rewound]
            .iter()
            .map(|path| parse_codex_file(path, 0).unwrap())
            .collect();
        let out = merge_codex_segments(parts);
        for path in [initial, continued, rewound] {
            std::fs::remove_file(path).ok();
        }

        assert_eq!(out.nodes.len(), 5);
        assert_eq!(
            out.nodes
                .iter()
                .filter(|node| matches!(node.kind, NodeKind::RollbackMarker))
                .count(),
            1
        );
        let edited = out
            .nodes
            .iter()
            .find(|node| node.user_prompt.as_deref() == Some("B edited"))
            .unwrap();
        let a = out
            .nodes
            .iter()
            .find(|node| node.user_prompt.as_deref() == Some("A"))
            .unwrap();
        assert_eq!(edited.parent.as_ref(), Some(&a.id));
        assert!(out.edges.iter().any(|edge| {
            edge.to == edited.id && edge.from == a.id && matches!(edge.kind, EdgeKind::Fork)
        }));
        let c = out
            .nodes
            .iter()
            .find(|node| node.user_prompt.as_deref() == Some("C"))
            .unwrap();
        assert!(!out
            .edges
            .iter()
            .any(|edge| edge.to == c.id && matches!(edge.kind, EdgeKind::Fork)));
        assert!(edited.is_live);
        assert!(!c.is_live);
    }

    #[test]
    fn records_subagent_activity_on_the_spawning_turn() {
        let path = write_rollout(
            "agent-activity",
            &[
                json!({"timestamp":"2026-08-12T00:00:00Z","type":"session_meta","payload":{"id":"parent","cwd":"/tmp","thread_source":"user"}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"delegate this"}}),
                json!({"timestamp":"2026-08-12T00:00:02Z","type":"event_msg","payload":{"type":"sub_agent_activity","event_id":"ev-1","occurred_at_ms":1234,"agent_thread_id":"child","agent_path":"/root/check","kind":"started"}}),
                json!({"timestamp":"2026-08-12T00:00:03Z","type":"event_msg","payload":{"type":"task_complete"}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();
        std::fs::remove_file(path).ok();
        assert_eq!(out.nodes.len(), 1);
        assert_eq!(out.agent_activities.len(), 1);
        let a = &out.agent_activities[0];
        assert_eq!(a.parent_node_id.0, "codex:parent:0");
        assert_eq!(a.agent_session_id, "child");
        assert_eq!(a.kind, "started");
    }

    #[test]
    fn parses_response_item_only_turns_from_new_codex_logs() {
        let path = write_rollout(
            "response-only-turns",
            &[
                json!({"timestamp":"2026-08-30T00:00:00Z","type":"session_meta","payload":{"id":"session","cwd":"/work","thread_source":"user"}}),
                json!({"timestamp":"2026-08-30T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>generated</environment_context>"}]}}),
                json!({"timestamp":"2026-08-30T00:00:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"first real\nprompt"}]}}),
                json!({"timestamp":"2026-08-30T00:00:03Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"first answer"}]}}),
                json!({"timestamp":"2026-08-30T00:00:04Z","type":"response_item","payload":{"type":"custom_tool_call","name":"exec"}}),
                json!({"timestamp":"2026-08-30T00:01:00Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"second real prompt"}]}}),
                json!({"timestamp":"2026-08-30T00:01:01Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"second answer"}]}}),
                json!({"timestamp":"2026-08-30T00:01:02Z","type":"event_msg","payload":{"type":"task_complete"}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();
        std::fs::remove_file(path).ok();

        assert_eq!(out.nodes.len(), 2);
        assert_eq!(
            out.nodes[0].user_prompt.as_deref(),
            Some("first real\nprompt")
        );
        assert_eq!(
            out.nodes[1].user_prompt.as_deref(),
            Some("second real prompt")
        );
        assert!(out.nodes[0].searchable_text.contains("first answer"));
        assert_eq!(out.nodes[0].tool_summary.counts.get("exec"), Some(&1));
        assert!(!out.nodes[0].searchable_text.contains("environment_context"));
    }

    #[test]
    fn keeps_mid_response_compaction_inside_the_same_turn() {
        let path = write_rollout(
            "mid-response-compaction",
            &[
                json!({"timestamp":"2026-12-12T13:00:00Z","ordinal":0,"type":"session_meta","payload":{"id":"session","cwd":"/work","thread_source":"user"}}),
                json!({"timestamp":"2026-12-12T13:00:01Z","ordinal":1,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"plan it"}]}}),
                json!({"timestamp":"2026-12-12T13:00:02Z","ordinal":2,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"working"}]}}),
                json!({"timestamp":"2026-12-12T13:00:03Z","ordinal":3,"type":"compacted","payload":{"message":"","replacement_history":[],"retained_context":{"assistant_messages_incomplete":true}}}),
                json!({"timestamp":"2026-12-12T13:00:04Z","ordinal":4,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"final answer"}]}}),
                json!({"timestamp":"2026-12-12T13:00:05Z","ordinal":5,"type":"event_msg","payload":{"type":"task_complete"}}),
                json!({"timestamp":"2026-12-12T13:01:00Z","ordinal":6,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"next question"}]}}),
                json!({"timestamp":"2026-12-12T13:01:01Z","ordinal":7,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"next answer"}]}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();

        assert_eq!(out.nodes.len(), 2);
        assert!(!out
            .nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::CompactBoundary)));
        let first = &out.nodes[0];
        assert_eq!(first.user_prompt.as_deref(), Some("plan it"));
        assert!(first.searchable_text.contains("working"));
        assert!(first.searchable_text.contains("final answer"));
        let transcript = crate::transcript::read_transcript(
            &path,
            Provider::Codex,
            first.byte_start,
            first.byte_end,
        )
        .unwrap();
        assert!(transcript.iter().any(|event| {
            event.kind == "assistant" && event.text.as_deref() == Some("final answer")
        }));
        assert!(transcript
            .iter()
            .any(|event| event.kind == "compact_summary"));
        assert_eq!(out.nodes[1].parent.as_ref(), Some(&first.id));

        std::fs::remove_file(path).ok();
    }

    #[test]
    fn keeps_running_task_compaction_inside_turn_when_messages_are_complete() {
        let path = write_rollout(
            "running-task-compaction",
            &[
                json!({"timestamp":"2026-12-17T15:25:49Z","ordinal":0,"type":"session_meta","payload":{"id":"session","cwd":"/work","thread_source":"user"}}),
                json!({"timestamp":"2026-12-17T15:25:50Z","ordinal":1,"type":"event_msg","payload":{"type":"task_started"}}),
                json!({"timestamp":"2026-12-17T15:25:51Z","ordinal":2,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"plan it"}]}}),
                json!({"timestamp":"2026-12-17T15:25:52Z","ordinal":3,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"first update"}]}}),
                json!({"timestamp":"2026-12-17T15:28:13Z","ordinal":4,"type":"compacted","payload":{"message":"","replacement_history":[],"retained_context":{"assistant_messages_incomplete":false,"incomplete":false,"user_messages_incomplete":false}}}),
                json!({"timestamp":"2026-12-17T15:28:17Z","ordinal":5,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"continued after compact"}]}}),
                json!({"timestamp":"2026-12-17T15:32:38Z","ordinal":6,"type":"event_msg","payload":{"type":"task_complete"}}),
                json!({"timestamp":"2026-12-17T15:38:48Z","ordinal":7,"type":"event_msg","payload":{"type":"task_started"}}),
                json!({"timestamp":"2026-12-17T15:38:49Z","ordinal":8,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"next question"}]}}),
                json!({"timestamp":"2026-12-17T15:38:53Z","ordinal":9,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"next answer"}]}}),
                json!({"timestamp":"2026-12-17T15:41:07Z","ordinal":10,"type":"event_msg","payload":{"type":"task_complete"}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();

        assert_eq!(out.nodes.len(), 2);
        assert!(!out
            .nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::CompactBoundary)));
        let first = &out.nodes[0];
        assert_eq!(first.user_prompt.as_deref(), Some("plan it"));
        assert!(first.searchable_text.contains("first update"));
        assert!(first.searchable_text.contains("continued after compact"));
        let transcript = crate::transcript::read_transcript(
            &path,
            Provider::Codex,
            first.byte_start,
            first.byte_end,
        )
        .unwrap();
        assert!(transcript.iter().any(|event| {
            event.kind == "assistant" && event.text.as_deref() == Some("continued after compact")
        }));
        assert_eq!(out.nodes[1].parent.as_ref(), Some(&first.id));

        std::fs::remove_file(path).ok();
    }

    #[test]
    fn keeps_completed_compaction_as_a_graph_boundary() {
        let path = write_rollout(
            "completed-compaction",
            &[
                json!({"timestamp":"2026-12-12T13:00:00Z","ordinal":0,"type":"session_meta","payload":{"id":"session","cwd":"/work","thread_source":"user"}}),
                json!({"timestamp":"2026-12-12T13:00:01Z","ordinal":1,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"first"}]}}),
                json!({"timestamp":"2026-12-12T13:00:02Z","ordinal":2,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}}),
                json!({"timestamp":"2026-12-12T13:00:03Z","ordinal":3,"type":"event_msg","payload":{"type":"task_complete"}}),
                json!({"timestamp":"2026-12-12T13:00:04Z","ordinal":4,"type":"compacted","payload":{"message":"summary","replacement_history":[],"retained_context":{"assistant_messages_incomplete":false}}}),
                json!({"timestamp":"2026-12-12T13:01:00Z","ordinal":5,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"second"}]}}),
                json!({"timestamp":"2026-12-12T13:01:01Z","ordinal":6,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();
        std::fs::remove_file(path).ok();

        assert_eq!(out.nodes.len(), 3);
        assert!(matches!(out.nodes[1].kind, NodeKind::CompactBoundary));
        assert_eq!(out.nodes[2].parent.as_ref(), Some(&out.nodes[1].id));
        assert!(out.edges.iter().any(|edge| {
            edge.from == out.nodes[1].id
                && edge.to == out.nodes[2].id
                && matches!(edge.kind, EdgeKind::CompactContinuation)
        }));
    }

    #[test]
    fn coalesces_old_response_and_event_user_message_pair() {
        let path = write_rollout(
            "dual-user-record",
            &[
                json!({"timestamp":"2026-08-12T00:00:00Z","type":"session_meta","payload":{"id":"session","cwd":"/work","thread_source":"user"}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"one prompt"}]}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"one prompt"}}),
                json!({"timestamp":"2026-08-12T00:00:02Z","type":"event_msg","payload":{"type":"agent_message","message":"answer"}}),
                json!({"timestamp":"2026-08-12T00:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();
        std::fs::remove_file(path).ok();

        assert_eq!(out.nodes.len(), 1);
        assert_eq!(out.nodes[0].user_prompt.as_deref(), Some("one prompt"));
        assert_eq!(
            out.nodes[0].searchable_text.matches("one prompt").count(),
            1
        );
    }

    #[test]
    fn snapshots_model_and_effort_per_turn() {
        let path = write_rollout(
            "per-turn-runtime",
            &[
                json!({"timestamp":"2026-08-12T00:00:00Z","type":"session_meta","payload":{"id":"session","cwd":"/work","thread_source":"user"}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"event_msg","payload":{"type":"task_started"}}),
                json!({"timestamp":"2026-08-12T00:00:02Z","type":"turn_context","payload":{"model":"gpt-a","effort":"high"}}),
                json!({"timestamp":"2026-08-12T00:00:03Z","type":"event_msg","payload":{"type":"user_message","message":"first"}}),
                json!({"timestamp":"2026-08-12T00:00:04Z","type":"event_msg","payload":{"type":"task_complete"}}),
                json!({"timestamp":"2026-08-12T00:01:01Z","type":"event_msg","payload":{"type":"task_started"}}),
                json!({"timestamp":"2026-08-12T00:01:02Z","type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":{"cwd":"/work/next","model":"gpt-b","reasoning_effort":"xhigh"}}}),
                json!({"timestamp":"2026-08-12T00:01:03Z","type":"event_msg","payload":{"type":"user_message","message":"second"}}),
                json!({"timestamp":"2026-08-12T00:01:04Z","type":"event_msg","payload":{"type":"task_complete"}}),
                json!({"timestamp":"2026-08-12T00:02:01Z","type":"event_msg","payload":{"type":"task_started"}}),
                json!({"timestamp":"2026-08-12T00:02:02Z","type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":{"model":"gpt-c","reasoning_effort":null}}}),
                json!({"timestamp":"2026-08-12T00:02:03Z","type":"event_msg","payload":{"type":"user_message","message":"third"}}),
                json!({"timestamp":"2026-08-12T00:02:04Z","type":"event_msg","payload":{"type":"task_complete"}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();
        std::fs::remove_file(path).ok();

        assert_eq!(out.nodes.len(), 3);
        assert_eq!(out.nodes[0].model.as_deref(), Some("gpt-a"));
        assert_eq!(out.nodes[0].effort.as_deref(), Some("high"));
        assert_eq!(out.nodes[1].model.as_deref(), Some("gpt-b"));
        assert_eq!(out.nodes[1].effort.as_deref(), Some("xhigh"));
        assert_eq!(out.nodes[2].model.as_deref(), Some("gpt-c"));
        assert_eq!(out.nodes[2].effort, None);
    }

    #[test]
    fn side_chat_starts_after_task_started_not_injected_boundary() {
        let path = write_rollout(
            "side-structural-boundary",
            &[
                json!({"timestamp":"2026-08-12T00:00:00Z","type":"session_meta","payload":{"id":"side","cwd":"/work","forked_from_id":"parent","thread_source":"tui_side_chat"}}),
                json!({"timestamp":"2026-08-12T00:00:00Z","type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"side policy"}]}}),
                json!({"timestamp":"2026-08-12T00:00:00Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"wording that is deliberately not matched"}]}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"event_msg","payload":{"type":"task_started"}}),
                json!({"timestamp":"2026-08-12T00:00:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"the real side prompt"}]}}),
                json!({"timestamp":"2026-08-12T00:00:03Z","type":"event_msg","payload":{"type":"agent_message","message":"answer"}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();
        std::fs::remove_file(path).ok();

        assert_eq!(out.nodes.len(), 1);
        assert_eq!(out.nodes[0].seq, 0);
        assert_eq!(
            out.nodes[0].user_prompt.as_deref(),
            Some("the real side prompt")
        );
        assert!(!out.nodes[0]
            .searchable_text
            .contains("deliberately not matched"));
    }

    #[test]
    fn reads_subagent_identity_runtime_and_lifecycle() {
        let path = write_rollout(
            "agent-meta",
            &[
                json!({"timestamp":"2026-08-12T00:00:00Z","type":"session_meta","payload":{"id":"child","cwd":"/work","forked_from_id":"parent","thread_source":"subagent","parent_thread_id":"parent","agent_path":"/root/check","agent_nickname":"Ada","source":{"subagent":{"thread_spawn":{"depth":2}}}}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"event_msg","payload":{"type":"task_started"}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"turn_context","payload":{"cwd":"/work/sub","model":"gpt-test","effort":"ultra"}}),
                json!({"timestamp":"2026-08-12T00:00:02Z","type":"event_msg","payload":{"type":"user_message","message":"inspect it"}}),
                json!({"timestamp":"2026-08-12T00:00:05Z","type":"event_msg","payload":{"type":"task_complete","duration_ms":3000,"time_to_first_token_ms":250,"last_agent_message":"done"}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();
        std::fs::remove_file(path).ok();
        assert_eq!(out.nodes[0].model.as_deref(), Some("gpt-test"));
        assert_eq!(out.nodes[0].effort.as_deref(), Some("ultra"));
        let s = out.session.unwrap();
        assert_eq!(s.thread_source.as_deref(), Some("subagent"));
        assert_eq!(s.parent_thread_id.as_deref(), Some("parent"));
        assert_eq!(s.agent_depth, Some(2));
        assert_eq!(s.model.as_deref(), Some("gpt-test"));
        assert_eq!(s.effort.as_deref(), Some("ultra"));
        assert_eq!(s.cwd.as_deref(), Some("/work/sub"));
        assert_eq!(s.task_status.as_deref(), Some("completed"));
        assert_eq!(s.task_duration_ms, Some(3000));
        assert_eq!(s.last_agent_message.as_deref(), Some("done"));
    }

    #[test]
    fn subagent_view_starts_at_activation_and_uses_delegated_task() {
        let path = write_rollout(
            "agent-boundary",
            &[
                json!({"timestamp":"2026-08-12T00:00:00Z","type":"session_meta","payload":{"id":"child","cwd":"/work","forked_from_id":"parent","thread_source":"subagent","parent_thread_id":"parent","agent_path":"/root/check","source":{"subagent":{"thread_spawn":{"depth":1}}}}}),
                json!({"timestamp":"2026-08-11T23:50:00Z","type":"session_meta","payload":{"id":"parent","thread_source":"user"}}),
                json!({"timestamp":"2026-08-11T23:51:00Z","type":"event_msg","payload":{"type":"user_message","message":"copied parent prompt"}}),
                json!({"timestamp":"2026-08-11T23:51:01Z","type":"event_msg","payload":{"type":"agent_message","message":"copied parent response"}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"event_msg","payload":{"type":"task_started"}}),
                json!({"timestamp":"2026-08-12T00:00:01Z","type":"turn_context","payload":{"cwd":"/work/child","model":"gpt-test","effort":"ultra"}}),
                json!({"timestamp":"2026-08-12T00:00:02Z","type":"inter_agent_communication_metadata","payload":{"trigger_turn":true}}),
                json!({"timestamp":"2026-08-12T00:00:02Z","type":"response_item","payload":{"type":"agent_message","author":"/root","recipient":"/root/check","content":[{"type":"input_text","text":"Message Type: NEW_TASK\nTask name: /root/check\nSender: /root\nPayload:\nInspect only the parser boundary"}]}}),
                json!({"timestamp":"2026-08-12T00:00:03Z","type":"event_msg","payload":{"type":"agent_message","message":"checking the child-only segment"}}),
                json!({"timestamp":"2026-08-12T00:00:04Z","type":"response_item","payload":{"type":"function_call","name":"exec_command"}}),
                json!({"timestamp":"2026-08-12T00:00:05Z","type":"event_msg","payload":{"type":"task_complete","last_agent_message":"done"}}),
            ],
        );
        let out = parse_codex_file(&path, 0).unwrap();
        let child_segment = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).ok();

        assert_eq!(out.nodes.len(), 1);
        let node = &out.nodes[0];
        assert_eq!(
            node.user_prompt.as_deref(),
            Some("Inspect only the parser boundary")
        );
        assert_eq!(node.model.as_deref(), Some("gpt-test"));
        assert_eq!(node.effort.as_deref(), Some("ultra"));
        assert_eq!(node.tool_summary.counts.get("exec_command"), Some(&1));
        assert!(!node.searchable_text.contains("copied parent"));
        let visible_raw = String::from_utf8_lossy(
            &child_segment[node.byte_start as usize..node.byte_end as usize],
        );
        assert!(!visible_raw.contains("copied parent prompt"));
        assert!(visible_raw.contains("Inspect only the parser boundary"));

        let session = out.session.unwrap();
        assert_eq!(
            session.agent_task.as_deref(),
            Some("Inspect only the parser boundary")
        );
        assert_eq!(session.cwd.as_deref(), Some("/work/child"));
        assert_eq!(session.task_status.as_deref(), Some("completed"));
    }
}
