import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import {
  api,
  type NodeView,
  type SessionView,
  type TreeSession,
  type TreeView,
} from "../api/tauri";
import { ActionsBar } from "../actions/ActionsBar";
import { CompressedView } from "../detail/CompressedView";
import { DetailTabs } from "../detail/DetailTabs";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { C, MONO } from "../theme";
import { useUi } from "../state/store";
import { relTime } from "../utils/time";
import { owningMainSessionId } from "../utils/sessionGrouping";
import { forkMarkerDirection, forkMarkerId } from "../graph/layout";

export function DetailPanel() {
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);
  const selectedNodeId = useUi((s) => s.selectedNodeId);
  const focusNode = useUi((s) => s.focusNode);
  const selectSession = useUi((s) => s.selectSession);
  const compressedChains = useUi((s) => s.compressedChains);
  const forkMarkers = useUi((s) => s.forkMarkers);
  const focusForkMarker = useUi((s) => s.focusForkMarker);
  const selectNode = useUi((s) => s.selectNode);

  // Tree view is always loaded when a tree is selected — we need its
  // `sessions[]` to render resume points, resolve a clicked node's owning
  // session, and so on.
  const treeQ = useQuery({
    enabled: !!selectedTreeId,
    queryKey: ["tree-view", selectedTreeId],
    queryFn: () => api.getTreeView(selectedTreeId!),
  });

  // Session view is loaded only when a specific session is selected.
  const sessionQ = useQuery({
    enabled: !!selectedSessionId,
    queryKey: ["session-view", selectedSessionId],
    queryFn: () => api.getSessionView(selectedSessionId!),
  });

  if (!selectedTreeId) {
    return <Hint>Select a tree to begin.</Hint>;
  }

  const selectedFork = selectedNodeId ? forkMarkers[selectedNodeId] : undefined;
  if (selectedFork) {
    const counterpart =
      selectedFork.direction === "to"
        ? selectedFork.relation.to
        : selectedFork.relation.from;
    return (
      <div style={paneColScroll}>
        <h3 style={railH}>
          {selectedFork.direction === "to" ? "FORK TO" : "FORKED FROM"}
        </h3>
        <div style={{ fontSize: 14, lineHeight: 1.4 }}>
          {counterpart.session_title}
        </div>
        <KV k="relation" v={selectedFork.relation.kind.replace("_", " ")} />
        <KV k="session" v={counterpart.session_id} mono />
        <KV k="node" v={counterpart.node_label} />
        {counterpart.started_at != null && counterpart.started_at > 0 && (
          <KV k="time" v={new Date(counterpart.started_at).toLocaleString()} />
        )}
        <PlainButton
          onClick={() =>
            focusForkMarker(
              selectedTreeId,
              counterpart.view_session_id,
              selectedFork.counterpartMarkerId,
            )
          }
          style={relationButtonStyle}
        >
          {selectedFork.direction === "to" ? "View branch" : "View parent"}
        </PlainButton>
      </div>
    );
  }

  // Compressed-chain placeholder selected: the id lives only in the
  // canvas, so we look the hidden node ids up via the store. Render
  // their transcripts as one combined view.
  if (selectedNodeId && compressedChains[selectedNodeId]) {
    return (
      <div style={paneCol}>
        <h3 style={railH}>COLLAPSED CHAIN</h3>
        <div style={{ flex: 1, minHeight: 0, overflow: "auto" }}>
          <CompressedView nodeIds={compressedChains[selectedNodeId]} />
        </div>
      </div>
    );
  }

  const tree = treeQ.data;
  const selectedNode = findNodeAcrossViews(selectedNodeId, sessionQ.data, tree);
  const nodeSession = findOwningSession(selectedNode, sessionQ.data, tree);

  // ── node selected ────────────────────────────────────────────────
  if (selectedNode && nodeSession) {
    return (
      <div style={paneCol}>
        <ActionsBar
          provider={nodeSession.provider}
          sessionId={nodeSession.session_id}
          cwd={nodeSession.cwd}
          jsonlPath={nodeSession.file_path}
          nodeId={selectedNodeId!}
          allowResume={selectedNode.is_live}
        />
        {selectedNode.kind === "turn" && <NodeRuntimeMeta node={selectedNode} />}
        <div style={{ flex: 1, minHeight: 0 }}>
          <DetailTabs key={selectedNodeId} nodeId={selectedNodeId!} />
        </div>
      </div>
    );
  }

  // ── session selected (node not selected) ─────────────────────────
  if (selectedSessionId && sessionQ.data) {
    const s = sessionQ.data;
    const lives = s.included_sessions
      .map((session) => {
        const node = s.nodes.find(
          (candidate) => candidate.session_id === session.session_id && candidate.is_live,
        );
        return node ? { session, node } : null;
      })
      .filter((entry): entry is { session: TreeSession; node: NodeView } => entry !== null);
    return (
      <div style={paneColScroll}>
        <h3 style={railH}>SESSION</h3>
        <CollapsiblePrompt key={`session-title:${s.session_id}`} text={s.title} />
        <KV k="provider" v={s.provider} />
        <KV k="cwd" v={s.cwd ?? "—"} mono />
        <KV k="nodes" v={String(s.node_count)} />
        <ModelEffortBand nodes={s.nodes} />
        {s.last_prompt && (
          <CollapsiblePrompt
            key={`last-prompt:${s.session_id}`}
            label="last prompt"
            text={s.last_prompt}
            fontSize={12}
          />
        )}
        {lives.length > 0 && (
          <ResumePointLinks
            entries={lives}
            onJump={(treeId, _sid, nid) => focusNode(treeId, s.session_id, nid)}
            treeId={selectedTreeId}
            heading="resume points"
          />
        )}
        {s.relations.length > 0 && (
          <div>
            <h3 style={railH}>CONNECTIONS</h3>
            <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
              {s.relations.map((relation) => {
                const scope = new Set(
                  s.included_sessions.map((session) => session.session_id),
                );
                const outgoing = scope.has(relation.from.session_id);
                const counterpart = outgoing ? relation.to : relation.from;
                return (
                  <PlainButton
                    key={relation.id}
                    onClick={() => {
                      selectNode(
                        forkMarkerId(relation, forkMarkerDirection(relation, scope)),
                      );
                    }}
                    style={connectionRowStyle}
                  >
                    <span style={{ color: C.textDimmer, fontSize: 10 }}>
                      {outgoing ? "fork to" : "forked from"}
                    </span>
                    <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {counterpart.session_title}
                    </span>
                  </PlainButton>
                );
              })}
            </div>
          </div>
        )}
        <PlainButton
          onClick={() => selectSession(null)}
          style={{
            background: "transparent",
            color: C.textDim,
            border: `1px solid ${C.border}`,
            borderRadius: 4,
            padding: "4px 8px",
            fontSize: 11,
            cursor: "pointer",
            alignSelf: "flex-start",
          }}
        >
          ← back to tree
        </PlainButton>
      </div>
    );
  }

  // ── tree selected (no session) ───────────────────────────────────
  if (!tree) return null;
  const liveByTree = liveNodesForTree(tree);
  const sideSessions = tree.sessions.filter((session) => session.thread_source === "tui_side_chat").length;
  const mainSessions = tree.sessions.length - sideSessions;
  return (
    <div style={paneColScroll}>
      <h3 style={railH}>TREE</h3>
      <CollapsiblePrompt key={`tree-title:${tree.tree_id}`} text={tree.title} />
      <KV
        k="sessions"
        v={`${mainSessions}${sideSessions > 0 ? ` + ${sideSessions} side` : ""}`}
      />
      <KV k="nodes" v={String(tree.nodes.length)} />
      <ModelEffortBand nodes={tree.nodes} />
      <TreeCwd sessions={tree.sessions} />
      <ResumePointLinks
        entries={liveByTree}
        onJump={(treeId, sid, nid) =>
          focusNode(treeId, owningMainSessionId(tree.sessions, sid), nid)
        }
        treeId={tree.tree_id}
        heading="resume points"
      />
    </div>
  );
}

