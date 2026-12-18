import {
  Background,
  type Edge as RFEdge,
  ReactFlow,
  useEdgesState,
  useNodesState,
  useReactFlow,
} from "@xyflow/react";
import { useEffect, useMemo, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { api, type SessionView, type TreeView } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { C } from "../theme";
import { isEditable } from "../utils/dom";
import { useUi } from "../state/store";
import { nodeDims } from "./constants";
import { GraphMiniMap } from "./GraphMiniMap";
import {
  centroid,
  chainHiddenIds,
  effectiveParent,
  forkMarkerDirection,
  forkMarkerId,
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
  const setForkMarkers = useUi((s) => s.setForkMarkers);
  const centerRequestId = useUi((s) => s.centerRequestId);
  const centerOnNodeId = useUi((s) => s.centerOnNodeId);
  const { setCenter, getViewport, viewportInitialized } = useReactFlow();

  // Single conditional fetch — tree-level vs session-level view differ in
  // scope but share the {nodes, edges} shape we need for layout.
  const viewQ = useQuery<TreeView | SessionView>({
    queryKey: sessionId
      ? ["session-view", sessionId]
      : ["tree-view", treeId],
    queryFn: () =>
      sessionId
        ? api.getSessionView(sessionId)
        : api.getTreeView(treeId),
  });

  const view = useMemo<TreeView | SessionView | undefined>(() => {
    const data = viewQ.data;
    if (!data) return data;

    const sideSessionIds = new Set<string>();
    if ("sessions" in data) {
      for (const session of data.sessions) {
        if (session.thread_source === "tui_side_chat") {
          sideSessionIds.add(session.session_id);
        }
      }
    } else {
      for (const session of data.included_sessions) {
        if (session.thread_source === "tui_side_chat") {
          sideSessionIds.add(session.session_id);
        }
      }
    }

    // Claude records side status per node; Codex records it per session.
    // Normalize both into NodeView.is_sidechain so the existing purple card
    // treatment and "side" pill apply consistently across providers.
    const sideNodeIds = new Set(
      data.nodes
        .filter((node) => node.is_sidechain || sideSessionIds.has(node.session_id))
        .map((node) => node.id),
    );
    const annotatedNodes = data.nodes.map((node) =>
      sideNodeIds.has(node.id) && !node.is_sidechain
        ? { ...node, is_sidechain: true }
        : node,
    );
    const annotatedEdges = data.edges.map((edge) =>
      sideNodeIds.has(edge.to) && !sideNodeIds.has(edge.from) && edge.kind !== "sidechain"
        ? { ...edge, kind: "sidechain" as const }
        : edge,
    );

    if ("sessions" in data) {
      return {
        ...data,
        nodes: annotatedNodes,
        edges: annotatedEdges,
      };
    }
    return { ...data, nodes: annotatedNodes, edges: annotatedEdges };
  }, [viewQ.data]);

  // Re-layout only when the graph's *structure* changes (view switch, a
  // real node-count change, or compression toggle). Watcher refreshes that
  // don't change structure preserve the user's pan/zoom.
  const viewKey = sessionId
    ? `s:${sessionId}`
    : `t:${treeId}`;
  // Keep the empty relation list referentially stable. A fresh `[]` on every
  // render makes the layout effect below run again after its own setNodes /
  // setEdges calls, continuously replacing the graph before React Flow can
  // settle and draw its SVG edge layer.
  const markerRelations = useMemo(
    () =>
      sessionId && view && !("sessions" in view)
        ? view.relations
        : [],
    [sessionId, view],
  );
  const markerSessionIds = useMemo(
    () =>
      sessionId && view && !("sessions" in view)
        ? new Set(view.included_sessions.map((session) => session.session_id))
        : new Set<string>(),
    [sessionId, view],
  );
  const markerScopeKey = [...markerSessionIds].sort().join(",");
  const structureKey = view
    ? `${viewKey}:${view.nodes.length}:${view.edges.length}:${markerScopeKey}:${markerRelations.map((relation) => relation.id).join(",")}:${compressLinear ? 1 : 0}`
    : "";
  const layoutP = useMemo(
    () =>
      view
        ? layout(
            view.nodes,
            view.edges,
            compressLinear,
            markerRelations,
            sessionId,
            markerSessionIds,
          )
        : Promise.resolve({ nodes: [] as GraphRFNode[], edges: [] as RFEdge[] }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [structureKey],
  );

  const [nodes, setNodes, onNodesChange] = useNodesState<GraphRFNode>([]);
  const [edges, setEdges, onEdgesChange] = useEdgesState<RFEdge>([]);
  // The node state intentionally survives a tree/session switch, so it can
  // briefly contain the preceding view while the new ELK layout is pending.
  // Record the view whose completed layout was actually centered rather than
  // treating any non-empty node array as the new view.
  const laidOutViewRef = useRef<string | null>(null);
  const centeredViewRef = useRef<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    layoutP.then((laid) => {
      if (cancelled) return;
      // A cross-session marker jump selects its synthetic id before the new
      // session's async layout is ready. Preserve that current selection as
      // the freshly laid-out nodes are installed; otherwise every node is
      // reset to selected=false and the selection effect does not rerun.
      const currentSelection = useUi.getState().selectedNodeId;
      laidOutViewRef.current = viewKey;
      setNodes(
        laid.nodes.map((node) => ({
          ...node,
          data: { ...node.data, selected: node.id === currentSelection },
        })),
      );
      setEdges(laid.edges);
      // Publish chain → hidden node ids mapping for DetailPanel.
      const chains: Record<string, string[]> = {};
      for (const n of laid.nodes) {
        if (n.data.node.kind === "compressed") {
          chains[n.id] = chainHiddenIds(n.data.node);
        }
      }
      setCompressedChains(chains);
      const markers: Parameters<typeof setForkMarkers>[0] = {};
      if (sessionId) {
        for (const relation of markerRelations) {
          const direction = forkMarkerDirection(relation, markerSessionIds);
          const markerId = forkMarkerId(relation, direction);
          markers[markerId] = {
            markerId,
            counterpartMarkerId: forkMarkerId(
              relation,
              direction === "to" ? "from" : "to",
            ),
            direction,
            relation,
          };
        }
      }
      setForkMarkers(markers);
    });
    return () => {
      cancelled = true;
    };
  }, [
    layoutP,
    viewKey,
    markerRelations,
    markerSessionIds,
    sessionId,
    setNodes,
    setEdges,
    setCompressedChains,
    setForkMarkers,
  ]);

  // Center only after the nodes installed above are known to belong to the
  // current view and React Flow's viewport is mounted. This prevents a tree
  // switch from consuming the one-shot center request with the preceding
  // tree's still-populated node state.
  useEffect(() => {
    if (!viewportInitialized) return;
    if (laidOutViewRef.current !== viewKey) return;
    if (centeredViewRef.current === viewKey || nodes.length === 0) return;
    const { cx, cy } = centroid(nodes);
    setCenter(cx, cy, { zoom: getViewport().zoom, duration: 0 });
    centeredViewRef.current = viewKey;
  }, [viewKey, nodes, viewportInitialized, setCenter, getViewport]);

  // Highlight selected node — no panning, just style.
  useEffect(() => {
    setNodes((prev) =>
      prev.map((n) => ({
        ...n,
        data: { ...n.data, selected: n.id === selectedNodeId },
      })),
    );
  }, [selectedNodeId, setNodes]);

  // Pan to the requested node when an *external* caller (resume points list,
  // search hit jump, compaction continue, …) bumps `centerRequestId`. Plain
  // node clicks on the canvas don't bump it — node is already visible.
  const centeredRequestRef = useRef(0);
  useEffect(() => {
    if (centerRequestId === 0 || !centerOnNodeId) return;
    if (centeredRequestRef.current === centerRequestId) return;
    const rfNode = nodes.find((n) => n.id === centerOnNodeId);
    if (!rfNode) return;
    const vp = getViewport();
    const [w, h] = nodeDims(rfNode.data.node.kind);
    setCenter(
      (rfNode.position.x ?? 0) + w / 2,
      (rfNode.position.y ?? 0) + h / 2,
      { zoom: vp.zoom, duration: 250 },
    );
    centeredRequestRef.current = centerRequestId;
  }, [centerRequestId, centerOnNodeId, nodes, getViewport, setCenter]);

  // Arrow keys move focus along the graph structure.
  useEffect(() => {
    const validMarker =
      !!sessionId &&
      markerRelations.some(
        (relation) =>
          forkMarkerId(relation, forkMarkerDirection(relation, markerSessionIds)) === selectedNodeId,
      );
    if (
      selectedNodeId &&
      view &&
      !view.nodes.some((node) => node.id === selectedNodeId) &&
      !selectedNodeId.startsWith("__chain__:") &&
      !validMarker
    ) {
      selectNode(null);
    }
  }, [selectedNodeId, view, selectNode, sessionId, markerRelations, markerSessionIds]);

  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (isEditable(e.target)) return;
      if (!view) return;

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
      const cur = view.nodes.find((n) => n.id === selectedNodeId);
      if (!cur) return;

      const parentKey = effectiveParent(
        view.nodes,
        view.edges,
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
          const byParent = view.nodes
            .filter((n) => n.parent_id === selectedNodeId)
            .sort((a, b) => a.seq - b.seq);
          if (byParent.length > 0) {
            nextId = byParent[0].id;
          } else {
            const outgoing = view.edges.find((e2) => e2.from === selectedNodeId);
            nextId = outgoing?.to ?? null;
          }
          break;
        }
        case "ArrowLeft":
        case "ArrowRight": {
          if (!parentKey) break;
          const xOf = new Map(nodes.map((n) => [n.id, n.position.x]));
          const sibs = view.nodes
            .filter(
              (n) =>
                effectiveParent(
                  view.nodes,
                  view.edges,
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
  }, [view, selectedNodeId, nodes, getViewport, setCenter, selectNode]);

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
  if (!view || view.nodes.length === 0) {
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
        <GraphMiniMap nodes={nodes} />
      </ReactFlow>
      <PlainButton
        onClick={() => setCompressLinear(!compressLinear)}
        title="Hide nodes in the middle of a straight chain (show only branch points and leaves)"
        style={{
          position: "absolute",
          top: 8,
          right: 8,
          zIndex: 10,
          ...graphToggleStyle(compressLinear),
        }}
      >
        compress {compressLinear ? "on" : "off"}
      </PlainButton>
    </div>
  );
}

function graphToggleStyle(active: boolean): React.CSSProperties {
  return {
    background: active ? C.accent : C.bgPanel,
    color: active ? C.text : C.textDim,
    border: `1px solid ${active ? C.borderStrong : C.border}`,
    borderRadius: 4,
    padding: "3px 8px",
    fontSize: 10,
    textTransform: "uppercase",
    letterSpacing: 0.4,
    cursor: "pointer",
  };
}
