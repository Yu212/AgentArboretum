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

export function DetailPanel() {
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);
  const selectedNodeId = useUi((s) => s.selectedNodeId);
  const hideSide = useUi((s) => s.hideSide);
  const focusNode = useUi((s) => s.focusNode);
  const selectSession = useUi((s) => s.selectSession);
  const compressedChains = useUi((s) => s.compressedChains);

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
        <div style={{ flex: 1, minHeight: 0 }}>
          <DetailTabs key={selectedNodeId} nodeId={selectedNodeId!} />
        </div>
      </div>
    );
  }

  // ── session selected (node not selected) ─────────────────────────
  if (selectedSessionId && sessionQ.data) {
    const s = sessionQ.data;
    const live = s.nodes.find((n) => n.is_live) ?? null;
    return (
      <div style={paneColScroll}>
        <h3 style={railH}>SESSION</h3>
        <div style={{ fontSize: 14, lineHeight: 1.4 }}>{s.title}</div>
        <KV k="provider" v={s.provider} />
        <KV k="cwd" v={s.cwd ?? "—"} mono />
        <KV k="nodes" v={String(s.node_count)} />
        {s.last_prompt && <KV k="last prompt" v={s.last_prompt} />}
        {live && (
          <ResumePointLinks
            entries={[
              {
                session: {
                  session_id: s.session_id,
                  provider: s.provider,
                  thread_source: s.thread_source,
                  title: s.title,
                  cwd: s.cwd,
                  file_path: s.file_path,
                  forked_from_session: s.forked_from_session,
                },
                node: live,
              },
            ]}
            onJump={(treeId, sid, nid) => focusNode(treeId, sid, nid)}
            treeId={selectedTreeId}
            heading="resume points"
          />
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
  const visibleTreeSessions = hideSide
    ? tree.sessions.filter((session) => session.thread_source !== "tui_side_chat")
    : tree.sessions;
  const visibleSessionIds = new Set(visibleTreeSessions.map((session) => session.session_id));
  const visibleTreeNodes = hideSide
    ? tree.nodes.filter(
        (node) => !node.is_sidechain && visibleSessionIds.has(node.session_id),
      )
    : tree.nodes;
  const liveByTree = liveNodesForTree({
    ...tree,
    sessions: visibleTreeSessions,
    nodes: visibleTreeNodes,
  });
  const sideSessions = tree.sessions.filter((session) => session.thread_source === "tui_side_chat").length;
  const mainSessions = tree.sessions.length - sideSessions;
  return (
    <div style={paneColScroll}>
      <h3 style={railH}>TREE</h3>
      <div style={{ fontSize: 14, lineHeight: 1.4 }}>{tree.title}</div>
      <KV
        k="sessions"
        v={`${mainSessions}${!hideSide && sideSessions > 0 ? ` + ${sideSessions} side` : ""}`}
      />
      <KV k="nodes" v={String(visibleTreeNodes.length)} />
      <TreeCwd sessions={visibleTreeSessions} />
      <ResumePointLinks
        entries={liveByTree}
        onJump={(treeId, sid, nid) => focusNode(treeId, sid, nid)}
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
  if (session && session.session_id === node.session_id) {
    return {
      session_id: session.session_id,
      provider: session.provider,
      thread_source: session.thread_source,
      title: session.title,
      cwd: session.cwd,
      file_path: session.file_path,
      forked_from_session: session.forked_from_session,
    };
  }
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
      style={{
        background: "#173225",
        border: `1px solid ${C.ok}55`,
        borderLeft: `3px solid ${C.ok}`,
        borderRadius: 4,
        overflow: "hidden",
      }}
    >
      <PlainButton
        onClick={onJump}
        title="jump to resume point"
        style={{
          width: "100%",
          background: "transparent",
          color: C.text,
          border: 0,
          padding: "4px 8px 3px",
          cursor: "pointer",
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
      </PlainButton>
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
          onClick={copyId}
          onKeyDown={(event) => {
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
