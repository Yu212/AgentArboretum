use crate::state::AppState;
use agent_arboretum_core::{
    NodeLocation, NodeRow, Provider, SearchHit, SessionRow, Store, TokenUsage,
};
use agent_arboretum_providers::{
    build_tool_trace, read_byte_range, read_compaction, read_transcript, CompactBeforeMessage,
    ToolEvent, TranscriptEvent,
};
use base64::Engine;
use globset::{GlobBuilder, GlobMatcher};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;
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
pub async fn list_providers(state: State<'_, AppState>) -> Result<Vec<ProviderStatus>, String> {
    let sessions = state.store.list_sessions().await.map_err(to_err)?;
    let mut codex = 0i64;
    let mut claude = 0i64;
    let mut agy = 0i64;
    for s in sessions.iter().filter(|s| s.thread_source != "subagent") {
        match s.provider.as_str() {
            "codex" => codex += 1,
            "claude" => claude += 1,
            "agy" => agy += 1,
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
    let agy_mtime = state
        .store
        .provider_last_mtime(Provider::Agy)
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
        ProviderStatus {
            provider: "agy".into(),
            log_root: "~/.gemini/antigravity-cli/conversations".into(),
            session_count: agy,
            last_log_mtime: agy_mtime,
            cleanup_period_days: None,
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
    pub cwd_pattern: Option<String>,
}

impl TreeFilter {
    fn matches_session(&self, r: &SessionRow, cwd: Option<&CwdPattern>) -> bool {
        if !self.matches_session_without_cwd(r) {
            return false;
        }
        cwd.is_none_or(|pattern| {
            r.cwd
                .as_deref()
                .is_some_and(|session_cwd| pattern.matches(session_cwd))
        })
    }

    fn matches_session_without_cwd(&self, r: &SessionRow) -> bool {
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
        true
    }
}

/// A deliberately small, directory-oriented glob language. Literal paths and
/// glob matches both denote a directory scope: once an ancestor matches, all
/// of its descendants match too. Relative patterns can start at any depth;
/// absolute patterns stay anchored at the filesystem root.
#[derive(Debug)]
enum CwdPattern {
    Literal { path: PathBuf, anchored: bool },
    Glob(GlobMatcher),
}

impl CwdPattern {
    fn compile(raw: Option<&str>) -> Result<Option<Self>, String> {
        let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        if raw.chars().any(|c| matches!(c, '[' | ']' | '{' | '}')) {
            return Err("directory filter supports only * , ** and ? wildcards".into());
        }

        let anchored = Path::new(raw).is_absolute();
        if !raw.contains('*') && !raw.contains('?') {
            return Ok(Some(Self::Literal {
                path: PathBuf::from(raw),
                anchored,
            }));
        }

        let pattern = if anchored {
            raw.to_string()
        } else {
            format!("**/{raw}")
        };
        let glob = GlobBuilder::new(&pattern)
            .literal_separator(true)
            .case_insensitive(cfg!(windows))
            .build()
            .map_err(|e| format!("invalid directory filter: {e}"))?;
        Ok(Some(Self::Glob(glob.compile_matcher())))
    }

    fn matches(&self, cwd: &str) -> bool {
        let cwd = Path::new(cwd);
        match self {
            Self::Literal { path, anchored } => {
                if *anchored {
                    cwd.starts_with(path)
                } else {
                    cwd.ancestors().any(|ancestor| ancestor.ends_with(path))
                }
            }
            Self::Glob(matcher) => cwd.ancestors().any(|ancestor| matcher.is_match(ancestor)),
        }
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
    pub thread_source: String,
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
    pub primary_cwd: Option<String>,
    pub session_count: i64,
    pub main_session_count: i64,
    pub side_session_count: i64,
    pub node_count: i64,
    /// Sessions in this tree, root first, then descendants.
    pub sessions: Vec<SessionSummary>,
}

#[tauri::command]
pub async fn list_trees(
    state: State<'_, AppState>,
    filter: TreeFilter,
) -> Result<Vec<TreeSummary>, String> {
    build_tree_summaries(&state.store, filter, None).await
}

/// Resolve pinned tree/session targets independently of the active list
/// filters. The UI stores a tree id alongside every pin, so returning compact
/// tree summaries is enough to render both target kinds without shipping the
/// entire unfiltered tree list to the webview.
#[tauri::command]
pub async fn list_pinned_trees(
    state: State<'_, AppState>,
    tree_ids: Vec<String>,
) -> Result<Vec<TreeSummary>, String> {
    let only_tree_ids: HashSet<String> = tree_ids.into_iter().collect();
    if only_tree_ids.is_empty() {
        return Ok(Vec::new());
    }
    build_tree_summaries(&state.store, TreeFilter::default(), Some(&only_tree_ids)).await
}

async fn build_tree_summaries(
    store: &Store,
    filter: TreeFilter,
    only_tree_ids: Option<&HashSet<String>>,
) -> Result<Vec<TreeSummary>, String> {
    let cwd_pattern = CwdPattern::compile(filter.cwd_pattern.as_deref())?;
    let rows: Vec<SessionRow> = store
        .list_sessions()
        .await
        .map_err(to_err)?
        .into_iter()
        .filter(|s| s.thread_source != "subagent")
        .collect();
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
            if only_tree_ids.is_some_and(|ids| !ids.contains(&tree_id)) {
                return None;
            }
            // Skip the entire tree if no session in it matches the filter —
            // matching one session is enough to include the whole tree.
            let matching_session_ids: HashSet<String> = group
                .iter()
                .filter(|s| filter.matches_session(s, cwd_pattern.as_ref()))
                .map(|s| s.session_id.clone())
                .collect();
            if matching_session_ids.is_empty() {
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
            let primary_cwd = if cwd_pattern.is_some() {
                group
                    .iter()
                    .filter(|s| matching_session_ids.contains(s.session_id.as_str()))
                    .filter_map(|s| {
                        s.cwd
                            .clone()
                            .map(|cwd| (s.last_ts.or(s.first_ts).unwrap_or(0), cwd))
                    })
                    .max_by_key(|(activity, _)| *activity)
                    .map(|(_, cwd)| cwd)
            } else {
                root.cwd.clone().or_else(|| {
                    group
                        .iter()
                        .filter_map(|s| {
                            s.cwd
                                .clone()
                                .map(|cwd| (s.last_ts.or(s.first_ts).unwrap_or(0), cwd))
                        })
                        .max_by_key(|(activity, _)| *activity)
                        .map(|(_, cwd)| cwd)
                })
            };
            let side_session_count = group
                .iter()
                .filter(|s| s.thread_source == "tui_side_chat")
                .count() as i64;
            let main_session_count = group.len() as i64 - side_session_count;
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
                    thread_source: s.thread_source,
                    forked_from_session: s.forked_from_session,
                })
                .collect();
            Some(TreeSummary {
                tree_id,
                title: root.display_title(),
                provider: root.provider,
                latest_activity_ts: latest,
                primary_cwd,
                session_count: sessions.len() as i64,
                main_session_count,
                side_session_count,
                node_count,
                sessions,
            })
        })
        .collect();
    trees.sort_by(|a, b| b.latest_activity_ts.cmp(&a.latest_activity_ts));
    Ok(trees)
}

#[derive(Debug, Serialize)]
pub struct DirectorySummary {
    pub path: String,
    pub session_count: i64,
    pub tree_count: i64,
    pub latest_activity_ts: Option<i64>,
}

/// Compact cwd facets for the directory filter's autocomplete. The active
/// cwd pattern is intentionally ignored so users can replace it without first
/// clearing the field; provider and time filters still apply.
#[tauri::command]
pub async fn list_directories(
    state: State<'_, AppState>,
    filter: TreeFilter,
) -> Result<Vec<DirectorySummary>, String> {
    #[derive(Default)]
    struct Acc {
        sessions: i64,
        trees: HashSet<String>,
        latest: Option<i64>,
    }

    let rows: Vec<SessionRow> = state
        .store
        .list_sessions()
        .await
        .map_err(to_err)?
        .into_iter()
        .filter(|s| s.thread_source != "subagent")
        .collect();
    let by_id = session_index(&rows);
    let mut by_cwd: HashMap<String, Acc> = HashMap::new();
    for row in rows
        .iter()
        .filter(|row| filter.matches_session_without_cwd(row))
    {
        let Some(cwd) = row.cwd.as_ref() else {
            continue;
        };
        let acc = by_cwd.entry(cwd.clone()).or_default();
        acc.sessions += 1;
        acc.trees.insert(tree_id_for(&by_id, &row.session_id));
        let activity = row.last_ts.or(row.first_ts);
        acc.latest = acc.latest.max(activity);
    }
    let mut directories: Vec<DirectorySummary> = by_cwd
        .into_iter()
        .map(|(path, acc)| DirectorySummary {
            path,
            session_count: acc.sessions,
            tree_count: acc.trees.len() as i64,
            latest_activity_ts: acc.latest,
        })
        .collect();
    directories.sort_by(|a, b| {
        b.latest_activity_ts
            .cmp(&a.latest_activity_ts)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(directories)
}

// ============================================================================
// Graph views: tree-level (whole family) and session-level (single session)
// ============================================================================

#[derive(Clone, Debug, Serialize)]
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
    pub model: Option<String>,
    pub effort: Option<String>,
    pub tools: Vec<(String, u32)>,
    /// Token accounting for the turn, when reported by the provider.
    pub usage: Option<TokenUsage>,
    /// Which session in the tree this node lives in.
    pub session_id: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct EdgeView {
    pub from: String,
    pub to: String,
    pub kind: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TreeSession {
    pub session_id: String,
    pub provider: String,
    pub thread_source: String,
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
    let sessions: Vec<SessionRow> = state
        .store
        .list_sessions()
        .await
        .map_err(to_err)?
        .into_iter()
        .filter(|s| s.thread_source != "subagent")
        .collect();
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
            thread_source: s.thread_source.clone(),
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
    pub thread_source: String,
    pub title: String,
    pub cwd: Option<String>,
    pub file_path: String,
    pub node_count: i64,
    pub last_prompt: Option<String>,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    pub forked_from_session: Option<String>,
    /// Main session plus all recursive side-chat descendants grouped into it.
    pub included_sessions: Vec<TreeSession>,
    /// Cross-session links that cross the grouped view's boundary. Internal
    /// side-chat links are already real graph edges and are omitted here.
    pub relations: Vec<SessionRelation>,
    pub nodes: Vec<NodeView>,
    pub edges: Vec<EdgeView>,
}

#[derive(Debug, Serialize)]
pub struct SessionRelation {
    pub id: String,
    pub kind: String,
    pub from: RelationEndpoint,
    pub to: RelationEndpoint,
}

#[derive(Debug, Serialize)]
pub struct RelationEndpoint {
    pub session_id: String,
    pub view_session_id: String,
    pub session_title: String,
    pub thread_source: String,
    pub node_id: String,
    pub node_label: String,
    pub started_at: Option<i64>,
}

#[tauri::command]
pub async fn get_session_view(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<SessionView, String> {
    let sessions = state.store.list_sessions().await.map_err(to_err)?;
    let by_id = session_index(&sessions);
    let session_id = grouped_session_id_for(&by_id, &session_id);
    let row = require_session(&sessions, &session_id)?.clone();
    let tree_id = tree_id_for(&by_id, &session_id);
    let mut included_ids = vec![session_id.clone()];
    let mut index = 0;
    while index < included_ids.len() {
        let parent = included_ids[index].clone();
        for child in sessions.iter().filter(|candidate| {
            candidate.thread_source == "tui_side_chat"
                && candidate.forked_from_session.as_deref() == Some(parent.as_str())
        }) {
            if !included_ids.contains(&child.session_id) {
                included_ids.push(child.session_id.clone());
            }
        }
        index += 1;
    }
    let included_sessions: Vec<TreeSession> = included_ids
        .iter()
        .filter_map(|id| {
            sessions
                .iter()
                .find(|candidate| &candidate.session_id == id)
        })
        .map(tree_session_from_row)
        .collect();
    let mut nodes: Vec<NodeView> = Vec::new();
    for id in &included_ids {
        nodes.extend(
            state
                .store
                .session_nodes(id)
                .await
                .map_err(to_err)?
                .into_iter()
                .map(|node| node_row_to_view(node, id.clone())),
        );
    }
    let edges = state
        .store
        .edges_within(&included_ids)
        .await
        .map_err(to_err)?
        .into_iter()
        .map(|(from, to, kind)| EdgeView { from, to, kind })
        .collect();
    let relations = session_relations(&state.store, &sessions, &tree_id, &included_ids).await?;
    let title = if row.thread_source == "subagent" {
        row.agent_task
            .clone()
            .or_else(|| row.agent_path.clone())
            .unwrap_or_else(|| "agent session".into())
    } else {
        row.display_title()
    };
    Ok(SessionView {
        session_id: row.session_id,
        tree_id,
        title,
        provider: row.provider,
        thread_source: row.thread_source,
        cwd: row.cwd,
        file_path: row.file_path,
        node_count: nodes.len() as i64,
        last_prompt: row.last_prompt,
        first_ts: row.first_ts,
        last_ts: row.last_ts,
        forked_from_session: row.forked_from_session,
        included_sessions,
        relations,
        nodes,
        edges,
    })
}

fn tree_session_from_row(row: &SessionRow) -> TreeSession {
    TreeSession {
        session_id: row.session_id.clone(),
        provider: row.provider.clone(),
        thread_source: row.thread_source.clone(),
        title: row.display_title(),
        cwd: row.cwd.clone(),
        file_path: row.file_path.clone(),
        forked_from_session: row.forked_from_session.clone(),
    }
}

async fn session_relations(
    store: &Store,
    sessions: &[SessionRow],
    tree_id: &str,
    included_session_ids: &[String],
) -> Result<Vec<SessionRelation>, String> {
    let family_ids = tree_session_ids(sessions, tree_id);
    let by_session: HashMap<&str, &SessionRow> = sessions
        .iter()
        .map(|session| (session.session_id.as_str(), session))
        .collect();
    let mut nodes: HashMap<String, RelationEndpoint> = HashMap::new();
    for id in &family_ids {
        let Some(session) = by_session.get(id.as_str()) else {
            continue;
        };
        for node in store.session_nodes(id).await.map_err(to_err)? {
            nodes.insert(
                node.id.clone(),
                RelationEndpoint {
                    session_id: id.clone(),
                    view_session_id: grouped_session_id_for(&by_session, id),
                    session_title: session.display_title(),
                    thread_source: session.thread_source.clone(),
                    node_id: node.id,
                    node_label: node.user_prompt.unwrap_or(node.title),
                    started_at: node.started_at,
                },
            );
        }
    }
    let included: HashSet<&str> = included_session_ids.iter().map(String::as_str).collect();
    let mut relations = Vec::new();
    for (from_id, to_id, kind) in store.edges_within(&family_ids).await.map_err(to_err)? {
        let (Some(from), Some(to)) = (nodes.get(&from_id), nodes.get(&to_id)) else {
            continue;
        };
        let from_inside = included.contains(from.session_id.as_str());
        let to_inside = included.contains(to.session_id.as_str());
        if from.session_id == to.session_id || from_inside == to_inside {
            continue;
        }
        relations.push(SessionRelation {
            id: format!("{}->{}", from.node_id, to.node_id),
            kind,
            from: RelationEndpoint {
                session_id: from.session_id.clone(),
                view_session_id: from.view_session_id.clone(),
                session_title: from.session_title.clone(),
                thread_source: from.thread_source.clone(),
                node_id: from.node_id.clone(),
                node_label: from.node_label.clone(),
                started_at: from.started_at,
            },
            to: RelationEndpoint {
                session_id: to.session_id.clone(),
                view_session_id: to.view_session_id.clone(),
                session_title: to.session_title.clone(),
                thread_source: to.thread_source.clone(),
                node_id: to.node_id.clone(),
                node_label: to.node_label.clone(),
                started_at: to.started_at,
            },
        });
    }
    relations.sort_by_key(|relation| {
        relation
            .from
            .started_at
            .or(relation.to.started_at)
            .unwrap_or_default()
    });
    Ok(relations)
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
        model: n.model,
        effort: n.effort,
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
            if s.thread_source != "subagent"
                && s.forked_from_session.as_deref() == Some(id.as_str())
            {
                stack.push(s.session_id.clone());
            }
        }
    }
    family
}

/// Build a quick index from session_id → SessionRow. Used by callers that
/// need to walk the forked_from_session chain repeatedly.
fn session_index(sessions: &[SessionRow]) -> HashMap<&str, &SessionRow> {
    sessions
        .iter()
        .map(|s| (s.session_id.as_str(), s))
        .collect()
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

/// Side chats are always rendered inside their nearest non-side ancestor.
/// Accepting physical side ids here keeps search hits and old saved links
/// usable while exposing one canonical session view to the frontend.
fn grouped_session_id_for(by_id: &HashMap<&str, &SessionRow>, session_id: &str) -> String {
    let mut cur = session_id.to_string();
    let mut seen = HashSet::new();
    while let Some(row) = by_id.get(cur.as_str()) {
        if row.thread_source != "tui_side_chat" || !seen.insert(cur.clone()) {
            break;
        }
        match &row.forked_from_session {
            Some(parent) if by_id.contains_key(parent.as_str()) => cur = parent.clone(),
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
pub async fn get_node(state: State<'_, AppState>, node_id: String) -> Result<NodeDetail, String> {
    let loc = require_node_loc(&state.store, &node_id).await?;
    let provider = parse_provider(&loc.provider)?;
    let file_path = loc.file_path.clone();
    let byte_start = loc.byte_start;
    let byte_end = loc.byte_end;
    let mut events: Vec<TranscriptEvent> = tokio::task::spawn_blocking(move || {
        read_transcript(Path::new(&file_path), provider, byte_start, byte_end)
    })
    .await
    .map_err(to_err)?
    .map_err(to_err)?;
    // Codex records starts/interactions in the parent turn, while completion
    // lives in the child rollout. Add a compact synthetic completion event so
    // the transcript still tells the whole chronological story; full output
    // remains in the Agents tab.
    let activities = state
        .store
        .agent_activities_for_node(&node_id)
        .await
        .map_err(to_err)?;
    if !activities.is_empty() {
        let session_rows = state.store.list_sessions().await.map_err(to_err)?;
        let direct_ids: HashSet<&str> = activities
            .iter()
            .map(|a| a.agent_session_id.as_str())
            .collect();
        for s in session_rows
            .iter()
            .filter(|s| direct_ids.contains(s.session_id.as_str()))
        {
            let Some(status) = s.task_status.as_deref() else {
                continue;
            };
            if status != "completed" && status != "aborted" {
                continue;
            }
            let path = s.agent_path.clone().unwrap_or_else(|| "agent".into());
            events.push(TranscriptEvent {
                kind: "agent_activity".into(),
                ts_ms: s.last_ts.unwrap_or(0),
                text: Some(format!("{status}: {path}")),
                agent_thread_id: Some(s.session_id.clone()),
                agent_path: s.agent_path.clone(),
                agent_activity_kind: Some(status.into()),
                ..Default::default()
            });
        }
        events.sort_by_key(|e| e.ts_ms);
    }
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

// ============================================================================
// Inline visualizations
// ============================================================================

const MAX_VISUALIZATION_BYTES: u64 = 1_000_000;
const MAX_TRANSCRIPT_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct VisualizationDocument {
    pub path: String,
    pub fragment: String,
    pub size_bytes: u64,
    pub modified_at_ms: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct TranscriptImage {
    pub path: String,
    pub data_url: String,
    pub size_bytes: u64,
}

/// Read a local image referenced by Markdown in a transcript. Relative paths
/// belong to the selected node's working directory; absolute paths are kept
/// absolute. Returning a data URL avoids granting the webview general file
/// access.
#[tauri::command]
pub async fn get_transcript_image(
    state: State<'_, AppState>,
    node_id: String,
    source: String,
) -> Result<TranscriptImage, String> {
    let loc = require_node_loc(&state.store, &node_id).await?;
    let cwd = loc.cwd;
    tokio::task::spawn_blocking(move || load_transcript_image(&source, cwd.as_deref()))
        .await
        .map_err(to_err)?
}

fn load_transcript_image(source: &str, cwd: Option<&str>) -> Result<TranscriptImage, String> {
    if source.is_empty() || source.contains('\0') {
        return Err("image path is empty or invalid".into());
    }
    let source_path = Path::new(source);
    let path = if source_path.is_absolute() {
        source_path.to_path_buf()
    } else {
        let cwd =
            cwd.ok_or_else(|| "node has no working directory for a relative image".to_string())?;
        Path::new(cwd).join(source_path)
    };

    let link_meta = std::fs::symlink_metadata(&path)
        .map_err(|error| format!("cannot read image metadata: {error}"))?;
    if link_meta.file_type().is_symlink() || !link_meta.is_file() {
        return Err("image source must be a regular, non-symlink file".into());
    }

    let file = std::fs::File::open(&path).map_err(|error| format!("cannot open image: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("cannot read image metadata: {error}"))?;
    if !metadata.is_file() {
        return Err("image source must be a regular file".into());
    }
    if metadata.len() > MAX_TRANSCRIPT_IMAGE_BYTES {
        return Err(format!(
            "image exceeds the {} byte limit",
            MAX_TRANSCRIPT_IMAGE_BYTES
        ));
    }

    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_TRANSCRIPT_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read image: {error}"))?;
    if bytes.len() as u64 > MAX_TRANSCRIPT_IMAGE_BYTES {
        return Err(format!(
            "image exceeds the {} byte limit",
            MAX_TRANSCRIPT_IMAGE_BYTES
        ));
    }
    let mime = image_mime(&bytes)
        .ok_or_else(|| "image must be a PNG, JPEG, GIF, or WebP file".to_string())?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(TranscriptImage {
        path: path.to_string_lossy().into_owned(),
        data_url: format!("data:{mime};base64,{encoded}"),
        size_bytes: metadata.len(),
    })
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Read an HTML fragment referenced by a `visualize` content marker.
///
/// Rendering happens in a script-only sandbox in the UI. Keeping file access
/// here lets us reject links, unexpectedly large files, and full HTML
/// documents before any untrusted markup reaches the webview.
#[tauri::command]
pub async fn get_visualization(path: String) -> Result<VisualizationDocument, String> {
    tokio::task::spawn_blocking(move || load_visualization(Path::new(&path)))
        .await
        .map_err(to_err)?
}

fn load_visualization(path: &Path) -> Result<VisualizationDocument, String> {
    if !path.is_absolute() {
        return Err("visualization path must be absolute".into());
    }
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html"))
    {
        return Err("visualization source must be an .html file".into());
    }

    let link_meta = std::fs::symlink_metadata(path)
        .map_err(|error| format!("cannot read visualization metadata: {error}"))?;
    if link_meta.file_type().is_symlink() || !link_meta.is_file() {
        return Err("visualization source must be a regular, non-symlink file".into());
    }

    // Check the metadata on the opened handle as well. This narrows the race
    // between the path check above and opening the file, and gives us the size
    // of the object we will actually read.
    let file =
        std::fs::File::open(path).map_err(|error| format!("cannot open visualization: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("cannot read visualization metadata: {error}"))?;
    if !metadata.is_file() {
        return Err("visualization source must be a regular file".into());
    }
    if metadata.len() > MAX_VISUALIZATION_BYTES {
        return Err(format!(
            "visualization exceeds the {} byte limit",
            MAX_VISUALIZATION_BYTES
        ));
    }

    // The bounded read protects against a file growing after the metadata
    // check. Fragment files are UTF-8 by contract.
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_VISUALIZATION_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read visualization: {error}"))?;
    if bytes.len() as u64 > MAX_VISUALIZATION_BYTES {
        return Err(format!(
            "visualization exceeds the {} byte limit",
            MAX_VISUALIZATION_BYTES
        ));
    }
    let fragment = String::from_utf8(bytes)
        .map_err(|_| "visualization source must be valid UTF-8".to_string())?;
    validate_visualization_fragment(&fragment)?;

    let modified_at_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64);
    Ok(VisualizationDocument {
        path: path.to_string_lossy().into_owned(),
        fragment,
        size_bytes: metadata.len(),
        modified_at_ms,
    })
}

fn validate_visualization_fragment(fragment: &str) -> Result<(), String> {
    let lower = fragment.to_ascii_lowercase();
    if lower.contains("<!doctype")
        || ["html", "head", "body"]
            .iter()
            .any(|tag| contains_html_tag(&lower, tag))
    {
        return Err("visualization source must be an HTML fragment, not a document".into());
    }
    Ok(())
}

fn contains_html_tag(lower: &str, tag: &str) -> bool {
    let marker = format!("<{tag}");
    lower.match_indices(&marker).any(|(start, _)| {
        lower[start + marker.len()..]
            .chars()
            .next()
            .is_none_or(|next| next.is_ascii_whitespace() || next == '>' || next == '/')
    })
}

// ============================================================================
// Collaboration agents attached to a conversation node
// ============================================================================

#[derive(Debug, Default, Serialize)]
pub struct AgentUsageSummary {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

#[derive(Debug, Serialize)]
pub struct AgentSummary {
    /// The Codex thread id used by `codex resume`.
    pub session_id: String,
    pub parent_session_id: Option<String>,
    pub direct: bool,
    pub agent_path: Option<String>,
    pub nickname: Option<String>,
    pub depth: Option<i64>,
    pub status: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cwd: Option<String>,
    pub task: Option<String>,
    pub result: Option<String>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub duration_ms: Option<i64>,
    pub time_to_first_token_ms: Option<i64>,
    pub node_count: i64,
    pub live_node_id: Option<String>,
    pub tool_count: u64,
    pub usage: AgentUsageSummary,
}

#[derive(Debug, Serialize)]
pub struct NodeAgents {
    pub node_id: String,
    pub agents: Vec<AgentSummary>,
}

#[tauri::command]
pub async fn get_node_agents(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<NodeAgents, String> {
    // Validate first so a stale/synthetic node id produces the same friendly
    // error as every other node command.
    require_node_loc(&state.store, &node_id).await?;
    let activities = state
        .store
        .agent_activities_for_node(&node_id)
        .await
        .map_err(to_err)?;
    let direct_ids: HashSet<String> = activities
        .iter()
        .map(|a| a.agent_session_id.clone())
        .collect();
    if direct_ids.is_empty() {
        return Ok(NodeAgents {
            node_id,
            agents: Vec::new(),
        });
    }

    let sessions = state.store.list_sessions().await.map_err(to_err)?;
    let mut included = direct_ids.clone();
    loop {
        let mut changed = false;
        for s in &sessions {
            if s.thread_source == "subagent"
                && s.parent_thread_id
                    .as_ref()
                    .is_some_and(|p| included.contains(p))
                && included.insert(s.session_id.clone())
            {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let interrupted_direct: HashSet<&str> = activities
        .iter()
        .filter(|a| a.kind == "interrupted")
        .map(|a| a.agent_session_id.as_str())
        .collect();
    let direct_started: HashMap<&str, i64> = activities
        .iter()
        .filter(|a| a.kind == "started")
        .map(|a| (a.agent_session_id.as_str(), a.occurred_at))
        .collect();

    let mut out = Vec::new();
    for s in sessions.iter().filter(|s| included.contains(&s.session_id)) {
        let nodes = state
            .store
            .session_nodes(&s.session_id)
            .await
            .map_err(to_err)?;
        let mut usage = AgentUsageSummary::default();
        let mut tool_count = 0u64;
        for n in &nodes {
            tool_count += parse_tool_summary(n.tool_summary_json.as_deref())
                .into_iter()
                .map(|(_, count)| u64::from(count))
                .sum::<u64>();
            if let Some(u) = n
                .token_usage_json
                .as_deref()
                .and_then(|j| serde_json::from_str::<TokenUsage>(j).ok())
            {
                usage.input += u64::from(u.input);
                usage.cached += u64::from(u.cached);
                usage.output += u64::from(u.output);
            }
        }
        let status = if interrupted_direct.contains(s.session_id.as_str()) {
            "interrupted".to_string()
        } else {
            s.task_status.clone().unwrap_or_else(|| "unknown".into())
        };
        out.push(AgentSummary {
            session_id: s.session_id.clone(),
            parent_session_id: s.parent_thread_id.clone(),
            direct: direct_ids.contains(&s.session_id),
            agent_path: s.agent_path.clone(),
            nickname: s.agent_nickname.clone(),
            depth: s.agent_depth,
            status,
            model: s.model.clone(),
            effort: s.effort.clone(),
            cwd: s.cwd.clone(),
            // Only the message delivered at the child activation boundary is
            // the delegated task. A child rollout may contain copied parent
            // history, so session first/last user prompts are not valid
            // fallbacks here.
            task: s.agent_task.clone(),
            result: s.last_agent_message.clone(),
            started_at: direct_started
                .get(s.session_id.as_str())
                .copied()
                .or(s.first_ts),
            ended_at: s.last_ts,
            duration_ms: s.task_duration_ms,
            time_to_first_token_ms: s.time_to_first_token_ms,
            node_count: s.node_count,
            live_node_id: nodes.iter().find(|n| n.is_live).map(|n| n.id.clone()),
            tool_count,
            usage,
        });
    }
    out.sort_by(|a, b| {
        a.started_at
            .cmp(&b.started_at)
            .then_with(|| a.agent_path.cmp(&b.agent_path))
    });
    Ok(NodeAgents {
        node_id,
        agents: out,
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
            (
                SpawnKind::Resume,
                result.new_session_id.clone(),
                Some(result.new_session_id),
            )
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
        ("agy", SpawnKind::Resume) => {
            format!("agy --conversation {}", sh_quote(&effective_session))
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
            let size = std::fs::metadata(&s.file_path)
                .map(|m| m.len())
                .unwrap_or(0);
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
        "agy" => AGY_PARSER_HINT,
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

const AGY_PARSER_HINT: &str = "\
Antigravity CLI stores each conversation in SQLite, with searchable text in the adjacent \
`conversation_summaries.db` database. The source path points at the per-conversation database, \
and this handoff's range is an exclusive step-index range rather than a byte range. \
Use `conversations_fts.user_body` / `agent_body` plus their `*_step_byte_offsets` columns \
for the conversation id (the source filename without `.db`) to reconstruct messages.";

// ============================================================================
// Search
// ============================================================================

#[tauri::command]
pub async fn search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<u32>,
    session_scope: Option<Vec<String>>,
    cwd_pattern: Option<String>,
) -> Result<Vec<SearchHit>, String> {
    let mut scope: Option<HashSet<String>> = session_scope.map(|v| v.into_iter().collect());
    if let Some(pattern) = CwdPattern::compile(cwd_pattern.as_deref())? {
        let path_scope: HashSet<String> = state
            .store
            .list_sessions()
            .await
            .map_err(to_err)?
            .into_iter()
            .filter(|s| s.thread_source != "subagent")
            .filter(|s| s.cwd.as_deref().is_some_and(|cwd| pattern.matches(cwd)))
            .map(|s| s.session_id)
            .collect();
        scope = Some(match scope {
            Some(existing) => existing.intersection(&path_scope).cloned().collect(),
            None => path_scope,
        });
    }
    let g = state.searcher.read().await;
    Ok(g.search(&query, limit.unwrap_or(50) as usize, scope.as_ref()))
}

#[tauri::command]
pub async fn get_raw_segment(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<String, String> {
    let loc = require_node_loc(&state.store, &node_id).await?;
    if loc.provider == "agy" {
        let provider = Provider::Agy;
        let path = loc.file_path.clone();
        let start = loc.byte_start;
        let end = loc.byte_end;
        let events = tokio::task::spawn_blocking(move || {
            read_transcript(Path::new(&path), provider, start, end)
        })
        .await
        .map_err(to_err)?
        .map_err(to_err)?;
        return serde_json::to_string_pretty(&events).map_err(to_err);
    }
    let path = loc.file_path.clone();
    let start = loc.byte_start;
    let end = loc.byte_end;
    let bytes = tokio::task::spawn_blocking(move || read_byte_range(Path::new(&path), start, end))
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

#[cfg(test)]
mod tests {
    use super::{
        load_transcript_image, load_visualization, validate_visualization_fragment, CwdPattern,
        MAX_TRANSCRIPT_IMAGE_BYTES,
    };
    use std::path::PathBuf;

    fn pattern(raw: &str) -> CwdPattern {
        CwdPattern::compile(Some(raw)).unwrap().unwrap()
    }

    #[test]
    fn literal_directory_includes_descendants_but_not_sibling_prefixes() {
        let p = pattern("/work/project");
        assert!(p.matches("/work/project"));
        assert!(p.matches("/work/project/src/bin"));
        assert!(!p.matches("/work/project-old"));
    }

    #[test]
    fn absolute_glob_matches_a_directory_scope() {
        let p = pattern("/**/a/*/b");
        assert!(p.matches("/home/user/a/one/b"));
        assert!(p.matches("/home/user/a/one/b/src"));
        assert!(!p.matches("/home/user/a/one/c"));
    }

    #[test]
    fn relative_patterns_can_start_at_any_depth() {
        let p = pattern("research/**/common_modulus_?");
        assert!(p.matches("/home/user/projects/research/math/common_modulus_4"));
        assert!(p.matches("/home/user/projects/research/math/common_modulus_4/tmp"));
        assert!(!p.matches("/home/user/projects/archive/common_modulus_4"));
    }

    fn visualization_fixture(name: &str, contents: &[u8]) -> (PathBuf, PathBuf) {
        let directory = std::env::temp_dir().join(format!(
            "agent-arboretum-visualization-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(name);
        std::fs::write(&path, contents).unwrap();
        (directory, path)
    }

    #[test]
    fn transcript_image_loader_accepts_absolute_and_cwd_relative_pngs() {
        let (directory, path) = visualization_fixture("diagram.png", b"\x89PNG\r\n\x1a\nfixture");
        let absolute = load_transcript_image(path.to_str().unwrap(), None).unwrap();
        assert!(absolute.data_url.starts_with("data:image/png;base64,"));
        let relative = load_transcript_image("diagram.png", directory.to_str()).unwrap();
        assert_eq!(relative.path, path.to_string_lossy());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn transcript_image_loader_rejects_missing_non_images_and_oversized_files() {
        let (directory, text_path) = visualization_fixture("notes.txt", b"not an image");
        assert!(load_transcript_image(text_path.to_str().unwrap(), None).is_err());
        assert!(load_transcript_image("missing.png", directory.to_str()).is_err());

        let oversized_path = directory.join("large.png");
        let oversized = std::fs::File::create(&oversized_path).unwrap();
        oversized.set_len(MAX_TRANSCRIPT_IMAGE_BYTES + 1).unwrap();
        assert!(load_transcript_image(oversized_path.to_str().unwrap(), None).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn visualization_loader_accepts_a_bounded_html_fragment() {
        let (directory, path) = visualization_fixture(
            "chart.html",
            b"<div id=\"chart\"><script>document.body.dataset.ready='1'</script></div>",
        );
        let document = load_visualization(&path).unwrap();
        assert!(document.fragment.contains("id=\"chart\""));
        assert_eq!(document.size_bytes, document.fragment.len() as u64);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn visualization_loader_rejects_non_html_and_invalid_utf8() {
        let (directory, text_path) = visualization_fixture("chart.txt", b"<div></div>");
        assert!(load_visualization(&text_path).is_err());
        let html_path = directory.join("invalid.html");
        std::fs::write(&html_path, [0xff, 0xfe]).unwrap();
        assert!(load_visualization(&html_path).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn visualization_loader_rejects_documents_and_oversized_files() {
        assert!(validate_visualization_fragment("<!doctype html><html></html>").is_err());
        assert!(validate_visualization_fragment("<div>html fragment</div>").is_ok());
        // Similar custom-element names must not be mistaken for document tags.
        assert!(validate_visualization_fragment("<bodyguard-view></bodyguard-view>").is_ok());

        let oversized = vec![b'x'; super::MAX_VISUALIZATION_BYTES as usize + 1];
        let (directory, path) = visualization_fixture("large.html", &oversized);
        assert!(load_visualization(&path).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn visualization_loader_rejects_symlinks() {
        use std::os::unix::fs::symlink;

        let (directory, target) = visualization_fixture("target.html", b"<div></div>");
        let link = directory.join("linked.html");
        symlink(target, &link).unwrap();
        assert!(load_visualization(&link).is_err());

        let image_target = directory.join("target.png");
        std::fs::write(&image_target, b"\x89PNG\r\n\x1a\nfixture").unwrap();
        let image_link = directory.join("linked.png");
        symlink(image_target, &image_link).unwrap();
        assert!(load_transcript_image(image_link.to_str().unwrap(), None).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
