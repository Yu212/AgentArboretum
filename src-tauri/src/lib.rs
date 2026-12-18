pub mod commands;
pub mod fork;
pub mod state;

use crate::state::AppState;
use agent_arboretum_indexer::{IndexFileOutcome, WatcherEvent};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Emitter, Manager};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    tauri::Builder::default()
        .setup(|app| {
            let db_path = resolve_db_path();
            let roots = default_roots();
            tracing::info!(?db_path, ?roots, "starting up");

            let app_handle = app.handle().clone();
            let setup_handle = app_handle.clone();
            let (store, searcher, watcher) = tauri::async_runtime::block_on(async move {
                let store = agent_arboretum_core::Store::open(&db_path).await?;
                let scan_handle = setup_handle.clone();
                let result = agent_arboretum_indexer::initial_scan(&store, &roots, move |p| {
                    let _ = scan_handle.emit(
                        "index:progress",
                        serde_json::json!({
                            "done": p.done,
                            "total": p.total,
                            "current": p.current.display().to_string(),
                        }),
                    );
                })
                .await?;
                tracing::info!(
                    indexed = result.indexed,
                    unchanged = result.unchanged,
                    failed = result.failed,
                    pending = result.pending_resolved,
                    forks = result.codex_forks_resolved,
                    agy_forks = result.agy_forks_resolved,
                    "initial scan complete"
                );
                let _ = setup_handle.emit("index:done", ());

                let searcher = agent_arboretum_core::Searcher::load(&store).await?;
                tracing::info!(turns = searcher.len(), "search index loaded");
                let (watcher, rx) = agent_arboretum_indexer::spawn_watcher(roots.clone())?;
                Ok::<_, anyhow::Error>((store, searcher, (watcher, rx)))
            })?;

            let searcher = Arc::new(tokio::sync::RwLock::new(searcher));
            let (watcher_handle, watcher_rx) = watcher;

            // Background event pump: consume watcher events forever, re-index
            // each touched file, refresh the in-memory search index, and emit
            // a Tauri event so the UI can invalidate its queries.
            spawn_watcher_pump(
                store.clone(),
                searcher.clone(),
                app_handle.clone(),
                watcher_rx,
            );

            app.manage(AppState {
                store,
                searcher,
                _watcher: watcher_handle,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_providers,
            commands::list_trees,
            commands::list_pinned_trees,
            commands::list_directories,
            commands::get_tree_view,
            commands::get_session_view,
            commands::get_node,
            commands::get_transcript_image,
            commands::get_visualization,
            commands::get_node_agents,
            commands::get_raw_segment,
            commands::get_compaction,
            commands::get_rollback,
            commands::search,
            commands::check_wezterm,
            commands::spawn_session,
            commands::get_handoff,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

fn spawn_watcher_pump(
    store: agent_arboretum_core::Store,
    searcher: Arc<tokio::sync::RwLock<agent_arboretum_core::Searcher>>,
    app: tauri::AppHandle,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<WatcherEvent>,
) {
    tauri::async_runtime::spawn(async move {
        let mut pending_claude_edges = Vec::new();
        while let Some(event) = rx.recv().await {
            match event {
                WatcherEvent::Changed(path) => {
                    match agent_arboretum_indexer::index_file(&store, &path).await {
                        Ok((IndexFileOutcome::Updated { session_id, .. }, more_pending)) => {
                            pending_claude_edges.extend(more_pending);
                            if !pending_claude_edges.is_empty() {
                                let _ = agent_arboretum_indexer::resolve_pending_edges(
                                    &store,
                                    &pending_claude_edges,
                                )
                                .await;
                                pending_claude_edges.clear();
                            }
                            let _ = agent_arboretum_indexer::resolve_codex_forks(&store).await;
                            let _ = agent_arboretum_indexer::resolve_agy_forks(&store).await;
                            let _ =
                                agent_arboretum_indexer::infer_forks_from_parent_uuid(&store).await;

                            // Hot-reload the in-memory fuzzy index. ~100ms at 10k
                            // turns — fine for human-paced writes.
                            if let Ok(new) = agent_arboretum_core::Searcher::load(&store).await {
                                *searcher.write().await = new;
                            }

                            let _ = app.emit(
                                "watcher:node-added",
                                serde_json::json!({
                                    "session_id": session_id,
                                    "path": path.display().to_string(),
                                }),
                            );
                        }
                        Ok(_) => {}
                        Err(e) => {
                            tracing::warn!(?e, path = %path.display(), "watcher reindex failed")
                        }
                    }
                }
                WatcherEvent::Removed(path) => {
                    let key = path.to_string_lossy().into_owned();
                    if let Err(e) = store.forget_file(&key).await {
                        tracing::warn!(?e, path = %path.display(), "forget_file failed");
                    }
                    let _ = app.emit(
                        "watcher:file-removed",
                        serde_json::json!({ "path": path.display().to_string() }),
                    );
                }
            }
        }
    });
}

fn default_roots() -> Vec<PathBuf> {
    let home = match std::env::var_os("HOME") {
        Some(h) => PathBuf::from(h),
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    for sub in [
        ".codex/sessions",
        ".claude/projects",
        ".gemini/antigravity-cli",
    ] {
        let p = home.join(sub);
        if p.exists() {
            out.push(p);
        }
    }
    out
}

fn resolve_db_path() -> PathBuf {
    if let Ok(env) = std::env::var("AGENT_ARBORETUM_DB") {
        return PathBuf::from(env);
    }
    // The cache holds parsed conversation text, prompts, cwds and search
    // index — i.e. the user's actual content. It must live in a per-user
    // data directory, never inside whatever project tree the app happens to
    // be launched from (where it could be committed by accident). Follow XDG:
    // $XDG_DATA_HOME/agent-arboretum, else ~/.local/share/agent-arboretum.
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("agent-arboretum").join("cache.db")
}
