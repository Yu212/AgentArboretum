use crate::state::AppState;
use agent_arboretum_core::{
    NodeLocation, NodeRow, Provider, SearchHit, SessionRow, Store, TokenUsage,
};
use agent_arboretum_providers::{
    build_tool_trace, read_byte_range, read_compaction, read_transcript, CompactBeforeMessage,
    ToolEvent, TranscriptEvent,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use tauri::State;

// ============================================================================
// Vocabulary
// ============================================================================
// - tree    : a fork family — one root session plus every session forked from
//             it (transitively). `tree_id` is the root session's id.
// - session : a single CLI session (one JSONL file). Belongs to exactly one tree.
// - node    : one row in the per-session graph (Turn / CompactBoundary /
//             RollbackMarker / SessionRoot). `seq` is its position within the
//             session in emission order.
// ============================================================================

#[derive(Debug, Serialize)]
pub struct ProviderStatus {
    pub provider: String,
    pub log_root: String,
    pub session_count: i64,
    pub last_log_mtime: Option<i64>,
    /// Claude only — pulled from `~/.claude/settings.json`. Number of days
    /// Claude keeps logs before pruning them; null if not configured.
    pub cleanup_period_days: Option<i64>,
}

#[tauri::command]
pub async fn list_providers(
    state: State<'_, AppState>,
) -> Result<Vec<ProviderStatus>, String> {
    let sessions = state.store.list_sessions().await.map_err(to_err)?;
    let mut codex = 0i64;
    let mut claude = 0i64;
    for s in &sessions {
        match s.provider.as_str() {
            "codex" => codex += 1,
            "claude" => claude += 1,
            _ => {}
        }
    }
    let codex_mtime = state
        .store
        .provider_last_mtime(Provider::Codex)
        .await
        .map_err(to_err)?;
    let claude_mtime = state
        .store
        .provider_last_mtime(Provider::Claude)
        .await
        .map_err(to_err)?;
    Ok(vec![
        ProviderStatus {
            provider: "codex".into(),
            log_root: "~/.codex/sessions".into(),
            session_count: codex,
            last_log_mtime: codex_mtime,
            cleanup_period_days: None,
        },
        ProviderStatus {
            provider: "claude".into(),
            log_root: "~/.claude/projects".into(),
            session_count: claude,
            last_log_mtime: claude_mtime,
            cleanup_period_days: read_claude_cleanup_period_days(),
        },
    ])
}

fn read_claude_cleanup_period_days() -> Option<i64> {
    let home = std::env::var_os("HOME")?;
    let path = std::path::PathBuf::from(home).join(".claude/settings.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("cleanupPeriodDays").and_then(|x| x.as_i64())
}

// ============================================================================
// Listing trees + sessions
// ============================================================================

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TreeFilter {
    pub provider: Option<String>,
    pub since_ts: Option<i64>,
    pub until_ts: Option<i64>,
    pub cwd_prefix: Option<String>,
}

impl TreeFilter {
    /// A tree matches if any of its sessions matches.
    fn matches_session(&self, r: &SessionRow) -> bool {
        if let Some(p) = &self.provider {
            if r.provider != *p {
                return false;
            }
        }
        if let Some(since) = self.since_ts {
            if r.last_ts.or(r.first_ts).unwrap_or(0) < since {
                return false;
            }
        }
        if let Some(until) = self.until_ts {
            if r.first_ts.or(r.last_ts).unwrap_or(i64::MAX) > until {
                return false;
            }
        }
        if let Some(prefix) = &self.cwd_prefix {
            if !r.cwd.as_deref().unwrap_or("").starts_with(prefix) {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Serialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub tree_id: String,
    pub provider: String,
    pub cwd: Option<String>,
    pub title: String,
    pub file_path: String,
    pub node_count: i64,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    /// The session this one was forked from (if any). Always points to
    /// another session within the same tree.
    pub forked_from_session: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TreeSummary {
    /// = root session_id. Stable identifier the UI keys off.
    pub tree_id: String,
    pub title: String,
    pub provider: String,
    pub latest_activity_ts: Option<i64>,
    pub session_count: i64,
    pub node_count: i64,
    /// Sessions in this tree, root first, then descendants.
    pub sessions: Vec<SessionSummary>,
}

#[tauri::command]
pub async fn list_trees(
    state: State<'_, AppState>,
    filter: TreeFilter,
) -> Result<Vec<TreeSummary>, String> {
    let rows = state.store.list_sessions().await.map_err(to_err)?;
    let by_id = session_index(&rows);

    // Group sessions by their tree_id (the effective root each one rolls up
    // into).
    let mut groups: HashMap<String, Vec<SessionRow>> = HashMap::new();
    for s in &rows {
        let tid = tree_id_for(&by_id, &s.session_id);
        groups.entry(tid).or_default().push(s.clone());
    }

    let mut trees: Vec<TreeSummary> = groups
        .into_iter()
        .filter_map(|(tree_id, mut group)| {
            // Skip the entire tree if no session in it matches the filter —
            // matching one session is enough to include the whole tree.
            if !group.iter().any(|s| filter.matches_session(s)) {
                return None;
            }
            // Root first, then breadth-first by parent chain to keep parents
            // before children.
            group.sort_by(|a, b| {
                let ar = a.forked_from_session.is_some() as u8;
                let br = b.forked_from_session.is_some() as u8;
                ar.cmp(&br)
                    .then_with(|| a.first_ts.cmp(&b.first_ts))
                    .then_with(|| a.session_id.cmp(&b.session_id))
            });
            let root = group
                .iter()
                .find(|s| s.session_id == tree_id)
                .cloned()
                .unwrap_or_else(|| group[0].clone());
            let latest = group.iter().filter_map(|s| s.last_ts).max();
            let node_count = group.iter().map(|s| s.node_count).sum();
            let sessions: Vec<SessionSummary> = group
                .into_iter()
                .map(|s| SessionSummary {
                    tree_id: tree_id.clone(),
                    // Latest prompt is the most useful label for session
                    // rows in the tree list — each row tells you where the
                    // session is now, not where it started.
                    title: s.latest_title(),
                    session_id: s.session_id,
                    provider: s.provider,
                    cwd: s.cwd,
                    file_path: s.file_path,
                    node_count: s.node_count,
                    first_ts: s.first_ts,
                    last_ts: s.last_ts,
                    forked_from_session: s.forked_from_session,
                })
                .collect();
            Some(TreeSummary {
                tree_id,
                title: root.display_title(),
                provider: root.provider,
                latest_activity_ts: latest,
                session_count: sessions.len() as i64,
                node_count,
                sessions,
            })
        })
        .collect();
    trees.sort_by(|a, b| b.latest_activity_ts.cmp(&a.latest_activity_ts));
    Ok(trees)
}

// ============================================================================
// Graph views: tree-level (whole family) and session-level (single session)
// ============================================================================

#[derive(Debug, Serialize)]
pub struct NodeView {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub seq: i64,
    pub parent_id: Option<String>,
    pub is_sidechain: bool,
    pub interrupted: bool,
    /// True for the live tip of its session — what `resume` would land on.
    pub is_live: bool,
    pub started_at: Option<i64>,
    pub tools: Vec<(String, u32)>,
    /// Token accounting for the turn, when reported by the provider.
    pub usage: Option<TokenUsage>,
    /// Which session in the tree this node lives in.
    pub session_id: String,
}

#[derive(Debug, Serialize)]
pub struct EdgeView {
    pub from: String,
    pub to: String,
    pub kind: String,
}

#[derive(Debug, Serialize)]
pub struct TreeSession {
    pub session_id: String,
    pub provider: String,
    pub title: String,
    pub cwd: Option<String>,
    pub file_path: String,
    pub forked_from_session: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TreeView {
    pub tree_id: String,
    pub title: String,
    /// Every session in the tree (root first). Lets the UI pick the right
    /// session_id for actions when the user clicks a node belonging to a
    /// non-root session.
    pub sessions: Vec<TreeSession>,
    pub nodes: Vec<NodeView>,
    pub edges: Vec<EdgeView>,
}

#[tauri::command]
pub async fn get_tree_view(
    state: State<'_, AppState>,
    tree_id: String,
) -> Result<TreeView, String> {
    let sessions = state.store.list_sessions().await.map_err(to_err)?;
    let root = require_session(&sessions, &tree_id)
        .map_err(|_| format!("tree not found: {tree_id}"))?
        .clone();
    let tree_session_ids = tree_session_ids(&sessions, &tree_id);
    let tree_sessions: Vec<TreeSession> = tree_session_ids
        .iter()
        .filter_map(|sid| sessions.iter().find(|s| &s.session_id == sid))
        .map(|s| TreeSession {
            session_id: s.session_id.clone(),
            provider: s.provider.clone(),
            cwd: s.cwd.clone(),
            file_path: s.file_path.clone(),
            forked_from_session: s.forked_from_session.clone(),
            title: s.display_title(),
        })
        .collect();

    let mut nodes: Vec<NodeView> = Vec::new();
    for sid in &tree_session_ids {
        for n in state.store.session_nodes(sid).await.map_err(to_err)? {
            nodes.push(node_row_to_view(n, sid.clone()));
        }
    }
    let edges = state
        .store
        .edges_within(&tree_session_ids)
        .await
        .map_err(to_err)?
        .into_iter()
        .map(|(from, to, kind)| EdgeView { from, to, kind })
        .collect();

    let title = root.display_title();
    Ok(TreeView {
        tree_id: root.session_id,
        title,
        sessions: tree_sessions,
        nodes,
        edges,
    })
}

#[derive(Debug, Serialize)]
pub struct SessionView {
    pub session_id: String,
    pub tree_id: String,
    pub provider: String,
    pub title: String,
    pub cwd: Option<String>,
    pub file_path: String,
    pub node_count: i64,
    pub last_prompt: Option<String>,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    pub forked_from_session: Option<String>,
    pub nodes: Vec<NodeView>,
    pub edges: Vec<EdgeView>,
}

#[tauri::command]
pub async fn get_session_view(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<SessionView, String> {
    let sessions = state.store.list_sessions().await.map_err(to_err)?;
    let row = require_session(&sessions, &session_id)?.clone();
    let tree_id = tree_id_for(&session_index(&sessions), &session_id);
    let nodes: Vec<NodeView> = state
        .store
        .session_nodes(&session_id)
        .await
        .map_err(to_err)?
        .into_iter()
        .map(|n| node_row_to_view(n, session_id.clone()))
        .collect();
    let edges = state
        .store
        .edges_within(std::slice::from_ref(&session_id))
        .await
        .map_err(to_err)?
        .into_iter()
        .map(|(from, to, kind)| EdgeView { from, to, kind })
        .collect();
    let title = row.display_title();
    Ok(SessionView {
        session_id: row.session_id,
        tree_id,
        title,
        provider: row.provider,
        cwd: row.cwd,
        file_path: row.file_path,
        node_count: row.node_count,
        last_prompt: row.last_prompt,
        first_ts: row.first_ts,
        last_ts: row.last_ts,
        forked_from_session: row.forked_from_session,
        nodes,
        edges,
    })
}

fn node_row_to_view(n: NodeRow, session_id: String) -> NodeView {
    NodeView {
        id: n.id,
        // Prefer the full user_prompt; the truncated `title` is a fallback
        // for nodes that have no prompt (rare).
        label: n.user_prompt.unwrap_or(n.title),
        kind: n.kind,
        seq: n.seq,
        parent_id: n.parent_id,
        is_sidechain: n.is_sidechain,
        interrupted: n.interrupted,
        is_live: n.is_live,
        started_at: n.started_at,
        tools: parse_tool_summary(n.tool_summary_json.as_deref()),
        usage: n
            .token_usage_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<TokenUsage>(s).ok()),
        session_id,
    }
}

/// Decode the tool_summary_json blob into a list sorted by count (descending)
/// so the UI can render top-N badges directly. Returns empty on missing /
/// malformed JSON.
fn parse_tool_summary(json: Option<&str>) -> Vec<(String, u32)> {
    #[derive(Deserialize)]
    struct Shape {
        #[serde(default)]
        counts: BTreeMap<String, u32>,
    }
    let mut v: Vec<(String, u32)> = json
        .and_then(|s| serde_json::from_str::<Shape>(s).ok())
        .map(|t| t.counts.into_iter().collect())
        .unwrap_or_default();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v
}

/// All session_ids in the tree rooted at `tree_id`, root first, BFS.
fn tree_session_ids(sessions: &[SessionRow], tree_id: &str) -> Vec<String> {
    let mut family: Vec<String> = Vec::new();
    let mut stack = vec![tree_id.to_string()];
    while let Some(id) = stack.pop() {
        if family.contains(&id) {
            continue;
        }
        family.push(id.clone());
        for s in sessions {
            if s.forked_from_session.as_deref() == Some(id.as_str()) {
                stack.push(s.session_id.clone());
            }
        }
    }
    family
}

/// Build a quick index from session_id → SessionRow. Used by callers that
/// need to walk the forked_from_session chain repeatedly.
fn session_index(sessions: &[SessionRow]) -> HashMap<&str, &SessionRow> {
    sessions.iter().map(|s| (s.session_id.as_str(), s)).collect()
}

/// Climb `forked_from_session` until we hit a session whose parent isn't
/// indexed — that's the tree's root.
fn tree_id_for(by_id: &HashMap<&str, &SessionRow>, session_id: &str) -> String {
    let mut cur = session_id.to_string();
    while let Some(row) = by_id.get(cur.as_str()) {
        match &row.forked_from_session {
            Some(p) if by_id.contains_key(p.as_str()) => cur = p.clone(),
            _ => break,
        }
    }
    cur
}

/// Fetch a node's `NodeLocation` or return a UI-friendly error if it's not
/// indexed. Saves the `.await.map_err(to_err)?.ok_or_else(...)?` boilerplate
/// in every per-node command.
async fn require_node_loc(store: &Store, node_id: &str) -> Result<NodeLocation, String> {
    store
        .node_location(node_id)
        .await
        .map_err(to_err)?
        .ok_or_else(|| format!("node not found: {node_id}"))
}

/// Find a session row by id or return a UI-friendly error.
fn require_session<'a>(
    sessions: &'a [SessionRow],
    session_id: &str,
) -> Result<&'a SessionRow, String> {
    sessions
        .iter()
        .find(|s| s.session_id == session_id)
        .ok_or_else(|| format!("session not found: {session_id}"))
}

// ============================================================================
// Node detail
// ============================================================================

#[derive(Debug, Serialize)]
pub struct NodeDetail {
    pub id: String,
    pub provider: String,
    pub session_id: String,
    pub seq: i64,
    pub kind: String,
    pub title: String,
    pub user_prompt: Option<String>,
    pub cwd: Option<String>,
    pub is_sidechain: bool,
    pub file_path: String,
    pub byte_start: u64,
    pub byte_end: u64,
    pub events: Vec<TranscriptEvent>,
    pub tools: Vec<ToolEvent>,
}

#[tauri::command]
pub async fn get_node(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<NodeDetail, String> {
    let loc = require_node_loc(&state.store, &node_id).await?;
    let provider = parse_provider(&loc.provider)?;
    let file_path = loc.file_path.clone();
    let byte_start = loc.byte_start;
    let byte_end = loc.byte_end;
    let events: Vec<TranscriptEvent> = tokio::task::spawn_blocking(move || {
        read_transcript(Path::new(&file_path), provider, byte_start, byte_end)
    })
    .await
    .map_err(to_err)?
    .map_err(to_err)?;
    let tools = build_tool_trace(&events);
    Ok(NodeDetail {
        id: node_id,
        provider: loc.provider,
        session_id: loc.session_id,
        seq: loc.seq,
        kind: loc.kind,
        title: loc.title,
        user_prompt: loc.user_prompt,
        cwd: loc.cwd,
        is_sidechain: loc.is_sidechain,
        file_path: loc.file_path,
        byte_start,
        byte_end,
        events,
        tools,
    })
}

#[derive(Debug, Serialize)]
pub struct CompactionResult {
    pub node_id: String,
    pub provider: String,
    pub summary: String,
    pub before_messages: Vec<CompactBeforeMessage>,
    pub after_node_id: Option<String>,
}

#[tauri::command]
pub async fn get_compaction(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<CompactionResult, String> {
    let loc = require_node_loc(&state.store, &node_id).await?;
    if loc.kind != "compact_boundary" {
        return Err(format!("node is not a compact_boundary: {node_id}"));
    }
    let provider = parse_provider(&loc.provider)?;
    let file_path = loc.file_path.clone();
    let byte_start = loc.byte_start;
    let byte_end = loc.byte_end;
    let detail = tokio::task::spawn_blocking(move || {
        read_compaction(Path::new(&file_path), provider, byte_start, byte_end)
    })
    .await
    .map_err(to_err)?
    .map_err(to_err)?;

    let after_node_id = state
        .store
        .session_nodes(&loc.session_id)
        .await
        .map_err(to_err)?
        .into_iter()
        .find(|n| n.seq > loc.seq)
        .map(|n| n.id);

    Ok(CompactionResult {
        node_id,
        provider: loc.provider,
        summary: detail.summary,
        before_messages: detail.before_messages,
        after_node_id,
    })
}

#[derive(Debug, Serialize)]
pub struct RollbackResult {
    pub node_id: String,
    pub num_turns: i64,
    /// The node the post-rollback conversation continues at, if any. Lives
    /// at `marker.seq + 1` in the same session.
    pub next_node_id: Option<String>,
}

#[tauri::command]
pub async fn get_rollback(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<RollbackResult, String> {
    let loc = require_node_loc(&state.store, &node_id).await?;
    if loc.kind != "rollback_marker" {
        return Err(format!("node is not a rollback_marker: {node_id}"));
    }
    let num_turns: i64 = loc
        .user_prompt
        .as_deref()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let next_node_id = state
        .store
        .session_nodes(&loc.session_id)
        .await
        .map_err(to_err)?
        .into_iter()
        .find(|n| n.seq > loc.seq)
        .map(|n| n.id);
    Ok(RollbackResult {
        node_id,
        num_turns,
        next_node_id,
    })
}

// ============================================================================
// wezterm spawn + handoff
// ============================================================================

#[derive(Debug, Serialize)]
pub struct WezTermStatus {
    pub available: bool,
    pub version: Option<String>,
}

#[tauri::command]
pub fn check_wezterm() -> WezTermStatus {
    match Command::new("wezterm").arg("--version").output() {
        Ok(o) if o.status.success() => WezTermStatus {
            available: true,
            version: Some(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        },
        _ => WezTermStatus {
            available: false,
            version: None,
        },
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnKind {
    Resume,
    Fork,
}

#[derive(Debug, Serialize)]
pub struct SpawnResult {
    pub ok: bool,
    pub command_run: String,
    pub stderr_tail: String,
    /// When the spawn was a "fork from arbitrary node", this is the synthesised
    /// session id the agent is now resuming. UI can surface it so the user
    /// knows which session got created.
    pub forked_session_id: Option<String>,
}

#[tauri::command]
pub async fn spawn_session(
    state: State<'_, AppState>,
    provider: String,
    kind: SpawnKind,
    session_id: String,
    cwd: Option<String>,
    node_id: Option<String>,
) -> Result<SpawnResult, String> {
    let cwd = cwd.ok_or_else(|| "missing cwd".to_string())?;
    if !Path::new(&cwd).is_dir() {
        return Err(format!("cwd no longer exists on disk: {cwd}"));
    }

    // "Fork from this specific node" is implemented by synthesising a fresh
    // JSONL file that contains only the parent's history up to the target
    // — much more reliable than driving in-TUI rewind via keystrokes (which
    // races with the agent's startup screens and trust dialogs). The CLI is
    // then just told to resume the new session id.
    let (effective_kind, effective_session, forked) = match (kind, &node_id) {
        (SpawnKind::Fork, Some(nid)) => {
            let result = crate::fork::fork_at_node(&state.store, nid)
                .await
                .map_err(to_err)?;
            (SpawnKind::Resume, result.new_session_id.clone(), Some(result.new_session_id))
        }
        _ => (kind, session_id, None),
    };

    let agent_cmd = match (provider.as_str(), effective_kind) {
        ("codex", SpawnKind::Resume) => {
            format!("codex resume {}", sh_quote(&effective_session))
        }
        ("codex", SpawnKind::Fork) => {
            format!("codex fork {}", sh_quote(&effective_session))
        }
        ("claude", SpawnKind::Resume) => {
            format!("claude --resume {}", sh_quote(&effective_session))
        }
        ("claude", SpawnKind::Fork) => {
            format!(
                "claude --resume {} --fork-session",
                sh_quote(&effective_session)
            )
        }
        _ => return Err(format!("unsupported provider/kind: {provider} / {kind:?}")),
    };
    // Wrap in sh so Ctrl+C / exit lands back at a shell instead of closing
    // the pane — `exec $SHELL` replaces the wrapper with the user's
    // interactive shell when the agent process terminates.
    let wrapped = format!("{agent_cmd} ; exec \"${{SHELL:-/bin/sh}}\"");

    let mut cmd = Command::new("wezterm");
    cmd.args(["cli", "spawn", "--cwd", &cwd, "--", "sh", "-c", &wrapped]);
    let command_run = format!("{cmd:?}");
    let output = cmd.output().map_err(to_err)?;
    let stderr_tail: String = String::from_utf8_lossy(&output.stderr)
        .trim()
        .chars()
        .take(400)
        .collect();
    Ok(SpawnResult {
        ok: output.status.success(),
        command_run,
        stderr_tail,
        forked_session_id: forked,
    })
}

/// POSIX shell single-quote escape. We only ever pass session ids and cwds
/// through here, but defending against quote injection is cheap.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[derive(Debug, Serialize)]
pub struct HandoffInstructions {
    pub jsonl_path: String,
    pub byte_start: u64,
    pub byte_end: u64,
    pub source_provider: String,
    pub peer_provider: String,
    pub markdown: String,
}

#[tauri::command]
pub async fn get_handoff(
    state: State<'_, AppState>,
    target_kind: String,
    target_id: String,
    peer: String,
) -> Result<HandoffInstructions, String> {
    match target_kind.as_str() {
        "node" => {
            let loc = require_node_loc(&state.store, &target_id).await?;
            Ok(build_handoff(
                loc.provider,
                loc.file_path,
                loc.byte_start,
                loc.byte_end,
                Some(loc.session_id),
                peer,
            ))
        }
        "session" => {
            let sessions = state.store.list_sessions().await.map_err(to_err)?;
            let s = require_session(&sessions, &target_id)?.clone();
            let size = std::fs::metadata(&s.file_path).map(|m| m.len()).unwrap_or(0);
            Ok(build_handoff(
                s.provider,
                s.file_path,
                0,
                size,
                Some(s.session_id),
                peer,
            ))
        }
        other => Err(format!("unknown target_kind: {other}")),
    }
}

fn build_handoff(
    source_provider: String,
    jsonl_path: String,
    byte_start: u64,
    byte_end: u64,
    session_id: Option<String>,
    peer: String,
) -> HandoffInstructions {
    let parser_hint = match source_provider.as_str() {
        "codex" => CODEX_PARSER_HINT,
        "claude" => CLAUDE_PARSER_HINT,
        _ => "",
    };
    let session_line = session_id
        .as_deref()
        .map(|s| format!("- source session id: `{s}`\n"))
        .unwrap_or_default();
    let markdown = format!(
        "## Conversation log handoff\n\n\
         I'm passing you a previous conversation log so you can read it for context.\n\
         You do not need to re-run the source CLI — just open the file and parse it.\n\n\
         - source provider: {source_provider}\n\
         - JSONL path: `{jsonl_path}`\n\
         - byte range: `{byte_start}..{byte_end}` (entire file if range covers it)\n\
         {session_line}\n\
         ### How to read it\n\n\
         {parser_hint}\n",
    );
    HandoffInstructions {
        jsonl_path,
        byte_start,
        byte_end,
        source_provider,
        peer_provider: peer,
        markdown,
    }
}

const CODEX_PARSER_HINT: &str = "\
Codex rollouts are newline-delimited JSON. Each line is `{timestamp, type, payload}`.\n\
- `type=\"session_meta\"` is the header (`id`, `cwd`, `forked_from_id`).\n\
- `type=\"event_msg\"` carries user input (`payload.type=\"user_message\"`) and \
assistant messages (`payload.type=\"agent_message\"`).\n\
- `type=\"response_item\"` carries tool calls (`payload.type=\"function_call\"`) \
and their outputs (`payload.type=\"function_call_output\"`); pair them by `call_id`.\n\
- `type=\"compacted\"` carries the compact summary and `replacement_history`.\n\n\
Skim line by line, group by user_message → next user_message, and you have one turn.";

const CLAUDE_PARSER_HINT: &str = "\
Claude Code stores conversations as newline-delimited JSON. Each line has a `type`.\n\
- `type=\"user\"` with non-`tool_result` `message.content` starts a turn.\n\
- `type=\"assistant\"` carries the model's response; `message.content[]` includes \
`text`, `thinking`, and `tool_use` items.\n\
- `type=\"user\"` with `message.content[].type=\"tool_result\"` is the output of \
the prior assistant tool_use (match by `tool_use_id`).\n\
- `isCompactSummary: true` on a user message marks a /compact boundary; the body \
is the summary.\n\
- `forkedFrom: {sessionId, messageUuid}` on a user message marks a fork point.\n\n\
Skim line by line, group by user (non-tool_result) → next user, and you have one turn.";

// ============================================================================
// Search
// ============================================================================

#[tauri::command]
pub async fn search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<u32>,
    session_scope: Option<Vec<String>>,
) -> Result<Vec<SearchHit>, String> {
    let g = state.searcher.read().await;
    let scope: Option<HashSet<String>> = session_scope.map(|v| v.into_iter().collect());
    Ok(g.search(&query, limit.unwrap_or(50) as usize, scope.as_ref()))
}

#[tauri::command]
pub async fn get_raw_segment(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<String, String> {
    let loc = require_node_loc(&state.store, &node_id).await?;
    let path = loc.file_path.clone();
    let start = loc.byte_start;
    let end = loc.byte_end;
    let bytes = tokio::task::spawn_blocking(move || {
        read_byte_range(Path::new(&path), start, end)
    })
    .await
    .map_err(to_err)?
    .map_err(to_err)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn parse_provider(s: &str) -> Result<Provider, String> {
    Provider::from_db_str(s).ok_or_else(|| format!("unknown provider: {s}"))
}

fn to_err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}
