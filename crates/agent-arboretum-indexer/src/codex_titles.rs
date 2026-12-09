//! Pulls the thread-level titles Codex maintains in `~/.codex/state_*.sqlite`
//! and writes them into our own `sessions.ai_title` column. Lets the UI show
//! a one-line summary that the Codex CLI itself already generated.
use agent_arboretum_core::Store;
use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::Row;
use std::path::Path;
use std::str::FromStr;

/// Looks for `state_*.sqlite` next to `~/.codex` and copies non-empty
/// `threads.title` values into our `sessions.ai_title` for matching ids.
/// Existing `ai_title` values are NOT overwritten.
pub(crate) async fn import_codex_titles(store: &Store) -> Result<usize> {
    let Some(home) = std::env::var_os("HOME") else {
        return Ok(0);
    };
    let codex_dir = std::path::PathBuf::from(home).join(".codex");
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&codex_dir) {
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("state_") && name.ends_with(".sqlite") {
                paths.push(e.path());
            }
        }
    }
    let mut total = 0;
    for p in paths {
        total += import_from(store, &p).await.unwrap_or_else(|e| {
            tracing::warn!(?e, path = %p.display(), "codex title import failed");
            0
        });
    }
    Ok(total)
}

async fn import_from(store: &Store, db_path: &Path) -> Result<usize> {
    let url = format!("sqlite://{}?mode=ro", db_path.display());
    let opts = SqliteConnectOptions::from_str(&url)
        .with_context(|| format!("parsing {url}"))?
        .read_only(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;
    let rows = sqlx::query("SELECT id, title FROM threads WHERE title IS NOT NULL AND title != ''")
        .fetch_all(&pool)
        .await?;
    pool.close().await;

    let mut updated = 0usize;
    let mut tx = store.pool().begin().await?;
    for row in rows {
        let id: String = row.get(0);
        let title: String = row.get(1);
        let res = sqlx::query(
            "UPDATE sessions SET ai_title = ?1 \
             WHERE session_id = ?2 \
               AND COALESCE(thread_source, 'user') != 'subagent' \
               AND (ai_title IS NULL OR ai_title = '')",
        )
        .bind(&title)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() > 0 {
            updated += 1;
        }
    }
    tx.commit().await?;
    Ok(updated)
}
