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
/// JSONL-relevant change to an unbounded tokio channel after a 250 ms debounce.
/// Non-`.jsonl` paths are filtered out at the source.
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
                        if !is_jsonl(path) {
                            continue;
                        }
                        let event = if removed {
                            WatcherEvent::Removed(path.clone())
                        } else {
                            WatcherEvent::Changed(path.clone())
                        };
                        let _ = tx.send(event);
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

fn is_jsonl(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()) == Some("jsonl")
}
