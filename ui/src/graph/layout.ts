import ELK from "elkjs/lib/elk.bundled.js";
import { MarkerType, type Edge as RFEdge } from "@xyflow/react";
import type { EdgeView, NodeView, SessionRelation } from "../api/tauri";
import { C } from "../theme";
import {
  CHAIN_PREFIX,
  NODE_W,
  NODE_H,
  nodeDims,
} from "./constants";
import type { GraphRFNode } from "./renderers";

const elk = new ELK();

const ELK_OPTS = {
  "elk.algorithm": "layered",
  "elk.direction": "DOWN",
  "elk.layered.spacing.nodeNodeBetweenLayers": "60",
  "elk.spacing.nodeNode": "30",
  // Respect the order we feed nodes in when breaking ties within a layer, so
  // siblings (branches off one parent) line up left→right by divergence time.
  "elk.layered.considerModelOrder.strategy": "NODES_AND_EDGES",
};

export async function layout(
  inputNodes: NodeView[],
  inputEdges: EdgeView[],
  compress: boolean,
  relations: SessionRelation[] = [],
  sessionId: string | null = null,
  sessionScopeIds: Set<string> = new Set(),
): Promise<{ nodes: GraphRFNode[]; edges: RFEdge[] }> {
  const compressed = compress
    ? compressLinearChains(inputNodes, inputEdges)
    : {
        nodes: inputNodes,
        edges: inputEdges,
        representativeByNode: new Map(inputNodes.map((node) => [node.id, node.id])),
      };
  const view = sessionId
    ? addForkMarkers(compressed, relations, sessionId, sessionScopeIds)
    : compressed;
  // Group root nodes (no incoming edge) by session. When a session has
  // multiple roots — Claude rewind produces two "no parent" user nodes in
  // the same session — give elk a synthetic parent so they share a rank.
  const incoming = new Set(view.edges.map((e) => e.to));
  const rootsBySession = new Map<string, string[]>();
  for (const n of view.nodes) {
    if (!incoming.has(n.id)) {
      const list = rootsBySession.get(n.session_id) ?? [];
      list.push(n.id);
      rootsBySession.set(n.session_id, list);
    }
  }
  const virtualIds = new Set<string>();
  const virtualChildren: { id: string; width: number; height: number }[] = [];
  const virtualEdges: { id: string; sources: string[]; targets: string[] }[] = [];
  for (const [sid, roots] of rootsBySession) {
    if (roots.length < 2) continue;
    const vid = `__virt__:${sid}`;
    virtualIds.add(vid);
    virtualChildren.push({ id: vid, width: 1, height: 1 });
    for (const r of roots) {
      virtualEdges.push({
        id: `vedge:${vid}->${r}`,
        sources: [vid],
        targets: [r],
      });
    }
  }

  // Feed nodes to elk in divergence-time order (then seq as a stable
  // tiebreak). Combined with `considerModelOrder`, siblings end up ordered
  // left→right by when each branch started. Nodes without a timestamp sort
  // last but keep their seq order.
  const timeKey = (n: NodeView) => n.started_at ?? Number.MAX_SAFE_INTEGER;
  const orderedNodes = [...view.nodes].sort(
    (a, b) => timeKey(a) - timeKey(b) || a.seq - b.seq,
  );

  const graph = {
    id: "root",
    layoutOptions: ELK_OPTS,
    children: [
      ...orderedNodes.map((n) => {
        const [w, h] = nodeDims(n.kind);
        return { id: n.id, width: w, height: h };
      }),
      ...virtualChildren,
    ],
    edges: [
      ...view.edges.map((e, i) => ({
        id: `e${i}`,
        sources: [e.from],
        targets: [e.to],
      })),
      ...virtualEdges,
    ],
  };
  const laid = await elk.layout(graph as any);
  const sessionByNode = new Map(view.nodes.map((node) => [node.id, node.session_id]));
  const nodes: GraphRFNode[] = (laid.children ?? [])
    .filter((c) => !virtualIds.has(c.id))
    .map((c) => {
      const node = view.nodes.find((n) => n.id === c.id)!;
      const [w, h] = nodeDims(node.kind);
      const type: "node" | "marker" | "chain" =
        node.kind === "compressed"
          ? "chain"
          : node.kind === "compact_boundary" ||
              node.kind === "rollback_marker" ||
              node.kind === "fork_marker"
            ? "marker"
            : "node";
      return {
        id: node.id,
        position: { x: c.x ?? 0, y: c.y ?? 0 },
        data: { node, selected: false },
        type,
        width: w,
        height: h,
        draggable: false,
      };
    });
  const edges: RFEdge[] = view.edges.map((e, i) => {
    const sameSession = sessionByNode.get(e.from) === sessionByNode.get(e.to);
    const touchesForkMarker =
      view.nodes.find((node) => node.id === e.from)?.kind === "fork_marker" ||
      view.nodes.find((node) => node.id === e.to)?.kind === "fork_marker";
    const label =
      touchesForkMarker || e.kind === "sequential"
        ? undefined
        : e.kind === "fork" && sameSession
          ? "rewind"
          : e.kind.replace("_", " ");
    return {
      id: `e${i}`,
      source: e.from,
      target: e.to,
      type: "smoothstep",
      style: edgeStyle(e.kind),
      markerEnd: { type: MarkerType.ArrowClosed, color: edgeColor(e.kind) },
      label,
      labelStyle: { fill: "#aab0c0", fontSize: 10 },
      labelBgStyle: { fill: C.bg },
    };
  });
  return { nodes, edges };
}

