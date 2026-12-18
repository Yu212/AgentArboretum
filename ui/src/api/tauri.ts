import { invoke } from "@tauri-apps/api/core";

export type Provider = "codex" | "claude" | "agy";

// =============================================================================
// Vocabulary
// =============================================================================
// - tree    : a fork family — one root session plus all sessions forked from
//             it (transitively). `tree_id` is the root session's id.
// - session : a single CLI session (one JSONL file).
// - node    : one row in the per-session graph (Turn / CompactBoundary /
//             RollbackMarker / SessionRoot). `seq` = its position within
//             the session in emission order.
// =============================================================================

export interface ProviderStatus {
  provider: Provider;
  log_root: string;
  session_count: number;
  last_log_mtime: number | null;
  cleanup_period_days: number | null;
}

export interface TreeFilter {
  provider?: Provider | null;
  since_ts?: number | null;
  until_ts?: number | null;
  cwd_pattern?: string | null;
}

export interface SessionSummary {
  session_id: string;
  tree_id: string;
  provider: Provider;
  cwd: string | null;
  title: string;
  file_path: string;
  node_count: number;
  first_ts: number | null;
  last_ts: number | null;
  thread_source: string;
  forked_from_session: string | null;
}

export interface TreeSummary {
  tree_id: string;
  title: string;
  provider: Provider;
  latest_activity_ts: number | null;
  primary_cwd: string | null;
  session_count: number;
  main_session_count: number;
  side_session_count: number;
  node_count: number;
  sessions: SessionSummary[];
}

export interface DirectorySummary {
  path: string;
  session_count: number;
  tree_count: number;
  latest_activity_ts: number | null;
}

/// Kinds emitted by the backend.
export type BackendNodeKind = "turn" | "compact_boundary" | "rollback_marker" | "session_root";
/// All kinds the UI may render — adds a frontend-only synthetic placeholder
/// for collapsed linear chains.
export type NodeKind = BackendNodeKind | "compressed" | "fork_marker";

export interface TokenUsage {
  input: number;
  cached: number;
  output: number;
  context_used: number;
  context_window: number;
}

export interface NodeView {
  id: string;
  label: string;
  kind: NodeKind;
  seq: number;
  parent_id: string | null;
  is_sidechain: boolean;
  interrupted: boolean;
  is_live: boolean;
  started_at: number | null;
  model: string | null;
  effort: string | null;
  tools: [string, number][];
  usage: TokenUsage | null;
  session_id: string;
}

export interface EdgeView {
  from: string;
  to: string;
  kind: "sequential" | "fork" | "sidechain" | "compact_continuation";
}

export interface TreeSession {
  session_id: string;
  provider: Provider;
  thread_source: string;
  title: string;
  cwd: string | null;
  file_path: string;
  forked_from_session: string | null;
}

export interface TreeView {
  tree_id: string;
  title: string;
  sessions: TreeSession[];
  nodes: NodeView[];
  edges: EdgeView[];
}

export interface SessionView {
  session_id: string;
  tree_id: string;
  provider: Provider;
  thread_source: string;
  title: string;
  cwd: string | null;
  file_path: string;
  node_count: number;
  last_prompt: string | null;
  first_ts: number | null;
  last_ts: number | null;
  forked_from_session: string | null;
  included_sessions: TreeSession[];
  relations: SessionRelation[];
  nodes: NodeView[];
  edges: EdgeView[];
}

export interface RelationEndpoint {
  session_id: string;
  view_session_id: string;
  session_title: string;
  thread_source: string;
  node_id: string;
  node_label: string;
  started_at: number | null;
}

export interface SessionRelation {
  id: string;
  kind: EdgeView["kind"];
  from: RelationEndpoint;
  to: RelationEndpoint;
}

export interface TranscriptEvent {
  kind:
    | "user"
    | "assistant"
    | "reasoning"
    | "tool_use"
    | "tool_result"
    | "system"
    | "thinking"
    | "image"
    | "compact_summary"
    | "agent_activity"
    | "other";
  ts_ms: number;
  text: string | null;
  tool_name: string | null;
  tool_call_id: string | null;
  tool_args: unknown | null;
  tool_output: string | null;
  tool_exit: number | null;
  tool_duration_ms: number | null;
  tool_interrupted: boolean;
  image_data_url: string | null;
  agent_thread_id: string | null;
  agent_path: string | null;
  agent_activity_kind: string | null;
  raw_offset: number;
}

export interface AgentUsageSummary {
  input: number;
  cached: number;
  output: number;
}

