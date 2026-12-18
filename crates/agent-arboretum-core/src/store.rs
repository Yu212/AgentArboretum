use crate::model::{
    AgentActivity, CodexNodeOrigin, CodexSegment, Edge, Node, NodeId, Provider, SessionMeta,
};
use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};
use std::path::Path;
use std::str::FromStr;

// Increment whenever parser semantics require unchanged JSONL files to be
// rebuilt. Version 11 keeps compaction inside a running Codex task even when
// the retained assistant message itself is marked complete.
const INDEX_FORMAT_VERSION: &str = "13";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS cache_metadata (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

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
  node_count           INTEGER NOT NULL DEFAULT 0,
  thread_source        TEXT NOT NULL DEFAULT 'user',
  parent_thread_id     TEXT,
  agent_path           TEXT,
  agent_nickname       TEXT,
  agent_depth          INTEGER,
  agent_task           TEXT,
  model                TEXT,
  effort               TEXT,
  task_status          TEXT,
  task_duration_ms     INTEGER,
  time_to_first_token_ms INTEGER,
  last_agent_message   TEXT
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
  cwd               TEXT,
  model             TEXT,
  effort            TEXT,
  is_sidechain      INTEGER NOT NULL,
  interrupted       INTEGER NOT NULL DEFAULT 0,
  is_live           INTEGER NOT NULL DEFAULT 0,
  file_path         TEXT NOT NULL,
  byte_start        INTEGER,
  byte_end          INTEGER,
  tool_summary_json TEXT,
  token_usage_json  TEXT,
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

CREATE TABLE IF NOT EXISTS agent_activities (
  event_id          TEXT NOT NULL,
  parent_session_id TEXT NOT NULL,
  parent_node_id    TEXT NOT NULL,
  agent_session_id  TEXT NOT NULL,
  agent_path        TEXT,
  kind              TEXT NOT NULL,
  occurred_at       INTEGER,
  PRIMARY KEY (parent_session_id, event_id)
);
CREATE INDEX IF NOT EXISTS agent_activities_node
  ON agent_activities(parent_node_id);
CREATE INDEX IF NOT EXISTS agent_activities_agent
  ON agent_activities(agent_session_id);

CREATE TABLE IF NOT EXISTS codex_segments (
  segment_id                 TEXT PRIMARY KEY,
  session_id                 TEXT NOT NULL,
  file_path                  TEXT NOT NULL,
  created_at                 INTEGER NOT NULL,
  start_ordinal              INTEGER,
  end_ordinal                INTEGER,
  history_base_segment_id    TEXT,
  history_base_end_ordinal   INTEGER,
  forked_from_ordinal        INTEGER
);
CREATE INDEX IF NOT EXISTS codex_segments_session
  ON codex_segments(session_id);

CREATE TABLE IF NOT EXISTS codex_node_origins (
  node_id        TEXT PRIMARY KEY,
  segment_id     TEXT NOT NULL,
  ordinal_start  INTEGER,
  ordinal_end    INTEGER
);
CREATE INDEX IF NOT EXISTS codex_node_origins_segment
  ON codex_node_origins(segment_id);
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
    pub thread_source: String,
    pub parent_thread_id: Option<String>,
    pub agent_path: Option<String>,
    pub agent_nickname: Option<String>,
    pub agent_depth: Option<i64>,
    pub agent_task: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub task_status: Option<String>,
    pub task_duration_ms: Option<i64>,
    pub time_to_first_token_ms: Option<i64>,
    pub last_agent_message: Option<String>,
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
    pub model: Option<String>,
    pub effort: Option<String>,
    pub tool_summary_json: Option<String>,
    pub token_usage_json: Option<String>,
    pub user_prompt: Option<String>,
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
        // The cache predates these columns. SQLite's CREATE TABLE IF NOT
        // EXISTS does not evolve an existing table, so add columns in place
        // and force a one-time re-index to populate them (including per-node
        // cwd and collaboration metadata).
        let mut migrated = false;
        for (table, column, definition) in [
            ("sessions", "thread_source", "TEXT NOT NULL DEFAULT 'user'"),
            ("sessions", "parent_thread_id", "TEXT"),
            ("sessions", "agent_path", "TEXT"),
            ("sessions", "agent_nickname", "TEXT"),
            ("sessions", "agent_depth", "INTEGER"),
            ("sessions", "agent_task", "TEXT"),
            ("sessions", "model", "TEXT"),
            ("sessions", "effort", "TEXT"),
            ("sessions", "task_status", "TEXT"),
            ("sessions", "task_duration_ms", "INTEGER"),
            ("sessions", "time_to_first_token_ms", "INTEGER"),
            ("sessions", "last_agent_message", "TEXT"),
            ("nodes", "cwd", "TEXT"),
            ("nodes", "model", "TEXT"),
            ("nodes", "effort", "TEXT"),
        ] {
            migrated |= self.ensure_column(table, column, definition).await?;
        }
        // A collaboration event id is only unique within its parent thread.
        // Resumed/forked Codex rollouts can contain copied history with the
        // same event ids, so the original event_id-only primary key caused
        // whichever file was indexed last to steal the activity from every
        // earlier copy. Rebuild this cache table with a composite key.
        if self.agent_activities_has_legacy_primary_key().await? {
            let mut tx = self.pool.begin().await?;
            sqlx::query("DROP TABLE agent_activities")
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "CREATE TABLE agent_activities (\
                   event_id TEXT NOT NULL, parent_session_id TEXT NOT NULL, \
                   parent_node_id TEXT NOT NULL, agent_session_id TEXT NOT NULL, \
                   agent_path TEXT, kind TEXT NOT NULL, occurred_at INTEGER, \
                   PRIMARY KEY (parent_session_id, event_id))",
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query("CREATE INDEX agent_activities_node ON agent_activities(parent_node_id)")
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "CREATE INDEX agent_activities_agent ON agent_activities(agent_session_id)",
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            migrated = true;
        }
        let stored_index_version: Option<String> =
            sqlx::query("SELECT value FROM cache_metadata WHERE key = 'index_format_version'")
                .fetch_optional(&self.pool)
                .await?
                .map(|row| row.get(0));
        if stored_index_version.as_deref() != Some(INDEX_FORMAT_VERSION) {
            sqlx::query(
                "INSERT INTO cache_metadata(key, value) VALUES('index_format_version', ?1) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .bind(INDEX_FORMAT_VERSION)
            .execute(&self.pool)
            .await?;
            migrated = true;
        }
        if migrated {
            sqlx::query("DELETE FROM agent_activities")
                .execute(&self.pool)
                .await?;
            sqlx::query("DELETE FROM codex_node_origins")
                .execute(&self.pool)
                .await?;
            sqlx::query("DELETE FROM codex_segments")
                .execute(&self.pool)
                .await?;
            sqlx::query("DELETE FROM files").execute(&self.pool).await?;
        }
        Ok(())
    }

    async fn agent_activities_has_legacy_primary_key(&self) -> Result<bool> {
        let rows = sqlx::query("PRAGMA table_info(agent_activities)")
            .fetch_all(&self.pool)
            .await?;
        let event_pk = rows
            .iter()
            .find(|r| r.get::<String, _>("name") == "event_id")
            .map(|r| r.get::<i64, _>("pk"));
        let parent_pk = rows
            .iter()
            .find(|r| r.get::<String, _>("name") == "parent_session_id")
            .map(|r| r.get::<i64, _>("pk"));
        Ok(event_pk == Some(1) && parent_pk != Some(1))
    }

    async fn ensure_column(&self, table: &str, column: &str, definition: &str) -> Result<bool> {
        let rows = sqlx::query(&format!("PRAGMA table_info({table})"))
            .fetch_all(&self.pool)
            .await?;
        if rows.iter().any(|r| r.get::<String, _>("name") == column) {
            return Ok(false);
        }
        sqlx::query(&format!(
            "ALTER TABLE {table} ADD COLUMN {column} {definition}"
        ))
        .execute(&self.pool)
        .await?;
        Ok(true)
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

    /// Every physical rollout currently known for one logical session.
    /// Current Codex writes one new JSONL per resume/rewind, so indexing a
    /// changed file must rebuild the graph from all of these segments.
    pub async fn file_paths_for_session(&self, session_id: &str) -> Result<Vec<String>> {
        let rows = sqlx::query(
            "SELECT path FROM files WHERE session_id = ?1 AND provider = 'codex' ORDER BY path",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|row| row.get(0)).collect())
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
                     ai_title, last_prompt, first_ts, last_ts, node_count,
                     thread_source, parent_thread_id, agent_path, agent_nickname,
                     agent_depth, agent_task, model, effort, task_status,
                     task_duration_ms, time_to_first_token_ms, last_agent_message)
VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0,
       ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
ON CONFLICT(session_id) DO UPDATE SET
  file_path = excluded.file_path,
  cwd = COALESCE(excluded.cwd, sessions.cwd),
  forked_from_session = COALESCE(excluded.forked_from_session, sessions.forked_from_session),
  ai_title = CASE WHEN excluded.thread_source = 'subagent'
                  THEN excluded.ai_title
                  ELSE COALESCE(excluded.ai_title, sessions.ai_title) END,
  last_prompt = CASE WHEN excluded.thread_source = 'subagent'
                     THEN excluded.last_prompt
                     ELSE COALESCE(excluded.last_prompt, sessions.last_prompt) END,
  first_ts = CASE WHEN excluded.thread_source = 'subagent'
                  THEN excluded.first_ts
                  ELSE MIN(COALESCE(sessions.first_ts, excluded.first_ts), excluded.first_ts) END,
  last_ts = CASE WHEN excluded.thread_source = 'subagent'
                 THEN excluded.last_ts
                 ELSE MAX(COALESCE(sessions.last_ts, excluded.last_ts), excluded.last_ts) END,
  thread_source = COALESCE(excluded.thread_source, sessions.thread_source),
  parent_thread_id = COALESCE(excluded.parent_thread_id, sessions.parent_thread_id),
  agent_path = COALESCE(excluded.agent_path, sessions.agent_path),
  agent_nickname = COALESCE(excluded.agent_nickname, sessions.agent_nickname),
  agent_depth = COALESCE(excluded.agent_depth, sessions.agent_depth),
  agent_task = CASE WHEN excluded.thread_source = 'subagent'
                    THEN excluded.agent_task
                    ELSE COALESCE(excluded.agent_task, sessions.agent_task) END,
  model = COALESCE(excluded.model, sessions.model),
  effort = COALESCE(excluded.effort, sessions.effort),
  task_status = COALESCE(excluded.task_status, sessions.task_status),
  task_duration_ms = COALESCE(excluded.task_duration_ms, sessions.task_duration_ms),
  time_to_first_token_ms = COALESCE(excluded.time_to_first_token_ms, sessions.time_to_first_token_ms),
  last_agent_message = COALESCE(excluded.last_agent_message, sessions.last_agent_message)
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
        .bind(meta.thread_source.as_deref().unwrap_or("user"))
        .bind(&meta.parent_thread_id)
        .bind(&meta.agent_path)
        .bind(&meta.agent_nickname)
        .bind(meta.agent_depth.map(i64::from))
        .bind(&meta.agent_task)
        .bind(&meta.model)
        .bind(&meta.effort)
        .bind(&meta.task_status)
        .bind(meta.task_duration_ms)
        .bind(meta.time_to_first_token_ms)
        .bind(&meta.last_agent_message)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Replace one session's parsed graph and recompute `node_count`
    /// atomically. Full-file parsers can legitimately emit fewer nodes after
    /// a parser upgrade (for example when copied pre-fork history is hidden),
    /// so stale rows and their edges must not survive a re-index.
    pub async fn insert_nodes(&self, session_id: &str, nodes: &[Node]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "DELETE FROM edges WHERE \
             from_id IN (SELECT id FROM nodes WHERE session_id = ?1) OR \
             to_id IN (SELECT id FROM nodes WHERE session_id = ?1)",
        )
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM nodes WHERE session_id = ?1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        for n in nodes {
            let tool_json = serde_json::to_string(&n.tool_summary).unwrap_or_default();
            sqlx::query(
                r#"
INSERT INTO nodes(id, session_id, seq, parent_id, kind, title, user_prompt,
                  started_at, ended_at, cwd, model, effort, is_sidechain, interrupted, is_live,
                  file_path, byte_start, byte_end, tool_summary_json,
                  token_usage_json, searchable_text)
VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
ON CONFLICT(id) DO UPDATE SET
  parent_id        = excluded.parent_id,
  kind             = excluded.kind,
  title            = excluded.title,
  user_prompt      = excluded.user_prompt,
  started_at       = excluded.started_at,
  ended_at         = excluded.ended_at,
  cwd              = excluded.cwd,
  model            = excluded.model,
  effort           = excluded.effort,
  is_sidechain     = excluded.is_sidechain,
  interrupted      = excluded.interrupted,
  is_live = excluded.is_live,
  file_path        = excluded.file_path,
  byte_start       = excluded.byte_start,
  byte_end         = excluded.byte_end,
  tool_summary_json= excluded.tool_summary_json,
  token_usage_json = excluded.token_usage_json,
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
            .bind(&n.cwd)
            .bind(&n.model)
            .bind(&n.effort)
            .bind(n.is_sidechain as i64)
            .bind(n.interrupted as i64)
            .bind(n.is_live as i64)
            .bind(&n.file_path)
            .bind(n.byte_start as i64)
            .bind(n.byte_end as i64)
            .bind(&tool_json)
            .bind(
                n.token_usage
                    .as_ref()
                    .map(|u| serde_json::to_string(u).unwrap_or_default()),
            )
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

    /// Replace the ordinal lineage metadata associated with a merged Codex
    /// session graph. Nodes themselves are replaced separately by
    /// `insert_nodes`; keeping this cache normalized lets the post-pass
    /// resolver follow a history pointer across logical session boundaries.
    pub async fn replace_codex_lineage(
        &self,
        session_id: &str,
        segments: &[CodexSegment],
        origins: &[CodexNodeOrigin],
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "DELETE FROM codex_node_origins WHERE segment_id IN \
             (SELECT segment_id FROM codex_segments WHERE session_id = ?1)",
        )
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM codex_segments WHERE session_id = ?1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        for segment in segments {
            sqlx::query(
                "INSERT INTO codex_segments(\
                   segment_id, session_id, file_path, created_at, start_ordinal, end_ordinal, \
                   history_base_segment_id, history_base_end_ordinal, forked_from_ordinal) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind(&segment.segment_id)
            .bind(&segment.session_id)
            .bind(&segment.file_path)
            .bind(segment.created_at)
            .bind(segment.start_ordinal.map(|v| v as i64))
            .bind(segment.end_ordinal.map(|v| v as i64))
            .bind(&segment.history_base_segment_id)
            .bind(segment.history_base_end_ordinal.map(|v| v as i64))
            .bind(segment.forked_from_ordinal.map(|v| v as i64))
            .execute(&mut *tx)
            .await?;
        }
        for origin in origins {
            sqlx::query(
                "INSERT INTO codex_node_origins(\
                   node_id, segment_id, ordinal_start, ordinal_end) VALUES(?1, ?2, ?3, ?4)",
            )
            .bind(&origin.node_id.0)
            .bind(&origin.segment_id)
            .bind(origin.ordinal_start.map(|v| v as i64))
            .bind(origin.ordinal_end.map(|v| v as i64))
            .execute(&mut *tx)
            .await?;
        }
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

    pub async fn insert_agent_activities(&self, activities: &[AgentActivity]) -> Result<()> {
        if activities.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for a in activities {
            sqlx::query(
                "INSERT INTO agent_activities(event_id, parent_session_id, parent_node_id, \
                 agent_session_id, agent_path, kind, occurred_at) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT(parent_session_id, event_id) DO UPDATE SET \
                 parent_node_id=excluded.parent_node_id, \
                 agent_session_id=excluded.agent_session_id, \
                 agent_path=excluded.agent_path, kind=excluded.kind, \
                 occurred_at=excluded.occurred_at",
            )
            .bind(&a.event_id)
            .bind(&a.parent_session_id)
            .bind(&a.parent_node_id.0)
            .bind(&a.agent_session_id)
            .bind(&a.agent_path)
            .bind(&a.kind)
            .bind(a.occurred_at)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn agent_activities_for_node(&self, node_id: &str) -> Result<Vec<AgentActivity>> {
        let rows = sqlx::query(
            "SELECT event_id, parent_session_id, parent_node_id, agent_session_id, \
                    agent_path, kind, occurred_at \
             FROM agent_activities WHERE parent_node_id = ?1 ORDER BY occurred_at ASC",
        )
        .bind(node_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| AgentActivity {
                event_id: r.get(0),
                parent_session_id: r.get(1),
                parent_node_id: NodeId(r.get(2)),
                agent_session_id: r.get(3),
                agent_path: r.get(4),
                kind: r.get(5),
                occurred_at: r.get(6),
            })
            .collect())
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

    /// Returns (session_id, file_path, forked_from_session, thread_source) for
    /// every session
    /// that declared a parent fork at the thread level. Filtered by provider
    /// because the resolution policy differs: Codex only knows thread-level
    /// fork (last turn → first turn), while Claude already carries explicit
    /// per-message `forkedFrom` and produces precise pending edges.
    pub async fn list_forked_sessions(
        &self,
        provider: Provider,
    ) -> Result<Vec<(String, String, String, String)>> {
        let rows = sqlx::query(
            "SELECT session_id, file_path, forked_from_session, \
                    COALESCE(thread_source, 'user') FROM sessions \
             WHERE forked_from_session IS NOT NULL AND provider = ?1 \
               AND COALESCE(thread_source, 'user') != 'subagent'",
        )
        .bind(provider.as_str())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
            .collect())
    }

    pub async fn last_turn_of_session(&self, session_id: &str) -> Result<Option<String>> {
        let row =
            sqlx::query("SELECT id FROM nodes WHERE session_id = ?1 ORDER BY seq DESC LIMIT 1")
                .bind(session_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|r| r.get(0)))
    }

    pub async fn first_turn_of_session(&self, session_id: &str) -> Result<Option<String>> {
        let row =
            sqlx::query("SELECT id FROM nodes WHERE session_id = ?1 ORDER BY seq ASC LIMIT 1")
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
                    s.provider, COALESCE(n.cwd, s.cwd) \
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
                    COALESCE(s.thread_source, 'user'), s.parent_thread_id, s.agent_path, \
                    s.agent_nickname, s.agent_depth, s.agent_task, s.model, s.effort, s.task_status, \
                    s.task_duration_ms, s.time_to_first_token_ms, s.last_agent_message, \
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
                thread_source: r.get(10),
                parent_thread_id: r.get(11),
                agent_path: r.get(12),
                agent_nickname: r.get(13),
                agent_depth: r.get(14),
                agent_task: r.get(15),
                model: r.get(16),
                effort: r.get(17),
                task_status: r.get(18),
                task_duration_ms: r.get(19),
                time_to_first_token_ms: r.get(20),
                last_agent_message: r.get(21),
                first_prompt: r.get(22),
            })
            .collect())
    }

    /// Returns nodes in the session ordered by seq. `user_prompt` is
    /// included so the graph can render the full prompt with CSS line-clamp
    /// (no backend-side truncation that adds a stray "…" mid-sentence).
    pub async fn session_nodes(&self, session_id: &str) -> Result<Vec<NodeRow>> {
        let rows = sqlx::query(
            "SELECT id, seq, parent_id, kind, title, is_sidechain, interrupted, \
                    is_live, started_at, model, effort, tool_summary_json, token_usage_json, user_prompt \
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
                model: r.get(9),
                effort: r.get(10),
                tool_summary_json: r.get(11),
                token_usage_json: r.get(12),
                user_prompt: r.get(13),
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NodeKind, TokenUsage, ToolSummary};

    #[tokio::test]
    async fn persists_agent_metadata_activity_and_node_cwd() {
        let path =
            std::env::temp_dir().join(format!("agent-arboretum-store-{}.db", std::process::id()));
        for suffix in ["", "-wal", "-shm"] {
            std::fs::remove_file(format!("{}{}", path.display(), suffix)).ok();
        }
        let store = Store::open(&path).await.unwrap();
        let meta = SessionMeta {
            session_id: "child".into(),
            provider: Provider::Codex,
            file_path: "/tmp/child.jsonl".into(),
            cwd: Some("/work".into()),
            forked_from_session: Some("parent".into()),
            ai_title: None,
            last_prompt: Some("task".into()),
            first_ts: Some(10),
            last_ts: Some(20),
            thread_source: Some("subagent".into()),
            parent_thread_id: Some("parent".into()),
            agent_path: Some("/root/check".into()),
            agent_nickname: Some("Ada".into()),
            agent_depth: Some(1),
            agent_task: Some("inspect the parser".into()),
            model: Some("gpt-test".into()),
            effort: Some("ultra".into()),
            task_status: Some("completed".into()),
            task_duration_ms: Some(10),
            time_to_first_token_ms: Some(2),
            last_agent_message: Some("done".into()),
        };
        store.upsert_session(&meta).await.unwrap();
        let node = Node {
            id: NodeId("codex:child:0".into()),
            provider: Provider::Codex,
            session_id: "child".into(),
            seq: 0,
            parent: None,
            kind: NodeKind::Turn,
            title: "task".into(),
            user_prompt: Some("task".into()),
            started_at: 10,
            ended_at: 20,
            cwd: Some("/work/at-turn".into()),
            model: Some("gpt-test".into()),
            effort: Some("ultra".into()),
            is_sidechain: false,
            interrupted: false,
            is_live: true,
            file_path: "/tmp/child.jsonl".into(),
            byte_start: 0,
            byte_end: 10,
            tool_summary: ToolSummary::default(),
            token_usage: Some(TokenUsage::default()),
            searchable_text: "task done".into(),
        };
        let mut stale_node = node.clone();
        stale_node.id = NodeId("codex:child:1".into());
        stale_node.seq = 1;
        stale_node.parent = Some(node.id.clone());
        store
            .insert_nodes("child", &[node.clone(), stale_node])
            .await
            .unwrap();
        store
            .insert_nodes("child", std::slice::from_ref(&node))
            .await
            .unwrap();
        let activity = AgentActivity {
            event_id: "ev-1".into(),
            parent_session_id: "parent".into(),
            parent_node_id: NodeId("codex:parent:0".into()),
            agent_session_id: "child".into(),
            agent_path: Some("/root/check".into()),
            kind: "started".into(),
            occurred_at: 10,
        };
        let copied_activity = AgentActivity {
            event_id: "ev-1".into(),
            parent_session_id: "resumed-parent".into(),
            parent_node_id: NodeId("codex:resumed-parent:0".into()),
            agent_session_id: "child".into(),
            agent_path: Some("/root/check".into()),
            kind: "started".into(),
            occurred_at: 10,
        };
        store
            .insert_agent_activities(&[activity, copied_activity])
            .await
            .unwrap();

        let sessions = store.list_sessions().await.unwrap();
        assert_eq!(sessions[0].thread_source, "subagent");
        assert_eq!(sessions[0].effort.as_deref(), Some("ultra"));
        assert_eq!(
            sessions[0].agent_task.as_deref(),
            Some("inspect the parser")
        );
        let loc = store.node_location("codex:child:0").await.unwrap().unwrap();
        assert_eq!(loc.cwd.as_deref(), Some("/work/at-turn"));
        let stored_nodes = store.session_nodes("child").await.unwrap();
        assert_eq!(stored_nodes.len(), 1);
        assert_eq!(stored_nodes[0].model.as_deref(), Some("gpt-test"));
        assert_eq!(stored_nodes[0].effort.as_deref(), Some("ultra"));
        let activities = store
            .agent_activities_for_node("codex:parent:0")
            .await
            .unwrap();
        assert_eq!(activities.len(), 1);
        assert_eq!(activities[0].agent_session_id, "child");
        let copied = store
            .agent_activities_for_node("codex:resumed-parent:0")
            .await
            .unwrap();
        assert_eq!(copied.len(), 1);
        assert_eq!(copied[0].event_id, "ev-1");

        store.pool.close().await;
        for suffix in ["", "-wal", "-shm"] {
            std::fs::remove_file(format!("{}{}", path.display(), suffix)).ok();
        }
    }

    #[tokio::test]
    async fn migrates_legacy_cache_and_marks_files_for_reindex() {
        let path = std::env::temp_dir().join(format!(
            "agent-arboretum-legacy-store-{}.db",
            std::process::id()
        ));
        for suffix in ["", "-wal", "-shm"] {
            std::fs::remove_file(format!("{}{}", path.display(), suffix)).ok();
        }
        let url = format!("sqlite://{}", path.display());
        let opts = SqliteConnectOptions::from_str(&url)
            .unwrap()
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE files(path TEXT PRIMARY KEY, provider TEXT NOT NULL, \
             size INTEGER NOT NULL, mtime INTEGER NOT NULL, session_id TEXT)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE sessions(session_id TEXT PRIMARY KEY, provider TEXT NOT NULL, \
             file_path TEXT NOT NULL, cwd TEXT, forked_from_session TEXT, ai_title TEXT, \
             last_prompt TEXT, first_ts INTEGER, last_ts INTEGER, \
             node_count INTEGER NOT NULL DEFAULT 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE nodes(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, seq INTEGER NOT NULL, \
             parent_id TEXT, kind TEXT NOT NULL, title TEXT NOT NULL, user_prompt TEXT, \
             started_at INTEGER, ended_at INTEGER, is_sidechain INTEGER NOT NULL, \
             interrupted INTEGER NOT NULL DEFAULT 0, is_live INTEGER NOT NULL DEFAULT 0, \
             file_path TEXT NOT NULL, byte_start INTEGER, byte_end INTEGER, \
             tool_summary_json TEXT, token_usage_json TEXT, searchable_text TEXT, \
             UNIQUE(session_id, seq))",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE agent_activities(event_id TEXT PRIMARY KEY, \
             parent_session_id TEXT NOT NULL, parent_node_id TEXT NOT NULL, \
             agent_session_id TEXT NOT NULL, agent_path TEXT, kind TEXT NOT NULL, \
             occurred_at INTEGER)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_activities(event_id, parent_session_id, parent_node_id, \
             agent_session_id, kind) VALUES('copied-event','old-parent', \
             'codex:old-parent:0','child','started')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO files(path, provider, size, mtime) VALUES('/tmp/old.jsonl','codex',1,1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;

        let store = Store::open(&path).await.unwrap();
        let session_columns: Vec<String> = sqlx::query("PRAGMA table_info(sessions)")
            .fetch_all(store.pool())
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get("name"))
            .collect();
        let node_columns: Vec<String> = sqlx::query("PRAGMA table_info(nodes)")
            .fetch_all(store.pool())
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get("name"))
            .collect();
        let mut activity_pk: Vec<(String, i64)> =
            sqlx::query("PRAGMA table_info(agent_activities)")
                .fetch_all(store.pool())
                .await
                .unwrap()
                .into_iter()
                .map(|r| (r.get("name"), r.get("pk")))
                .filter(|(_, pk)| *pk > 0)
                .collect();
        activity_pk.sort_by_key(|(_, pk)| *pk);
        let files: i64 = sqlx::query("SELECT COUNT(*) FROM files")
            .fetch_one(store.pool())
            .await
            .unwrap()
            .get(0);
        assert!(session_columns.contains(&"thread_source".to_string()));
        assert!(session_columns.contains(&"agent_path".to_string()));
        assert!(session_columns.contains(&"agent_task".to_string()));
        assert!(node_columns.contains(&"cwd".to_string()));
        assert!(node_columns.contains(&"model".to_string()));
        assert!(node_columns.contains(&"effort".to_string()));
        assert_eq!(
            activity_pk,
            vec![
                ("parent_session_id".to_string(), 1),
                ("event_id".to_string(), 2)
            ]
        );
        assert_eq!(files, 0);

        store.pool.close().await;
        for suffix in ["", "-wal", "-shm"] {
            std::fs::remove_file(format!("{}{}", path.display(), suffix)).ok();
        }
    }
}
