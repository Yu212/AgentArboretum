/// Layout dimensions shared between the elk layout pass and the React Flow
/// node renderers — keep them in one place so renderers can't drift from
/// what the layout reserved.
export const NODE_W = 350;
export const NODE_H = 156;
/// Compact / rollback markers render as small circles instead of full nodes.
export const MARKER_SIZE = 32;
/// Compressed-chain placeholders are small horizontal pills.
export const CHAIN_W = 180;
export const CHAIN_H = 36;

/// Synthetic id prefix used for compressed-chain placeholder nodes — never
/// emitted by the backend.
export const CHAIN_PREFIX = "__chain__:";

/// Pre-rendered dimensions for any node kind we may lay out.
export function nodeDims(kind: string): [number, number] {
  if (kind === "compact_boundary" || kind === "rollback_marker") {
    return [MARKER_SIZE, MARKER_SIZE];
  }
  if (kind === "fork_marker") return [MARKER_SIZE, MARKER_SIZE];
  if (kind === "compressed") {
    return [CHAIN_W, CHAIN_H];
  }
  return [NODE_W, NODE_H];
}
