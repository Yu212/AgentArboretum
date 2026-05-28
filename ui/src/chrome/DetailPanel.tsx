import { useQuery } from "@tanstack/react-query";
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
  const focusNode = useUi((s) => s.focusNode);
  const selectSession = useUi((s) => s.selectSession);
  const compressedChains = useUi((s) => s.compressedChains);

  // Tree view is always loaded when a tree is selected — we need its
  // `sessions[]` to render LIVE NODES, resolve a clicked node's owning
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
          <LiveNodeLinks
            entries={[
              {
                session: {
                  session_id: s.session_id,
                  provider: s.provider,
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
            heading="live node"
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
  const liveByTree = liveNodesForTree(tree);
  return (
    <div style={paneColScroll}>
      <h3 style={railH}>TREE</h3>
      <div style={{ fontSize: 14, lineHeight: 1.4 }}>{tree.title}</div>
      <KV k="sessions" v={String(tree.sessions.length)} />
      <KV k="nodes" v={String(tree.nodes.length)} />
      <LiveNodeLinks
        entries={liveByTree}
        onJump={(treeId, sid, nid) => focusNode(treeId, sid, nid)}
        treeId={tree.tree_id}
        heading={`live nodes (${liveByTree.length})`}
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

function LiveNodeLinks({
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
      <div style={kvLabel}>{heading}</div>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        {entries.map(({ session, node }) => (
          <PlainButton
            key={session.session_id}
            onClick={() => onJump(treeId, session.session_id, node.id)}
            title={session.session_id}
            style={{
              background: "#173225",
              color: C.text,
              border: `1px solid ${C.ok}55`,
              borderLeft: `3px solid ${C.ok}`,
              borderRadius: 4,
              padding: "4px 8px",
              cursor: "pointer",
              textAlign: "left",
              display: "flex",
              flexDirection: "column",
              gap: 2,
            }}
          >
            <div
              style={{
                fontSize: 11,
                color: C.text,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {node.label}
            </div>
            <div
              style={{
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
            </div>
          </PlainButton>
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
