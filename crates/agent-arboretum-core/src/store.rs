use crate::model::{Edge, Node, NodeKind, Provider, SessionMeta};
use anyhow::{Context, Result};
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous,
};
use sqlx::{Row, SqlitePool};
use std::path::Path;
use std::str::FromStr;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS files (
  path                TEXT PRIMARY KEY,
  provider            TEXT NOT NULL,
  size                INTEGER NOT NULL,
  mtime               INTEGER NOT NULL,
  session_id          TEXT
);

CREATE TABLE IF NOT EXISTS sessions (
  session_id           TEXT PRIMARY KEY,
  provider             TEXT NOT NULL,
  file_path            TEXT NOT NULL,
  cwd                  TEXT,
  forked_from_session  TEXT,
  ai_title             TEXT,
  last_prompt          TEXT,
  first_ts             INTEGER,
  last_ts              INTEGER,
  node_count           INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS sessions_cwd  ON sessions(cwd);
CREATE INDEX IF NOT EXISTS sessions_fork ON sessions(forked_from_session);

CREATE TABLE IF NOT EXISTS nodes (
  id                TEXT PRIMARY KEY,
  session_id        TEXT NOT NULL,
  seq               INTEGER NOT NULL,
  parent_id         TEXT,
  kind              TEXT NOT NULL,
  title             TEXT NOT NULL,
  user_prompt       TEXT,
  started_at        INTEGER,
  ended_at          INTEGER,
  is_sidechain      INTEGER NOT NULL,
  interrupted       INTEGER NOT NULL DEFAULT 0,
  is_live           INTEGER NOT NULL DEFAULT 0,
  file_path         TEXT NOT NULL,
  byte_start        INTEGER,
  byte_end          INTEGER,
  tool_summary_json TEXT,
  searchable_text   TEXT,
  UNIQUE(session_id, seq)
);
CREATE INDEX IF NOT EXISTS nodes_parent  ON nodes(parent_id);
CREATE INDEX IF NOT EXISTS nodes_session ON nodes(session_id);

CREATE TABLE IF NOT EXISTS edges (
  from_id        TEXT NOT NULL,
  to_id          TEXT NOT NULL,
  kind           TEXT NOT NULL,
  metadata_json  TEXT,
  PRIMARY KEY (from_id, to_id, kind)
);

-- Maps every JSONL event uuid we have seen (Claude only for now) to the
-- node id of the node it belongs to. Used to resolve cross-file parentUuid /
-- forkedFrom references in a post-parse pass.
CREATE TABLE IF NOT EXISTS uuid_index (
  uuid        TEXT PRIMARY KEY,
  node_id     TEXT NOT NULL,
  session_id  TEXT NOT NULL,
  provider    TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS uuid_index_node    ON uuid_index(node_id);
CREATE INDEX IF NOT EXISTS uuid_index_session ON uuid_index(session_id);
"#;

#[derive(Clone, Debug)]
pub struct FileState {
    pub size: i64,
    pub mtime: i64,
}

#[derive(Clone, Debug)]
pub struct SessionRow {
    pub session_id: String,
    pub provider: String,
    pub file_path: String,
    pub cwd: Option<String>,
    pub ai_title: Option<String>,
    pub last_prompt: Option<String>,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    pub node_count: i64,
    pub forked_from_session: Option<String>,
    /// First non-null user_prompt across all nodes in the session — usually
    /// makes a better title than `last_prompt`.
    pub first_prompt: Option<String>,
}

impl SessionRow {
    /// "Identity" title — what the conversation set out to be. Used for
    /// tree-level labels where stability matters more than recency.
    pub fn display_title(&self) -> String {
        self.ai_title
            .clone()
            .or_else(|| self.first_prompt.clone())
            .or_else(|| self.last_prompt.clone())
            .unwrap_or_else(|| "(no title)".into())
    }

    /// "Latest activity" title — what the conversation has moved on to.
    /// Used per-session in the tree list so each session row reflects what
    /// the user is currently working on, not where they started.
    pub fn latest_title(&self) -> String {
        self.last_prompt
            .clone()
            .or_else(|| self.ai_title.clone())
            .or_else(|| self.first_prompt.clone())
            .unwrap_or_else(|| "(no title)".into())
    }
}

#[derive(Clone, Debug)]
pub struct NodeLocation {
    pub file_path: String,
    pub byte_start: u64,
    pub byte_end: u64,
    pub session_id: String,
    pub kind: String,
    pub title: String,
    pub user_prompt: Option<String>,
    pub seq: i64,
    pub is_sidechain: bool,
    pub provider: String,
    pub cwd: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NodeRow {
    pub id: String,
    pub seq: i64,
    pub parent_id: Option<String>,
    pub kind: String,
    pub title: String,
    pub is_sidechain: bool,
    pub interrupted: bool,
    pub is_live: bool,
    pub started_at: Option<i64>,
    pub tool_summary_json: Option<String>,
    pub user_prompt: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub files: i64,
    pub sessions: i64,
    pub nodes: i64,
    pub edges: i64,
    pub orphans: i64,
}

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let url = format!("sqlite://{}", path.display());
        let opts = SqliteConnectOptions::from_str(&url)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await
            .with_context(|| format!("opening sqlite at {}", path.display()))?;
        let me = Self { pool };
        me.init_schema().await?;
        Ok(me)
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    async fn init_schema(&self) -> Result<()> {
        for stmt in SCHEMA.split(';') {
            let trimmed = stmt.trim();
            if trimmed.is_empty() {
                continue;
            }
            sqlx::query(trimmed)
                .execute(&self.pool)
                .await
                .with_context(|| format!("schema: {}", trimmed.lines().next().unwrap_or("")))?;
        }
        Ok(())
    }

    pub async fn file_state(&self, path: &str) -> Result<Option<FileState>> {
        let row = sqlx::query("SELECT size, mtime FROM files WHERE path = ?1")
            .bind(path)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| FileState {
            size: r.get::<i64, _>(0),
            mtime: r.get::<i64, _>(1),
        }))
    }

    pub async fn upsert_file(
        &self,
        path: &str,
        provider: Provider,
        size: i64,
        mtime: i64,
        session_id: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"
INSERT INTO files(path, provider, size, mtime, session_id)
VALUES(?1, ?2, ?3, ?4, ?5)
ON CONFLICT(path) DO UPDATE SET
  provider = excluded.provider,
  size = excluded.size,
  mtime = excluded.mtime,
  session_id = excluded.session_id
"#,
        )
        .bind(path)
        .bind(provider.as_str())
        .bind(size)
        .bind(mtime)
        .bind(session_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn forget_file(&self, path: &str) -> Result<()> {
        sqlx::query("DELETE FROM files WHERE path = ?1")
            .bind(path)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn upsert_session(&self, meta: &SessionMeta) -> Result<()> {
        sqlx::query(
            r#"
INSERT INTO sessions(session_id, provider, file_path, cwd, forked_from_session,
                     ai_title, last_prompt, first_ts, last_ts, node_count)
VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)
ON CONFLICT(session_id) DO UPDATE SET
  file_path = excluded.file_path,
  cwd = COALESCE(excluded.cwd, sessions.cwd),
  forked_from_session = COALESCE(excluded.forked_from_session, sessions.forked_from_session),
  ai_title = COALESCE(excluded.ai_title, sessions.ai_title),
  last_prompt = COALESCE(excluded.last_prompt, sessions.last_prompt),
  first_ts = MIN(COALESCE(sessions.first_ts, excluded.first_ts), excluded.first_ts),
  last_ts  = MAX(COALESCE(sessions.last_ts,  excluded.last_ts),  excluded.last_ts)
"#,
        )
        .bind(&meta.session_id)
        .bind(meta.provider.as_str())
        .bind(&meta.file_path)
        .bind(&meta.cwd)
        .bind(&meta.forked_from_session)
        .bind(&meta.ai_title)
        .bind(&meta.last_prompt)
        .bind(meta.first_ts)
        .bind(meta.last_ts)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Insert a batch of nodes and recompute the session's `node_count` atomically.
    pub async fn insert_nodes(&self, session_id: &str, nodes: &[Node]) -> Result<()> {
        if nodes.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for n in nodes {
            let tool_json = serde_json::to_string(&n.tool_summary).unwrap_or_default();
            sqlx::query(
                r#"
INSERT INTO nodes(id, session_id, seq, parent_id, kind, title, user_prompt,
                  started_at, ended_at, is_sidechain, interrupted, is_live,
                  file_path, byte_start, byte_end, tool_summary_json, searchable_text)
VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
ON CONFLICT(id) DO UPDATE SET
  parent_id        = excluded.parent_id,
  kind             = excluded.kind,
  title            = excluded.title,
  user_prompt      = excluded.user_prompt,
  started_at       = excluded.started_at,
  ended_at         = excluded.ended_at,
  is_sidechain     = excluded.is_sidechain,
  interrupted      = excluded.interrupted,
  is_live = excluded.is_live,
  file_path        = excluded.file_path,
  byte_start       = excluded.byte_start,
  byte_end         = excluded.byte_end,
  tool_summary_json= excluded.tool_summary_json,
  searchable_text  = excluded.searchable_text
"#,
            )
            .bind(&n.id.0)
            .bind(&n.session_id)
            .bind(n.seq as i64)
            .bind(n.parent.as_ref().map(|p| p.0.clone()))
            .bind(n.kind.as_str())
            .bind(&n.title)
            .bind(&n.user_prompt)
            .bind(n.started_at)
            .bind(n.ended_at)
            .bind(n.is_sidechain as i64)
            .bind(n.interrupted as i64)
            .bind(n.is_live as i64)
            .bind(&n.file_path)
            .bind(n.byte_start as i64)
            .bind(n.byte_end as i64)
            .bind(&tool_json)
            .bind(&n.searchable_text)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "UPDATE sessions SET node_count = (SELECT COUNT(*) FROM nodes WHERE session_id = ?1) \
             WHERE session_id = ?1",
        )
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn insert_edges(&self, edges: &[Edge]) -> Result<()> {
        if edges.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for e in edges {
            // Self-loops can arise from Claude `forkedFrom` rows whose
            // messageUuid points back at the very same turn (the user opened
            // the fork from the line about to be created). Drop them — they
            // carry no graph meaning.
            if e.from.0 == e.to.0 {
                continue;
            }
            let meta = serde_json::to_string(&e.metadata).unwrap_or_else(|_| "null".into());
            sqlx::query(
                r#"
INSERT INTO edges(from_id, to_id, kind, metadata_json)
VALUES(?1, ?2, ?3, ?4)
ON CONFLICT(from_id, to_id, kind) DO UPDATE SET
  metadata_json = excluded.metadata_json
"#,
            )
            .bind(&e.from.0)
            .bind(&e.to.0)
            .bind(e.kind.as_str())
            .bind(&meta)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Register a uuid → node_id mapping. Used by the Claude parser so that
    /// later resolution passes can answer "which turn does this uuid belong to?"
    /// across files.
    pub async fn insert_uuid_index(
        &self,
        entries: &[(String, String, String, Provider)],
    ) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for (uuid, node_id, session_id, provider) in entries {
            sqlx::query(
                "INSERT INTO uuid_index(uuid, node_id, session_id, provider) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(uuid) DO UPDATE SET \
                 node_id = excluded.node_id",
            )
            .bind(uuid)
            .bind(node_id)
            .bind(session_id)
            .bind(provider.as_str())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn lookup_uuid(&self, uuid: &str) -> Result<Option<(String, String)>> {
        let row = sqlx::query("SELECT node_id, session_id FROM uuid_index WHERE uuid = ?1")
            .bind(uuid)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1))))
    }

    /// Returns (session_id, file_path, forked_from_session) for every session
    /// that declared a parent fork at the thread level. Filtered by provider
    /// because the resolution policy differs: Codex only knows thread-level
    /// fork (last turn → first turn), while Claude already carries explicit
    /// per-message `forkedFrom` and produces precise pending edges.
    pub async fn list_forked_sessions(
        &self,
        provider: Provider,
    ) -> Result<Vec<(String, String, String)>> {
        let rows = sqlx::query(
            "SELECT session_id, file_path, forked_from_session FROM sessions \
             WHERE forked_from_session IS NOT NULL AND provider = ?1",
        )
        .bind(provider.as_str())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect())
    }

    pub async fn last_turn_of_session(&self, session_id: &str) -> Result<Option<String>> {
        let row = sqlx::query(
            "SELECT id FROM nodes WHERE session_id = ?1 ORDER BY seq DESC LIMIT 1",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| r.get(0)))
    }

    pub async fn first_turn_of_session(&self, session_id: &str) -> Result<Option<String>> {
        let row = sqlx::query(
            "SELECT id FROM nodes WHERE session_id = ?1 ORDER BY seq ASC LIMIT 1",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| r.get(0)))
    }

    /// Resolve a node id to everything the on-demand transcript reader needs:
    /// which file, which byte range, which provider.
    pub async fn node_location(&self, node_id: &str) -> Result<Option<NodeLocation>> {
        let row = sqlx::query(
            "SELECT n.file_path, n.byte_start, n.byte_end, n.session_id, n.kind, \
                    n.title, n.user_prompt, n.seq, n.is_sidechain, \
                    s.provider, s.cwd \
             FROM nodes n JOIN sessions s ON s.session_id = n.session_id \
             WHERE n.id = ?1",
        )
        .bind(node_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| NodeLocation {
            file_path: r.get(0),
            byte_start: r.get::<i64, _>(1) as u64,
            byte_end: r.get::<i64, _>(2) as u64,
            session_id: r.get(3),
            kind: r.get(4),
            title: r.get(5),
            user_prompt: r.get::<Option<String>, _>(6),
            seq: r.get(7),
            is_sidechain: r.get::<i64, _>(8) != 0,
            provider: r.get(9),
            cwd: r.get(10),
        }))
    }

    /// Latest mtime across all indexed files for a provider — used to surface
    /// "your Claude logs were last touched at …" in the UI.
    pub async fn provider_last_mtime(&self, provider: Provider) -> Result<Option<i64>> {
        let row = sqlx::query("SELECT MAX(mtime) FROM files WHERE provider = ?1")
            .bind(provider.as_str())
            .fetch_one(&self.pool)
            .await?;
        let v: Option<i64> = row.get(0);
        Ok(v)
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionRow>> {
        let rows = sqlx::query(
            "SELECT s.session_id, s.provider, s.file_path, s.cwd, s.ai_title, s.last_prompt, \
                    s.first_ts, s.last_ts, s.node_count, s.forked_from_session, \
                    (SELECT user_prompt FROM nodes \
                      WHERE session_id = s.session_id AND user_prompt IS NOT NULL \
                      ORDER BY seq ASC LIMIT 1) AS first_prompt \
             FROM sessions s ORDER BY COALESCE(s.last_ts, s.first_ts, 0) DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| SessionRow {
                session_id: r.get(0),
                provider: r.get(1),
                file_path: r.get(2),
                cwd: r.get(3),
                ai_title: r.get(4),
                last_prompt: r.get(5),
                first_ts: r.get(6),
                last_ts: r.get(7),
                node_count: r.get(8),
                forked_from_session: r.get(9),
                first_prompt: r.get(10),
            })
            .collect())
    }

    /// Returns nodes in the session ordered by seq. `user_prompt` is
    /// included so the graph can render the full prompt with CSS line-clamp
    /// (no backend-side truncation that adds a stray "…" mid-sentence).
    pub async fn session_nodes(&self, session_id: &str) -> Result<Vec<NodeRow>> {
        let rows = sqlx::query(
            "SELECT id, seq, parent_id, kind, title, is_sidechain, interrupted, \
                    is_live, started_at, tool_summary_json, user_prompt \
             FROM nodes WHERE session_id = ?1 ORDER BY seq ASC",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| NodeRow {
                id: r.get(0),
                seq: r.get(1),
                parent_id: r.get(2),
                kind: r.get(3),
                title: r.get(4),
                is_sidechain: r.get::<i64, _>(5) != 0,
                interrupted: r.get::<i64, _>(6) != 0,
                is_live: r.get::<i64, _>(7) != 0,
                started_at: r.get(8),
                tool_summary_json: r.get(9),
                user_prompt: r.get(10),
            })
            .collect())
    }

    /// Returns all edges whose endpoints both live within the given session
    /// set. Used to assemble a tree into one big DAG — pass the full list
    /// of session ids in the tree (root + descendants) and you get
    /// every intra- and cross-session edge between them.
    pub async fn edges_within(
        &self,
        session_ids: &[String],
    ) -> Result<Vec<(String, String, String)>> {
        if session_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = (0..session_ids.len())
            .map(|i| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(",");
        let from_ph = placeholders.clone();
        let to_ph = (0..session_ids.len())
            .map(|i| format!("?{}", i + 1 + session_ids.len()))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT e.from_id, e.to_id, e.kind FROM edges e \
             JOIN nodes nf ON nf.id = e.from_id AND nf.session_id IN ({from_ph}) \
             JOIN nodes nt ON nt.id = e.to_id   AND nt.session_id IN ({to_ph})"
        );
        let mut q = sqlx::query(&sql);
        for sid in session_ids {
            q = q.bind(sid);
        }
        for sid in session_ids {
            q = q.bind(sid);
        }
        let rows = q.fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect())
    }

    pub async fn stats(&self) -> Result<Stats> {
        let row = sqlx::query(
            r#"
SELECT
  (SELECT COUNT(*) FROM files)    AS files,
  (SELECT COUNT(*) FROM sessions) AS sessions,
  (SELECT COUNT(*) FROM nodes)    AS nodes,
  (SELECT COUNT(*) FROM edges)    AS edges,
  (SELECT COUNT(*) FROM nodes WHERE parent_id IS NULL AND kind = ?1) AS orphans
"#,
        )
        .bind(NodeKind::Turn.as_str())
        .fetch_one(&self.pool)
        .await?;
        Ok(Stats {
            files: row.get(0),
            sessions: row.get(1),
            nodes: row.get(2),
            edges: row.get(3),
            orphans: row.get(4),
        })
    }
}
