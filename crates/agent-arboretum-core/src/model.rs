use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Codex,
    Claude,
}

impl Provider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Provider::Codex => "codex",
            Provider::Claude => "claude",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "codex" => Some(Provider::Codex),
            "claude" => Some(Provider::Claude),
            _ => None,
        }
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NodeId(pub String);

impl NodeId {
    pub fn new(provider: Provider, session_id: &str, seq: u32) -> Self {
        Self(format!("{}:{}:{}", provider.as_str(), session_id, seq))
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Turn,
    CompactBoundary,
    RollbackMarker,
    SessionRoot,
}

impl NodeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeKind::Turn => "turn",
            NodeKind::CompactBoundary => "compact_boundary",
            NodeKind::RollbackMarker => "rollback_marker",
            NodeKind::SessionRoot => "session_root",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Sequential,
    Fork,
    Sidechain,
    CompactContinuation,
}

impl EdgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EdgeKind::Sequential => "sequential",
            EdgeKind::Fork => "fork",
            EdgeKind::Sidechain => "sidechain",
            EdgeKind::CompactContinuation => "compact_continuation",
        }
    }
}

/// Per-turn tool summary. Counts per tool name so the UI can render badges
/// without re-reading the full transcript.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolSummary {
    pub counts: BTreeMap<String, u32>,
    pub unpaired: u32,
}

impl ToolSummary {
    pub fn bump(&mut self, name: &str) {
        *self.counts.entry(name.to_string()).or_insert(0) += 1;
    }
    pub fn total(&self) -> u32 {
        self.counts.values().copied().sum()
    }
}

/// Per-turn token accounting, normalised across providers so the UI can show
/// one consistent picture. `input`/`cached` split the prompt into fresh vs
/// cache-reused tokens (cache hit ratio = `cached / (input + cached)`);
/// `context_used`/`context_window` drive the per-node context-fill bar.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Fresh (non-cached) prompt tokens.
    pub input: u32,
    /// Prompt tokens served from the cache (the "hit").
    pub cached: u32,
    /// Output tokens (includes reasoning tokens where the provider reports them).
    pub output: u32,
    /// Cumulative context size at this turn's end.
    pub context_used: u32,
    /// Model's max context window; 0 when unknown (e.g. Claude, derived from
    /// the model id heuristically and left 0 if we can't tell).
    pub context_window: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub provider: Provider,
    pub session_id: String,
    /// Position within the session, in emission order. Increments on every
    /// emitted node regardless of kind (Turn / CompactBoundary / RollbackMarker).
    pub seq: u32,
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
    pub title: String,
    pub user_prompt: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
    pub cwd: Option<String>,
    pub is_sidechain: bool,
    /// One of this turn's tool calls was cancelled mid-flight (user hit Esc).
    /// Surfaces on the node so you can tell apart "no reply yet" from
    /// "reply was killed".
    pub interrupted: bool,
    /// True for the *live* turn of its session — the leaf the CLI's `resume`
    /// would land on. All other leaves (from rewind / rollback) are dead
    /// branches that can't be resumed directly.
    pub is_live: bool,
    pub file_path: String,
    pub byte_start: u64,
    pub byte_end: u64,
    pub tool_summary: ToolSummary,
    /// Token accounting for the turn, when the provider reported it.
    pub token_usage: Option<TokenUsage>,
    /// Concatenated text used for fuzzy search: user prompt + assistant text.
    /// Tool args / output are intentionally excluded so matches surface
    /// conversation, not shell noise. Truncated per turn so the in-memory
    /// nucleo index can score every node on each keystroke.
    pub searchable_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub session_id: String,
    pub provider: Provider,
    pub file_path: String,
    pub cwd: Option<String>,
    pub forked_from_session: Option<String>,
    pub ai_title: Option<String>,
    pub last_prompt: Option<String>,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
}
