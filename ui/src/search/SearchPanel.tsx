import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import { api, type SearchHit } from "../api/tauri";
import { Hint } from "../components/Hint";
import { ProviderDot } from "../components/ProviderDot";
import { C, MONO } from "../theme";
import { useUi } from "../state/store";
import { pathPatternError } from "../utils/pathFilter";

export function SearchPanel({ query }: { query: string }) {
  const focusNode = useUi((s) => s.focusNode);
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);
  const searchScope = useUi((s) => s.searchScope);
  const cwdPattern = useUi((s) => s.cwdPattern);
  const groupSideSessions = useUi((s) => s.groupSideSessions);
  const activeCwdPattern = cwdPattern.trim() && !pathPatternError(cwdPattern)
    ? cwdPattern.trim()
    : undefined;
  const [debounced, setDebounced] = useState(query);
  useEffect(() => {
    const id = setTimeout(() => setDebounced(query), 80);
    return () => clearTimeout(id);
  }, [query]);

  // Resolve the search scope to a concrete session_id list (or undefined
  // for index-wide). `tree` requires the tree's sessions which we fetch
  // when applicable.
  const treeQ = useQuery({
    enabled: searchScope === "tree" && !!selectedTreeId,
    queryKey: ["tree-view", selectedTreeId],
    queryFn: () => api.getTreeView(selectedTreeId!),
  });
  const sessionQ = useQuery({
    enabled: searchScope === "session" && !!selectedSessionId,
    queryKey: ["session-view", selectedSessionId, groupSideSessions],
    queryFn: () => api.getSessionView(selectedSessionId!, groupSideSessions),
  });
  const sessionScope = useMemo<string[] | undefined>(() => {
    if (searchScope === "session" && selectedSessionId) {
      return sessionQ.data?.included_sessions.map((session) => session.session_id) ?? [selectedSessionId];
    }
    if (searchScope === "tree" && treeQ.data) {
      return treeQ.data.sessions.map((s) => s.session_id);
    }
    return undefined;
  }, [searchScope, selectedSessionId, sessionQ.data, treeQ.data]);

  const q = useQuery({
    enabled: debounced.trim().length > 0,
    queryKey: ["search", debounced, sessionScope?.join(",") ?? "all", activeCwdPattern ?? "all-cwds"],
    queryFn: () => api.search(debounced, { limit: 80, sessionScope, cwdPattern: activeCwdPattern }),
  });

  if (q.isLoading) return <Hint>searching…</Hint>;
  if (q.error) return <Hint tone="error">error: {String(q.error)}</Hint>;
  const hits = q.data ?? [];
  if (hits.length === 0) return <Hint>no matches</Hint>;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
      {hits.map((h) => (
        <button
          tabIndex={-1}
          key={h.node_id}
          onClick={() => {
            const groupedOwner =
              groupSideSessions &&
              selectedSessionId &&
              h.tree_id === selectedTreeId &&
              sessionQ.data?.included_sessions.some((session) => session.session_id === h.session_id)
                ? selectedSessionId
                : h.session_id;
            focusNode(h.tree_id, groupedOwner, h.node_id);
          }}
          title={h.title}
          style={{
            textAlign: "left",
            background: C.bgRaised,
            border: `1px solid ${C.border}`,
            borderRadius: 6,
            padding: "6px 8px",
            cursor: "pointer",
            color: C.text,
            fontSize: 12,
            display: "flex",
            flexDirection: "column",
            gap: 4,
            outline: "none",
          }}
        >
          <HitHeader hit={h} />
          <div
            style={{
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              color: C.textMuted,
            }}
          >
            {h.title}
          </div>
          <Highlighted text={h.snippet} indices={h.indices} />
        </button>
      ))}
    </div>
  );
}

function HitHeader({ hit }: { hit: SearchHit }) {
  return (
    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
      <ProviderDot provider={hit.provider} size={6} />
      <span style={{ color: C.textDimmer, fontSize: 10 }}>
        {hit.provider} · #{hit.seq}
        {hit.kind !== "turn" ? ` · ${hit.kind}` : ""}
      </span>
      <span style={{ marginLeft: "auto", color: C.textFaint, fontSize: 9 }}>
        score {hit.score}
      </span>
    </div>
  );
}

/// Renders `text` with the characters at the given char-offsets wrapped in
/// `<mark>`. Mirrors how fzf paints the matched subsequence.
function Highlighted({ text, indices }: { text: string; indices: number[] }) {
  const chars = Array.from(text);
  const idxSet = new Set(indices);
  return (
    <div
      style={{
        fontSize: 11,
        color: "#bcc2d0",
        lineHeight: 1.4,
        whiteSpace: "normal",
        wordBreak: "break-word",
        fontFamily: MONO,
      }}
    >
      {chars.map((c, i) =>
        idxSet.has(i) ? (
          <mark
            key={i}
            style={{
              background: "#3a3a1a",
              color: "#ffd966",
              padding: "0 1px",
              borderRadius: 2,
            }}
          >
            {c}
          </mark>
        ) : (
          <span key={i}>{c}</span>
        ),
      )}
    </div>
  );
}
