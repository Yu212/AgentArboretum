//! File indexing and live watching for both Codex and Claude rollouts.
//! Shared between the CLI (`arbor index-all`) and the Tauri backend.
pub mod codex_titles;
pub mod file;
pub mod resolve;
pub mod scan;
pub mod watcher;

pub use codex_titles::import_codex_titles;
pub use file::{detect_provider, index_file, IndexFileOutcome};
pub use resolve::{infer_forks_from_parent_uuid, resolve_codex_forks, resolve_pending_edges};
pub use scan::{collect_jsonl, initial_scan, ScanProgress, ScanResult};
pub use watcher::{spawn_watcher, WatcherEvent, WatcherHandle};
