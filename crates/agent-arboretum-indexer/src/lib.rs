//! File indexing and live watching for both Codex and Claude rollouts.
mod codex_titles;
mod file;
mod resolve;
mod scan;
mod watcher;

pub use file::{index_file, IndexFileOutcome};
pub use resolve::{
    infer_forks_from_parent_uuid, resolve_agy_forks, resolve_codex_forks, resolve_pending_edges,
};
pub use scan::{initial_scan, ScanProgress, ScanResult};
pub use watcher::{spawn_watcher, WatcherEvent, WatcherHandle};
