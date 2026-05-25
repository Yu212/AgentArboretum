use agent_arboretum_core::{Provider, Store};
use agent_arboretum_providers::{parse_claude_file, parse_codex_file, PendingEdge};
use anyhow::Result;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum IndexFileOutcome {
    Unchanged,
    Skipped,
    Updated {
        provider: Provider,
        session_id: Option<String>,
        node_count: usize,
        edge_count: usize,
    },
}

/// Provider is inferred from the JSONL's path. Codex writes under
/// `~/.codex/sessions/`, Claude under `~/.claude/projects/`.
pub fn detect_provider(path: &Path) -> Option<Provider> {
    let s = path.to_string_lossy();
    if s.contains("/.codex/sessions/") {
        Some(Provider::Codex)
    } else if s.contains("/.claude/projects/") {
        Some(Provider::Claude)
    } else {
        None
    }
}

fn file_meta(path: &Path) -> std::io::Result<(i64, i64)> {
    let m = std::fs::metadata(path)?;
    let size = m.len() as i64;
    let mtime = m
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    Ok((size, mtime))
}

/// Idempotent. Re-parses the entire file and upserts every node and edge —
/// `INSERT OR REPLACE` on `(session_id, seq)` means re-running on an
/// unchanged file is a no-op DB-wise, and a file that grew picks up the new
/// turns at the tail without us having to track byte offsets.
///
/// Returns the outcome plus any cross-file pending edges (Claude only) that
/// callers should accumulate and pass to `resolve_pending_edges` later.
pub async fn index_file(
    store: &Store,
    path: &Path,
) -> Result<(IndexFileOutcome, Vec<PendingEdge>)> {
    let Some(provider) = detect_provider(path) else {
        return Ok((IndexFileOutcome::Skipped, Vec::new()));
    };
    let (size, mtime) = match file_meta(path) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(?e, path = %path.display(), "metadata failed");
            return Ok((IndexFileOutcome::Skipped, Vec::new()));
        }
    };
    let path_str = path.to_string_lossy().into_owned();

    if let Some(state) = store.file_state(&path_str).await? {
        if state.size == size && state.mtime == mtime {
            return Ok((IndexFileOutcome::Unchanged, Vec::new()));
        }
    }

    match provider {
        Provider::Codex => index_codex(store, path, &path_str, size, mtime).await,
        Provider::Claude => index_claude(store, path, &path_str, size, mtime).await,
    }
}

async fn index_codex(
    store: &Store,
    path: &Path,
    path_str: &str,
    size: i64,
    mtime: i64,
) -> Result<(IndexFileOutcome, Vec<PendingEdge>)> {
    let owned: PathBuf = path.to_path_buf();
    let out = tokio::task::spawn_blocking(move || parse_codex_file(&owned, 0)).await??;
    let Some(meta) = out.session.as_ref() else {
        return Ok((IndexFileOutcome::Skipped, Vec::new()));
    };
    store.upsert_session(meta).await?;
    store
        .upsert_file(path_str, Provider::Codex, size, mtime, Some(&meta.session_id))
        .await?;
    store.insert_nodes(&meta.session_id, &out.nodes).await?;
    store.insert_edges(&out.edges).await?;
    Ok((
        IndexFileOutcome::Updated {
            provider: Provider::Codex,
            session_id: Some(meta.session_id.clone()),
            node_count: out.nodes.len(),
            edge_count: out.edges.len(),
        },
        Vec::new(),
    ))
}

async fn index_claude(
    store: &Store,
    path: &Path,
    path_str: &str,
    size: i64,
    mtime: i64,
) -> Result<(IndexFileOutcome, Vec<PendingEdge>)> {
    let owned: PathBuf = path.to_path_buf();
    let out = tokio::task::spawn_blocking(move || parse_claude_file(&owned, 0)).await??;
    let Some(meta) = out.session.as_ref() else {
        return Ok((IndexFileOutcome::Skipped, Vec::new()));
    };
    store.upsert_session(meta).await?;
    store
        .upsert_file(path_str, Provider::Claude, size, mtime, Some(&meta.session_id))
        .await?;
    store.insert_nodes(&meta.session_id, &out.nodes).await?;
    store.insert_edges(&out.edges).await?;
    let uuid_entries: Vec<_> = out
        .uuid_index
        .iter()
        .map(|(u, nid)| {
            (
                u.clone(),
                nid.0.clone(),
                meta.session_id.clone(),
                Provider::Claude,
            )
        })
        .collect();
    store.insert_uuid_index(&uuid_entries).await?;
    Ok((
        IndexFileOutcome::Updated {
            provider: Provider::Claude,
            session_id: Some(meta.session_id.clone()),
            node_count: out.nodes.len(),
            edge_count: out.edges.len(),
        },
        out.pending_edges,
    ))
}
