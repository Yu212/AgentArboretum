import { useQuery } from "@tanstack/react-query";
import { api } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { C, MONO } from "../theme";
import { useUi } from "../state/store";

export function RollbackView({ nodeId }: { nodeId: string }) {
  const selectNode = useUi((s) => s.selectNode);
  const q = useQuery({
    queryKey: ["rollback", nodeId],
    queryFn: () => api.getRollback(nodeId),
  });
  if (q.isLoading) return <Hint>loading…</Hint>;
  if (q.error) return <Hint tone="error">error: {String(q.error)}</Hint>;
  if (!q.data) return null;
  const d = q.data;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div
        style={{
          border: `1px solid ${C.rollback.border}`,
          background: C.rollback.bg,
          borderRadius: 6,
          padding: "10px 12px",
        }}
      >
        <div
          style={{
            fontSize: 10,
            color: C.rollback.fg,
            letterSpacing: 0.5,
            fontWeight: 600,
            marginBottom: 4,
          }}
        >
          ROLLBACK
        </div>
        <div style={{ fontSize: 13 }}>
          Rolled back <b>{d.num_turns}</b>{" "}
          {d.num_turns === 1 ? "turn" : "turns"}. The conversation continues
          from a turn earlier in the chain — visible as the new branch in the
          graph.
        </div>
      </div>

      {d.next_node_id && (
        <div>
          <div style={sectionLabel}>CONTINUES AT</div>
          <PlainButton
            onClick={() => selectNode(d.next_node_id)}
            style={{
              background: "#10231f",
              color: "#a3e0d4",
              border: `1px solid ${C.assistant.border}`,
              borderRadius: 6,
              padding: "6px 10px",
              cursor: "pointer",
              fontSize: 12,
              width: "100%",
              textAlign: "left",
              fontFamily: MONO,
            }}
          >
            → {shortId(d.next_node_id)}
          </PlainButton>
        </div>
      )}
    </div>
  );
}

function shortId(id: string): string {
  return id.length > 40 ? id.slice(0, 8) + "…" + id.slice(-8) : id;
}

const sectionLabel: React.CSSProperties = {
  fontSize: 10,
  color: C.textDimmer,
  letterSpacing: 0.5,
  marginBottom: 4,
};
