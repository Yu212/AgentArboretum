import { useState } from "react";
import type { AgentSummary, NodeAgents } from "../api/tauri";
import { Button } from "../components/Button";
import { Hint } from "../components/Hint";
import { useUi } from "../state/store";
import { C, MONO } from "../theme";

export function AgentsView({ data }: { data: NodeAgents }) {
  const selectSession = useUi((s) => s.selectSession);
  const focusNode = useUi((s) => s.focusNode);
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  if (data.agents.length === 0) return <Hint>(no agents started in this turn)</Hint>;

  const direct = data.agents.filter((a) => a.direct).length;
  const descendants = data.agents.length - direct;
  const completed = data.agents.filter((a) => a.status === "completed").length;
  const active = data.agents.filter((a) => a.status === "running").length;
  const interrupted = data.agents.filter(
    (a) => a.status === "interrupted" || a.status === "aborted",
  ).length;
  const minDepth = Math.min(...data.agents.map((a) => a.depth ?? 1));

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 8,
          color: C.textDim,
          fontSize: 11,
          paddingBottom: 6,
          borderBottom: `1px solid ${C.border}`,
        }}
      >
        <span>{direct} direct</span>
        {descendants > 0 && <span>{descendants} descendants</span>}
        {completed > 0 && <span style={{ color: C.ok }}>{completed} completed</span>}
        {active > 0 && <span style={{ color: C.link }}>{active} running</span>}
        {interrupted > 0 && <span style={{ color: C.error }}>{interrupted} interrupted</span>}
      </div>
      {data.agents.map((agent) => (
        <AgentCard
          key={agent.session_id}
          agent={agent}
          indent={Math.max(0, (agent.depth ?? minDepth) - minDepth)}
          onOpen={() => {
            if (selectedTreeId && agent.live_node_id) {
              focusNode(selectedTreeId, agent.session_id, agent.live_node_id);
            } else {
              selectSession(agent.session_id);
            }
          }}
        />
      ))}
    </div>
  );
}

function AgentCard({
  agent,
  indent,
  onOpen,
}: {
  agent: AgentSummary;
  indent: number;
  onOpen: () => void;
}) {
  const [copied, setCopied] = useState(false);
  const copyId = async () => {
    try {
      await navigator.clipboard.writeText(agent.session_id);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    } catch {
      setCopied(false);
    }
  };
  const path = agent.agent_path ?? `agent ${agent.session_id.slice(0, 8)}`;
  return (
    <article
      style={{
        marginLeft: Math.min(indent, 5) * 12,
        background: C.bgRaised,
        border: `1px solid ${C.border}`,
        borderLeft: `3px solid ${statusColor(agent.status)}`,
        borderRadius: 5,
        padding: 8,
        display: "flex",
        flexDirection: "column",
        gap: 6,
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
        <span
          style={{
            fontFamily: MONO,
            fontSize: 11,
            color: C.text,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
          title={path}
        >
          {indent > 0 ? "↳ " : ""}{path}
        </span>
        <span
          style={{
            marginLeft: "auto",
            color: statusColor(agent.status),
            fontSize: 9,
            fontWeight: 700,
            textTransform: "uppercase",
          }}
        >
          {agent.status}
        </span>
      </div>
      <div style={{ color: C.textDim, fontSize: 10, display: "flex", flexWrap: "wrap", gap: 7 }}>
        {agent.nickname && <span>{agent.nickname}</span>}
        {agent.model && <span>{agent.model}</span>}
        {agent.effort && <span>{agent.effort}</span>}
        {agent.duration_ms != null && <span>{formatDuration(agent.duration_ms)}</span>}
        <span>{agent.node_count} turns</span>
        <span>{agent.tool_count} tools</span>
        <span>{formatTokens(agent.usage.input + agent.usage.cached + agent.usage.output)} tok</span>
      </div>
      {agent.cwd && <MetaLine label="cwd" value={agent.cwd} />}
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "auto minmax(0, 1fr)",
          alignItems: "center",
          gap: 6,
        }}
      >
        <span style={metaLabel}>resume id</span>
        <code
          role="button"
          tabIndex={0}
          aria-label="Copy resume ID"
          title={copied ? "Copied" : "Click to copy resume ID"}
          onClick={copyId}
          onKeyDown={(event) => {
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              void copyId();
            }
          }}
          style={{
            fontFamily: MONO,
            fontSize: 10,
            color: copied ? C.ok : C.textMuted,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
            cursor: "copy",
          }}
        >
          {agent.session_id}
        </code>
      </div>
      {agent.task && <Disclosure label="Task" text={agent.task} />}
      {!agent.task && (
        <div style={{ color: C.textDimmer, fontSize: 10 }}>
          Task unavailable (not stored as plaintext in this log)
        </div>
      )}
      {agent.result && <Disclosure label="Result" text={agent.result} />}
      <Button onClick={onOpen} style={{ alignSelf: "flex-start", padding: "3px 8px", fontSize: 10 }}>
        Open agent session
      </Button>
    </article>
  );
}

function MetaLine({ label, value }: { label: string; value: string }) {
  return (
    <div style={{ display: "grid", gridTemplateColumns: "auto minmax(0, 1fr)", gap: 6 }}>
      <span style={metaLabel}>{label}</span>
      <code
        title={value}
        style={{
          fontFamily: MONO,
          fontSize: 10,
          color: C.textDim,
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {value}
      </code>
    </div>
  );
}

function Disclosure({ label, text }: { label: string; text: string }) {
  return (
    <details>
      <summary style={{ cursor: "pointer", color: C.textDim, fontSize: 10 }}>{label}</summary>
      <div style={{ marginTop: 5, color: C.textMuted, fontSize: 11, whiteSpace: "pre-wrap" }}>
        {text}
      </div>
    </details>
  );
}

function statusColor(status: AgentSummary["status"]): string {
  if (status === "completed") return C.ok;
  if (status === "running") return C.link;
  if (status === "aborted" || status === "interrupted") return C.error;
  return C.textDimmer;
}

function formatDuration(ms: number): string {
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return `${minutes}m ${rest}s`;
}

function formatTokens(n: number): string {
  if (n < 1_000) return String(n);
  if (n < 10_000) return `${(n / 1_000).toFixed(1)}k`;
  return `${Math.round(n / 1_000)}k`;
}

const metaLabel: React.CSSProperties = {
  color: C.textDimmer,
  fontSize: 9,
  textTransform: "uppercase",
  letterSpacing: 0.4,
};