/// Look the selected node up in whichever view currently holds it. During a
/// refetch the two views may be momentarily out of sync, so we try both.
function findNodeAcrossViews(
  id: string | null,
  session: SessionView | undefined,
  tree: TreeView | undefined,
): NodeView | null {
  if (!id) return null;
  return (
    session?.nodes.find((n) => n.id === id) ??
    tree?.nodes.find((n) => n.id === id) ??
    null
  );
}

/// Find the TreeSession a node belongs to. Falls back to synthesising one
/// from the SessionView when the tree view doesn't yet have it.
function findOwningSession(
  node: NodeView | null,
  session: SessionView | undefined,
  tree: TreeView | undefined,
): TreeSession | null {
  if (!node) return null;
  const fromTree = tree?.sessions.find((s) => s.session_id === node.session_id);
  if (fromTree) return fromTree;
  const included = session?.included_sessions.find((s) => s.session_id === node.session_id);
  if (included) return included;
  return null;
}

function liveNodesForTree(
  tree: TreeView,
): { session: TreeSession; node: NodeView }[] {
  return tree.sessions
    .map((s) => {
      const node = tree.nodes.find((n) => n.session_id === s.session_id && n.is_live);
      return node ? { session: s, node } : null;
    })
    .filter((x): x is { session: TreeSession; node: NodeView } => x !== null);
}

