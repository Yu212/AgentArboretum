import {
  Handle,
  Position,
  type Node as RFNode,
  type NodeProps,
} from "@xyflow/react";
import type { NodeView } from "../api/tauri";
import { C } from "../theme";
import { relTime } from "../utils/time";
import {
  CHAIN_H,
  CHAIN_W,
  MARKER_SIZE,
  NODE_H,
  NODE_W,
} from "./constants";

/// Data payload carried on every RFNode in the graph canvas.
export interface GraphNodeData extends Record<string, unknown> {
  node: NodeView;
  selected: boolean;
}

/// The three node "types" React Flow needs to render — selected by
/// `nodeTypes` in the canvas. `node` = regular turn card, `marker` = small
/// dot (compact / rollback), `chain` = horizontal pill (collapsed run).
export type GraphRFNode = RFNode<GraphNodeData, "node" | "marker" | "chain">;

export const nodeTypes = {
  node: NodeRenderer,
  marker: MarkerNodeRenderer,
  chain: ChainNodeRenderer,
};

const SELECTION_RING =
  "0 0 0 2px #e6c45a, 0 0 0 5px rgba(230,196,90,0.25)";
const INVISIBLE_HANDLE: React.CSSProperties = { opacity: 0 };

function NodeRenderer({ data }: NodeProps<GraphRFNode>) {
  const n = data.node;
  const isSide = n.is_sidechain;
  const isInterrupted = n.interrupted;
  const isLive = n.is_live;
  const bg = isLive
    ? "#173225"
    : isInterrupted
      ? "#2e1818"
      : isSide
        ? C.side.bg
        : "#1f2533";
  const baseBorder = isLive
    ? C.ok
    : isInterrupted
      ? "#e08080"
      : isSide
        ? C.side.fg
        : "#4a5374";
  return (
    <div
      style={{
        background: bg,
        border: `1px solid ${baseBorder}`,
        borderRadius: 8,
        padding: "8px 10px",
        color: C.text,
        fontSize: 12,
        // Use the same dimensions elk reserved. box-sizing: border-box keeps
        // the border *inside* the laid-out box so the edge arrows land
        // exactly on the visible outline.
        width: NODE_W,
        height: NODE_H,
        boxSizing: "border-box",
        boxShadow: data.selected ? SELECTION_RING : "0 1px 0 rgba(0,0,0,0.35)",
        lineHeight: 1.3,
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
      }}
    >
      <Handle type="target" position={Position.Top} style={INVISIBLE_HANDLE} />
      <div style={{ display: "flex", gap: 6, alignItems: "center", marginBottom: 4 }}>
        <span style={{ color: C.textDim, fontSize: 10 }}>#{n.seq}</span>
        {isSide && <Pill color={C.side.fg}>side</Pill>}
        {isInterrupted && (
          <Pill color="#e08080" filled>
            interrupted
          </Pill>
        )}
        {isLive && (
          <Pill color={C.ok} filled>
            live
          </Pill>
        )}
        <span style={{ flex: 1 }} />
        <Meta tools={n.tools.reduce((a, [, c]) => a + c, 0)} startedAt={n.started_at} />
      </div>
      <div
        style={{
          overflow: "hidden",
          whiteSpace: "pre-wrap",
          wordBreak: "break-word",
          flex: 1,
        }}
      >
        {n.label}
      </div>
      <Handle type="source" position={Position.Bottom} style={INVISIBLE_HANDLE} />
    </div>
  );
}

function MarkerNodeRenderer({ data }: NodeProps<GraphRFNode>) {
  const n = data.node;
  const isCompact = n.kind === "compact_boundary";
  const color = isCompact ? C.compact.fg : C.rollback.fg;
  return (
    <div
      style={{
        width: MARKER_SIZE,
        height: MARKER_SIZE,
        boxSizing: "border-box",
        borderRadius: "50%",
        background: color + "33",
        border: `2px solid ${color}`,
        display: "grid",
        placeItems: "center",
        boxShadow: data.selected ? SELECTION_RING : "none",
        cursor: "pointer",
      }}
      title={isCompact ? "compact" : "rollback"}
    >
      <Handle type="target" position={Position.Top} style={INVISIBLE_HANDLE} />
      <MarkerIcon kind={isCompact ? "compact" : "rollback"} color={color} />
      <Handle type="source" position={Position.Bottom} style={INVISIBLE_HANDLE} />
    </div>
  );
}