export type ForkMarkerDirection = "from" | "to";

export function forkMarkerDirection(
  relation: SessionRelation,
  sessionScopeIds: Set<string>,
): ForkMarkerDirection {
  return sessionScopeIds.has(relation.from.session_id) ? "to" : "from";
}

export function forkMarkerId(
  relation: SessionRelation,
  direction: ForkMarkerDirection,
): string {
  return `__fork__:${relation.id}:${direction}`;
}

function addForkMarkers(
  view: {
    nodes: NodeView[];
    edges: EdgeView[];
    representativeByNode: Map<string, string>;
  },
  relations: SessionRelation[],
  sessionId: string,
  sessionScopeIds: Set<string>,
) {
  const nodes = [...view.nodes];
  const edges = [...view.edges];
  for (const relation of relations) {
    const direction = forkMarkerDirection(relation, sessionScopeIds);
    const outgoing = direction === "to";
    const endpoint = outgoing ? relation.from : relation.to;
    const representative = view.representativeByNode.get(endpoint.node_id);
    if (!representative) continue;
    const markerId = forkMarkerId(relation, direction);
    nodes.push({
      id: markerId,
      label: outgoing ? "fork to" : "forked from",
      kind: "fork_marker",
      seq: outgoing ? Number.MAX_SAFE_INTEGER : -1,
      parent_id: null,
      is_sidechain: relation.kind === "sidechain",
      interrupted: false,
      is_live: false,
      started_at: endpoint.started_at,
      model: null,
      effort: null,
      tools: [],
      usage: null,
      session_id: sessionId,
    });
    edges.push({
      from: outgoing ? representative : markerId,
      to: outgoing ? markerId : representative,
      kind: relation.kind,
    });
  }
  return { ...view, nodes, edges };
}

/// Effective parent of `id`: prefer `parent_id`, else the source of an
/// incoming edge (fork-link continuations). For true roots return a synthetic
/// key so multiple roots in the same session can still sibling each other.
export function effectiveParent(
  allNodes: NodeView[],
  allEdges: EdgeView[],
  id: string,
  fallbackParent: string | null,
): string | null {
  if (fallbackParent) return fallbackParent;
  const incoming = allEdges.find((e) => e.to === id);
  if (incoming) return incoming.from;
  const me = allNodes.find((n) => n.id === id);
  return me ? `__root__:${me.session_id}` : null;
}

export function centroid(nodes: GraphRFNode[]): { cx: number; cy: number } {
  const xs = nodes.map((n) => n.position.x);
  const ys = nodes.map((n) => n.position.y);
  const cx = (Math.min(...xs) + Math.max(...xs)) / 2 + NODE_W / 2;
  const cy = (Math.min(...ys) + Math.max(...ys)) / 2 + NODE_H / 2;
  return { cx, cy };
}

/// Extract the hidden node ids from a compressed-placeholder node. They
/// were stashed in `tools[0][0]` as a comma-joined string.
export function chainHiddenIds(n: NodeView): string[] {
  if (n.kind !== "compressed") return [];
  const blob = n.tools[0]?.[0] ?? "";
  return blob ? blob.split(",") : [];
}