function ResumePointLinks({
  entries,
  onJump,
  treeId,
  heading,
}: {
  entries: { session: TreeSession; node: NodeView }[];
  onJump: (treeId: string, sessionId: string, nodeId: string) => void;
  treeId: string;
  heading: string;
}) {
  if (entries.length === 0) return null;
  return (
    <div>
      <div style={kvLabel}>{heading} ({entries.length})</div>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        {entries.map(({ session, node }) => (
          <ResumePointCard
            key={session.session_id}
            session={session}
            node={node}
            onJump={() => onJump(treeId, session.session_id, node.id)}
          />
        ))}
      </div>
    </div>
  );
}

function ResumePointCard({
  session,
  node,
  onJump,
}: {
  session: TreeSession;
  node: NodeView;
  onJump: () => void;
}) {
  const [copied, setCopied] = useState(false);
  const copyId = async () => {
    try {
      await navigator.clipboard.writeText(session.session_id);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    } catch {
      setCopied(false);
    }
  };
  return (
    <div
      role="button"
      tabIndex={-1}
      title="jump to resume point"
      onClick={onJump}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onJump();
        }
      }}
      style={{
        background: "#173225",
        border: `1px solid ${C.ok}55`,
        borderLeft: `3px solid ${C.ok}`,
        borderRadius: 4,
        overflow: "hidden",
        cursor: "pointer",
      }}
    >
      <div
        style={{
          width: "100%",
          boxSizing: "border-box",
          background: "transparent",
          color: C.text,
          padding: "4px 8px 3px",
          textAlign: "left",
          display: "flex",
          flexDirection: "column",
        }}
      >
        <div
          style={{
            width: "100%",
            fontSize: 11,
            color: C.text,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {node.label}
        </div>
      </div>
      <div
        style={{
          width: "100%",
          boxSizing: "border-box",
          padding: "0 8px 4px",
          fontSize: 10,
          color: C.textDim,
          display: "flex",
          gap: 6,
          alignItems: "center",
          fontFamily: MONO,
        }}
      >
        <span>#{node.seq}</span>
        {node.started_at != null && node.started_at > 0 && (
          <>
            <span style={{ width: 1, height: 10, background: C.border }} />
            <span title={new Date(node.started_at).toLocaleString()}>
              {relTime(node.started_at)}
            </span>
          </>
        )}
        <code
          role="button"
          tabIndex={0}
          aria-label="Copy resume ID"
          title={copied ? "Copied" : "Click to copy resume ID"}
          onClick={(event) => {
            event.stopPropagation();
            void copyId();
          }}
          onKeyDown={(event) => {
            event.stopPropagation();
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              void copyId();
            }
          }}
          style={{
            marginLeft: "auto",
            minWidth: 0,
            maxWidth: "70%",
            fontFamily: MONO,
            fontSize: 9,
            color: copied ? C.ok : C.textDim,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
            cursor: "copy",
          }}
        >
          {session.session_id}
        </code>
      </div>
    </div>
  );
}

