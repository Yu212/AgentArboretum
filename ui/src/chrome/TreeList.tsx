import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo } from "react";
import { api, type SessionSummary, type TreeFilter, type TreeSummary } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { ProviderDot } from "../components/ProviderDot";
import { SearchPanel } from "../search/SearchPanel";
import {
  mainSessionRowKey,
  mainTreeRowKey,
  type PinnedTarget,
  pinnedTargetKey,
  pinnedTargetRowKey,
  pinnedTreeSessionRowKey,
  useUi,
} from "../state/store";
import { C, MONO, providerColor } from "../theme";
import { compactPath } from "../utils/pathFilter";
import { relTime } from "../utils/time";
import { owningMainSessionId, sideDescendantIds } from "../utils/sessionGrouping";
import { treeCanExpand, visibleTreeSessions } from "../utils/treeListRows";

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
  const expandedTreeIds = useUi((s) => s.expandedTreeIds);
  const expandedPinnedTreeIds = useUi((s) => s.expandedPinnedTreeIds);
  const pinnedTargets = useUi((s) => s.pinnedTargets);
  const treeListCursor = useUi((s) => s.treeListCursor);
  const selectTree = useUi((s) => s.selectTree);
  const selectSession = useUi((s) => s.selectSession);
  const selectTreeListRow = useUi((s) => s.selectTreeListRow);
  const toggleTreeExpanded = useUi((s) => s.toggleTreeExpanded);
  const togglePinnedTreeExpanded = useUi((s) => s.togglePinnedTreeExpanded);
  const togglePinnedTarget = useUi((s) => s.togglePinnedTarget);

  const treesQ = useQuery({
    queryKey: ["trees", filter],
    queryFn: () => api.listTrees(filter),
  });

  const trees = useMemo(() => {
    const xs = treesQ.data ? [...treesQ.data] : [];
    xs.sort((a, b) => (b.latest_activity_ts ?? 0) - (a.latest_activity_ts ?? 0));
    return xs;
  }, [treesQ.data]);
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
  const pinnedKeys = useMemo(
    () => new Set(pinnedTargets.map(pinnedTargetKey)),
    [pinnedTargets],
  );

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
    const existsInList = treesQ.data.some((tree) => tree.tree_id === selectedTreeId);
    const existsInPins = pinnedTreesById.has(selectedTreeId);
    if (!existsInList && !existsInPins && !pinnedTreesQ.isLoading) selectTree(null);
  }, [treesQ.data, pinnedTreesById, pinnedTreesQ.isLoading, selectedTreeId, selectTree]);

  useEffect(() => {
    if (!selectedSessionId) return;
    const allTrees = [...(treesQ.data ?? []), ...(pinnedTreesQ.data ?? [])];
    const tree = allTrees.find((candidate) =>
      candidate.sessions.some((session) => session.session_id === selectedSessionId),
    );
    if (!tree) return;
    const owner = owningMainSessionId(tree.sessions, selectedSessionId);
    if (owner !== selectedSessionId) selectSession(owner);
  }, [selectedSessionId, treesQ.data, pinnedTreesQ.data, selectSession]);

  return (
    <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
      <div style={scrollList}>
        {!searchQuery.trim() && pinnedTargets.length > 0 && (
          <section style={pinnedSectionStyle}>
            <h3 style={railH}>PINNED</h3>
            {pinnedTreesQ.isLoading && <Hint>loading pins…</Hint>}
            {pinnedTreesQ.error && (
              <Hint tone="error">error: {String(pinnedTreesQ.error)}</Hint>
            )}
            {!pinnedTreesQ.isLoading &&
              pinnedTargets.map((target) => {
                const tree = pinnedTreesById.get(target.treeId);
                const session =
                  target.kind === "session"
                    ? tree?.sessions.find((item) => item.session_id === target.sessionId)
                    : undefined;
                const ownerPinKey = pinnedTargetKey(target);
                const rowKey = pinnedTargetRowKey(target);
                const expanded =
                  target.kind === "tree" && expandedPinnedTreeIds.includes(target.treeId);
                return (
                  <div key={ownerPinKey} style={{ marginBottom: 2 }}>
                    <PinnedRow
                      target={target}
                      tree={tree}
                      session={session}
                      selected={treeListCursor?.rowKey === rowKey}
                      expanded={expanded}
                      canExpand={target.kind === "tree" && !!tree && treeCanExpand(tree)}
                      onToggle={() => togglePinnedTreeExpanded(target.treeId)}
                      onSelect={() => {
                        if (!tree || (target.kind === "session" && !session)) return;
                        selectTreeListRow(
                          target.treeId,
                          target.kind === "session" ? target.sessionId : null,
                          {
                            section: "pinned",
                            rowKey,
                            ownerPinKey,
                          },
                        );
                      }}
                      onUnpin={() => togglePinnedTarget(target)}
                    />
                    {target.kind === "tree" && tree && expanded && treeCanExpand(tree) && (
                      <div
                        style={{
                          marginLeft: 8,
                          paddingLeft: 3,
                          borderLeft: `1px solid ${C.border}`,
                        }}
                      >
                        {visibleTreeSessions(tree).map((childSession) => {
                          const childRowKey = pinnedTreeSessionRowKey(
                            target.treeId,
                            childSession.session_id,
                          );
                          const sideIds = sideDescendantIds(
                            tree.sessions,
                            childSession.session_id,
                          );
                          const groupedIds = [childSession.session_id, ...sideIds];
                          return (
                            <SessionRow
                              key={childSession.session_id}
                              session={childSession}
                              groupedSideCount={sideIds.length}
                              groupedNodeCount={groupedIds
                                .map(
                                  (id) =>
                                    tree.sessions.find(
                                      (candidate) => candidate.session_id === id,
                                    )?.node_count ?? 0,
                                )
                                .reduce((sum, count) => sum + count, 0)}
                              groupedLastTs={
                                groupedIds
                                  .map(
                                    (id) =>
                                      tree.sessions.find(
                                        (candidate) => candidate.session_id === id,
                                      )?.last_ts ?? 0,
                                  )
                                  .reduce(
                                    (latest, timestamp) => Math.max(latest, timestamp),
                                    0,
                                  ) || null
                              }
                              pinned={pinnedKeys.has(`session:${childSession.session_id}`)}
                              selected={treeListCursor?.rowKey === childRowKey}
                              onSelect={() =>
                                selectTreeListRow(
                                  target.treeId,
                                  childSession.session_id,
                                  {
                                    section: "pinned",
                                    rowKey: childRowKey,
                                    ownerPinKey,
                                  },
                                )
                              }
                              onTogglePin={() =>
                                togglePinnedTarget({
                                  kind: "session",
                                  treeId: target.treeId,
                                  sessionId: childSession.session_id,
                                })
                              }
                            />
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })}
          </section>
        )}
        <h3 style={railH}>
          {searchQuery.trim()
            ? "SEARCH RESULTS"
            : `${grouping === "directory" ? "DIRECTORIES" : "TREES"}${
                treesQ.data ? ` (${treesQ.data.length})` : ""
              }`}
        </h3>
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
                    showDirectory
                    pinned={pinnedKeys.has(`tree:${tree.tree_id}`)}
                    pinnedSessionIds={pinnedKeys}
                    expanded={expandedTreeIds.includes(tree.tree_id)}
                    activeRowKey={
                      treeListCursor?.section === "main" ? treeListCursor.rowKey : null
                    }
                    onToggle={() => toggleTreeExpanded(tree.tree_id)}
                    onTogglePin={() =>
                      togglePinnedTarget({ kind: "tree", treeId: tree.tree_id })
                    }
                    onToggleSessionPin={(sessionId) =>
                      togglePinnedTarget({
                        kind: "session",
                        treeId: tree.tree_id,
                        sessionId,
                      })
                    }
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
                          showDirectory={false}
                          pinned={pinnedKeys.has(`tree:${tree.tree_id}`)}
                          pinnedSessionIds={pinnedKeys}
                          expanded={expandedTreeIds.includes(tree.tree_id)}
                          activeRowKey={
                            treeListCursor?.section === "main" ? treeListCursor.rowKey : null
                          }
                          onToggle={() => toggleTreeExpanded(tree.tree_id)}
                          onTogglePin={() =>
                            togglePinnedTarget({ kind: "tree", treeId: tree.tree_id })
                          }
                          onToggleSessionPin={(sessionId) =>
                            togglePinnedTarget({
                              kind: "session",
                              treeId: tree.tree_id,
                              sessionId,
                            })
                          }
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

function PinnedRow({
  target,
  tree,
  session,
  selected,
  expanded,
  canExpand,
  onToggle,
  onSelect,
  onUnpin,
}: {
  target: PinnedTarget;
  tree: TreeSummary | undefined;
  session: SessionSummary | undefined;
  selected: boolean;
  expanded: boolean;
  canExpand: boolean;
  onToggle: () => void;
  onSelect: () => void;
  onUnpin: () => void;
}) {
  const missing = !tree || (target.kind === "session" && !session);
  const title = target.kind === "tree" ? tree?.title : session?.title;
  const groupedSessionNodeCount =
    tree && session
      ? [session.session_id, ...sideDescendantIds(tree.sessions, session.session_id)]
          .map(
            (id) =>
              tree.sessions.find((candidate) => candidate.session_id === id)?.node_count ?? 0,
          )
          .reduce((sum, count) => sum + count, 0)
      : 0;
  const subtitle = missing
    ? "missing"
    : target.kind === "tree"
      ? `${tree!.main_session_count} sessions · ${tree!.node_count} nodes`
      : `session · ${groupedSessionNodeCount} nodes`;
  return (
    <PlainButton
      onClick={onSelect}
      title={title ?? (target.kind === "tree" ? target.treeId : target.sessionId)}
      style={{
        width: "100%",
        minWidth: 0,
        textAlign: "left",
        background: selected ? C.accent : "transparent",
        color: missing ? C.textFaint : selected ? C.text : C.textMuted,
        border: 0,
        borderRadius: 4,
        padding: "3px 5px",
        cursor: missing ? "default" : "pointer",
        display: "flex",
        flexDirection: "column",
        gap: 2,
      }}
    >
      <span style={{ width: "100%", display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
        {tree && target.kind === "tree" && canExpand ? (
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
        ) : tree ? (
          <ProviderDot provider={tree.provider} />
        ) : (
          <span style={{ width: 7 }} />
        )}
        <span style={{ ...ellipsisFlex, fontSize: 12, lineHeight: 1.25 }}>
          {title ?? (target.kind === "tree" ? target.treeId : target.sessionId)}
        </span>
        <PinIndicator onClick={onUnpin} title="Unpin (L)" />
      </span>
      <span style={{ width: "100%", display: "flex", gap: 5, color: C.textFaint, fontSize: 9 }}>
        <span>{target.kind}</span>
        {tree?.primary_cwd && (
          <span title={tree.primary_cwd} style={ellipsisFlex}>
            {compactPath(tree.primary_cwd)}
          </span>
        )}
        <span style={{ marginLeft: "auto", flexShrink: 0 }}>{subtitle}</span>
      </span>
    </PlainButton>
  );
}

function PinIndicator({ onClick, title }: { onClick: () => void; title: string }) {
  return (
    <span
      role="button"
      title={title}
      aria-label={title}
      onClick={(event) => {
        event.stopPropagation();
        onClick();
      }}
      style={{
        width: 13,
        height: 13,
        flexShrink: 0,
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        color: C.textDim,
        cursor: "pointer",
      }}
    >
      <svg width="11" height="11" viewBox="0 0 24 24" aria-hidden="true">
        <path
          d="M9 3h6l-.7 5.1 3.2 3.2v1.2h-4.7V21l-.8 1-.8-1v-8.5H6.5v-1.2l3.2-3.2L9 3Z"
          fill="currentColor"
        />
      </svg>
    </span>
  );
}

function TreeRow({
  tree,
  showDirectory,
  pinned,
  pinnedSessionIds,
  expanded,
  activeRowKey,
  onToggle,
  onTogglePin,
  onToggleSessionPin,
  onSelectTree,
  onSelectSession,
}: {
  tree: TreeSummary;
  showDirectory: boolean;
  pinned: boolean;
  pinnedSessionIds: Set<string>;
  expanded: boolean;
  activeRowKey: string | null;
  onToggle: () => void;
  onTogglePin: () => void;
  onToggleSessionPin: (sessionId: string) => void;
  onSelectTree: (id: string) => void;
  onSelectSession: (id: string) => void;
}) {
  const visibleSessions = tree.sessions.filter(
    (session) => session.thread_source !== "tui_side_chat",
  );
  const canExpand = tree.sessions.length > 1;
  const showSessions = canExpand && expanded;
  const treeRowActive = activeRowKey === mainTreeRowKey(tree.tree_id);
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
            {pinned && <PinIndicator onClick={onTogglePin} title="Unpin tree (L)" />}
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
              {visibleSessions.length} sessions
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
              groupedSideCount={sideDescendantIds(tree.sessions, session.session_id).length}
              groupedNodeCount={[session.session_id, ...sideDescendantIds(tree.sessions, session.session_id)]
                .map((id) => tree.sessions.find((candidate) => candidate.session_id === id)?.node_count ?? 0)
                .reduce((sum, count) => sum + count, 0)}
              groupedLastTs={[session.session_id, ...sideDescendantIds(tree.sessions, session.session_id)]
                .map((id) => tree.sessions.find((candidate) => candidate.session_id === id)?.last_ts ?? 0)
                .reduce((latest, timestamp) => Math.max(latest, timestamp), 0) || null}
              pinned={pinnedSessionIds.has(`session:${session.session_id}`)}
              selected={activeRowKey === mainSessionRowKey(tree.tree_id, session.session_id)}
              onSelect={onSelectSession}
              onTogglePin={() => onToggleSessionPin(session.session_id)}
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
  pinned,
  selected,
  onSelect,
  onTogglePin,
}: {
  session: SessionSummary;
  groupedSideCount: number;
  groupedNodeCount: number;
  groupedLastTs: number | null;
  pinned: boolean;
  selected: boolean;
  onSelect: (id: string) => void;
  onTogglePin: () => void;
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
      <span
        style={{ width: "100%", display: "flex", alignItems: "center", gap: 5, minWidth: 0 }}
      >
        <span style={{ ...ellipsisFlex, fontSize: 11 }}>{session.title}</span>
        {pinned && <PinIndicator onClick={onTogglePin} title="Unpin session (L)" />}
      </span>
      <span style={{ width: "100%", display: "flex", gap: 5, color: C.textFaint, fontSize: 9 }}>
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

const pinnedSectionStyle: React.CSSProperties = {
  borderBottom: `1px solid ${C.border}`,
  paddingBottom: 5,
  marginBottom: 8,
};

const railH: React.CSSProperties = {
  fontSize: 11,
  margin: 0,
  marginBottom: 8,
  color: C.textDimmer,
  letterSpacing: 0.5,
};
