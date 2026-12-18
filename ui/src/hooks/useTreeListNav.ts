import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo } from "react";
import { api, type TreeFilter } from "../api/tauri";
import { useUi } from "../state/store";
import { isEditable } from "../utils/dom";
import {
  buildMainTreeRows,
  buildPinnedTreeRows,
  cursorForRow,
  type TreeListRow,
} from "../utils/treeListRows";

/// Up/Down walks the visible rows in the section that owns the current list
/// cursor. Pinned and main occurrences deliberately form separate navigation
/// domains, even when they point at the same tree or session.
export function useTreeListNav(filter: TreeFilter) {
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);
  const selectedNodeId = useUi((s) => s.selectedNodeId);
  const searchQuery = useUi((s) => s.searchQuery);
  const grouping = useUi((s) => s.treeListGrouping);
  const expandedTreeIds = useUi((s) => s.expandedTreeIds);
  const expandedPinnedTreeIds = useUi((s) => s.expandedPinnedTreeIds);
  const pinnedTargets = useUi((s) => s.pinnedTargets);
  const treeListCursor = useUi((s) => s.treeListCursor);
  const selectTreeListRow = useUi((s) => s.selectTreeListRow);
  const toggleTreeExpanded = useUi((s) => s.toggleTreeExpanded);
  const togglePinnedTreeExpanded = useUi((s) => s.togglePinnedTreeExpanded);
  const togglePinnedTarget = useUi((s) => s.togglePinnedTarget);

  const treesQ = useQuery({
    queryKey: ["trees", filter],
    queryFn: () => api.listTrees(filter),
  });
  const pinnedTreeIds = useMemo(
    () => [...new Set(pinnedTargets.map((target) => target.treeId))].sort(),
    [pinnedTargets],
  );
  const pinnedTreesQ = useQuery({
    enabled: pinnedTreeIds.length > 0,
    queryKey: ["pinned-trees", pinnedTreeIds.join(",")],
    queryFn: () => api.listPinnedTrees(pinnedTreeIds),
  });
  const pinnedTreesById = useMemo(
    () => new Map((pinnedTreesQ.data ?? []).map((tree) => [tree.tree_id, tree])),
    [pinnedTreesQ.data],
  );
  const mainRows = useMemo(
    () => buildMainTreeRows(treesQ.data, grouping, expandedTreeIds),
    [treesQ.data, grouping, expandedTreeIds],
  );
  const pinnedRows = useMemo(
    () => buildPinnedTreeRows(pinnedTargets, pinnedTreesById, expandedPinnedTreeIds),
    [pinnedTargets, pinnedTreesById, expandedPinnedTreeIds],
  );

  useEffect(() => {
    const activateRow = (row: TreeListRow) => {
      selectTreeListRow(row.treeId, row.sessionId ?? null, cursorForRow(row));
    };
    const toggleExpanded = (row: TreeListRow) => {
      if (row.section === "pinned") togglePinnedTreeExpanded(row.treeId);
      else toggleTreeExpanded(row.treeId);
    };
    const handler = (e: KeyboardEvent) => {
      if (isEditable(e.target)) return;
      if (
        e.code === "KeyL" &&
        !e.repeat &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey &&
        selectedTreeId
      ) {
        togglePinnedTarget(
          selectedSessionId
            ? {
                kind: "session",
                treeId: selectedTreeId,
                sessionId: selectedSessionId,
              }
            : { kind: "tree", treeId: selectedTreeId },
        );
        e.preventDefault();
        return;
      }
      if (selectedNodeId) return; // graph owns the keys once a node has focus
      if (searchQuery.trim()) return;

      const rows = treeListCursor?.section === "pinned" ? pinnedRows : mainRows;
      const currentRow = treeListCursor
        ? rows.find((row) => row.rowKey === treeListCursor.rowKey)
        : undefined;

      if (e.key === " " && !e.repeat) {
        if (!currentRow || currentRow.kind !== "tree" || !currentRow.canExpand) return;
        toggleExpanded(currentRow);
        e.preventDefault();
        return;
      }
      if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
        if (!currentRow) return;
        if (currentRow.kind === "session") {
          if (e.key !== "ArrowLeft" || !currentRow.parentRowKey) return;
          const parent = rows.find((row) => row.rowKey === currentRow.parentRowKey);
          if (!parent) return;
          activateRow(parent);
          e.preventDefault();
          return;
        }
        if (!currentRow.canExpand) return;
        if (e.key === "ArrowRight" && !currentRow.expanded) {
          toggleExpanded(currentRow);
          e.preventDefault();
        } else if (e.key === "ArrowLeft" && currentRow.expanded) {
          toggleExpanded(currentRow);
          e.preventDefault();
        }
        return;
      }
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      if (rows.length === 0) return;

      const curIdx = currentRow
        ? rows.findIndex((row) => row.rowKey === currentRow.rowKey)
        : -1;
      const step = e.key === "ArrowDown" ? 1 : -1;
      const nextIdx =
        curIdx === -1 ? 0 : Math.max(0, Math.min(rows.length - 1, curIdx + step));
      const next = rows[nextIdx];
      e.preventDefault();
      if (next) activateRow(next);
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [
    selectedTreeId,
    selectedSessionId,
    selectedNodeId,
    searchQuery,
    treeListCursor,
    mainRows,
    pinnedRows,
    selectTreeListRow,
    toggleTreeExpanded,
    togglePinnedTreeExpanded,
    togglePinnedTarget,
  ]);
}
