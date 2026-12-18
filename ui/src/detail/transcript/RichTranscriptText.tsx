import { useMemo } from "react";
import { MarkdownBlock, PreBlock } from "./MarkdownBlock";
import { VisualizationBlock, type VisualizationContext } from "./VisualizationBlock";
import { splitVisualizationReferences } from "./visualize";

export function RichTranscriptText({
  text,
  renderMarkdown,
  renderTex,
  enableVisualizations,
  visualizationContext,
}: {
  text: string;
  renderMarkdown: boolean;
  renderTex: boolean;
  enableVisualizations: boolean;
  visualizationContext: VisualizationContext;
}) {
  const segments = useMemo(
    () =>
      enableVisualizations
        ? splitVisualizationReferences(text)
        : [{ kind: "text" as const, text }],
    [enableVisualizations, text],
  );

  return (
    <>
      {segments.map((segment, index) =>
        segment.kind === "visualization" ? (
          <VisualizationBlock
            key={`visualization:${index}:${segment.reference.path}`}
            reference={segment.reference}
            context={visualizationContext}
          />
        ) : renderMarkdown ? (
          <MarkdownBlock
            key={`text:${index}`}
            text={segment.text}
            renderTex={renderTex}
            nodeId={visualizationContext.nodeId}
          />
        ) : (
          <PreBlock key={`text:${index}`} text={segment.text} />
        ),
      )}
    </>
  );
}
