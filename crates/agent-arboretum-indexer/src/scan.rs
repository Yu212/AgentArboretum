use crate::file::{index_file, IndexFileOutcome};
use crate::resolve::{infer_forks_from_parent_uuid, resolve_codex_forks, resolve_pending_edges};
use agent_arboretum_core::Store;
use agent_arboretum_providers::PendingEdge;
use anyhow::Result;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ScanProgress {
    pub done: usize,
    pub total: usize,
    pub current: PathBuf,
}

#[derive(Debug, Default)]
pub struct ScanResult {
    pub indexed: usize,
    pub unchanged: usize,
    pub failed: usize,
    pub codex_forks_resolved: usize,
    pub pending_resolved: usize,
}

pub fn collect_jsonl(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in roots {
        if p.is_file() {
            if has_jsonl_ext(p) {
                out.push(p.clone());
            }
        } else if p.is_dir() {
            for entry in walkdir::WalkDir::new(p).into_iter().filter_map(|e| e.ok()) {
                let path = entry.path();
                if path.is_file() && has_jsonl_ext(path) {
                    out.push(path.to_path_buf());
                }
            }
        }
    }
    out.sort();
    out
}

fn has_jsonl_ext(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()) == Some("jsonl")
}

/// Walks every root, indexes any file whose `(size, mtime)` differs from the
/// last-seen value, and resolves cross-file edges at the end. Calls
/// `on_progress` after each file so the caller can report startup progress.
pub async fn initial_scan(
    store: &Store,
    roots: &[PathBuf],
    mut on_progress: impl FnMut(ScanProgress),
) -> Result<ScanResult> {
    let files = collect_jsonl(roots);
    let total = files.len();
    let mut result = ScanResult::default();
    let mut pending: Vec<PendingEdge> = Vec::new();
    for (i, path) in files.iter().enumerate() {
        on_progress(ScanProgress {
            done: i,
            total,
            current: path.clone(),
        });
        match index_file(store, path).await {
            Ok((IndexFileOutcome::Updated { .. }, more_pending)) => {
                result.indexed += 1;
                pending.extend(more_pending);
            }
            Ok((IndexFileOutcome::Unchanged, _)) => result.unchanged += 1,
            Ok((IndexFileOutcome::Skipped, _)) => {}
            Err(e) => {
                tracing::warn!(?e, path = %path.display(), "index failed");
                result.failed += 1;
            }
        }
    }
    on_progress(ScanProgress {
        done: total,
        total,
        current: PathBuf::new(),
    });
    result.codex_forks_resolved = resolve_codex_forks(store).await?;
    result.pending_resolved = resolve_pending_edges(store, &pending).await?;
    let inferred = infer_forks_from_parent_uuid(store).await?;
    tracing::info!(inferred, "inferred Claude forks from cross-file parent_uuid");
    let codex_titles = crate::codex_titles::import_codex_titles(store).await?;
    tracing::info!(codex_titles, "imported codex thread titles");
    Ok(result)
}
