import { create } from "zustand";
import type { Provider } from "./../api/tauri";

/// Search scope levels (most permissive first). When no tree is selected
/// only "all" is meaningful; when a tree is selected "tree" narrows; when a
/// session is selected "session" narrows further.
export type SearchScope = "all" | "tree" | "session";

interface UiState {
  providerFilter: Provider | null;
  daysWindow: number; // 0 means "no time filter"

  /// Three-level focus.
  ///   selectedTreeId    null = nothing picked
  ///                      set  = a tree (fork family) is in focus
  ///   selectedSessionId null = the tree as a whole
  ///                      set  = a specific session within the tree
  ///   selectedNodeId    null = no node picked
  ///                      set  = inspecting that node's transcript / tools
  /// Picking a tree clears session+node. Picking a session clears node.
  selectedTreeId: string | null;
  selectedSessionId: string | null;
  selectedNodeId: string | null;

  searchQuery: string;
  searchScope: SearchScope;

  /// Bumped whenever the graph canvas should pan to `centerOnNodeId`. Plain
  /// node clicks on the canvas DON'T bump this — only programmatic jumps
  /// (LIVE NODES list, search hit, compaction continue, …) do.
  centerRequestId: number;
  centerOnNodeId: string | null;

  /// Collapse linear chains in the graph view so only branch points and
  /// leaves stay full-size.
  compressLinear: boolean;
  /// Map from a compressed-chain placeholder id (`__chain__:…`) to the
  /// list of real node ids that placeholder stands in for. Written by
  /// GraphCanvas after each layout pass; read by DetailPanel when the
  /// user selects a chain placeholder.
  compressedChains: Record<string, string[]>;

  setProviderFilter: (p: Provider | null) => void;
  setDaysWindow: (d: number) => void;
  setSearchQuery: (q: string) => void;
  setSearchScope: (s: SearchScope) => void;
  setCompressLinear: (v: boolean) => void;
  setCompressedChains: (m: Record<string, string[]>) => void;

  /// Pick a tree from the left rail. Clears session/node focus.
  selectTree: (treeId: string | null) => void;
  /// Pick a session within the current tree. Clears node focus.
  selectSession: (sessionId: string | null) => void;
  /// Pick a node within the current session.
  selectNode: (nodeId: string | null) => void;

  /// Programmatic jump: select a node and request the graph re-center on it.
  focusNode: (treeId: string, sessionId: string, nodeId: string) => void;
}

export const useUi = create<UiState>((set, get) => ({
  providerFilter: null,
  daysWindow: 30,

  selectedTreeId: null,
  selectedSessionId: null,
  selectedNodeId: null,

  searchQuery: "",
  searchScope: "all",
  centerRequestId: 0,
  centerOnNodeId: null,
  compressLinear: false,
  compressedChains: {},

  setProviderFilter: (p) => set({ providerFilter: p }),
  setDaysWindow: (d) => set({ daysWindow: d }),
  setSearchQuery: (q) => set({ searchQuery: q }),
  setSearchScope: (s) => set({ searchScope: s }),
  setCompressLinear: (v) => set({ compressLinear: v }),
  setCompressedChains: (m) => set({ compressedChains: m }),

  selectTree: (treeId) =>
    set({
      selectedTreeId: treeId,
      selectedSessionId: null,
      selectedNodeId: null,
    }),
  selectSession: (sessionId) =>
    set({ selectedSessionId: sessionId, selectedNodeId: null }),
  selectNode: (nodeId) => set({ selectedNodeId: nodeId }),

  focusNode: (treeId, sessionId, nodeId) =>
    set({
      selectedTreeId: treeId,
      selectedSessionId: sessionId,
      selectedNodeId: nodeId,
      centerOnNodeId: nodeId,
      centerRequestId: get().centerRequestId + 1,
    }),
}));
