import { useMemo, useState } from "react";
import { C, MONO } from "../../theme";
import { PreBlock } from "./MarkdownBlock";
import { RichTranscriptText } from "./RichTranscriptText";
import { ImageBits, ToolBits } from "./ToolBits";
import type { VisualizationContext } from "./VisualizationBlock";
import { DEFAULT_OPEN, keyMeta, type MergedEvent } from "./merge";
import { collectRenderBits, headerSuffix } from "./render-bits";

/// Collapsible card rendering a single merged conversation event (user turn,
/// assistant message, tool pair, image gallery, …). The header is always
/// visible; the body opens on click when there's content.
export function EventBlock({
  merged,
  renderMarkdown,
  renderTex,
  visualizationContext,
}: {
  merged: MergedEvent;
  renderMarkdown: boolean;
  renderTex: boolean;
  visualizationContext: VisualizationContext;
}) {
  const meta = keyMeta(merged.key);
  const bits = useMemo(() => collectRenderBits(merged), [merged]);
  const hasContent = !!(
    bits.markdownText ||
    bits.bodyText ||
    bits.toolBits ||
    (bits.imageBits && bits.imageBits.length > 0)
  );
  const [open, setOpen] = useState(DEFAULT_OPEN.has(merged.family));

  return (
    <section
      style={{
        background: meta.bg,
        borderLeft: `3px solid ${meta.color}`,
        borderRadius: 3,
        overflow: "hidden",
        flexShrink: 0,
      }}
    >
      <header
        onClick={hasContent ? () => setOpen(!open) : undefined}
        style={{
          // alignItems: center + lineHeight 1 + matching fontSize keeps the
          // LABEL pixel-stable when the inline summary appears/disappears.
          display: "flex",
          alignItems: "center",
          gap: 6,
          cursor: hasContent ? "pointer" : "default",
          padding: "0 8px",
          height: 22,
          lineHeight: 1,
          fontSize: 10,
          userSelect: "none",
        }}
      >
        <span
          style={{
            color: hasContent ? meta.color : C.textFaint,
            width: 12,
            fontSize: 13,
            textAlign: "center",
          }}
        >
          {hasContent ? (open ? "▾" : "▸") : "·"}
        </span>
        <span
          style={{
            color: meta.color,
            fontWeight: 700,
            letterSpacing: 0.5,
            textTransform: "uppercase",
            fontFamily: MONO,
          }}
        >
          {meta.label}
        </span>
        {bits.toolBits?.interrupted && (
          <span
            style={{
              background: C.compact.fg + "33",
              color: C.compact.fg,
              padding: "0 5px",
              borderRadius: 8,
              fontSize: 9,
              textTransform: "uppercase",
              letterSpacing: 0.4,
            }}
          >
            interrupted
          </span>
        )}
        {!open && hasContent && (
          <span
            style={{
              color: C.textDim,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              flex: 1,
              fontFamily: merged.family === "tool" ? MONO : undefined,
            }}
          >
            {headerSuffix(merged, bits)}
          </span>
        )}
      </header>
      {open && hasContent && (
        <div style={{ padding: "2px 8px 6px 18px" }}>
          {bits.markdownText && (
            <RichTranscriptText
              text={bits.markdownText}
              renderMarkdown={renderMarkdown}
              renderTex={renderTex}
              enableVisualizations={merged.family === "assistant"}
              visualizationContext={visualizationContext}
            />
          )}
          {bits.bodyText && !bits.markdownText && (
            <PreBlock text={bits.bodyText} mono />
          )}
          {bits.toolBits && <ToolBits bits={bits.toolBits} />}
          {bits.imageBits && bits.imageBits.length > 0 && (
            <ImageBits images={bits.imageBits} />
          )}
        </div>
      )}
    </section>
  );
}