export interface AgentSummary {
  session_id: string;
  parent_session_id: string | null;
  direct: boolean;
  agent_path: string | null;
  nickname: string | null;
  depth: number | null;
  status: "running" | "completed" | "aborted" | "interrupted" | "unknown";
  model: string | null;
  effort: string | null;
  cwd: string | null;
  task: string | null;
  result: string | null;
  started_at: number | null;
  ended_at: number | null;
  duration_ms: number | null;
  time_to_first_token_ms: number | null;
  node_count: number;
  live_node_id: string | null;
  tool_count: number;
  usage: AgentUsageSummary;
}

export interface NodeAgents {
  node_id: string;
  agents: AgentSummary[];
}

export interface ToolEvent {
  call_id: string;
  name: string;
  started_at: number;
  duration_ms: number | null;
  args: unknown;
  output: string;
  exit_code: number | null;
  status: "ok" | "pending" | "error" | "interrupted";
}

export interface NodeDetail {
  id: string;
  provider: Provider;
  session_id: string;
  seq: number;
  kind: string;
  title: string;
  user_prompt: string | null;
  cwd: string | null;
  is_sidechain: boolean;
  file_path: string;
  byte_start: number;
  byte_end: number;
  events: TranscriptEvent[];
  tools: ToolEvent[];
}

export interface VisualizationDocument {
  path: string;
  fragment: string;
  size_bytes: number;
  modified_at_ms: number | null;
}

export interface TranscriptImage {
  path: string;
  data_url: string;
  size_bytes: number;
}

export interface CompactBeforeMessage {
  role: string;
  text: string;
}

export interface CompactionResult {
  node_id: string;
  provider: Provider;
  summary: string;
  before_messages: CompactBeforeMessage[];
  after_node_id: string | null;
}

export interface RollbackResult {
  node_id: string;
  num_turns: number;
  next_node_id: string | null;
}

export interface WezTermStatus {
  available: boolean;
  version: string | null;
}

export interface SpawnResult {
  ok: boolean;
  command_run: string;
  stderr_tail: string;
  /// Set when this spawn was an arbitrary-node Fork — the synthesised
  /// session id the new tab is resuming.
  forked_session_id: string | null;
}

export interface HandoffInstructions {
  jsonl_path: string;
  byte_start: number;
  byte_end: number;
  source_provider: Provider;
  peer_provider: Provider;
  markdown: string;
}

export interface SearchHit {
  node_id: string;
  score: number;
  indices: number[];
  snippet: string;
  session_id: string;
  view_session_id: string;
  tree_id: string;
  kind: string;
  title: string;
  seq: number;
  provider: Provider;
  cwd: string | null;
}

export const api = {
  listProviders: () => invoke<ProviderStatus[]>("list_providers"),
  listTrees: (filter: TreeFilter = {}) =>
    invoke<TreeSummary[]>("list_trees", { filter }),
  listPinnedTrees: (treeIds: string[]) =>
    invoke<TreeSummary[]>("list_pinned_trees", { treeIds }),
  listDirectories: (filter: TreeFilter = {}) =>
    invoke<DirectorySummary[]>("list_directories", { filter }),
  getTreeView: (treeId: string) =>
    invoke<TreeView>("get_tree_view", { treeId }),
  getSessionView: (sessionId: string) =>
    invoke<SessionView>("get_session_view", { sessionId }),
  getNode: (nodeId: string) => invoke<NodeDetail>("get_node", { nodeId }),
  getTranscriptImage: (nodeId: string, source: string) =>
    invoke<TranscriptImage>("get_transcript_image", { nodeId, source }),
  getVisualization: (path: string) =>
    invoke<VisualizationDocument>("get_visualization", { path }),
  getNodeAgents: (nodeId: string) =>
    invoke<NodeAgents>("get_node_agents", { nodeId }),
  getRawSegment: (nodeId: string) =>
    invoke<string>("get_raw_segment", { nodeId }),
  getCompaction: (nodeId: string) =>
    invoke<CompactionResult>("get_compaction", { nodeId }),
  getRollback: (nodeId: string) =>
    invoke<RollbackResult>("get_rollback", { nodeId }),
  search: (
    query: string,
    opts: { limit?: number; sessionScope?: string[]; cwdPattern?: string } = {},
  ) =>
    invoke<SearchHit[]>("search", {
      query,
      limit: opts.limit ?? 50,
      sessionScope: opts.sessionScope ?? null,
      cwdPattern: opts.cwdPattern ?? null,
    }),
  checkWezterm: () => invoke<WezTermStatus>("check_wezterm"),
  spawnSession: (args: {
    provider: Provider;
    kind: "resume" | "fork";
    sessionId: string;
    cwd: string | null;
    nodeId?: string;
  }) => invoke<SpawnResult>("spawn_session", args),
  getHandoff: (args: {
    targetKind: "session" | "node";
    targetId: string;
    peer: Provider;
  }) => invoke<HandoffInstructions>("get_handoff", args),
};
