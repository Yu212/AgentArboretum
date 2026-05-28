use agent_arboretum_core::{Edge, EdgeKind, NodeId, Provider, Store};
use agent_arboretum_providers::PendingEdge;
use anyhow::Result;
use sqlx::Row;

/// Resolve thread-level forks for Codex sessions. We attach the new session's
/// first turn to the parent session's last turn with a `Fork` edge.
/// Claude is excluded — it carries explicit `forkedFrom` info per message
/// and is resolved separately via `resolve_pending_edges`.
pub async fn resolve_codex_forks(store: &Store) -> Result<usize> {
    let forked = store.list_forked_sessions(Provider::Codex).await?;
    let mut edges = Vec::new();
    for (child_session, _file_path, parent_session) in forked {
        let Some(parent_last) = store.last_turn_of_session(&parent_session).await? else {
            continue;
        };
        let Some(child_first) = store.first_turn_of_session(&child_session).await? else {
            continue;
        };
        edges.push(Edge {
            from: NodeId(parent_last),
            to: NodeId(child_first),
            kind: EdgeKind::Fork,
            metadata: serde_json::json!({"turn_point": "thread_level"}),
        });
    }
    let n = edges.len();
    store.insert_edges(&edges).await?;
    Ok(n)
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
