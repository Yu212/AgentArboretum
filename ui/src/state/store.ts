import { create } from "zustand";
import type { Provider, SessionRelation } from "./../api/tauri";

export interface ForkMarkerInfo {
  markerId: string;
  counterpartMarkerId: string;
  direction: "to" | "from";
  relation: SessionRelation;
}

/// Search scope levels (most permissive first). When no tree is selected
/// only "all" is meaningful; when a tree is selected "tree" narrows; when a
/// session is selected "session" narrows further.
export type SearchScope = "all" | "tree" | "session";
export type TreeListGrouping = "recent" | "directory";

const PREFS_KEY = "agent-arboretum:list-prefs";

function loadListPrefs(): { cwdPattern: string; treeListGrouping: TreeListGrouping } {
  try {
    const parsed = JSON.parse(localStorage.getItem(PREFS_KEY) ?? "{}") as {
      cwdPattern?: unknown;
      treeListGrouping?: unknown;
    };
    return {
      cwdPattern: typeof parsed.cwdPattern === "string" ? parsed.cwdPattern : "",
      treeListGrouping:
        parsed.treeListGrouping === "directory" ? "directory" : "recent",
    };
  } catch {
    return { cwdPattern: "", treeListGrouping: "recent" };
  }
}

function saveListPrefs(cwdPattern: string, treeListGrouping: TreeListGrouping) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify({ cwdPattern, treeListGrouping }));
  } catch {
    // Persistence is a convenience; filtering still works without storage.
  }
}

const initialListPrefs = loadListPrefs();

interface UiState {
  providerFilter: Provider | null;
  daysWindow: number; // 0 means "no time filter"
  cwdPattern: string;
  treeListGrouping: TreeListGrouping;
  groupSideSessions: boolean;
  expandedTreeIds: string[];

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
  /// (resume points list, search hit, compaction continue, …) do.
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
  forkMarkers: Record<string, ForkMarkerInfo>;

  setProviderFilter: (p: Provider | null) => void;
  setDaysWindow: (d: number) => void;
  setCwdPattern: (pattern: string) => void;
  setTreeListGrouping: (grouping: TreeListGrouping) => void;
  setGroupSideSessions: (group: boolean) => void;
  toggleTreeExpanded: (treeId: string) => void;
  setSearchQuery: (q: string) => void;
  setSearchScope: (s: SearchScope) => void;
  setCompressLinear: (v: boolean) => void;
  setCompressedChains: (m: Record<string, string[]>) => void;
  setForkMarkers: (m: Record<string, ForkMarkerInfo>) => void;

  /// Pick a tree from the left rail. Clears session/node focus.
  selectTree: (treeId: string | null) => void;
  /// Pick a session within the current tree. Clears node focus.
  selectSession: (sessionId: string | null) => void;
  /// Pick a node within the current session.
  selectNode: (nodeId: string | null) => void;

  /// Programmatic jump: select a node and request the graph re-center on it.
  focusNode: (treeId: string, sessionId: string, nodeId: string) => void;
  focusForkMarker: (treeId: string, sessionId: string, markerId: string) => void;
}

export const useUi = create<UiState>((set, get) => ({
  providerFilter: null,
  daysWindow: 30,
  cwdPattern: initialListPrefs.cwdPattern,
  treeListGrouping: initialListPrefs.treeListGrouping,
  groupSideSessions: false,
  expandedTreeIds: [],

  selectedTreeId: null,
  selectedSessionId: null,
  selectedNodeId: null,

  searchQuery: "",
  searchScope: "all",
  centerRequestId: 0,
  centerOnNodeId: null,
  compressLinear: false,
  compressedChains: {},
  forkMarkers: {},

  setProviderFilter: (p) => set({ providerFilter: p }),
  setDaysWindow: (d) => set({ daysWindow: d }),
  setCwdPattern: (cwdPattern) => {
    saveListPrefs(cwdPattern, get().treeListGrouping);
    set({ cwdPattern });
  },
  setTreeListGrouping: (treeListGrouping) => {
    saveListPrefs(get().cwdPattern, treeListGrouping);
    set({ treeListGrouping });
  },
  setGroupSideSessions: (groupSideSessions) => set({ groupSideSessions }),
  toggleTreeExpanded: (treeId) =>
    set((state) => ({
      expandedTreeIds: state.expandedTreeIds.includes(treeId)
        ? state.expandedTreeIds.filter((id) => id !== treeId)
        : [...state.expandedTreeIds, treeId],
    })),
  setSearchQuery: (q) => set({ searchQuery: q }),
  setSearchScope: (s) => set({ searchScope: s }),
  setCompressLinear: (v) => set({ compressLinear: v }),
  setCompressedChains: (m) => set({ compressedChains: m }),
  setForkMarkers: (m) => set({ forkMarkers: m }),

  selectTree: (treeId) =>
    set({
      selectedTreeId: treeId,
      selectedSessionId: null,
      selectedNodeId: null,
    }),
  selectSession: (sessionId) =>
    set((state) => ({
      selectedSessionId: sessionId,
      selectedNodeId: null,
      expandedTreeIds:
        sessionId && state.selectedTreeId && !state.expandedTreeIds.includes(state.selectedTreeId)
          ? [...state.expandedTreeIds, state.selectedTreeId]
          : state.expandedTreeIds,
    })),
  selectNode: (nodeId) => set({ selectedNodeId: nodeId }),

  focusNode: (treeId, sessionId, nodeId) =>
    set((state) => ({
      selectedTreeId: treeId,
      selectedSessionId: sessionId,
      selectedNodeId: nodeId,
      centerOnNodeId: nodeId,
      centerRequestId: get().centerRequestId + 1,
      expandedTreeIds: state.expandedTreeIds.includes(treeId)
        ? state.expandedTreeIds
        : [...state.expandedTreeIds, treeId],
    })),
  focusForkMarker: (treeId, sessionId, markerId) =>
    set((state) => ({
      // Fork markers intentionally exist only in a physical-session view.
      // An explicit relation jump therefore leaves grouped-side mode.
      groupSideSessions: false,
      selectedTreeId: treeId,
      selectedSessionId: sessionId,
      selectedNodeId: markerId,
      centerOnNodeId: markerId,
      centerRequestId: get().centerRequestId + 1,
      expandedTreeIds: state.expandedTreeIds.includes(treeId)
        ? state.expandedTreeIds
        : [...state.expandedTreeIds, treeId],
    })),
}));
