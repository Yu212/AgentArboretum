import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { api } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { C } from "../theme";
import { TranscriptView } from "./TranscriptView";
import { ToolTraceView } from "./ToolTraceView";
import { RawView } from "./RawView";
import { CompactionView } from "./CompactionView";
import { RollbackView } from "./RollbackView";
import { AgentsView } from "./AgentsView";

type Tab = "transcript" | "agents" | "tools" | "raw" | "compaction" | "rollback";

export function DetailTabs({ nodeId }: { nodeId: string }) {
  const nodeQ = useQuery({
    queryKey: ["node", nodeId],
    queryFn: () => api.getNode(nodeId),
  });
  const agentsQ = useQuery({
    queryKey: ["node-agents", nodeId],
    queryFn: () => api.getNodeAgents(nodeId),
  });
  const agentCount = agentsQ.data?.agents.length ?? 0;
  const kind = nodeQ.data?.kind;
  const isCompact = kind === "compact_boundary";
  const isRollback = kind === "rollback_marker";
  const isMarker = isCompact || isRollback;
  const defaultTab: Tab = isCompact
    ? "compaction"
    : isRollback
      ? "rollback"
      : "transcript";
  const [tab, setTab] = useState<Tab>(defaultTab);
  useEffect(() => {
    setTab(defaultTab);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nodeId, isCompact, isRollback]);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10, height: "100%" }}>
      <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
        {isCompact && (
          <TabButton active={tab === "compaction"} onClick={() => setTab("compaction")}>
            Compaction
          </TabButton>
        )}
        {isRollback && (
          <TabButton active={tab === "rollback"} onClick={() => setTab("rollback")}>
            Rollback
          </TabButton>
        )}
        <TabButton active={tab === "transcript"} onClick={() => setTab("transcript")}>
          Transcript
          {nodeQ.data && <span style={tabBadge}>{nodeQ.data.events.length}</span>}
        </TabButton>
        {agentCount > 0 && (
          <TabButton active={tab === "agents"} onClick={() => setTab("agents")}>
            Agents <span style={tabBadge}>{agentCount}</span>
          </TabButton>
        )}
        {!isMarker && (
          <TabButton active={tab === "tools"} onClick={() => setTab("tools")}>
            Tools
            {nodeQ.data && <span style={tabBadge}>{nodeQ.data.tools.length}</span>}
          </TabButton>
        )}
        <TabButton active={tab === "raw"} onClick={() => setTab("raw")}>
          Raw
        </TabButton>
      </div>

      {/* Outer pane provides height + flex column. Transcript owns its own
          scroll (so its filter bar can sit above the scrolling list). Other
          tabs are short / scroll their content naturally inside a single
          overflow:auto wrapper. */}
      <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
        {nodeQ.isLoading && <Hint>loading…</Hint>}
        {nodeQ.error && <Hint tone="error">error: {String(nodeQ.error)}</Hint>}
        {tab === "transcript" && nodeQ.data && (
          <TranscriptView detail={nodeQ.data} />
        )}
        {tab !== "transcript" && (
          <div style={{ flex: 1, minHeight: 0, overflow: "auto" }}>
            {tab === "compaction" && isCompact && <CompactionView nodeId={nodeId} />}
            {tab === "rollback" && isRollback && <RollbackView nodeId={nodeId} />}
            {tab === "agents" && agentsQ.isLoading && <Hint>loading agents…</Hint>}
            {tab === "agents" && agentsQ.error && (
              <Hint tone="error">error: {String(agentsQ.error)}</Hint>
            )}
            {tab === "agents" && agentsQ.data && <AgentsView data={agentsQ.data} />}
            {nodeQ.data && tab === "tools" && <ToolTraceView detail={nodeQ.data} />}
            {tab === "raw" && <RawView nodeId={nodeId} />}
          </div>
        )}
      </div>
    </div>
  );
}

function TabButton({
  active,
  onClick,
  children,
}: {
  active: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <PlainButton
      onClick={onClick}
      style={{
        background: active ? C.accent : C.bgRaised,
        color: active ? C.text : C.textDim,
        border: `1px solid ${active ? C.borderStrong : C.border}`,
        borderRadius: 6,
        padding: "5px 10px",
        cursor: "pointer",
        fontSize: 12,
        display: "flex",
        alignItems: "center",
        gap: 6,
      }}
    >
      {children}
    </PlainButton>
  );
}

const tabBadge: React.CSSProperties = {
  background: C.bg,
  borderRadius: 8,
  padding: "1px 6px",
  fontSize: 10,
  color: C.textMuted,
};
