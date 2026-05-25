import type { MergedEvent } from "./merge";
import type { ToolBitsData } from "./ToolBits";

/// Decoded payload for an EventBlock — the part that's expensive to compute,
/// memoized once per merged event.
export interface RenderBits {
  markdownText?: string;
  bodyText?: string;
  toolBits?: ToolBitsData;
  imageBits?: { dataUrl: string }[];
}

/// Extract the renderable bits from a MergedEvent. The family decides which
/// shape we produce: tool pair, image gallery, markdown prose, or raw text.
export function collectRenderBits(merged: MergedEvent): RenderBits {
  if (merged.family === "tool") {
    const useEv = merged.events.find((e) => e.kind === "tool_use");
    const resEv = merged.events.find((e) => e.kind === "tool_result");
    return {
      toolBits: {
        name: useEv?.tool_name ?? merged.tool_name ?? undefined,
        callId: useEv?.tool_call_id ?? resEv?.tool_call_id ?? undefined,
        args: useEv?.tool_args ?? undefined,
        output: resEv?.tool_output ?? undefined,
        exit: resEv?.tool_exit ?? undefined,
        durationMs: resEv?.tool_duration_ms ?? undefined,
        interrupted: resEv?.tool_interrupted ?? false,
      },
    };
  }
  if (merged.family === "image") {
    const images = merged.events
      .map((e) => e.image_data_url)
      .filter((u): u is string => !!u)
      .map((dataUrl) => ({ dataUrl }));
    return { imageBits: images };
  }
  const text = merged.events
    .map((e) => e.text ?? "")
    .filter(Boolean)
    .join("\n");
  if (!text) return {};
  if (
    merged.family === "user" ||
    merged.family === "assistant" ||
    merged.family === "compact_summary"
  ) {
    return { markdownText: text };
  }
  return { bodyText: text };
}

/// One-line preview shown in the collapsed header — varies by family so
/// tool calls show args/exit while text blocks show a snippet.
export function headerSuffix(merged: MergedEvent, bits: RenderBits): string {
  if (merged.family === "tool" && bits.toolBits) {
    const { exit, durationMs, args } = bits.toolBits;
    const parts: string[] = [];
    const preview = argsPreview(args);
    if (preview) parts.push(preview);
    if (exit !== null && exit !== undefined) parts.push(`exit=${exit}`);
    if (durationMs !== null && durationMs !== undefined) parts.push(`${durationMs}ms`);
    return parts.join(" · ");
  }
  if (merged.family === "image" && bits.imageBits) {
    return `${bits.imageBits.length} image${bits.imageBits.length === 1 ? "" : "s"}`;
  }
  const text = merged.events.find((e) => e.text)?.text ?? "";
  return text.replace(/\s+/g, " ").slice(0, 140);
}

function argsPreview(args: unknown): string | null {
  const MAX = 100;
  const clip = (s: string) =>
    (s.length > MAX ? s.slice(0, MAX) + "…" : s).replace(/\s+/g, " ");
  if (typeof args === "string") return clip(args);
  if (!args || typeof args !== "object" || Array.isArray(args)) return null;
  const rec = args as Record<string, unknown>;
  const preferred = ["command", "file_path", "filePath", "path", "query", "pattern", "url"];
  for (const k of preferred) {
    const v = rec[k];
    if (typeof v === "string" && v) return clip(v);
  }
  for (const v of Object.values(rec)) {
    if (typeof v === "string" && v) return clip(v);
  }
  return null;
}
