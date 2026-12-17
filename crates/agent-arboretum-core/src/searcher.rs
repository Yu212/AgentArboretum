//! In-memory fuzzy search index over every node's `searchable_text`.
//! Uses nucleo-matcher (fzf-style scoring + match positions) so a fresh
//! score is computed on every keystroke without going through SQLite.
use crate::store::Store;
use anyhow::Result;
use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::Serialize;
use sqlx::Row;
use std::collections::HashSet;

#[derive(Clone, Debug, Serialize)]
pub struct SearchHit {
    pub node_id: String,
    pub score: u32,
    /// Byte offsets into `text` where the match characters land — UI uses
    /// these to highlight the same `<mark>` regions fzf shows.
    pub indices: Vec<u32>,
    /// Truncated turn text used for snippet rendering.
    pub snippet: String,
    pub session_id: String,
    /// Main session whose grouped view contains `session_id`. For ordinary
    /// sessions this is identical to `session_id`; side chats climb to their
    /// nearest non-side ancestor.
    pub view_session_id: String,
    pub tree_id: String,
    pub kind: String,
    pub title: String,
    pub seq: i64,
    pub provider: String,
    pub cwd: Option<String>,
}

#[derive(Clone)]
struct Entry {
    node_id: String,
    session_id: String,
    view_session_id: String,
    tree_id: String,
    kind: String,
    title: String,
    seq: i64,
    provider: String,
    cwd: Option<String>,
    text: String,
}

/// Loads every node's searchable_text into memory once and answers queries
/// by re-scoring all entries on each call. With ~10k turns and snippets
/// capped at a few KB this is comfortably sub-millisecond.
pub struct Searcher {
    entries: Vec<Entry>,
}

impl Searcher {
    pub async fn load(store: &Store) -> Result<Self> {
        // Precompute every session's tree_id (= the root we get to by
        // walking forked_from_session up while it's still in the index).
        let sessions = store.list_sessions().await?;
        let by_id: std::collections::HashMap<String, &crate::store::SessionRow> =
            sessions.iter().map(|s| (s.session_id.clone(), s)).collect();
        let tree_id_of = |sid: &str| -> String {
            let mut cur = sid.to_string();
            while let Some(row) = by_id.get(&cur) {
                match &row.forked_from_session {
                    Some(p) if by_id.contains_key(p) => cur = p.clone(),
                    _ => break,
                }
            }
            cur
        };
        let view_session_id_of = |sid: &str| -> String {
            let mut cur = sid.to_string();
            let mut seen = HashSet::new();
            while let Some(row) = by_id.get(&cur) {
                if row.thread_source != "tui_side_chat" || !seen.insert(cur.clone()) {
                    break;
                }
                match &row.forked_from_session {
                    Some(parent) if by_id.contains_key(parent) => cur = parent.clone(),
                    _ => break,
                }
            }
            cur
        };
        let rows = sqlx::query(
            "SELECT n.id, n.session_id, n.kind, n.title, n.seq, \
                    COALESCE(n.searchable_text, COALESCE(n.user_prompt, n.title)) AS txt, \
                    s.provider, s.cwd \
             FROM nodes n JOIN sessions s ON s.session_id = n.session_id",
        )
        .fetch_all(store.pool())
        .await?;
        let entries = rows
            .into_iter()
            .map(|r| {
                let session_id: String = r.get(1);
                let tree_id = tree_id_of(&session_id);
                let view_session_id = view_session_id_of(&session_id);
                Entry {
                    node_id: r.get(0),
                    session_id,
                    view_session_id,
                    tree_id,
                    kind: r.get(2),
                    title: r.get(3),
                    seq: r.get(4),
                    text: r.get(5),
                    provider: r.get(6),
                    cwd: r.get::<Option<String>, _>(7),
                }
            })
            .collect();
        Ok(Self { entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `scope` narrows the search to entries whose `session_id` is in the set.
    /// Pass `None` for an index-wide search.
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        scope: Option<&HashSet<String>>,
    ) -> Vec<SearchHit> {
        let query = query.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut hay_buf: Vec<char> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut scored: Vec<(u32, &Entry, Vec<u32>)> = Vec::new();
        let in_scope = |e: &Entry| scope.is_none_or(|s| s.contains(&e.session_id));

        // Leading apostrophe switches to substring-exact mode (case-insensitive),
        // the same affordance fzf TUIs use for "don't fuzzy this, find the
        // literal string". Without it, single-token queries fan out via fuzzy
        // subsequence matching.
        if let Some(rest) = query
            .strip_prefix('\'')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let atom = Atom::new(
                rest,
                CaseMatching::Smart,
                Normalization::Smart,
                AtomKind::Substring,
                false,
            );
            for e in &self.entries {
                if !in_scope(e) {
                    continue;
                }
                hay_buf.clear();
                indices.clear();
                let hay = Utf32Str::new(&e.text, &mut hay_buf);
                if let Some(score) = atom.indices(hay, &mut matcher, &mut indices) {
                    scored.push((score as u32, e, indices.clone()));
                }
            }
        } else {
            let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
            for e in &self.entries {
                if !in_scope(e) {
                    continue;
                }
                hay_buf.clear();
                indices.clear();
                let hay = Utf32Str::new(&e.text, &mut hay_buf);
                if let Some(score) = pattern.indices(hay, &mut matcher, &mut indices) {
                    scored.push((score, e, indices.clone()));
                }
            }
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0));
        scored
            .into_iter()
            .take(limit)
            .map(|(score, e, indices)| {
                let snippet = build_snippet(&e.text, &indices, 220);
                SearchHit {
                    node_id: e.node_id.clone(),
                    score,
                    indices: shift_indices_for_snippet(&e.text, &indices, &snippet),
                    snippet,
                    session_id: e.session_id.clone(),
                    view_session_id: e.view_session_id.clone(),
                    tree_id: e.tree_id.clone(),
                    kind: e.kind.clone(),
                    title: e.title.clone(),
                    seq: e.seq,
                    provider: e.provider.clone(),
                    cwd: e.cwd.clone(),
                }
            })
            .collect()
    }
}

