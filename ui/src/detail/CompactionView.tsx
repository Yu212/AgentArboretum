import { useQuery } from "@tanstack/react-query";
import { api } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { C, MONO } from "../theme";
import { useUi } from "../state/store";

export function CompactionView({ nodeId }: { nodeId: string }) {
  const selectNode = useUi((s) => s.selectNode);
  const q = useQuery({
    queryKey: ["compaction", nodeId],
    queryFn: () => api.getCompaction(nodeId),
  });
  if (q.isLoading) return <Hint>loading…</Hint>;
  if (q.error) return <Hint tone="error">error: {String(q.error)}</Hint>;
  if (!q.data) return null;
  const d = q.data;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <div
        style={{
          border: `1px solid ${C.compact.border}`,
          background: C.compact.bg,
          borderRadius: 6,
          padding: "8px 10px",
        }}
      >
        <div
          style={{
            fontSize: 10,
            color: C.compact.fg,
            letterSpacing: 0.5,
            marginBottom: 4,
            fontWeight: 600,
          }}
        >
          COMPACT SUMMARY
        </div>
        <pre
          style={{
            margin: 0,
            fontSize: 12,
            lineHeight: 1.45,
            whiteSpace: "pre-wrap",
            wordBreak: "break-word",
            maxHeight: 260,
            overflow: "auto",
          }}
        >
          {d.summary || "(no summary text)"}
        </pre>
      </div>

      {d.after_node_id && (
        <div>
          <div style={sectionLabel}>CONTINUES AT</div>
          <PlainButton
            onClick={() => selectNode(d.after_node_id)}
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
            → {shortId(d.after_node_id)}
          </PlainButton>
        </div>
      )}

      <div>
        <div
          style={{
            ...sectionLabel,
            display: "flex",
            justifyContent: "space-between",
          }}
        >
          <span>
            PRE-COMPACT HISTORY (
            {d.before_messages.length === 0
              ? "not preserved"
              : `${d.before_messages.length} msgs`}
            )
          </span>
        </div>
        {d.before_messages.length === 0 && d.provider === "claude" && (
          <Hint size={11}>
            Claude logs only retain the post-compact summary; the original
            messages must be read from the parent session, if it is still in
            cache (cleanupPeriodDays).
          </Hint>
        )}
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          {d.before_messages.map((m, i) => {
            const r = roleTheme(m.role);
            return (
              <div
                key={i}
                style={{
                  border: `1px solid ${r.border}`,
                  background: r.bg,
                  borderRadius: 6,
                  padding: "6px 8px",
                }}
              >
                <div
                  style={{
                    fontSize: 10,
                    color: r.fg,
                    textTransform: "uppercase",
                    letterSpacing: 0.5,
                    fontWeight: 600,
                    marginBottom: 2,
                  }}
                >
                  {m.role}
                </div>
                <pre
                  style={{
                    margin: 0,
                    fontSize: 12,
                    lineHeight: 1.4,
                    whiteSpace: "pre-wrap",
                    wordBreak: "break-word",
                    maxHeight: 240,
                    overflow: "auto",
                  }}
                >
                  {m.text}
                </pre>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}

function shortId(id: string): string {
  return id.length > 40 ? id.slice(0, 8) + "…" + id.slice(-8) : id;
}

function roleTheme(role: string) {
  if (role === "user") return C.user;
  if (role === "assistant") return C.assistant;
  return { fg: C.textDim, bg: "#16191f", border: C.border };
}

const sectionLabel: React.CSSProperties = {
  fontSize: 10,
  color: C.textDimmer,
  letterSpacing: 0.5,
  marginBottom: 4,
};
