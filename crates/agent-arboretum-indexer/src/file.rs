use agent_arboretum_core::{Provider, Store};
use agent_arboretum_providers::{
    merge_codex_segments, parse_agy_file, parse_claude_file, parse_codex_file, PendingEdge,
};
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
/// `~/.codex/sessions/`, Claude under `~/.claude/projects/`, and agy under
/// `~/.gemini/antigravity-cli/conversations/`.
fn detect_provider(path: &Path) -> Option<Provider> {
    let s = path.to_string_lossy();
    if s.contains("/.codex/sessions/") {
        Some(Provider::Codex)
    } else if s.contains("/.claude/projects/") {
        Some(Provider::Claude)
    } else if s.contains("/.gemini/antigravity-cli/conversations/")
        && path.extension().and_then(|ext| ext.to_str()) == Some("db")
    {
        Some(Provider::Agy)
    } else {
        None
    }
}

fn file_meta(path: &Path, provider: Provider) -> std::io::Result<(i64, i64)> {
    let mut sources = vec![path.to_path_buf(), sqlite_sidecar(path, "-wal")];
    if provider == Provider::Agy {
        if let Some(root) = path.parent().and_then(Path::parent) {
            let summary = root.join("conversation_summaries.db");
            sources.push(summary.clone());
            sources.push(sqlite_sidecar(&summary, "-wal"));
        }
    }
    let mut size = 0i64;
    let mut mtime = 0i64;
    let mut saw_primary = false;
    for source in sources {
        match std::fs::metadata(&source) {
            Ok(meta) => {
                if source == path {
                    saw_primary = true;
                }
                size = size.saturating_add(meta.len() as i64);
                let changed = meta
                    .modified()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                mtime = mtime.max(changed);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    if saw_primary {
        Ok((size, mtime))
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("missing {}", path.display()),
        ))
    }
}

fn sqlite_sidecar(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{}", path.to_string_lossy(), suffix))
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
    let (size, mtime) = match file_meta(path, provider) {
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
        Provider::Agy => index_agy(store, path, &path_str, size, mtime).await,
    }
}

async fn index_agy(
    store: &Store,
    path: &Path,
    path_str: &str,
    size: i64,
    mtime: i64,
) -> Result<(IndexFileOutcome, Vec<PendingEdge>)> {
    let owned = path.to_path_buf();
    let out = tokio::task::spawn_blocking(move || parse_agy_file(&owned)).await??;
    let Some(meta) = out.session.as_ref() else {
        return Ok((IndexFileOutcome::Skipped, Vec::new()));
    };
    store.upsert_session(meta).await?;
    store
        .upsert_file(path_str, Provider::Agy, size, mtime, Some(&meta.session_id))
        .await?;
    store.insert_nodes(&meta.session_id, &out.nodes).await?;
    store.insert_edges(&out.edges).await?;
    Ok((
        IndexFileOutcome::Updated {
            provider: Provider::Agy,
            session_id: Some(meta.session_id.clone()),
            node_count: out.nodes.len(),
            edge_count: out.edges.len(),
        },
        Vec::new(),
    ))
}

async fn index_codex(
    store: &Store,
    path: &Path,
    path_str: &str,
    size: i64,
    mtime: i64,
) -> Result<(IndexFileOutcome, Vec<PendingEdge>)> {
    let owned: PathBuf = path.to_path_buf();
    let current = tokio::task::spawn_blocking(move || parse_codex_file(&owned, 0)).await??;
    let Some(current_meta) = current.session.as_ref() else {
        return Ok((IndexFileOutcome::Skipped, Vec::new()));
    };
    let session_id = current_meta.session_id.clone();
    // Record the changed file first so it participates in the session-wide
    // rebuild below. A logical Codex session may now span many rollout files.
    store
        .upsert_file(path_str, Provider::Codex, size, mtime, Some(&session_id))
        .await?;
    let mut segment_paths: Vec<PathBuf> = store
        .file_paths_for_session(&session_id)
        .await?
        .into_iter()
        .map(PathBuf::from)
        .filter(|candidate| candidate.exists())
        .collect();
    if !segment_paths.iter().any(|candidate| candidate == path) {
        segment_paths.push(path.to_path_buf());
    }
    segment_paths.sort();
    segment_paths.dedup();
    let parts = tokio::task::spawn_blocking(move || {
        segment_paths
            .iter()
            .map(|segment_path| parse_codex_file(segment_path, 0))
            .collect::<Result<Vec<_>>>()
    })
    .await??;
    let out = merge_codex_segments(parts);
    let Some(meta) = out.session.as_ref() else {
        return Ok((IndexFileOutcome::Skipped, Vec::new()));
    };
    store.upsert_session(meta).await?;
    store.insert_nodes(&meta.session_id, &out.nodes).await?;
    store.insert_edges(&out.edges).await?;
    store.insert_agent_activities(&out.agent_activities).await?;
    store
        .replace_codex_lineage(&meta.session_id, &out.segments, &out.node_origins)
        .await?;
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
        .upsert_file(
            path_str,
            Provider::Claude,
            size,
            mtime,
            Some(&meta.session_id),
        )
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
