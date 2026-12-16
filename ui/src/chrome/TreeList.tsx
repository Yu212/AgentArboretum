import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo } from "react";
import { api, type SessionSummary, type TreeFilter, type TreeSummary } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { ProviderDot } from "../components/ProviderDot";
import { SearchPanel } from "../search/SearchPanel";
import { useUi } from "../state/store";
import { C, MONO, providerColor } from "../theme";
import { compactPath } from "../utils/pathFilter";
import { relTime } from "../utils/time";
import { owningMainSessionId, sideDescendantIds } from "../utils/sessionGrouping";

interface Props {
  filter: TreeFilter;
}

interface DirectoryGroup {
  path: string | null;
  trees: TreeSummary[];
  latest: number;
}

export function TreeList({ filter }: Props) {
  const searchQuery = useUi((s) => s.searchQuery);
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);
  const grouping = useUi((s) => s.treeListGrouping);
  const groupSideSessions = useUi((s) => s.groupSideSessions);
  const expandedTreeIds = useUi((s) => s.expandedTreeIds);
  const selectTree = useUi((s) => s.selectTree);
  const selectSession = useUi((s) => s.selectSession);
  const toggleTreeExpanded = useUi((s) => s.toggleTreeExpanded);

  const treesQ = useQuery({
    queryKey: ["trees", filter],
    queryFn: () => api.listTrees(filter),
  });

  const trees = useMemo(() => {
    const xs = treesQ.data ? [...treesQ.data] : [];
    xs.sort((a, b) => (b.latest_activity_ts ?? 0) - (a.latest_activity_ts ?? 0));
    return xs;
  }, [treesQ.data]);

  const directoryGroups = useMemo<DirectoryGroup[]>(() => {
    const groups = new Map<string, DirectoryGroup>();
    for (const tree of trees) {
      const key = tree.primary_cwd ?? "__unknown_cwd__";
      const group = groups.get(key) ?? {
        path: tree.primary_cwd,
        trees: [],
        latest: 0,
      };
      group.trees.push(tree);
      group.latest = Math.max(group.latest, tree.latest_activity_ts ?? 0);
      groups.set(key, group);
    }
    return [...groups.values()].sort(
      (a, b) => b.latest - a.latest || (a.path ?? "").localeCompare(b.path ?? ""),
    );
  }, [trees]);

  useEffect(() => {
    if (!treesQ.data || !selectedTreeId) return;
    if (!treesQ.data.some((tree) => tree.tree_id === selectedTreeId)) selectTree(null);
  }, [treesQ.data, selectedTreeId, selectTree]);

  useEffect(() => {
    if (!groupSideSessions || !selectedSessionId || !treesQ.data) return;
    const tree = treesQ.data.find((candidate) =>
      candidate.sessions.some((session) => session.session_id === selectedSessionId),
    );
    if (!tree) return;
    const owner = owningMainSessionId(tree.sessions, selectedSessionId);
    if (owner !== selectedSessionId) selectSession(owner);
  }, [groupSideSessions, selectedSessionId, treesQ.data, selectSession]);

  return (
    <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
      <h3 style={railH}>
        {searchQuery.trim()
          ? "SEARCH RESULTS"
          : `${grouping === "directory" ? "DIRECTORIES" : "TREES"}${
              treesQ.data ? ` (${treesQ.data.length})` : ""
            }`}
      </h3>
      <div style={scrollList}>
        {searchQuery.trim() ? (
          <SearchPanel query={searchQuery} />
        ) : (
          <>
            {treesQ.isLoading && <Hint>loading…</Hint>}
            {treesQ.error && <Hint tone="error">error: {String(treesQ.error)}</Hint>}
            {grouping === "recent"
              ? trees.map((tree) => (
                  <TreeRow
                    key={tree.tree_id}
                    tree={tree}
                    groupSideSessions={groupSideSessions}
                    showDirectory
                    expanded={expandedTreeIds.includes(tree.tree_id)}
                    selectedTreeId={selectedTreeId}
                    selectedSessionId={selectedSessionId}
                    onToggle={() => toggleTreeExpanded(tree.tree_id)}
                    onSelectTree={selectTree}
                    onSelectSession={selectSession}
                  />
                ))
              : directoryGroups.map((group) => {
                  const key = group.path ?? "__unknown_cwd__";
                  return (
                    <DirectorySection key={key} group={group}>
                      {group.trees.map((tree) => (
                        <TreeRow
                          key={tree.tree_id}
                          tree={tree}
                          groupSideSessions={groupSideSessions}
                          showDirectory={false}
                          expanded={expandedTreeIds.includes(tree.tree_id)}
                          selectedTreeId={selectedTreeId}
                          selectedSessionId={selectedSessionId}
                          onToggle={() => toggleTreeExpanded(tree.tree_id)}
                          onSelectTree={selectTree}
                          onSelectSession={selectSession}
                        />
                      ))}
                    </DirectorySection>
                  );
                })}
            {treesQ.data && treesQ.data.length === 0 && (
              <Hint>no trees match the current filter.</Hint>
            )}
          </>
        )}
      </div>
    </div>
  );
}

