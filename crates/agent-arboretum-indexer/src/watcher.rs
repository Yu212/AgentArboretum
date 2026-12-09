use anyhow::Result;
use notify::{EventKind, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{new_debouncer, DebounceEventResult, Debouncer, RecommendedCache};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc::{self, UnboundedReceiver};

#[derive(Debug, Clone)]
pub enum WatcherEvent {
    /// File was created or modified — caller should re-`index_file`.
    Changed(PathBuf),
    /// File disappeared — caller should `forget_file`.
    Removed(PathBuf),
}

/// Keeps the underlying debouncer alive. Dropping it stops the watch.
pub struct WatcherHandle {
    _debouncer: Debouncer<RecommendedWatcher, RecommendedCache>,
}

/// Spawns a recursive watcher over the given roots and forwards every
/// supported history change to an unbounded tokio channel after a 250 ms
/// debounce.  agy uses SQLite WAL files, so sidecar changes are normalised
/// back to the owning conversation database.
pub fn spawn_watcher(
    roots: Vec<PathBuf>,
) -> Result<(WatcherHandle, UnboundedReceiver<WatcherEvent>)> {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut debouncer = new_debouncer(
        Duration::from_millis(250),
        None,
        move |result: DebounceEventResult| match result {
            Ok(events) => {
                for de in events {
                    let removed = matches!(de.event.kind, EventKind::Remove(_));
                    for path in &de.event.paths {
                        for history_path in affected_history_files(path) {
                            let event = if removed && history_path == *path {
                                WatcherEvent::Removed(history_path)
                            } else {
                                WatcherEvent::Changed(history_path)
                            };
                            let _ = tx.send(event);
                        }
                    }
                }
            }
            Err(errors) => {
                for e in errors {
                    tracing::warn!(?e, "watcher error");
                }
            }
        },
    )?;
    for root in &roots {
        // Missing roots are OK — the user may not use both providers.
        if root.exists() {
            debouncer.watch(root.as_path(), RecursiveMode::Recursive)?;
        }
    }
    Ok((
        WatcherHandle {
            _debouncer: debouncer,
        },
        rx,
    ))
}

fn affected_history_files(path: &Path) -> Vec<PathBuf> {
    if path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
        return vec![path.to_path_buf()];
    }
    let raw = path.to_string_lossy();
    let db_path = raw
        .strip_suffix("-wal")
        .or_else(|| raw.strip_suffix("-shm"))
        .unwrap_or(&raw);
    let db_path = PathBuf::from(db_path);
    if db_path.file_name().and_then(|name| name.to_str()) == Some("conversation_summaries.db") {
        let Some(root) = db_path.parent() else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(root.join("conversations")) else {
            return Vec::new();
        };
        let mut conversations: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|candidate| candidate.extension().and_then(|ext| ext.to_str()) == Some("db"))
            .collect();
        conversations.sort();
        return conversations;
    }
    if db_path.extension().and_then(|ext| ext.to_str()) == Some("db")
        && db_path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            == Some("conversations")
    {
        return vec![db_path];
    }
    Vec::new()
}
