import { useMemo } from "react";
import { useUi } from "../../state/store";
import { ALWAYS_OFF, type MergedKey } from "./merge";

/**
 * Transcript filters belong to the viewer, not an individual node. Keeping
 * explicit overrides in the UI store means arrowing to a neighboring node (or
 * opening a compressed chain) preserves choices such as hiding exec_command.
 */
export function useTranscriptFilters(counts: Map<MergedKey, number>) {
  const overrides = useUi((s) => s.transcriptFilterOverrides);
  const setFilterVisible = useUi((s) => s.setTranscriptFilterVisible);
  const renderMarkdown = useUi((s) => s.transcriptRenderMarkdown);
  const setRenderMarkdown = useUi((s) => s.setTranscriptRenderMarkdown);
  const renderTex = useUi((s) => s.transcriptRenderTex);
  const setRenderTex = useUi((s) => s.setTranscriptRenderTex);

  const visible = useMemo(() => {
    const next = new Set<MergedKey>();
    for (const key of counts.keys()) {
      if (overrides[key] ?? !ALWAYS_OFF.has(key)) next.add(key);
    }
    return next;
  }, [counts, overrides]);

  const toggle = (key: MergedKey) => {
    const currentlyVisible = overrides[key] ?? !ALWAYS_OFF.has(key);
    setFilterVisible(key, !currentlyVisible);
  };

  return {
    visible,
    toggle,
    renderMarkdown,
    setRenderMarkdown,
    renderTex,
    setRenderTex,
  };
}
