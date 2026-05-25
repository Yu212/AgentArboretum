use agent_arboretum_core::{Searcher, Store};
use agent_arboretum_indexer::WatcherHandle;
use std::sync::Arc;
use tokio::sync::RwLock;

pub struct AppState {
    pub store: Store,
    pub searcher: Arc<RwLock<Searcher>>,
    /// Kept alive so the underlying notify watcher keeps firing; the actual
    /// event loop drains a channel started in `setup` and is decoupled from
    /// this handle.
    pub _watcher: WatcherHandle,
}
