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

export type PinnedTarget =
  | { kind: "tree"; treeId: string }
  | { kind: "session"; treeId: string; sessionId: string };

export interface TreeListCursor {
  section: "pinned" | "main";
  rowKey: string;
  /// The top-level pin that owns this row. Child sessions under an expanded
  /// tree pin carry the tree pin's key so removing it can move focus safely.
  ownerPinKey?: string;
}

export function pinnedTargetKey(target: PinnedTarget): string {
  return target.kind === "tree" ? `tree:${target.treeId}` : `session:${target.sessionId}`;
}

export function mainTreeRowKey(treeId: string): string {
  return `main:tree:${treeId}`;
}

export function mainSessionRowKey(treeId: string, sessionId: string): string {
  return `main:session:${treeId}:${sessionId}`;
}

export function pinnedTargetRowKey(target: PinnedTarget): string {
  return `pinned:target:${pinnedTargetKey(target)}`;
}

export function pinnedTreeSessionRowKey(treeId: string, sessionId: string): string {
  return `pinned:tree:${treeId}:session:${sessionId}`;
}

const PREFS_KEY = "agent-arboretum:list-prefs";
const PINS_KEY = "agent-arboretum:pins-v1";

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

function loadPinnedTargets(): PinnedTarget[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(PINS_KEY) ?? "[]");
    if (!Array.isArray(value)) return [];
    const seen = new Set<string>();
    const pins: PinnedTarget[] = [];
    for (const entry of value) {
      if (!entry || typeof entry !== "object" || Array.isArray(entry)) continue;
      const row = entry as Record<string, unknown>;
      const target: PinnedTarget | null =
        row.kind === "tree" && typeof row.treeId === "string"
          ? { kind: "tree", treeId: row.treeId }
          : row.kind === "session" &&
              typeof row.treeId === "string" &&
              typeof row.sessionId === "string"
            ? { kind: "session", treeId: row.treeId, sessionId: row.sessionId }
            : null;
      if (!target) continue;
      const key = pinnedTargetKey(target);
      if (seen.has(key)) continue;
      seen.add(key);
      pins.push(target);
    }
    return pins;
  } catch {
    return [];
  }
}

function savePinnedTargets(targets: PinnedTarget[]) {
  try {
    localStorage.setItem(PINS_KEY, JSON.stringify(targets));
  } catch {
    // Pins still work for the lifetime of the app when persistence is unavailable.
  }
}

const initialPinnedTargets = loadPinnedTargets();

interface UiState {
  providerFilter: Provider | null;
  daysWindow: number; // 0 means "no time filter"
  cwdPattern: string;
  treeListGrouping: TreeListGrouping;
  expandedTreeIds: string[];
  expandedPinnedTreeIds: string[];
  pinnedTargets: PinnedTarget[];
  treeListCursor: TreeListCursor | null;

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

  /// Transcript display preferences are shared across node changes. Only
  /// explicit per-kind choices live in the override map; unseen kinds still
  /// get their normal default when they first appear.
  transcriptFilterOverrides: Record<string, boolean>;
  transcriptRenderMarkdown: boolean;
  transcriptRenderTex: boolean;

  setProviderFilter: (p: Provider | null) => void;
  setDaysWindow: (d: number) => void;
  setCwdPattern: (pattern: string) => void;
  setTreeListGrouping: (grouping: TreeListGrouping) => void;
  toggleTreeExpanded: (treeId: string) => void;
  togglePinnedTreeExpanded: (treeId: string) => void;
  togglePinnedTarget: (target: PinnedTarget) => void;
  setSearchQuery: (q: string) => void;
  setSearchScope: (s: SearchScope) => void;
  setCompressLinear: (v: boolean) => void;
  setCompressedChains: (m: Record<string, string[]>) => void;
  setForkMarkers: (m: Record<string, ForkMarkerInfo>) => void;
  setTranscriptFilterVisible: (key: string, visible: boolean) => void;
  setTranscriptRenderMarkdown: (render: boolean) => void;
  setTranscriptRenderTex: (render: boolean) => void;

