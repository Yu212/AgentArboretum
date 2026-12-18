import {
  Panel,
  useReactFlow,
  useStore,
  useViewport,
} from "@xyflow/react";
import {
  type PointerEvent as ReactPointerEvent,
  type WheelEvent as ReactWheelEvent,
  useMemo,
  useRef,
} from "react";
import { C } from "../theme";
import { MARKER_SIZE, nodeDims } from "./constants";
import type { GraphRFNode } from "./renderers";

const MAP_W = 200;
const MAP_H = 300;
const MAP_PAD = 10;

interface Props {
  nodes: GraphRFNode[];
}

interface Projection {
  scale: number;
  offsetX: number;
  offsetY: number;
}

export function GraphMiniMap({ nodes }: Props) {
  const { setCenter, zoomTo } = useReactFlow();
  const { x: viewportX, y: viewportY, zoom } = useViewport();
  const flowWidth = useStore((state) => state.width);
  const flowHeight = useStore((state) => state.height);
  const dragging = useRef(false);

  const projection = useMemo<Projection | null>(() => {
    if (nodes.length === 0) return null;
    let minX = Number.POSITIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let maxY = Number.NEGATIVE_INFINITY;
    for (const node of nodes) {
      const [width, height] = nodeDims(node.data.node.kind);
      minX = Math.min(minX, node.position.x);
      minY = Math.min(minY, node.position.y);
      maxX = Math.max(maxX, node.position.x + width);
      maxY = Math.max(maxY, node.position.y + height);
    }
    const graphWidth = Math.max(1, maxX - minX);
    const graphHeight = Math.max(1, maxY - minY);
    const scale = Math.min(
      (MAP_W - MAP_PAD * 2) / graphWidth,
      (MAP_H - MAP_PAD * 2) / graphHeight,
    );
    return {
      scale,
      offsetX: (MAP_W - graphWidth * scale) / 2 - minX * scale,
      offsetY: (MAP_H - graphHeight * scale) / 2 - minY * scale,
    };
  }, [nodes]);

  if (!projection) return null;

  const toMapX = (value: number) => value * projection.scale + projection.offsetX;
  const toMapY = (value: number) => value * projection.scale + projection.offsetY;
  const viewport = {
    x: toMapX(-viewportX / zoom),
    y: toMapY(-viewportY / zoom),
    width: (flowWidth / zoom) * projection.scale,
    height: (flowHeight / zoom) * projection.scale,
  };

  const panToPointer = (event: ReactPointerEvent<SVGSVGElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    const mapX = ((event.clientX - rect.left) / rect.width) * MAP_W;
    const mapY = ((event.clientY - rect.top) / rect.height) * MAP_H;
    const flowX = (mapX - projection.offsetX) / projection.scale;
    const flowY = (mapY - projection.offsetY) / projection.scale;
    void setCenter(flowX, flowY, { zoom, duration: 0 });
  };

  const onPointerDown = (event: ReactPointerEvent<SVGSVGElement>) => {
    if (event.button !== 0) return;
    dragging.current = true;
    event.currentTarget.setPointerCapture(event.pointerId);
    panToPointer(event);
    event.preventDefault();
  };

  const onPointerMove = (event: ReactPointerEvent<SVGSVGElement>) => {
    if (!dragging.current) return;
    panToPointer(event);
    event.preventDefault();
  };

  const stopDragging = (event: ReactPointerEvent<SVGSVGElement>) => {
    dragging.current = false;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  };

  const onWheel = (event: ReactWheelEvent<SVGSVGElement>) => {
    event.preventDefault();
    event.stopPropagation();
    const nextZoom = Math.max(0.1, Math.min(2.5, zoom * Math.exp(-event.deltaY * 0.0015)));
    void zoomTo(nextZoom, { duration: 0 });
  };

  return (
    <Panel position="bottom-right" style={panelStyle}>
      <svg
        width="100%"
        height="100%"
        viewBox={`0 0 ${MAP_W} ${MAP_H}`}
        role="img"
        aria-label="Graph minimap. Drag to pan and scroll to zoom."
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={stopDragging}
        onPointerCancel={stopDragging}
        onWheel={onWheel}
        style={{ display: "block", cursor: "crosshair", touchAction: "none" }}
      >
        <rect width={MAP_W} height={MAP_H} rx={6} fill="#11151e" />

        <g aria-hidden="true">
          {nodes.map((node) => {
            const graphNode = node.data.node;
            const [flowNodeWidth, flowNodeHeight] = nodeDims(graphNode.kind);
            const centerX = toMapX(node.position.x + flowNodeWidth / 2);
            const centerY = toMapY(node.position.y + flowNodeHeight / 2);
            const width = Math.max(3.5, flowNodeWidth * projection.scale);
            const height = Math.max(3, flowNodeHeight * projection.scale);
            const fill = miniNodeColor(node);
            const selectedStroke = node.data.selected ? "#f2d76f" : "none";

            if (isMarker(graphNode.kind)) {
              return (
                <circle
                  key={node.id}
                  cx={centerX}
                  cy={centerY}
                  r={(MARKER_SIZE * projection.scale) / 2}
                  fill={fill}
                  stroke={selectedStroke}
                  strokeWidth={node.data.selected ? 1.5 : 0}
                />
              );
            }

            return (
              <rect
                key={node.id}
                x={centerX - width / 2}
                y={centerY - height / 2}
                width={width}
                height={height}
                fill={fill}
                stroke={selectedStroke}
                strokeWidth={node.data.selected ? 1.5 : 0}
              />
            );
          })}
        </g>

        {flowWidth > 0 && flowHeight > 0 && (
          <rect
            x={viewport.x}
            y={viewport.y}
            width={viewport.width}
            height={viewport.height}
            fill="rgba(105, 137, 220, 0.10)"
            stroke="#8ea8ec"
            strokeWidth={1.25}
            pointerEvents="none"
          />
        )}
        <rect
          x={0.5}
          y={0.5}
          width={MAP_W - 1}
          height={MAP_H - 1}
          rx={6}
          fill="none"
          stroke={C.borderStrong}
        />
      </svg>
    </Panel>
  );
}

function isMarker(kind: string): boolean {
  return kind === "compact_boundary" || kind === "rollback_marker" || kind === "fork_marker";
}

function miniNodeColor(node: GraphRFNode): string {
  const graphNode = node.data.node;
  if (graphNode.kind === "compact_boundary") return C.compact.fg;
  if (graphNode.kind === "rollback_marker") return C.rollback.fg;
  if (graphNode.kind === "fork_marker") return C.compact.fg;
  if (graphNode.kind === "compressed") return C.textDimmer;
  if (graphNode.is_live) return "#4e9a61";
  if (graphNode.interrupted) return "#a95550";
  if (graphNode.is_sidechain) return "#714087";
  return "#65759c";
}

const panelStyle: React.CSSProperties = {
  width: MAP_W,
  height: MAP_H,
  margin: 12,
  padding: 0,
  overflow: "hidden",
  borderRadius: 7,
  boxShadow: "0 8px 22px rgba(0, 0, 0, 0.35)",
};