function TreeCwd({ sessions }: { sessions: TreeSession[] }) {
  const cwds = [...new Set(sessions.map((s) => s.cwd).filter((x): x is string => !!x))];
  if (cwds.length === 0) return <KV k="cwd" v="—" mono />;
  if (cwds.length === 1) return <KV k="cwd" v={cwds[0]} mono />;
  return (
    <div>
      <div style={kvLabel}>cwds ({cwds.length})</div>
      <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
        {cwds.map((cwd) => (
          <code
            key={cwd}
            title={cwd}
            style={{ fontFamily: MONO, fontSize: 10, color: C.textDim, wordBreak: "break-all" }}
          >
            {cwd}
          </code>
        ))}
      </div>
    </div>
  );
}

function KV({ k, v, mono }: { k: string; v: string; mono?: boolean }) {
  return (
    <div>
      <div style={kvLabel}>{k}</div>
      <div
        style={{
          fontSize: 12,
          fontFamily: mono ? MONO : undefined,
          wordBreak: "break-all",
        }}
      >
        {v}
      </div>
    </div>
  );
}

function NodeRuntimeMeta({ node }: { node: NodeView }) {
  return (
    <div
      style={{
        background: C.bgRaised,
        border: `1px solid ${C.border}`,
        borderRadius: 4,
        padding: "5px 8px",
        display: "flex",
        alignItems: "center",
        gap: 7,
        minWidth: 0,
        fontSize: 10,
      }}
    >
      <span style={runtimeLabelStyle}>MODEL</span>
      <code style={runtimeValueStyle}>{knownValue(node.model)}</code>
      <span style={{ width: 1, height: 11, background: C.border, flexShrink: 0 }} />
      <span style={runtimeLabelStyle}>EFFORT</span>
      <code style={runtimeValueStyle}>{knownValue(node.effort)}</code>
      <span style={{ width: 1, height: 11, background: C.border, flexShrink: 0 }} />
      <span style={runtimeLabelStyle}>TIME</span>
      <code style={{ ...runtimeValueStyle, flex: "0 0 auto" }}>
        {absoluteDateTime(node.started_at)}
      </code>
    </div>
  );
}

interface RuntimeShare {
  key: string;
  model: string;
  effort: string;
  count: number;
  color: string;
}