/// Build a window around the first match so the user sees the hit in context.
/// `indices` are char offsets into the *full* text; the returned snippet is a
/// slice of the original text with ellipses on each side if truncated.
fn build_snippet(text: &str, indices: &[u32], max_chars: usize) -> String {
    if text.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    if total <= max_chars {
        return text.to_string();
    }
    let first = indices.first().copied().unwrap_or(0) as usize;
    let half = max_chars / 2;
    let start = first.saturating_sub(half);
    let end = (start + max_chars).min(total);
    let start = end.saturating_sub(max_chars);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(chars[start..end].iter());
    if end < total {
        out.push('…');
    }
    out
}

/// `indices` are char offsets into the full text; the snippet may have been
/// shifted (and a leading ellipsis prepended). Re-map indices so the UI can
/// highlight inside the snippet directly.
fn shift_indices_for_snippet(text: &str, indices: &[u32], snippet: &str) -> Vec<u32> {
    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    if snippet.chars().count() == total {
        return indices.to_vec();
    }
    let snip_chars: Vec<char> = snippet.chars().collect();
    let lead = snip_chars.first().copied() == Some('…');
    // Find the snippet's window start in the original text by matching the
    // first non-ellipsis char and a few neighbours. Approximate is fine:
    // we just need to anchor the index shift.
    let probe_start = if lead { 1 } else { 0 };
    let probe_end = (probe_start + 8).min(snip_chars.len());
    let probe: String = snip_chars[probe_start..probe_end].iter().collect();
    let mut window_start = 0usize;
    if let Some(pos) = text.find(&probe) {
        window_start = text[..pos].chars().count();
    }
    let ellipsis_shift = if lead { 1 } else { 0 };
    indices
        .iter()
        .filter_map(|i| {
            let i = *i as usize;
            if i < window_start {
                None
            } else {
                let new = i - window_start + ellipsis_shift;
                if new < snip_chars.len() {
                    Some(new as u32)
                } else {
                    None
                }
            }
        })
        .collect()
}