  /// Pick a tree from the left rail. Clears session/node focus.
  selectTree: (treeId: string | null) => void;
  /// Pick a session within the current tree. Clears node focus.
  selectSession: (sessionId: string | null) => void;
  /// Pick a concrete occurrence in the left rail. The graph selection and
  /// list cursor change atomically so duplicate pinned/main rows do not both
  /// appear active.
  selectTreeListRow: (
    treeId: string,
    sessionId: string | null,
    cursor: TreeListCursor,
  ) => void;
  /// Pick a node within the current session.
  selectNode: (nodeId: string | null) => void;

  /// Programmatic jump: select a node and request the graph re-center on it.
  focusNode: (treeId: string, sessionId: string, nodeId: string) => void;
  focusSession: (treeId: string, sessionId: string) => void;
  focusForkMarker: (treeId: string, sessionId: string, markerId: string) => void;
}

export const useUi = create<UiState>((set, get) => ({
  providerFilter: null,
  daysWindow: 30,
  cwdPattern: initialListPrefs.cwdPattern,
  treeListGrouping: initialListPrefs.treeListGrouping,
  expandedTreeIds: [],
  expandedPinnedTreeIds: [],
  pinnedTargets: initialPinnedTargets,
  treeListCursor: null,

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
  transcriptFilterOverrides: {},
  transcriptRenderMarkdown: true,
  transcriptRenderTex: true,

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
  toggleTreeExpanded: (treeId) =>
    set((state) => {
      const collapsing = state.expandedTreeIds.includes(treeId);
      const hidingActiveChild =
        collapsing &&
        state.treeListCursor?.section === "main" &&
        state.treeListCursor.rowKey.startsWith(`main:session:${treeId}:`);
      return {
        expandedTreeIds: collapsing
          ? state.expandedTreeIds.filter((id) => id !== treeId)
          : [...state.expandedTreeIds, treeId],
        ...(hidingActiveChild
          ? {
              selectedTreeId: treeId,
              selectedSessionId: null,
              selectedNodeId: null,
              treeListCursor: {
                section: "main" as const,
                rowKey: mainTreeRowKey(treeId),
              },
            }
          : {}),
      };
    }),
  togglePinnedTreeExpanded: (treeId) =>
    set((state) => {
      const collapsing = state.expandedPinnedTreeIds.includes(treeId);
      const ownerPinKey = pinnedTargetKey({ kind: "tree", treeId });
      const hidingActiveChild =
        collapsing &&
        state.treeListCursor?.section === "pinned" &&
        state.treeListCursor.rowKey.startsWith(`pinned:tree:${treeId}:session:`);
      return {
        expandedPinnedTreeIds: collapsing
          ? state.expandedPinnedTreeIds.filter((id) => id !== treeId)
          : [...state.expandedPinnedTreeIds, treeId],
        ...(hidingActiveChild
          ? {
              selectedTreeId: treeId,
              selectedSessionId: null,
              selectedNodeId: null,
              treeListCursor: {
                section: "pinned" as const,
                rowKey: pinnedTargetRowKey({ kind: "tree", treeId }),
                ownerPinKey,
              },
            }
          : {}),
      };
    }),
  togglePinnedTarget: (target) =>
    set((state) => {
      const key = pinnedTargetKey(target);
      const exists = state.pinnedTargets.some((item) => pinnedTargetKey(item) === key);
      const pinnedTargets = exists
        ? state.pinnedTargets.filter((item) => pinnedTargetKey(item) !== key)
        : [target, ...state.pinnedTargets];
      savePinnedTargets(pinnedTargets);
      const cursorWasRemoved =
        exists &&
        state.treeListCursor?.section === "pinned" &&
        state.treeListCursor.ownerPinKey === key;
      const fallbackCursor = state.selectedTreeId
        ? {
            section: "main" as const,
            rowKey: state.selectedSessionId
              ? mainSessionRowKey(state.selectedTreeId, state.selectedSessionId)
              : mainTreeRowKey(state.selectedTreeId),
          }
        : null;
      return {
        pinnedTargets,
        expandedTreeIds:
          cursorWasRemoved && state.selectedTreeId && state.selectedSessionId
            ? state.expandedTreeIds.includes(state.selectedTreeId)
              ? state.expandedTreeIds
              : [...state.expandedTreeIds, state.selectedTreeId]
            : state.expandedTreeIds,
        expandedPinnedTreeIds:
          exists && target.kind === "tree"
            ? state.expandedPinnedTreeIds.filter((id) => id !== target.treeId)
            : state.expandedPinnedTreeIds,
        treeListCursor: cursorWasRemoved ? fallbackCursor : state.treeListCursor,
      };
    }),
  setSearchQuery: (q) => set({ searchQuery: q }),
  setSearchScope: (s) => set({ searchScope: s }),
  setCompressLinear: (v) => set({ compressLinear: v }),
  setCompressedChains: (m) => set({ compressedChains: m }),
  setForkMarkers: (m) => set({ forkMarkers: m }),
  setTranscriptFilterVisible: (key, visible) =>
    set((state) => ({
      transcriptFilterOverrides: {
        ...state.transcriptFilterOverrides,
        [key]: visible,
      },
    })),
  setTranscriptRenderMarkdown: (transcriptRenderMarkdown) =>
    set({ transcriptRenderMarkdown }),
  setTranscriptRenderTex: (transcriptRenderTex) => set({ transcriptRenderTex }),

  selectTree: (treeId) =>
    set({
      selectedTreeId: treeId,
      selectedSessionId: null,
      selectedNodeId: null,
      treeListCursor: treeId
        ? { section: "main", rowKey: mainTreeRowKey(treeId) }
        : null,
    }),
  selectSession: (sessionId) =>
    set((state) => ({
      selectedSessionId: sessionId,
      selectedNodeId: null,
      treeListCursor: state.selectedTreeId
        ? {
            section: "main",
            rowKey: sessionId
              ? mainSessionRowKey(state.selectedTreeId, sessionId)
              : mainTreeRowKey(state.selectedTreeId),
          }
        : null,
      expandedTreeIds:
        sessionId && state.selectedTreeId && !state.expandedTreeIds.includes(state.selectedTreeId)
          ? [...state.expandedTreeIds, state.selectedTreeId]
          : state.expandedTreeIds,
    })),
  selectTreeListRow: (treeId, sessionId, treeListCursor) =>
    set({
      selectedTreeId: treeId,
      selectedSessionId: sessionId,
      selectedNodeId: null,
      treeListCursor,
    }),
  selectNode: (nodeId) => set({ selectedNodeId: nodeId }),

  focusNode: (treeId, sessionId, nodeId) =>
    set((state) => ({
      selectedTreeId: treeId,
      selectedSessionId: sessionId,
      selectedNodeId: nodeId,
      centerOnNodeId: nodeId,
      centerRequestId: get().centerRequestId + 1,
      treeListCursor: {
        section: "main",
        rowKey: mainSessionRowKey(treeId, sessionId),
      },
      expandedTreeIds: state.expandedTreeIds.includes(treeId)
        ? state.expandedTreeIds
        : [...state.expandedTreeIds, treeId],
    })),
  focusSession: (treeId, sessionId) =>
    set((state) => ({
      selectedTreeId: treeId,
      selectedSessionId: sessionId,
      selectedNodeId: null,
      treeListCursor: {
        section: "main",
        rowKey: mainSessionRowKey(treeId, sessionId),
      },
      expandedTreeIds: state.expandedTreeIds.includes(treeId)
        ? state.expandedTreeIds
        : [...state.expandedTreeIds, treeId],
    })),
  focusForkMarker: (treeId, sessionId, markerId) =>
    set((state) => ({
      selectedTreeId: treeId,
      selectedSessionId: sessionId,
      selectedNodeId: markerId,
      centerOnNodeId: markerId,
      centerRequestId: get().centerRequestId + 1,
      treeListCursor: {
        section: "main",
        rowKey: mainSessionRowKey(treeId, sessionId),
      },
      expandedTreeIds: state.expandedTreeIds.includes(treeId)
        ? state.expandedTreeIds
        : [...state.expandedTreeIds, treeId],
    })),
}));
