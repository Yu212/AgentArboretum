import { useQueries } from "@tanstack/react-query";
import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, type NodeDetail } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { C, MONO } from "../theme";
import { useUi } from "../state/store";
import { EventBlock } from "./transcript/EventBlock";
import { FilterBar } from "./transcript/FilterBar";
import {
  type MergedEvent,
  type MergedKey,
  mergeToolPairs,
} from "./transcript/merge";
import { useTranscriptFilters } from "./transcript/useTranscriptFilters";

/// Right-pane view for a compressed-chain placeholder. Fetches every hidden
/// node in parallel and presents them as one continuous transcript using
/// the same EventBlock primitives as the single-node TranscriptView. A
/// section-index strip above the list lets the user jump directly to any
/// node's boundary.
export function CompressedView({ nodeIds }: { nodeIds: string[] }) {
  const focusNode = useUi((s) => s.focusNode);
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);

  const queryOptions = useMemo(
    () =>
      nodeIds.map((id) => ({
        queryKey: ["node", id],
        queryFn: () => api.getNode(id),
      })),
    [nodeIds],
  );
  const combineQueries = useCallback(
    (
      results: Array<{
        isLoading: boolean;
        error: Error | null;
        data: NodeDetail | undefined;
      }>,
    ) => ({
      loading: results.some((q) => q.isLoading),
      errored: results.find((q) => q.error)?.error ?? null,
      details: results.map((q) => q.data).filter((d): d is NodeDetail => !!d),
    }),
    [],
  );
  const { loading, errored, details } = useQueries({
    queries: queryOptions,
    combine: combineQueries,
  });

  const groups = useMemo(
    () =>
      loading || errored
        ? []
        : details.map((d) => ({
            detail: d,
            merged: mergeToolPairs(d.events, `${d.id}:`),
          })),
    [details, loading, errored],
  );

  const counts = useMemo(() => {
    const c = new Map<MergedKey, number>();
    for (const g of groups) {
      for (const m of g.merged) c.set(m.key, (c.get(m.key) ?? 0) + 1);
    }
    return c;
  }, [groups]);

  const {
    visible,
    toggle,
    renderMarkdown,
    setRenderMarkdown,
    renderTex,
    setRenderTex,
  } = useTranscriptFilters(counts);

  // Refs per section so the index strip can scroll-to-section.
  const scrollRef = useRef<HTMLDivElement>(null);
  const sectionRefs = useRef<Map<string, HTMLElement>>(new Map());
  const setSectionRef = (id: string, el: HTMLElement | null) => {
    if (el) sectionRefs.current.set(id, el);
    else sectionRefs.current.delete(id);
  };
  const jumpToSection = (id: string) => {
    const el = sectionRefs.current.get(id);
    if (el)
      el.scrollIntoView({ behavior: "smooth", block: "start" });
  };

  // Track which section's top has just crossed the scroll-area top so the
  // matching chip in the SECTIONS strip can light up — replaces the older
  // sticky-divider behavior.
  const [activeId, setActiveId] = useState<string | null>(null);
  useEffect(() => {
    const scrollEl = scrollRef.current;
    if (!scrollEl) return;
    const compute = () => {
      const scrollTop = scrollEl.getBoundingClientRect().top;
      let current: string | null = null;
      for (const [id, el] of sectionRefs.current.entries()) {
        if (el.getBoundingClientRect().top <= scrollTop + 16) current = id;
        else break;
      }
      setActiveId(current ?? details[0]?.id ?? null);
    };
    compute();
    scrollEl.addEventListener("scroll", compute, { passive: true });
    return () => scrollEl.removeEventListener("scroll", compute);
  }, [details]);

  if (loading) return <Hint>loading {nodeIds.length} nodes…</Hint>;
  if (errored) return <Hint tone="error">error: {String(errored)}</Hint>;
  if (details.length === 0) return <Hint>(no content)</Hint>;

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
      <SectionIndex details={details} onJump={jumpToSection} activeId={activeId} />
      <div
        ref={scrollRef}
        style={{
          flex: 1,
          minHeight: 0,
          overflow: "auto",
          display: "flex",
          flexDirection: "column",
          gap: 4,
        }}
      >
        {groups.map(({ detail, merged }, idx) => {
          const filtered = merged.filter((m: MergedEvent) => visible.has(m.key));
          return (
            <Fragment key={detail.id}>
              <SectionDivider
                detail={detail}
                refCallback={(el) => setSectionRef(detail.id, el)}
                showTop={idx > 0}
                onJumpToNode={() =>
                  selectedTreeId &&
                  focusNode(
                    selectedTreeId,
                    selectedSessionId ?? detail.session_id,
                    detail.id,
                  )
                }
              />
              {filtered.map((m: MergedEvent) => (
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
            </Fragment>
          );
        })}
      </div>
    </div>
  );
}

/// Compact strip listing every collapsed node's seq as a clickable chip.
/// Click → scroll the transcript area to that section. The chip matching
/// the section currently at the top of the scroll area is highlighted so
/// the strip doubles as a "you-are-here" indicator.
function SectionIndex({
  details,
  onJump,
  activeId,
}: {
  details: NodeDetail[];
  onJump: (id: string) => void;
  activeId: string | null;
}) {
  if (details.length <= 1) return null;
  return (
    <div
      style={{
        display: "flex",
        flexWrap: "wrap",
        gap: 3,
        padding: "4px 0",
        borderBottom: `1px solid ${C.borderSubtle}`,
        flexShrink: 0,
        alignItems: "center",
      }}
    >
      <span
        style={{
          fontSize: 9,
          color: C.textDimmer,
          letterSpacing: 0.5,
          textTransform: "uppercase",
          fontFamily: MONO,
          marginRight: 4,
        }}
      >
        sections
      </span>
      {details.map((d) => {
        const active = d.id === activeId;
        return (
          <PlainButton
            key={d.id}
            onClick={() => onJump(d.id)}
            title={d.title}
            style={{
              background: active ? C.accent : "transparent",
              color: active ? C.text : C.textDim,
              border: `1px solid ${active ? C.borderStrong : C.border}`,
              borderRadius: 8,
              padding: "0 6px",
              fontSize: 10,
              fontFamily: MONO,
              cursor: "pointer",
              lineHeight: 1.4,
            }}
          >
            #{d.seq}
          </PlainButton>
        );
      })}
    </div>
  );
}

/// Thin section boundary that scrolls with the content. The "you are here"
/// affordance lives in the SECTIONS chip strip above instead of a sticky
/// header.
function SectionDivider({
  detail,
  refCallback,
  showTop,
  onJumpToNode,
}: {
  detail: NodeDetail;
  refCallback: (el: HTMLElement | null) => void;
  showTop: boolean;
  onJumpToNode: () => void;
}) {
  return (
    <div
      ref={refCallback}
      style={{
        display: "flex",
        alignItems: "center",
        gap: 6,
        padding: "4px 0 4px",
        borderTop: showTop ? `1px solid ${C.border}` : "none",
        borderBottom: `1px solid ${C.borderSubtle}`,
        flexShrink: 0,
      }}
    >
      <span
        style={{
          fontSize: 10,
          fontFamily: MONO,
          color: C.textDim,
          background: C.bgPanel,
          border: `1px solid ${C.border}`,
          borderRadius: 8,
          padding: "0 6px",
          lineHeight: 1.4,
        }}
      >
        #{detail.seq}
      </span>
      <span style={{ flex: 1 }} />
      <PlainButton
        onClick={onJumpToNode}
        title="open this node in the graph"
        style={{
          background: C.bgPanel,
          color: C.textFaint,
          border: `1px solid ${C.border}`,
          borderRadius: 3,
          padding: "0 6px",
          fontSize: 10,
          fontFamily: MONO,
          cursor: "pointer",
        }}
      >
        jump →
      </PlainButton>
    </div>
  );
}
