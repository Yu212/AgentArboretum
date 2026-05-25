import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo } from "react";
import { api, type TreeFilter } from "../api/tauri";
import { isEditable } from "../utils/dom";
import { useUi } from "../state/store";

/// Up/Down keys walk the visible left-rail rows — trees AND their sessions,
/// in display order. Picking a tree row selects that tree; picking a session
/// row selects the session (which implicitly stays within its tree).
export function useTreeListNav(filter: TreeFilter) {
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);
  const selectedNodeId = useUi((s) => s.selectedNodeId);
  const searchQuery = useUi((s) => s.searchQuery);
  const selectTree = useUi((s) => s.selectTree);
  const selectSession = useUi((s) => s.selectSession);

  const treesQ = useQuery({
    queryKey: ["trees", filter],
    queryFn: () => api.listTrees(filter),
  });

  /// Flat ordered list of every navigable row.
  ///   kind="tree"    → tree header row
  ///   kind="session" → a child session row of an expanded tree
  ///
  /// A single-session tree has no session row beneath it (the list UI hides
  /// it; nav matches).
  const rows = useMemo(() => {
    const out: { kind: "tree" | "session"; treeId: string; sessionId?: string }[] = [];
    const sorted = treesQ.data
      ? [...treesQ.data].sort(
          (a, b) => (b.latest_activity_ts ?? 0) - (a.latest_activity_ts ?? 0),
        )
      : [];
    for (const t of sorted) {
      out.push({ kind: "tree", treeId: t.tree_id });
      if (t.sessions.length > 1) {
        for (const s of t.sessions) {
          out.push({ kind: "session", treeId: t.tree_id, sessionId: s.session_id });
        }
      }
    }
    return out;
  }, [treesQ.data]);

  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (isEditable(e.target)) return;
      if (selectedNodeId) return; // graph owns the keys once a node has focus
      if (searchQuery.trim()) return;
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      if (rows.length === 0) return;

      // Current index = whichever row matches today's selection. We rank
      // session-selected > tree-selected because session is more specific.
      const curIdx = rows.findIndex((r) => {
        if (selectedSessionId && r.kind === "session" && r.sessionId === selectedSessionId)
          return true;
        if (!selectedSessionId && r.kind === "tree" && r.treeId === selectedTreeId)
          return true;
        return false;
      });
      const step = e.key === "ArrowDown" ? 1 : -1;
      const nextIdx =
        curIdx === -1
          ? 0
          : Math.max(0, Math.min(rows.length - 1, curIdx + step));
      const next = rows[nextIdx];
      e.preventDefault();
      if (!next) return;
      if (next.kind === "tree") {
        if (next.treeId !== selectedTreeId || selectedSessionId) {
          selectTree(next.treeId);
        }
      } else {
        // Switching trees mid-nav: ensure tree is selected first so the
        // graph canvas is fetching the right family.
        if (next.treeId !== selectedTreeId) selectTree(next.treeId);
        if (next.sessionId && next.sessionId !== selectedSessionId) {
          selectSession(next.sessionId);
        }
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [
    rows,
    selectedTreeId,
    selectedSessionId,
    selectedNodeId,
    searchQuery,
    selectTree,
    selectSession,
  ]);
}
