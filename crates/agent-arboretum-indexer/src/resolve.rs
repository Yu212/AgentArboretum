use agent_arboretum_core::{Edge, EdgeKind, NodeId, Provider, Store};
use agent_arboretum_providers::{agy_lineage, PendingEdge};
use anyhow::Result;
use sqlx::Row;
use std::path::{Path, PathBuf};

/// Resolve Antigravity's protobuf `parent_references` after every conversation
/// has been indexed. Child databases physically copy their parent prefix; the
/// agy parser hides that prefix, and this pass joins the remaining child
/// suffix to the parent turn containing the recorded checkpoint step.
pub async fn resolve_agy_forks(store: &Store) -> Result<usize> {
    sqlx::query(
        "DELETE FROM edges WHERE rowid IN (\
           SELECT e.rowid FROM edges e \
           JOIN nodes child ON child.id = e.to_id \
           JOIN nodes parent ON parent.id = e.from_id \
           JOIN sessions s ON s.session_id = child.session_id \
           WHERE s.provider = 'agy' AND child.session_id != parent.session_id)",
    )
    .execute(store.pool())
    .await?;
    sqlx::query(
        "UPDATE nodes SET parent_id = NULL WHERE id IN (\
           SELECT child.id FROM nodes child \
           JOIN nodes parent ON parent.id = child.parent_id \
           JOIN sessions s ON s.session_id = child.session_id \
           WHERE s.provider = 'agy' AND child.session_id != parent.session_id)",
    )
    .execute(store.pool())
    .await?;

    let sessions = sqlx::query(
        "SELECT session_id, file_path, forked_from_session FROM sessions \
         WHERE provider = 'agy' AND forked_from_session IS NOT NULL",
    )
    .fetch_all(store.pool())
    .await?;
    let mut edges = Vec::new();
    for row in sessions {
        let child_session: String = row.get(0);
        let file_path: String = row.get(1);
        let stored_parent: String = row.get(2);
        let path = PathBuf::from(file_path);
        let lineage = tokio::task::spawn_blocking(move || agy_lineage(Path::new(&path))).await??;
        let Some(lineage) = lineage else {
            continue;
        };
        if lineage.parent_session_id != stored_parent {
            continue;
        }
        let parent_node = sqlx::query(
            "SELECT id FROM nodes \
             WHERE session_id = ?1 AND byte_start <= ?2 AND byte_end > ?2 \
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(&lineage.parent_session_id)
        .bind(lineage.fork_step as i64)
        .fetch_optional(store.pool())
        .await?
        .map(|row| row.get::<String, _>(0));
        let child_node = store.first_turn_of_session(&child_session).await?;
        let (Some(parent_node), Some(child_node)) = (parent_node, child_node) else {
            continue;
        };
        sqlx::query("UPDATE nodes SET parent_id = ?1 WHERE id = ?2")
            .bind(&parent_node)
            .bind(&child_node)
            .execute(store.pool())
            .await?;
        edges.push(Edge {
            from: NodeId(parent_node),
            to: NodeId(child_node),
            kind: EdgeKind::Fork,
            metadata: serde_json::json!({
                "turn_point": "agy_step",
                "step": lineage.fork_step,
            }),
        });
    }
    let count = edges.len();
    store.insert_edges(&edges).await?;
    Ok(count)
}

/// Resolve thread-level history links for Codex sessions. Current rollouts
/// retain the exact source segment and ordinal. A child created at that
/// segment's tip is a normal continuation; only a shorter history prefix is
/// a real fork/rewind.
/// Claude is excluded — it carries explicit `forkedFrom` info per message
/// and is resolved separately via `resolve_pending_edges`.
pub async fn resolve_codex_forks(store: &Store) -> Result<usize> {
    // The edge kind and endpoint can change after another rollout segment is
    // discovered. Remove only Codex cross-session links before rebuilding;
    // all within-session and Claude edges remain untouched.
    sqlx::query(
        "DELETE FROM edges WHERE rowid IN (\
           SELECT e.rowid FROM edges e \
           JOIN nodes child ON child.id = e.to_id \
           JOIN nodes parent ON parent.id = e.from_id \
           JOIN sessions s ON s.session_id = child.session_id \
           WHERE s.provider = 'codex' AND child.session_id != parent.session_id)",
    )
    .execute(store.pool())
    .await?;
    let forked = store.list_forked_sessions(Provider::Codex).await?;
    let mut edges = Vec::new();
    for (child_session, _file_path, parent_session, thread_source) in forked {
        let Some(child_first) = store.first_turn_of_session(&child_session).await? else {
            continue;
        };
        let lineage = sqlx::query(
            "SELECT history_base_segment_id, \
                    COALESCE(history_base_end_ordinal, forked_from_ordinal) \
             FROM codex_segments WHERE session_id = ?1 \
             ORDER BY created_at ASC, file_path ASC LIMIT 1",
        )
        .bind(&child_session)
        .fetch_optional(store.pool())
        .await?;
        let (parent_node, kind, metadata) = if let Some(row) = lineage {
            let base_segment: Option<String> = row.get(0);
            let cutoff: Option<i64> = row.get(1);
            match (base_segment, cutoff) {
                (Some(base_segment), Some(cutoff)) => {
                    let cutoff = cutoff.max(0) as u64;
                    let anchor = resolve_codex_history_anchor(store, &base_segment, cutoff).await?;
                    let segment_end: Option<i64> =
                        sqlx::query("SELECT end_ordinal FROM codex_segments WHERE segment_id = ?1")
                            .bind(&base_segment)
                            .fetch_optional(store.pool())
                            .await?
                            .and_then(|row| row.get(0));
                    let straight_continuation =
                        segment_end.is_some_and(|end| cutoff > end.max(0) as u64);
                    let fallback = store.last_turn_of_session(&parent_session).await?;
                    (
                        anchor.or(fallback),
                        if straight_continuation {
                            EdgeKind::Sequential
                        } else {
                            EdgeKind::Fork
                        },
                        serde_json::json!({
                            "turn_point": "ordinal",
                            "segment_id": base_segment,
                            "end_ordinal_exclusive": cutoff,
                        }),
                    )
                }
                _ => (
                    store.last_turn_of_session(&parent_session).await?,
                    EdgeKind::Fork,
                    serde_json::json!({"turn_point": "thread_level"}),
                ),
            }
        } else {
            (
                store.last_turn_of_session(&parent_session).await?,
                EdgeKind::Fork,
                serde_json::json!({"turn_point": "thread_level"}),
            )
        };
        let Some(parent_node) = parent_node else {
            continue;
        };
        edges.push(Edge {
            from: NodeId(parent_node),
            to: NodeId(child_first),
            kind: if thread_source == "tui_side_chat" {
                EdgeKind::Sidechain
            } else {
                kind
            },
            metadata,
        });
    }
    let n = edges.len();
    store.insert_edges(&edges).await?;
    Ok(n)
}

async fn resolve_codex_history_anchor(
    store: &Store,
    segment_id: &str,
    cutoff: u64,
) -> Result<Option<String>> {
    let mut current_segment = segment_id.to_string();
    let mut current_cutoff = cutoff;
    for _ in 0..64 {
        let candidate = sqlx::query(
            "SELECT n.id, n.parent_id, o.ordinal_end \
             FROM codex_node_origins o JOIN nodes n ON n.id = o.node_id \
             WHERE o.segment_id = ?1 AND o.ordinal_start < ?2 \
             ORDER BY o.ordinal_start DESC LIMIT 1",
        )
        .bind(&current_segment)
        .bind(current_cutoff as i64)
        .fetch_optional(store.pool())
        .await?;
        if let Some(row) = candidate {
            let node_id: String = row.get(0);
            let parent_id: Option<String> = row.get(1);
            let ordinal_end: Option<i64> = row.get(2);
            // A history prefix ending inside a turn means that turn itself is
            // being retried/edited, so the new branch begins at its parent.
            return Ok(
                if ordinal_end.is_some_and(|end| end.max(0) as u64 >= current_cutoff) {
                    parent_id
                } else {
                    Some(node_id)
                },
            );
        }
        let base = sqlx::query(
            "SELECT history_base_segment_id, history_base_end_ordinal \
             FROM codex_segments WHERE segment_id = ?1",
        )
        .bind(&current_segment)
        .fetch_optional(store.pool())
        .await?;
        let Some(base) = base else {
            return Ok(None);
        };
        let next_segment: Option<String> = base.get(0);
        let next_cutoff: Option<i64> = base.get(1);
        match (next_segment, next_cutoff) {
            (Some(segment), Some(cutoff)) => {
                current_segment = segment;
                current_cutoff = cutoff.max(0) as u64;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// Resolve Claude cross-file parent/fork references that the per-file parser
/// could not see (the parent uuid lives in another session's JSONL).
///
/// As a side effect, if a child's first turn (seq=0) is resolved to a
/// parent in a *different* session, we stamp `forked_from_session` on the
/// child session. Some Claude rewinds/branches don't carry the explicit
/// `forkedFrom` field but are still forks at the parentUuid level — this is
/// how we pick them up.
pub async fn resolve_pending_edges(store: &Store, pending: &[PendingEdge]) -> Result<usize> {
    let mut edges = Vec::new();
    for pe in pending {
        let Some((parent_node_id, parent_sid)) = store.lookup_uuid(&pe.from_uuid).await? else {
            continue;
        };
        // The edge kind is decided at parse time (the parser already promotes
        // a fork file's first turn to `Fork`); we just resolve the endpoint.
        edges.push(Edge {
            from: NodeId(parent_node_id),
            to: pe.to_node.clone(),
            kind: pe.kind,
            metadata: serde_json::Value::Null,
        });
        // Side effect: if the resolved parent lives in a different session and
        // this is the child's first turn, stamp `forked_from_session` so the
        // tree groups them — covers branches whose `forkedFrom` was absent.
        if let Some((child_sid, child_seq)) = split_node_id(&pe.to_node.0) {
            if child_seq == 0 && child_sid != parent_sid {
                sqlx::query(
                    "UPDATE sessions SET forked_from_session = ?1 \
                     WHERE session_id = ?2 AND forked_from_session IS NULL",
                )
                .bind(&parent_sid)
                .bind(child_sid)
                .execute(store.pool())
                .await?;
            }
        }
    }
    let n = edges.len();
    store.insert_edges(&edges).await?;
    Ok(n)
}

/// Pull `(session_id, seq)` out of a NodeId of the form
/// `<provider>:<session_id>:<seq>`. Session ids never contain `:` so a
/// rsplit is sufficient and avoids the cost of building a Vec.
fn split_node_id(id: &str) -> Option<(&str, u32)> {
    let (head, seq) = id.rsplit_once(':')?;
    let (_, sid) = head.split_once(':')?;
    let seq = seq.parse().ok()?;
    Some((sid, seq))
}

/// Stamp `forked_from_session` whenever a session's first turn's `parent_id`
/// resolves to a node in a different session. Runs after every file change
/// because cross-file parents may resolve only after their owner is indexed.
pub async fn infer_forks_from_parent_uuid(store: &Store) -> Result<usize> {
    let rows = sqlx::query(
        "SELECT child.session_id AS child_sid, \
                parent.session_id AS parent_sid \
         FROM nodes child \
         JOIN nodes parent ON parent.id = child.parent_id \
         JOIN sessions s ON s.session_id = child.session_id \
         WHERE child.seq = 0 \
           AND child.session_id != parent.session_id \
           AND s.forked_from_session IS NULL",
    )
    .fetch_all(store.pool())
    .await?;
    let mut n = 0usize;
    for row in rows {
        let child_sid: String = row.get(0);
        let parent_sid: String = row.get(1);
        let res = sqlx::query(
            "UPDATE sessions SET forked_from_session = ?1 \
             WHERE session_id = ?2 AND forked_from_session IS NULL",
        )
        .bind(&parent_sid)
        .bind(&child_sid)
        .execute(store.pool())
        .await?;
        if res.rows_affected() > 0 {
            n += 1;
        }
    }
    Ok(n)
}
