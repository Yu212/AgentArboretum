import type { TreeSummary } from "../api/tauri";
import {
  type PinnedTarget,
  type TreeListCursor,
  type TreeListGrouping,
  mainSessionRowKey,
  mainTreeRowKey,
  pinnedTargetKey,
  pinnedTargetRowKey,
  pinnedTreeSessionRowKey,
} from "../state/store";

export interface TreeListRow {
  kind: "tree" | "session";
  section: "pinned" | "main";
  rowKey: string;
  treeId: string;
  sessionId?: string;
  ownerPinKey?: string;
  parentRowKey?: string;
  canExpand?: boolean;
  expanded?: boolean;
}

export function visibleTreeSessions(tree: TreeSummary) {
  return tree.sessions.filter((session) => session.thread_source !== "tui_side_chat");
}

export function treeCanExpand(tree: TreeSummary): boolean {
  return tree.sessions.length > 1;
}

export function cursorForRow(row: TreeListRow): TreeListCursor {
  return {
    section: row.section,
    rowKey: row.rowKey,
    ownerPinKey: row.ownerPinKey,
  };
}

export function orderedMainTrees(
  trees: TreeSummary[] | undefined,
  grouping: TreeListGrouping,
): TreeSummary[] {
  const sorted = trees
    ? [...trees].sort(
        (a, b) => (b.latest_activity_ts ?? 0) - (a.latest_activity_ts ?? 0),
      )
    : [];
  if (grouping !== "directory") return sorted;

  const groups = new Map<string, TreeSummary[]>();
  const latest = new Map<string, number>();
  for (const tree of sorted) {
    const key = tree.primary_cwd ?? "__unknown_cwd__";
    groups.set(key, [...(groups.get(key) ?? []), tree]);
    latest.set(key, Math.max(latest.get(key) ?? 0, tree.latest_activity_ts ?? 0));
  }
  return [...groups.keys()]
    .sort((a, b) => (latest.get(b) ?? 0) - (latest.get(a) ?? 0) || a.localeCompare(b))
    .flatMap((key) => groups.get(key) ?? []);
}

export function buildMainTreeRows(
  trees: TreeSummary[] | undefined,
  grouping: TreeListGrouping,
  expandedTreeIds: string[],
): TreeListRow[] {
  const rows: TreeListRow[] = [];
  for (const tree of orderedMainTrees(trees, grouping)) {
    const expanded = expandedTreeIds.includes(tree.tree_id);
    const treeRowKey = mainTreeRowKey(tree.tree_id);
    rows.push({
      kind: "tree",
      section: "main",
      rowKey: treeRowKey,
      treeId: tree.tree_id,
      canExpand: treeCanExpand(tree),
      expanded,
    });
    if (!treeCanExpand(tree) || !expanded) continue;
    for (const session of visibleTreeSessions(tree)) {
      rows.push({
        kind: "session",
        section: "main",
        rowKey: mainSessionRowKey(tree.tree_id, session.session_id),
        treeId: tree.tree_id,
        sessionId: session.session_id,
        parentRowKey: treeRowKey,
      });
    }
  }
  return rows;
}

export function buildPinnedTreeRows(
  pinnedTargets: PinnedTarget[],
  treesById: Map<string, TreeSummary>,
  expandedTreeIds: string[],
): TreeListRow[] {
  const rows: TreeListRow[] = [];
  for (const target of pinnedTargets) {
    const tree = treesById.get(target.treeId);
    const ownerPinKey = pinnedTargetKey(target);
    if (!tree) continue;

    if (target.kind === "session") {
      if (!tree.sessions.some((session) => session.session_id === target.sessionId)) continue;
      rows.push({
        kind: "session",
        section: "pinned",
        rowKey: pinnedTargetRowKey(target),
        treeId: target.treeId,
        sessionId: target.sessionId,
        ownerPinKey,
      });
      continue;
    }

    const expanded = expandedTreeIds.includes(target.treeId);
    const treeRowKey = pinnedTargetRowKey(target);
    rows.push({
      kind: "tree",
      section: "pinned",
      rowKey: treeRowKey,
      treeId: target.treeId,
      ownerPinKey,
      canExpand: treeCanExpand(tree),
      expanded,
    });
    if (!treeCanExpand(tree) || !expanded) continue;
    for (const session of visibleTreeSessions(tree)) {
      rows.push({
        kind: "session",
        section: "pinned",
        rowKey: pinnedTreeSessionRowKey(target.treeId, session.session_id),
        treeId: target.treeId,
        sessionId: session.session_id,
        ownerPinKey,
        parentRowKey: treeRowKey,
      });
    }
  }
  return rows;
}
