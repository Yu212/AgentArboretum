import { PlainButton } from "../../components/Button";
import { C } from "../../theme";
import { keyMeta, type MergedKey } from "./merge";

export function FilterBar({
  counts,
  visible,
  toggle,
  renderMarkdown,
  setRenderMarkdown,
}: {
  counts: Map<MergedKey, number>;
  visible: Set<MergedKey>;
  toggle: (k: MergedKey) => void;
  renderMarkdown: boolean;
  setRenderMarkdown: (v: boolean) => void;
}) {
  const fixed: MergedKey[] = [
    "user",
    "assistant",
    "reasoning",
    "thinking",
    "image",
    "compact_summary",
    "system",
    "other",
  ];
  const tools = [...counts.keys()].filter((k) => k.startsWith("tool:")).sort();
  const seen = new Set([...fixed, ...tools]);
  const extras = [...counts.keys()].filter((k) => !seen.has(k)).sort();
  const order = [...fixed, ...tools, ...extras];

  return (
    <div
      style={{
        display: "flex",
        flexWrap: "wrap",
        gap: 4,
        padding: "6px 0",
        borderBottom: `1px solid ${C.border}`,
        flexShrink: 0,
      }}
    >
      {order.map((k) => {
        const count = counts.get(k) ?? 0;
        if (count === 0) return null;
        const on = visible.has(k);
        const meta = keyMeta(k);
        return (
          <PlainButton
            key={k}
            onClick={() => toggle(k)}
            style={{
              background: on ? meta.bg : "transparent",
              color: on ? meta.color : C.textFaint,
              border: `1px solid ${on ? meta.border : C.border}`,
              borderRadius: 10,
              padding: "1px 8px",
              fontSize: 10,
              textTransform: "uppercase",
              letterSpacing: 0.4,
              cursor: "pointer",
              opacity: on ? 1 : 0.55,
            }}
          >
            {meta.label} ({count})
          </PlainButton>
        );
      })}
      <span style={{ flex: 1 }} />
      <PlainButton
        onClick={() => setRenderMarkdown(!renderMarkdown)}
        title={renderMarkdown ? "render as raw text" : "render as markdown"}
        style={{
          background: renderMarkdown ? C.accent : "transparent",
          color: renderMarkdown ? C.text : C.textFaint,
          border: `1px solid ${renderMarkdown ? C.borderStrong : C.border}`,
          borderRadius: 10,
          padding: "1px 8px",
          fontSize: 10,
          textTransform: "uppercase",
          letterSpacing: 0.4,
          cursor: "pointer",
        }}
      >
        md {renderMarkdown ? "on" : "off"}
      </PlainButton>
    </div>
  );
}