function DirectorySection({
  group,
  children,
}: {
  group: DirectoryGroup;
  children: React.ReactNode;
}) {
  const label = group.path ? compactPath(group.path, 3) : "Unknown directory";
  return (
    <section style={{ borderBottom: `1px solid ${C.border}` }}>
      <div
        title={group.path ?? "cwd was not recorded"}
        style={{
          width: "100%",
          boxSizing: "border-box",
          minWidth: 0,
          display: "flex",
          alignItems: "center",
          gap: 5,
          padding: "4px 6px",
          color: C.text,
          background: "transparent",
          border: 0,
          textAlign: "left",
          fontSize: 12,
          fontWeight: 600,
          fontFamily: MONO,
        }}
      >
        <span style={ellipsisFlex}>{label}</span>
        <span
          style={{
            color: C.textFaint,
            fontSize: 10,
            fontWeight: 400,
            flexShrink: 0,
          }}
        >
          {group.trees.length} trees
        </span>
      </div>
      <div style={{ marginTop: 4 }}>{children}</div>
    </section>
  );
}

function TreeRow({
  tree,
  groupSideSessions,
  showDirectory,
  expanded,
  selectedTreeId,
  selectedSessionId,
  onToggle,
  onSelectTree,
  onSelectSession,
}: {
  tree: TreeSummary;
  groupSideSessions: boolean;
  showDirectory: boolean;
  expanded: boolean;
  selectedTreeId: string | null;
  selectedSessionId: string | null;
  onToggle: () => void;
  onSelectTree: (id: string) => void;
  onSelectSession: (id: string) => void;
}) {
  const visibleSessions = groupSideSessions
    ? tree.sessions.filter((session) => session.thread_source !== "tui_side_chat")
    : tree.sessions;
  const isThisTreeInFocus = selectedTreeId === tree.tree_id;
  const canExpand = groupSideSessions
    ? tree.sessions.length > 1
    : visibleSessions.length > 1;
  const showSessions = canExpand && expanded;
  const treeRowActive = isThisTreeInFocus && !selectedSessionId;
  const activity = tree.latest_activity_ts ? relTime(tree.latest_activity_ts) : "unknown time";
  const visibleNodeCount = tree.node_count;

  return (
    <div style={{ marginBottom: 2 }}>
      <div style={{ display: "flex", alignItems: "stretch", minWidth: 0 }}>
        <PlainButton
          onClick={() => onSelectTree(tree.tree_id)}
          title={tree.title}
          style={{
            flex: 1,
            minWidth: 0,
            textAlign: "left",
            background: treeRowActive ? C.accent : "transparent",
            color: treeRowActive ? C.text : C.textMuted,
            border: "none",
            borderRadius: 4,
            padding: "3px 5px",
            cursor: "pointer",
            display: "flex",
            flexDirection: "column",
            gap: 2,
          }}
        >
          <span
            style={{ width: "100%", display: "flex", gap: 6, alignItems: "center", minWidth: 0 }}
          >
            {canExpand ? (
              <span
                title={expanded ? "hide sessions" : "show sessions"}
                onClick={(event) => {
                  event.stopPropagation();
                  onToggle();
                }}
                style={{
                  width: 8,
                  flexShrink: 0,
                  color: providerColor(tree.provider),
                  cursor: "pointer",
                  fontSize: 10,
                  lineHeight: 1,
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                {expanded ? "▼" : "▶"}
              </span>
            ) : (
              <ProviderDot provider={tree.provider} />
            )}
            <span style={{ ...ellipsisFlex, fontSize: 12, lineHeight: 1.25 }}>{tree.title}</span>
          </span>
          <span
            style={{ width: "100%", display: "flex", gap: 5, color: C.textFaint, fontSize: 9, minWidth: 0 }}
          >
            <span style={{ flexShrink: 0 }}>{activity}</span>
            {showDirectory && tree.primary_cwd && (
              <span title={tree.primary_cwd} style={ellipsisFlex}>
                {compactPath(tree.primary_cwd)}
              </span>
            )}
            <span style={{ marginLeft: "auto", flexShrink: 0 }}>
              {groupSideSessions ? visibleSessions.length : tree.main_session_count} sessions
              {!groupSideSessions && tree.side_session_count > 0
                ? ` · ${tree.side_session_count} side`
                : ""}
              {` · ${visibleNodeCount} nodes`}
            </span>
          </span>
        </PlainButton>
      </div>
      {showSessions && (
        <div style={{ marginLeft: 8, paddingLeft: 3, borderLeft: `1px solid ${C.border}` }}>
          {visibleSessions.map((session) => (
            <SessionRow
              key={session.session_id}
              session={session}
              groupedSideCount={
                groupSideSessions
                  ? sideDescendantIds(tree.sessions, session.session_id).length
                  : 0
              }
              groupedNodeCount={
                groupSideSessions
                  ? [session.session_id, ...sideDescendantIds(tree.sessions, session.session_id)]
                      .map((id) => tree.sessions.find((candidate) => candidate.session_id === id)?.node_count ?? 0)
                      .reduce((sum, count) => sum + count, 0)
                  : session.node_count
              }
              groupedLastTs={
                groupSideSessions
                  ? [session.session_id, ...sideDescendantIds(tree.sessions, session.session_id)]
                      .map((id) => tree.sessions.find((candidate) => candidate.session_id === id)?.last_ts ?? 0)
                      .reduce((latest, timestamp) => Math.max(latest, timestamp), 0) || null
                  : session.last_ts
              }
              selected={selectedSessionId === session.session_id}
              onSelect={onSelectSession}
            />
          ))}
        </div>
      )}
    </div>
  );
}

function SessionRow({
  session,
  groupedSideCount,
  groupedNodeCount,
  groupedLastTs,
  selected,
  onSelect,
}: {
  session: SessionSummary;
  groupedSideCount: number;
  groupedNodeCount: number;
  groupedLastTs: number | null;
  selected: boolean;
  onSelect: (id: string) => void;
}) {
  return (
    <PlainButton
      onClick={() => onSelect(session.session_id)}
      title={session.title}
      style={{
        width: "100%",
        textAlign: "left",
        background: selected ? C.accent : "transparent",
        color: selected ? C.text : C.textMuted,
        border: "none",
        borderRadius: 4,
        padding: "4px 6px",
        cursor: "pointer",
        display: "flex",
        flexDirection: "column",
        gap: 1,
        minWidth: 0,
      }}
    >
      <span style={{ ...ellipsisFlex, width: "100%", fontSize: 11 }}>{session.title}</span>
      <span style={{ width: "100%", display: "flex", gap: 5, color: C.textFaint, fontSize: 9 }}>
        {session.thread_source === "tui_side_chat" && <span>side</span>}
        {groupedSideCount > 0 && <span>+{groupedSideCount} side</span>}
        {groupedLastTs != null && <span>{relTime(groupedLastTs)}</span>}
        <span style={{ marginLeft: "auto" }}>{groupedNodeCount} nodes</span>
      </span>
    </PlainButton>
  );
}

const ellipsisFlex: React.CSSProperties = {
  overflow: "hidden",
  textOverflow: "ellipsis",
  whiteSpace: "nowrap",
  flex: 1,
  minWidth: 0,
};

const scrollList: React.CSSProperties = {
  overflowY: "auto",
  overflowX: "hidden",
  flex: 1,
  marginRight: -6,
  paddingRight: 10,
  minWidth: 0,
};

const railH: React.CSSProperties = {
  fontSize: 11,
  margin: 0,
  marginBottom: 8,
  color: C.textDimmer,
  letterSpacing: 0.5,
};
