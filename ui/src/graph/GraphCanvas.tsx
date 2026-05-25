import {
  Background,
  type Edge as RFEdge,
  MiniMap,
  ReactFlow,
  useEdgesState,
  useNodesState,
  useReactFlow,
} from "@xyflow/react";
import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, type SessionView, type TreeView } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { C } from "../theme";
import { isEditable } from "../utils/dom";
import { useUi } from "../state/store";
import { nodeDims } from "./constants";
import {
  centroid,
  chainHiddenIds,
  effectiveParent,
  layout,
} from "./layout";
import { type GraphRFNode, nodeTypes } from "./renderers";

interface Props {
  /// Always required: which tree this canvas is rendering.
  treeId: string;
  /// When set, the canvas shows just this session's nodes (no other forks).
  /// When null, the whole tree is rendered.
  sessionId: string | null;
}

export function GraphCanvas({ treeId, sessionId }: Props) {
  const selectNode = useUi((s) => s.selectNode);
  const selectedNodeId = useUi((s) => s.selectedNodeId);
  const compressLinear = useUi((s) => s.compressLinear);
  const setCompressLinear = useUi((s) => s.setCompressLinear);
  const setCompressedChains = useUi((s) => s.setCompressedChains);
  const centerRequestId = useUi((s) => s.centerRequestId);
  const centerOnNodeId = useUi((s) => s.centerOnNodeId);
  const { setCenter, getViewport } = useReactFlow();

  // Single conditional fetch — tree-level vs session-level view differ in
  // scope but share the {nodes, edges} shape we need for layout.
  const viewQ = useQuery<TreeView | SessionView>({
    queryKey: sessionId ? ["session-view", sessionId] : ["tree-view", treeId],
    queryFn: () =>
      sessionId ? api.getSessionView(sessionId) : api.getTreeView(treeId),
  });

  // Re-layout only when the graph's *structure* changes (view switch, a
  // real node-count change, or compression toggle). Watcher refreshes that
  // don't change structure preserve the user's pan/zoom.
  const viewKey = sessionId ? `s:${sessionId}` : `t:${treeId}`;
  const structureKey = viewQ.data
    ? `${viewKey}:${viewQ.data.nodes.length}:${viewQ.data.edges.length}:${compressLinear ? 1 : 0}`
    : "";
  const layoutP = useMemo(
    () =>
      viewQ.data
        ? layout(viewQ.data.nodes, viewQ.data.edges, compressLinear)
        : Promise.resolve({ nodes: [] as GraphRFNode[], edges: [] as RFEdge[] }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [structureKey],
  );

  const [nodes, setNodes, onNodesChange] = useNodesState<GraphRFNode>([]);
  const [edges, setEdges, onEdgesChange] = useEdgesState<RFEdge>([]);

  useEffect(() => {
    let cancelled = false;
    layoutP.then((laid) => {
      if (cancelled) return;
      setNodes(laid.nodes);
      setEdges(laid.edges);
      // Publish chain → hidden node ids mapping for DetailPanel.
      const chains: Record<string, string[]> = {};
      for (const n of laid.nodes) {
        if (n.data.node.kind === "compressed") {
          chains[n.id] = chainHiddenIds(n.data.node);
        }
      }
      setCompressedChains(chains);
    });
    return () => {
      cancelled = true;
    };
  }, [layoutP, setNodes, setEdges, setCompressedChains]);

  // Highlight selected node — no panning, just style.
  useEffect(() => {
    setNodes((prev) =>
      prev.map((n) => ({
        ...n,
        data: { ...n.data, selected: n.id === selectedNodeId },
      })),
    );
  }, [selectedNodeId, setNodes]);

  // Pan to the requested node when an *external* caller (LIVE NODES list,
  // search hit jump, compaction continue, …) bumps `centerRequestId`. Plain
  // node clicks on the canvas don't bump it — node is already visible.
  useEffect(() => {
    if (centerRequestId === 0 || !centerOnNodeId) return;
    const rfNode = nodes.find((n) => n.id === centerOnNodeId);
    if (!rfNode) return;
    const vp = getViewport();
    const [w, h] = nodeDims(rfNode.data.node.kind);
    setCenter(
      (rfNode.position.x ?? 0) + w / 2,
      (rfNode.position.y ?? 0) + h / 2,
      { zoom: vp.zoom, duration: 250 },
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [centerRequestId]);

  // Arrow keys move focus along the graph structure.
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (isEditable(e.target)) return;
      if (!viewQ.data) return;

      // "0" / "Home" — reset zoom to 1 and recenter on the current view.
      if (e.key === "0" || e.key === "Home") {
        if (nodes.length > 0) {
          const { cx, cy } = centroid(nodes);
          setCenter(cx, cy, { zoom: 1, duration: 250 });
          e.preventDefault();
        }
        return;
      }

      if (!selectedNodeId) return;
      const cur = viewQ.data.nodes.find((n) => n.id === selectedNodeId);
      if (!cur) return;

      const parentKey = effectiveParent(
        viewQ.data.nodes,
        viewQ.data.edges,
        cur.id,
        cur.parent_id,
      );

      let nextId: string | null = null;
      switch (e.key) {
        case "ArrowUp":
          nextId =
            parentKey && !parentKey.startsWith("__root__:") ? parentKey : null;
          break;
        case "ArrowDown": {
          const byParent = viewQ.data.nodes
            .filter((n) => n.parent_id === selectedNodeId)
            .sort((a, b) => a.seq - b.seq);
          if (byParent.length > 0) {
            nextId = byParent[0].id;
          } else {
            const outgoing = viewQ.data.edges.find((e2) => e2.from === selectedNodeId);
            nextId = outgoing?.to ?? null;
          }
          break;
        }
        case "ArrowLeft":
        case "ArrowRight": {
          if (!parentKey) break;
          const xOf = new Map(nodes.map((n) => [n.id, n.position.x]));
          const sibs = viewQ.data.nodes
            .filter(
              (n) =>
                effectiveParent(
                  viewQ.data!.nodes,
                  viewQ.data!.edges,
                  n.id,
                  n.parent_id,
                ) === parentKey,
            )
            .sort((a, b) => (xOf.get(a.id) ?? 0) - (xOf.get(b.id) ?? 0));
          const idx = sibs.findIndex((n) => n.id === selectedNodeId);
          if (idx === -1 || sibs.length <= 1) break;
          const step = e.key === "ArrowLeft" ? -1 : 1;
          nextId = sibs[idx + step]?.id ?? null;
          break;
        }
        default:
          return;
      }
      if (!nextId) {
        e.preventDefault();
        return;
      }
      selectNode(nextId);
      const rfNode = nodes.find((n) => n.id === nextId);
      if (rfNode) {
        const vp = getViewport();
        const [w, h] = nodeDims(rfNode.data.node.kind);
        setCenter(
          (rfNode.position.x ?? 0) + w / 2,
          (rfNode.position.y ?? 0) + h / 2,
          { zoom: vp.zoom, duration: 0 },
        );
      }
      e.preventDefault();
    };
    window.addEventListener("keydown", handler, true);
    return () => window.removeEventListener("keydown", handler, true);
  }, [viewQ.data, selectedNodeId, nodes, getViewport, setCenter, selectNode]);

  // On view switch (tree → session or different tree) snap to the new
  // centroid keeping the user's current zoom. Watcher-driven node updates
  // within the same view do not move the viewport.
  const [pendingCenterFor, setPendingCenterFor] = useState<string | null>(viewKey);
  useEffect(() => {
    setPendingCenterFor(viewKey);
  }, [viewKey]);
  useEffect(() => {
    if (!pendingCenterFor) return;
    if (nodes.length === 0) return;
    const { cx, cy } = centroid(nodes);
    setCenter(cx, cy, { zoom: getViewport().zoom, duration: 0 });
    setPendingCenterFor(null);
  }, [pendingCenterFor, nodes, setCenter, getViewport]);

  if (viewQ.error) {
    return (
      <div style={{ padding: 24, color: C.error }}>
        Failed to load graph: {String(viewQ.error)}
      </div>
    );
  }
  if (viewQ.isLoading) {
    return <div style={{ padding: 24, color: C.textDim }}>Loading…</div>;
  }
  if (!viewQ.data || viewQ.data.nodes.length === 0) {
    return (
      <div style={{ padding: 24, color: C.textDim }}>
        (empty {sessionId ? "session" : "tree"})
      </div>
    );
  }

  return (
    <div style={{ width: "100%", height: "100%", position: "relative" }}>
      <ReactFlow
        nodes={nodes}
        edges={edges}
        nodeTypes={nodeTypes}
        onNodesChange={onNodesChange}
        onEdgesChange={onEdgesChange}
        onNodeClick={(_, n) => selectNode(n.id)}
        onPaneClick={() => selectNode(null)}
        nodesDraggable={false}
        nodesConnectable={false}
        elementsSelectable
        minZoom={0.1}
        maxZoom={2.5}
        defaultViewport={{ x: 0, y: 0, zoom: 1 }}
        proOptions={{ hideAttribution: true }}
        onlyRenderVisibleElements
        panOnScroll
        panOnScrollSpeed={1.6}
        zoomOnScroll={false}
        zoomOnPinch
      >
        <Background color="#1c2030" />
        <MiniMap pannable zoomable maskColor="rgba(0,0,0,0.6)" />
      </ReactFlow>
      <PlainButton
        onClick={() => setCompressLinear(!compressLinear)}
        title="Hide nodes in the middle of a straight chain (show only branch points and leaves)"
        style={{
          position: "absolute",
          top: 8,
          right: 8,
          zIndex: 10,
          background: compressLinear ? C.accent : C.bgPanel,
          color: compressLinear ? C.text : C.textDim,
          border: `1px solid ${compressLinear ? C.borderStrong : C.border}`,
          borderRadius: 4,
          padding: "3px 8px",
          fontSize: 10,
          textTransform: "uppercase",
          letterSpacing: 0.4,
          cursor: "pointer",
        }}
      >
        compress {compressLinear ? "on" : "off"}
      </PlainButton>
    </div>
  );
}
