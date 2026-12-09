import type { TranscriptEvent } from "../../api/tauri";
import { C } from "../../theme";

/// Filter key. `tool:<name>` keeps each tool toggleable separately; everything
/// else is a flat kind string matching `Family`.
export type MergedKey = string;
export type Family =
  | "user"
  | "assistant"
  | "reasoning"
  | "thinking"
  | "tool"
  | "agent_activity"
  | "image"
  | "compact_summary"
  | "system"
  | "other";

export const ALWAYS_OFF: Set<MergedKey> = new Set([
  "reasoning",
  "thinking",
  "system",
  "other",
]);

/// Families whose body is the meat of the conversation — start expanded
/// (still collapsible).
export const DEFAULT_OPEN: Set<Family> = new Set([
  "user",
  "assistant",
  "compact_summary",
  "image",
]);

export interface MergedEvent {
  id: string;
  key: MergedKey;
  family: Family;
  tool_name?: string;
  events: TranscriptEvent[];
}

/// Collapse `tool_use` + matching `tool_result` into a single merged entry so
/// the UI can render them as one expandable card.
export function mergeToolPairs(
  events: TranscriptEvent[],
  idPrefix = "",
): MergedEvent[] {
  const out: MergedEvent[] = [];
  const consumed = new Set<number>();
  for (let i = 0; i < events.length; i++) {
    if (consumed.has(i)) continue;
    const ev = events[i];
    if (ev.kind === "tool_use" && ev.tool_call_id) {
      let resIdx = -1;
      for (let j = i + 1; j < events.length; j++) {
        if (
          events[j].kind === "tool_result" &&
          events[j].tool_call_id === ev.tool_call_id
        ) {
          resIdx = j;
          break;
        }
      }
      const name = ev.tool_name ?? "unknown";
      const evs = resIdx !== -1 ? [ev, events[resIdx]] : [ev];
      if (resIdx !== -1) consumed.add(resIdx);
      out.push({
        id: `${idPrefix}tool:${ev.tool_call_id}:${i}`,
        key: `tool:${name}`,
        family: "tool",
        tool_name: name,
        events: evs,
      });
      continue;
    }
    if (ev.kind === "tool_result") {
      out.push({
        id: `${idPrefix}tool_result:${i}`,
        key: "tool:result-only",
        family: "tool",
        events: [ev],
      });
      continue;
    }
    out.push({
      id: `${idPrefix}${ev.kind}:${i}`,
      key: ev.kind,
      family: ev.kind as Family,
      events: [ev],
    });
  }
  return out;
}

/// Color / label theme per merged-event kind. Driven by the global theme
/// tokens so the filter chips and event blocks stay in sync.
export function keyMeta(key: MergedKey): {
  label: string;
  color: string;
  bg: string;
  border: string;
} {
  if (key.startsWith("tool:")) {
    return {
      label: key.slice(5),
      color: C.tool.fg,
      bg: C.tool.bg,
      border: C.tool.border,
    };
  }
  switch (key) {
    case "user":
      return { label: "USER", color: C.user.fg, bg: C.user.bg, border: C.user.border };
    case "assistant":
      return {
        label: "ASSISTANT",
        color: C.assistant.fg,
        bg: C.assistant.bg,
        border: C.assistant.border,
      };
    case "reasoning":
    case "thinking":
      return {
        label: key.toUpperCase(),
        color: C.thinking.fg,
        bg: C.thinking.bg,
        border: C.thinking.border,
      };
    case "image":
      return { label: "IMAGE", color: C.image.fg, bg: C.image.bg, border: C.image.border };
    case "compact_summary":
      return {
        label: "COMPACT",
        color: C.compact.fg,
        bg: C.compact.bg,
        border: C.compact.border,
      };
    case "system":
      return { label: "SYSTEM", color: C.textDimmer, bg: "#16191f", border: C.border };
    case "agent_activity":
      return {
        label: "AGENT",
        color: C.agent.fg,
        bg: C.agent.bg,
        border: C.agent.border,
      };
    default:
      return { label: key.toUpperCase(), color: C.textDim, bg: "#16191f", border: C.border };
  }
}