/// Replace every maximal run of "collapsible" nodes (kind=turn with at most
/// one parent) with a single synthetic placeholder. Branch points are kept
/// at the *tail* of a chain so their outgoing branches emerge from the
/// placeholder; markers are left alone (kind ≠ turn).
function compressLinearChains(
  inputNodes: NodeView[],
  inputEdges: EdgeView[],
): {
  nodes: NodeView[];
  edges: EdgeView[];
  representativeByNode: Map<string, string>;
} {
  const outMap = new Map<string, string[]>();
  const inMap = new Map<string, string[]>();
  for (const e of inputEdges) {
    if (!outMap.has(e.from)) outMap.set(e.from, []);
    outMap.get(e.from)!.push(e.to);
    if (!inMap.has(e.to)) inMap.set(e.to, []);
    inMap.get(e.to)!.push(e.from);
  }
  const byId = new Map(inputNodes.map((n) => [n.id, n]));
  const collapsible = (id: string) => {
    const n = byId.get(id);
    if (!n) return false;
    if (n.kind !== "turn") return false;
    // Live tips and interrupted turns carry status info worth surfacing on
    // their own card — never bury them inside a chain placeholder.
    if (n.is_live || n.interrupted) return false;
    return (inMap.get(id)?.length ?? 0) <= 1;
  };

  // Walk forward from each chain head. Head = collapsible node whose parent
  // isn't a chain-extending predecessor (no parent, parent not collapsible,
  // or parent ended its own chain as a branch tail).
  const inChain = new Set<string>();
  type Chain = { ids: string[]; sessionId: string };
  const chains: Chain[] = [];
  for (const n of inputNodes) {
    if (!collapsible(n.id) || inChain.has(n.id)) continue;
    const parent = inMap.get(n.id)?.[0];
    if (
      parent &&
      collapsible(parent) &&
      (outMap.get(parent)?.length ?? 0) <= 1
    ) {
      continue;
    }
    const ids: string[] = [];
    let cur: string | undefined = n.id;
    while (cur && collapsible(cur) && !inChain.has(cur)) {
      ids.push(cur);
      inChain.add(cur);
      const outs = outMap.get(cur)?.length ?? 0;
      if (outs !== 1) break;
      const nextId: string | undefined = outMap.get(cur)?.[0];
      if (!nextId || !collapsible(nextId)) break;
      cur = nextId;
    }
    chains.push({ ids, sessionId: n.session_id });
  }

  // Single-node chains add chrome without saving space — leave those nodes
  // as plain visible turns.
  for (const c of chains) {
    if (c.ids.length < 2) for (const id of c.ids) inChain.delete(id);
  }
  const usefulChains = chains.filter((c) => c.ids.length >= 2);

  const visibleNodes = inputNodes.filter((n) => !inChain.has(n.id));
  const placeholders: NodeView[] = usefulChains.map((c) => {
    const first = byId.get(c.ids[0])!;
    const blob = c.ids.join(",");
    return {
      id: `${CHAIN_PREFIX}${c.ids[0]}`,
      label: blob,
      kind: "compressed",
      seq: first.seq,
      parent_id: null,
      is_sidechain: false,
      interrupted: false,
      is_live: false,
      // Carry the chain head's start time so the placeholder sorts into the
      // same divergence-time order as a regular node would.
      started_at: first.started_at,
      model: null,
      effort: null,
      tools: [[blob, c.ids.length]],
      usage: null,
      session_id: c.sessionId,
    };
  });
  const chainByFirst = new Map(
    usefulChains.map((c, i) => [c.ids[0], placeholders[i].id]),
  );
  const chainByLast = new Map(
    usefulChains.map((c, i) => [c.ids[c.ids.length - 1], placeholders[i].id]),
  );
  const nodeToChain = new Map<string, string>();
  for (const [i, c] of usefulChains.entries()) {
    for (const id of c.ids) nodeToChain.set(id, placeholders[i].id);
  }

  const newEdges: EdgeView[] = [];
  for (const e of inputEdges) {
    const fromChain = nodeToChain.get(e.from);
    const toChain = nodeToChain.get(e.to);
    if (!fromChain && !toChain) {
      newEdges.push(e);
    } else if (!fromChain && toChain) {
      if (chainByFirst.get(e.to) === toChain) {
        newEdges.push({ from: e.from, to: toChain, kind: e.kind });
      }
    } else if (fromChain && !toChain) {
      if (chainByLast.get(e.from) === fromChain) {
        newEdges.push({ from: fromChain, to: e.to, kind: e.kind });
      }
    } else if (fromChain && toChain && fromChain !== toChain) {
      if (
        chainByLast.get(e.from) === fromChain &&
        chainByFirst.get(e.to) === toChain
      ) {
        newEdges.push({ from: fromChain, to: toChain, kind: e.kind });
      }
    }
  }

  const representativeByNode = new Map<string, string>();
  for (const node of inputNodes) {
    representativeByNode.set(node.id, nodeToChain.get(node.id) ?? node.id);
  }
  return {
    nodes: [...visibleNodes, ...placeholders],
    edges: newEdges,
    representativeByNode,
  };
}

function edgeStyle(kind: string): React.CSSProperties {
  switch (kind) {
    case "fork":
      return { stroke: C.compact.fg, strokeDasharray: "8 5", strokeWidth: 4 };
    case "sidechain":
      return { stroke: C.side.fg, strokeDasharray: "4 5", strokeWidth: 3.5 };
    case "compact_continuation":
      return { stroke: "#5ac4b5", strokeWidth: 3.8 };
    default:
      return { stroke: "#5a6a85", strokeWidth: 3.5 };
  }
}

function edgeColor(kind: string): string {
  switch (kind) {
    case "fork":
      return C.compact.fg;
    case "sidechain":
      return C.side.fg;
    case "compact_continuation":
      return "#5ac4b5";
    default:
      return "#5a6a85";
  }
}
