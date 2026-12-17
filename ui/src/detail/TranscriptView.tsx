import { useMemo } from "react";
import type { NodeDetail } from "../api/tauri";
import { Hint } from "../components/Hint";
import { EventBlock } from "./transcript/EventBlock";
import { FilterBar } from "./transcript/FilterBar";
import { type MergedKey, mergeToolPairs } from "./transcript/merge";
import { useTranscriptFilters } from "./transcript/useTranscriptFilters";

/// Single-node transcript view. The CompressedView (used for collapsed
/// chains) reuses the same merging + EventBlock primitives from
/// `transcript-parts`.
export function TranscriptView({ detail }: { detail: NodeDetail }) {
  const merged = useMemo(() => mergeToolPairs(detail.events), [detail.events]);
  const counts = useMemo(() => {
    const c = new Map<MergedKey, number>();
    for (const m of merged) c.set(m.key, (c.get(m.key) ?? 0) + 1);
    return c;
  }, [merged]);

  const {
    visible,
    toggle,
    renderMarkdown,
    setRenderMarkdown,
    renderTex,
    setRenderTex,
  } = useTranscriptFilters(counts);

  const filtered = merged.filter((m) => visible.has(m.key));

  if (detail.events.length === 0) {
    return <Hint>(no events in this turn)</Hint>;
  }
  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%", minHeight: 0 }}>
      <FilterBar
        counts={counts}
        visible={visible}
        toggle={toggle}
        renderMarkdown={renderMarkdown}
        setRenderMarkdown={setRenderMarkdown}
        renderTex={renderTex}
        setRenderTex={setRenderTex}
      />
      <div
        style={{
          flex: 1,
          minHeight: 0,
          overflow: "auto",
          display: "flex",
          flexDirection: "column",
          gap: 4,
          paddingTop: 6,
        }}
      >
        {filtered.length === 0 && <Hint>(all kinds filtered out)</Hint>}
        {filtered.map((m) => (
          <EventBlock
            key={m.id}
            merged={m}
            renderMarkdown={renderMarkdown}
            renderTex={renderTex}
            visualizationContext={{
              sessionId: detail.session_id,
              nodeId: detail.id,
            }}
          />
        ))}
      </div>
    </div>
  );
}
