import { PlainButton } from "../../components/Button";
import { C } from "../../theme";
import { keyMeta, type MergedKey } from "./merge";

export function FilterBar({
  counts,
  visible,
  toggle,
  renderMarkdown,
  setRenderMarkdown,
  renderTex,
  setRenderTex,
}: {
  counts: Map<MergedKey, number>;
  visible: Set<MergedKey>;
  toggle: (k: MergedKey) => void;
  renderMarkdown: boolean;
  setRenderMarkdown: (v: boolean) => void;
  renderTex: boolean;
  setRenderTex: (v: boolean) => void;
}) {
  const fixed: MergedKey[] = [
    "user",
    "assistant",
    "reasoning",
    "thinking",
    "image",
    "agent_activity",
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
      <div style={{ marginLeft: "auto", display: "flex", gap: 4 }}>
        <RenderToggle
          label="md"
          on={renderMarkdown}
          onClick={() => setRenderMarkdown(!renderMarkdown)}
          title={renderMarkdown ? "render as raw text" : "render as markdown"}
        />
        <RenderToggle
          label="tex"
          on={renderTex}
          onClick={() => setRenderTex(!renderTex)}
          title={renderTex ? "show TeX source" : "render TeX formulas"}
        />
      </div>
    </div>
  );
}

function RenderToggle({
  label,
  on,
  onClick,
  title,
}: {
  label: string;
  on: boolean;
  onClick: () => void;
  title: string;
}) {
  return (
    <PlainButton
      onClick={onClick}
      title={title}
      style={{
        background: on ? C.accent : "transparent",
        color: on ? C.text : C.textFaint,
        border: `1px solid ${on ? C.borderStrong : C.border}`,
        borderRadius: 10,
        padding: "1px 8px",
        fontSize: 10,
        textTransform: "uppercase",
        letterSpacing: 0.4,
        cursor: "pointer",
      }}
    >
      {label} {on ? "on" : "off"}
    </PlainButton>
  );
}
