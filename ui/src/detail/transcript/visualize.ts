export interface VisualizationReference {
  path: string;
  mode: "regular" | "wide";
  title?: string;
}

export type RichTextSegment =
  | { kind: "text"; text: string }
  | { kind: "visualization"; reference: VisualizationReference };

const VISUALIZE_LINE = /^\s*\uE200visualize\uE202(\{.*\})\uE201\s*$/;

/// Split assistant prose around standalone visualize content references.
/// Markers in fenced code or malformed markers remain ordinary text.
export function splitVisualizationReferences(text: string): RichTextSegment[] {
  const segments: RichTextSegment[] = [];
  let buffered = "";
  let fence: { char: string; length: number } | null = null;
  const lines = text.match(/[^\n]*(?:\n|$)/g) ?? [text];

  const flushText = () => {
    if (!buffered) return;
    segments.push({ kind: "text", text: buffered });
    buffered = "";
  };

  for (const rawLine of lines) {
    if (!rawLine) continue;
    const line = rawLine.replace(/\n$/, "").replace(/\r$/, "");
    const fenceMatch = line.match(/^ {0,3}(`{3,}|~{3,})/);
    if (fenceMatch) {
      const run = fenceMatch[1];
      if (!fence) fence = { char: run[0], length: run.length };
      else if (run[0] === fence.char && run.length >= fence.length) fence = null;
      buffered += rawLine;
      continue;
    }

    if (!fence) {
      const marker = line.match(VISUALIZE_LINE);
      const reference = marker ? decodeVisualizationReference(marker[1]) : null;
      if (reference) {
        flushText();
        segments.push({ kind: "visualization", reference });
        continue;
      }
    }
    buffered += rawLine;
  }
  flushText();
  return segments;
}

function decodeVisualizationReference(json: string): VisualizationReference | null {
  try {
    const value: unknown = JSON.parse(json);
    if (!value || typeof value !== "object" || Array.isArray(value)) return null;
    const object = value as Record<string, unknown>;
    if (typeof object.path !== "string" || !object.path.trim()) return null;
    if (object.mode !== undefined && object.mode !== "wide") return null;
    if (object.title !== undefined && typeof object.title !== "string") return null;
    const title = typeof object.title === "string" ? object.title.trim() : "";
    return {
      path: object.path,
      mode: object.mode === "wide" ? "wide" : "regular",
      ...(title ? { title } : {}),
    };
  } catch {
    return null;
  }
}
