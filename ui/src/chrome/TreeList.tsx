import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { api, type SessionSummary, type TreeFilter, type TreeSummary } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { ProviderDot } from "../components/ProviderDot";
import { C } from "../theme";
import { useUi } from "../state/store";
import { SearchPanel } from "../search/SearchPanel";

interface Props {
  filter: TreeFilter;
}

export function TreeList({ filter }: Props) {
  const searchQuery = useUi((s) => s.searchQuery);
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);
  const selectTree = useUi((s) => s.selectTree);
  const selectSession = useUi((s) => s.selectSession);
  const setSearchQuery = useUi((s) => s.setSearchQuery);
  const searchScope = useUi((s) => s.searchScope);
  const setSearchScope = useUi((s) => s.setSearchScope);

  const treesQ = useQuery({
    queryKey: ["trees", filter],
    queryFn: () => api.listTrees(filter),
  });

  const trees = useMemo(() => {
    const xs = treesQ.data ? [...treesQ.data] : [];
    xs.sort((a, b) => (b.latest_activity_ts ?? 0) - (a.latest_activity_ts ?? 0));
    return xs;
  }, [treesQ.data]);

  return (
    <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
      <h3 style={railH}>
        {searchQuery.trim()
          ? "SEARCH RESULTS"
          : `TREES${treesQ.data ? ` (${treesQ.data.length})` : ""}`}
      </h3>
      <input
        value={searchQuery}
        onChange={(e) => setSearchQuery(e.target.value)}
        placeholder="fuzzy search…  ('foo for exact match)"
        style={{
          background: C.bgInput,
          color: C.text,
          border: `1px solid ${C.border}`,
          borderRadius: 4,
          padding: "4px 8px",
          fontSize: 12,
          marginBottom: 4,
        }}
      />
      {searchQuery.trim() && selectedTreeId && (
        <div style={{ display: "flex", gap: 4, marginBottom: 6 }}>
          <ScopeChip active={searchScope === "all"} onClick={() => setSearchScope("all")}>
            all
          </ScopeChip>
          <ScopeChip
            active={searchScope === "tree"}
            onClick={() => setSearchScope("tree")}
          >
            this tree
          </ScopeChip>
          {selectedSessionId && (
            <ScopeChip
              active={searchScope === "session"}
              onClick={() => setSearchScope("session")}
            >
              this session
            </ScopeChip>
          )}
        </div>
      )}
      <div
        style={{
          // overflow-y only: text rows that would overflow horizontally get
          // truncated with ellipsis instead of triggering a horizontal
          // scroll on the entire list.
          overflowY: "auto",
          overflowX: "hidden",
          flex: 1,
          paddingRight: 4,
          minWidth: 0,
        }}
      >
        {searchQuery.trim() ? (
          <SearchPanel query={searchQuery} />
        ) : (
          <>
            {treesQ.isLoading && <Hint>loading…</Hint>}
            {trees.map((t) => (
              <TreeRow
                key={t.tree_id}
                tree={t}
                selectedTreeId={selectedTreeId}
                selectedSessionId={selectedSessionId}
                onSelectTree={selectTree}
                onSelectSession={selectSession}
              />
            ))}
            {treesQ.data && treesQ.data.length === 0 && (
              <Hint>no trees match the current filter.</Hint>
            )}
          </>
        )}
      </div>
    </div>
  );
}

function TreeRow({
  tree,
  selectedTreeId,
  selectedSessionId,
  onSelectTree,
  onSelectSession,
}: {
  tree: TreeSummary;
  selectedTreeId: string | null;
  selectedSessionId: string | null;
  onSelectTree: (id: string) => void;
  onSelectSession: (id: string) => void;
}) {
  // Show sessions only when this tree (or one of its sessions) is in focus.
  // Other trees stay collapsed to keep the list compact.
  const isThisTreeInFocus = selectedTreeId === tree.tree_id;
  const showSessions = tree.sessions.length > 1 && isThisTreeInFocus;
  const treeRowActive = isThisTreeInFocus && !selectedSessionId;

  return (
    <div style={{ marginBottom: 1 }}>
      <PlainButton
        onClick={() => onSelectTree(tree.tree_id)}
        style={{
          width: "100%",
          textAlign: "left",
          background: treeRowActive ? C.accent : "transparent",
          color: treeRowActive ? C.text : C.textMuted,
          border: "none",
          borderRadius: 4,
          padding: "4px 6px",
          cursor: "pointer",
          fontSize: 12,
          display: "flex",
          gap: 6,
          alignItems: "center",
          lineHeight: 1.3,
          minWidth: 0,
        }}
      >
        <ProviderDot provider={tree.provider} />
        <span style={ellipsisFlex}>{tree.title}</span>
        {tree.session_count > 1 && (
          <span style={{ color: C.textFaint, fontSize: 10 }}>
            {tree.session_count}×
          </span>
        )}
        <span style={{ color: C.textFaint, fontSize: 10 }}>{tree.node_count}</span>
      </PlainButton>
      {showSessions && (
        <div
          style={{
            marginLeft: 8,
            paddingLeft: 4,
          }}
        >
          {tree.sessions.map((s) => (
            <SessionRow
              key={s.session_id}
              session={s}
              selected={selectedSessionId === s.session_id}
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
  selected,
  onSelect,
}: {
  session: SessionSummary;
  selected: boolean;
  onSelect: (id: string) => void;
}) {
  return (
    <PlainButton
      onClick={() => onSelect(session.session_id)}
      style={{
        width: "100%",
        textAlign: "left",
        background: selected ? C.accent : "transparent",
        color: selected ? C.text : C.textMuted,
        border: "none",
        borderRadius: 4,
        padding: "3px 6px",
        cursor: "pointer",
        fontSize: 11,
        display: "flex",
        gap: 6,
        alignItems: "center",
        lineHeight: 1.3,
        minWidth: 0,
      }}
    >
      <span style={ellipsisFlex}>{session.title}</span>
      <span style={{ color: C.textFaint, fontSize: 10 }}>{session.node_count}</span>
    </PlainButton>
  );
}

function ScopeChip({
  active,
  onClick,
  children,
}: {
  active: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <PlainButton
      onClick={onClick}
      style={{
        background: active ? C.accent : "transparent",
        color: active ? C.text : C.textFaint,
        border: `1px solid ${active ? C.borderStrong : C.border}`,
        borderRadius: 10,
        padding: "1px 8px",
        fontSize: 10,
        textTransform: "uppercase",
        letterSpacing: 0.4,
        cursor: "pointer",
      }}
    >
      {children}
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

const railH: React.CSSProperties = {
  fontSize: 11,
  margin: 0,
  marginBottom: 8,
  color: C.textDimmer,
  letterSpacing: 0.5,
};