function ChainNodeRenderer({ data }: NodeProps<GraphRFNode>) {
  const n = data.node;
  const count = n.tools[0]?.[1] ?? 0;
  return (
    <div
      style={{
        background: C.bgRaised,
        border: `1px dashed ${C.border}`,
        borderRadius: 6,
        padding: "4px 10px",
        width: CHAIN_W,
        height: CHAIN_H,
        boxSizing: "border-box",
        boxShadow: data.selected ? SELECTION_RING : "none",
        cursor: "pointer",
        display: "flex",
        alignItems: "center",
        gap: 8,
        color: C.textDim,
        fontSize: 11,
      }}
      title="click to read the collapsed turns as one combined transcript"
    >
      <Handle type="target" position={Position.Top} style={INVISIBLE_HANDLE} />
      <span style={{ color: C.textFaint }}>⋯</span>
      <span style={{ flex: 1 }}>+{count} collapsed</span>
      <Handle type="source" position={Position.Bottom} style={INVISIBLE_HANDLE} />
    </div>
  );
}

/// Inline SVG so geometric centering is exact — unicode glyphs (`≣` / `↺`)
/// have inconsistent metrics across fonts and sit a few pixels off center.
function MarkerIcon({
  kind,
  color,
}: {
  kind: "compact" | "rollback";
  color: string;
}) {
  if (kind === "compact") {
    return (
      <svg width="14" height="14" viewBox="0 0 14 14" style={{ display: "block" }}>
        <rect x="2.5" y="3" width="9" height="1.6" rx="0.6" fill={color} />
        <rect x="2.5" y="6.2" width="9" height="1.6" rx="0.6" fill={color} />
        <rect x="2.5" y="9.4" width="9" height="1.6" rx="0.6" fill={color} />
      </svg>
    );
  }
  // Tabler's `rotate-2` glyph (MIT-licensed). Shorter arc (~180°) than
  // Lucide's rotate-ccw, with just a Γ-shaped arrowhead — no extra tail
  // line between the arc and the arrowhead.
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" style={{ display: "block" }}>
      <path
        d="M 8 5 A 8 8 0 1 0 16 5 M 16 10 V 5 H 21"
        stroke={color}
        strokeWidth="2.5"
        fill="none"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function Pill({
  color,
  children,
  filled,
}: {
  color: string;
  children: React.ReactNode;
  filled?: boolean;
}) {
  return (
    <span
      style={{
        fontSize: 9,
        textTransform: "uppercase",
        letterSpacing: 0.5,
        background: filled ? color : color + "33",
        color: filled ? "#0f1115" : color,
        fontWeight: filled ? 700 : 500,
        padding: "1px 5px",
        borderRadius: 8,
      }}
    >
      {children}
    </span>
  );
}

/// Right-aligned "N tools · 3h ago" cluster shown inside the node header.
function Meta({
  tools,
  startedAt,
}: {
  tools: number;
  startedAt: number | null;
}) {
  const hasTools = tools > 0;
  const hasTime = startedAt != null && startedAt > 0;
  if (!hasTools && !hasTime) return null;
  return (
    <span
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 6,
        color: C.textDim,
        fontSize: 10,
      }}
    >
      {hasTools && <span>{tools} tools</span>}
      {hasTools && hasTime && (
        <span style={{ width: 1, height: 10, background: C.border }} />
      )}
      {hasTime && (
        <span title={new Date(startedAt!).toLocaleString()}>
          {relTime(startedAt!)}
        </span>
      )}
    </span>
  );
}
