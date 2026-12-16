import type { SessionSummary, TreeSession } from "../api/tauri";

type SessionLike = Pick<
  SessionSummary | TreeSession,
  "session_id" | "thread_source" | "forked_from_session"
>;

export function owningMainSessionId(
  sessions: SessionLike[],
  sessionId: string,
): string {
  const byId = new Map(sessions.map((session) => [session.session_id, session]));
  const seen = new Set<string>();
  let current = byId.get(sessionId);
  while (current?.thread_source === "tui_side_chat" && current.forked_from_session) {
    if (seen.has(current.session_id)) break;
    seen.add(current.session_id);
    current = byId.get(current.forked_from_session);
  }
  return current?.session_id ?? sessionId;
}

export function sideDescendantIds(
  sessions: SessionLike[],
  parentId: string,
): string[] {
  const result: string[] = [];
  const queue = [parentId];
  while (queue.length > 0) {
    const parent = queue.shift()!;
    for (const session of sessions) {
      if (
        session.thread_source === "tui_side_chat" &&
        session.forked_from_session === parent &&
        !result.includes(session.session_id)
      ) {
        result.push(session.session_id);
        queue.push(session.session_id);
      }
    }
  }
  return result;
}