function ModelEffortBand({ nodes }: { nodes: NodeView[] }) {
  const turns = nodes.filter((node) => node.kind === "turn");
  if (turns.length === 0) return null;

  const counts = new Map<string, Omit<RuntimeShare, "count" | "color"> & { count: number }>();
  for (const node of turns) {
    const model = knownValue(node.model);
    const effort = knownValue(node.effort);
    const key = `${model}\u0000${effort}`;
    const current = counts.get(key);
    if (current) current.count += 1;
    else counts.set(key, { key, model, effort, count: 1 });
  }
  const shares: RuntimeShare[] = [...counts.values()]
    .sort((a, b) => b.count - a.count || a.key.localeCompare(b.key))
    .map((entry) => ({ ...entry, color: runtimeColor(entry.key) }));

  return (
    <div>
      <div style={kvLabel}>model / effort</div>
      <div
        style={{
          height: 12,
          width: "100%",
          display: "flex",
          overflow: "hidden",
          background: C.bgInput,
          border: `1px solid ${C.border}`,
          boxSizing: "border-box",
        }}
      >
        {shares.map((share) => (
          <div
            key={share.key}
            title={`${share.model} · ${share.effort}: ${share.count} / ${turns.length}`}
            style={{
              width: `${(share.count / turns.length) * 100}%`,
              height: "100%",
              background: share.color,
            }}
          />
        ))}
      </div>
      <div style={{ display: "flex", flexDirection: "column", gap: 3, marginTop: 6 }}>
        {shares.map((share) => {
          const percentage = (share.count / turns.length) * 100;
          return (
            <div
              key={share.key}
              style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}
            >
              <span
                style={{ width: 8, height: 8, flex: "0 0 auto", background: share.color }}
              />
              <code
                style={{
                  flex: 1,
                  minWidth: 0,
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                  color: C.textMuted,
                  fontFamily: MONO,
                  fontSize: 10,
                }}
              >
                {share.model} · {share.effort}
              </code>
              <span
                style={{
                  flex: "0 0 auto",
                  color: C.textDim,
                  fontSize: 10,
                  fontVariantNumeric: "tabular-nums",
                }}
              >
                {share.count} · {formatPercentage(percentage)}
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

function knownValue(value: string | null): string {
  const trimmed = value?.trim();
  return trimmed || "unknown";
}

function absoluteDateTime(timestamp: number | null): string {
  if (timestamp == null || timestamp <= 0) return "unknown";
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return "unknown";
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}/${pad(date.getMonth() + 1)}/${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function formatPercentage(value: number): string {
  return `${value >= 10 || Number.isInteger(value) ? value.toFixed(0) : value.toFixed(1)}%`;
}

function runtimeColor(key: string): string {
  if (key === "unknown\u0000unknown") return "#566071";
  const palette = [
    "#5f769f",
    "#5d8874",
    "#806b96",
    "#917052",
    "#527f8d",
    "#8c626d",
    "#727b55",
    "#686e91",
  ];
  let hash = 2166136261;
  for (let index = 0; index < key.length; index += 1) {
    hash ^= key.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return palette[(hash >>> 0) % palette.length];
}

function CollapsiblePrompt({
  text,
  label,
  fontSize = 14,
}: {
  text: string;
  label?: string;
  fontSize?: number;
}) {
  const [expanded, setExpanded] = useState(false);

  return (
    <div>
      {label && <div style={kvLabel}>{label}</div>}
      <PlainButton
        onClick={() => setExpanded((value) => !value)}
        style={{
          width: "100%",
          minWidth: 0,
          padding: 0,
          border: 0,
          background: "transparent",
          color: C.text,
          cursor: "pointer",
          display: "flex",
          alignItems: "flex-start",
          gap: 6,
          textAlign: "left",
        }}
      >
        <span
          style={{
            flex: 1,
            minWidth: 0,
            fontSize,
            lineHeight: 1.4,
            whiteSpace: "pre-wrap",
            overflowWrap: "anywhere",
            ...(expanded
              ? { display: "block" }
              : {
                  display: "-webkit-box",
                  WebkitBoxOrient: "vertical",
                  WebkitLineClamp: 3,
                  overflow: "hidden",
                }),
          }}
        >
          {text}
        </span>
        <span
          aria-hidden
          style={{
            flex: "0 0 auto",
            color: C.textDimmer,
            fontSize: 9,
            lineHeight: `${fontSize * 1.4}px`,
          }}
        >
          {expanded ? "▲" : "▼"}
        </span>
      </PlainButton>
    </div>
  );
}

const paneCol: React.CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 8,
  height: "100%",
};

const paneColScroll: React.CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 12,
  height: "100%",
  overflow: "auto",
};

const railH: React.CSSProperties = {
  fontSize: 11,
  margin: 0,
  marginBottom: 8,
  color: C.textDimmer,
  letterSpacing: 0.5,
};

const kvLabel: React.CSSProperties = {
  fontSize: 11,
  color: C.textDimmer,
  textTransform: "uppercase",
  letterSpacing: 0.5,
  marginBottom: 4,
};

const runtimeLabelStyle: React.CSSProperties = {
  color: C.textDimmer,
  letterSpacing: 0.4,
  flexShrink: 0,
};

const runtimeValueStyle: React.CSSProperties = {
  flex: "0 1 auto",
  minWidth: 0,
  overflow: "hidden",
  textOverflow: "ellipsis",
  whiteSpace: "nowrap",
  color: C.textMuted,
  fontFamily: MONO,
  fontSize: 10,
};

const relationButtonStyle: React.CSSProperties = {
  background: C.accent,
  color: C.text,
  border: `1px solid ${C.borderStrong}`,
  borderRadius: 4,
  padding: "6px 10px",
  fontSize: 11,
  cursor: "pointer",
  alignSelf: "flex-start",
};

const connectionRowStyle: React.CSSProperties = {
  width: "100%",
  background: C.bgRaised,
  color: C.textMuted,
  border: `1px solid ${C.border}`,
  borderRadius: 4,
  padding: "5px 7px",
  cursor: "pointer",
  display: "flex",
  flexDirection: "column",
  gap: 2,
  textAlign: "left",
  minWidth: 0,
};
