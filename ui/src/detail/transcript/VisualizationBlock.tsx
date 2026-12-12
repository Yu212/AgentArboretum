import { useQuery } from "@tanstack/react-query";
import { createPortal } from "react-dom";
import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../../api/tauri";
import { PlainButton } from "../../components/Button";
import { C, MONO } from "../../theme";
import type { VisualizationReference } from "./visualize";

export interface VisualizationContext {
  sessionId: string;
  nodeId: string;
}

export function VisualizationBlock({
  reference,
  context,
}: {
  reference: VisualizationReference;
  context: VisualizationContext;
}) {
  const [expanded, setExpanded] = useState(false);
  const query = useQuery({
    queryKey: ["visualization", reference.path],
    queryFn: () => api.getVisualization(reference.path),
    retry: false,
    refetchOnMount: "always",
  });
  const title = reference.title || fileName(reference.path) || "Visualization";
  const storageKey = `arboretum:visualize:${context.sessionId}:${context.nodeId}:${reference.path}`;

  return (
    <div
      style={{
        margin: "6px 0",
        border: `1px solid ${C.border}`,
        borderRadius: 5,
        background: C.bgInput,
        overflow: "hidden",
      }}
    >
      <div
        style={{
          height: 25,
          padding: "0 4px 0 8px",
          display: "flex",
          alignItems: "center",
          gap: 6,
          borderBottom: `1px solid ${C.border}`,
          color: C.textDim,
          fontFamily: MONO,
          fontSize: 10,
        }}
      >
        <span
          title={reference.path}
          style={{
            flex: 1,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {title}
        </span>
        {reference.mode === "wide" && (
          <span style={{ color: C.textDimmer, fontSize: 9 }}>WIDE</span>
        )}
        <HeaderButton
          title="Reload visualization"
          onClick={() => void query.refetch()}
        >
          ↻
        </HeaderButton>
        <HeaderButton title="Expand visualization" onClick={() => setExpanded(true)}>
          ⛶
        </HeaderButton>
      </div>

      {query.isLoading && <StatusLine>loading visualization…</StatusLine>}
      {query.error && (
        <StatusLine error>
          {errorText(query.error)}
        </StatusLine>
      )}
      {query.data && (
        <VisualizationFrame
          fragment={query.data.fragment}
          title={title}
          mode={reference.mode}
          storageKey={storageKey}
        />
      )}

      {expanded && query.data &&
        createPortal(
          <VisualizationDialog
            fragment={query.data.fragment}
            title={title}
            storageKey={storageKey}
            onClose={() => setExpanded(false)}
          />,
          document.body,
        )}
    </div>
  );
}

function VisualizationDialog({
  fragment,
  title,
  storageKey,
  onClose,
}: {
  fragment: string;
  title: string;
  storageKey: string;
  onClose: () => void;
}) {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose]);

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={title}
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 1000,
        padding: 28,
        boxSizing: "border-box",
        background: "rgba(4, 6, 10, 0.78)",
        display: "grid",
        placeItems: "center",
      }}
    >
      <div
        style={{
          width: "min(1024px, 100%)",
          height: "min(820px, 100%)",
          minHeight: 240,
          display: "flex",
          flexDirection: "column",
          background: C.bgPanel,
          border: `1px solid ${C.borderStrong}`,
          borderRadius: 7,
          boxShadow: "0 18px 60px rgba(0,0,0,.5)",
          overflow: "hidden",
        }}
      >
        <div
          style={{
            height: 34,
            flexShrink: 0,
            padding: "0 6px 0 12px",
            display: "flex",
            alignItems: "center",
            gap: 8,
            color: C.textMuted,
            borderBottom: `1px solid ${C.border}`,
            fontFamily: MONO,
            fontSize: 11,
          }}
        >
          <span style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis" }}>
            {title}
          </span>
          <HeaderButton title="Close visualization" onClick={onClose} large>
            ×
          </HeaderButton>
        </div>
        <div style={{ flex: 1, minHeight: 0, padding: 10 }}>
          <VisualizationFrame
            fragment={fragment}
            title={title}
            mode="wide"
            storageKey={storageKey}
            expanded
          />
        </div>
      </div>
    </div>
  );
}

function VisualizationFrame({
  fragment,
  title,
  mode,
  storageKey,
  expanded = false,
}: {
  fragment: string;
  title: string;
  mode: "regular" | "wide";
  storageKey: string;
  expanded?: boolean;
}) {
  const frameRef = useRef<HTMLIFrameElement>(null);
  const instanceRef = useRef(`viz-${randomToken()}`);
  const channelTokenRef = useRef(randomToken());
  const [contentHeight, setContentHeight] = useState(mode === "wide" ? 520 : 420);
  const initialState = useMemo(() => readSavedState(storageKey), [storageKey]);
  const srcDoc = useMemo(
    () =>
      buildVisualizationDocument(
        fragment,
        instanceRef.current,
        channelTokenRef.current,
        initialState,
      ),
    [fragment, initialState],
  );

  useEffect(() => {
    const receive = (event: MessageEvent) => {
      if (event.source !== frameRef.current?.contentWindow) return;
      const message = event.data;
      if (
        !message ||
        typeof message !== "object" ||
        message.source !== "agent-arboretum-visualize" ||
        message.instance !== instanceRef.current ||
        message.channelToken !== channelTokenRef.current
      ) {
        return;
      }
      if (message.type === "height" && Number.isFinite(message.height)) {
        setContentHeight(Math.max(120, Math.min(10_000, Math.ceil(message.height))));
      } else if (message.type === "state") {
        persistState(storageKey, message.state);
      } else if (message.type === "open-external" && typeof message.href === "string") {
        openExternal(message.href);
      }
    };
    window.addEventListener("message", receive);
    return () => window.removeEventListener("message", receive);
  }, [storageKey]);

  const maxInlineHeight = mode === "wide" ? 720 : 1600;
  return (
    <iframe
      ref={frameRef}
      title={title}
      srcDoc={srcDoc}
      sandbox="allow-scripts"
      referrerPolicy="no-referrer"
      style={{
        display: "block",
        width: "100%",
        height: expanded ? "100%" : Math.min(contentHeight, maxInlineHeight),
        minHeight: expanded ? 0 : 120,
        border: 0,
        background: C.bg,
      }}
    />
  );
}

function HeaderButton({
  title,
  onClick,
  children,
  large = false,
}: {
  title: string;
  onClick: () => void;
  children: React.ReactNode;
  large?: boolean;
}) {
  return (
    <PlainButton
      title={title}
      aria-label={title}
      onClick={onClick}
      style={{
        width: large ? 28 : 22,
        height: large ? 28 : 20,
        padding: 0,
        display: "grid",
        placeItems: "center",
        border: 0,
        borderRadius: 3,
        color: C.textDim,
        background: "transparent",
        cursor: "pointer",
        fontSize: large ? 19 : 13,
        lineHeight: 1,
      }}
    >
      {children}
    </PlainButton>
  );
}

function StatusLine({
  children,
  error = false,
}: {
  children: React.ReactNode;
  error?: boolean;
}) {
  return (
    <div
      style={{
        minHeight: 74,
        boxSizing: "border-box",
        padding: 12,
        display: "flex",
        alignItems: "center",
        color: error ? C.error : C.textDim,
        fontSize: 11,
        lineHeight: 1.4,
        wordBreak: "break-word",
      }}
    >
      {children}
    </div>
  );
}

function fileName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? "";
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function readSavedState(key: string): Record<string, unknown> | null {
  try {
    const raw = localStorage.getItem(key);
    if (!raw || new TextEncoder().encode(raw).length > 16 * 1024) return null;
    const value: unknown = JSON.parse(raw);
    return value && typeof value === "object" && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function persistState(key: string, value: unknown) {
  try {
    if (!value || typeof value !== "object" || Array.isArray(value)) return;
    const serialized = JSON.stringify(value);
    if (new TextEncoder().encode(serialized).length > 16 * 1024) return;
    localStorage.setItem(key, serialized);
  } catch {
    // A denied/full local store must not break the visualization itself.
  }
}

function openExternal(href: string) {
  try {
    const url = new URL(href);
    if (!["http:", "https:", "mailto:"].includes(url.protocol)) return;
    window.open(url.href, "_blank", "noopener,noreferrer");
  } catch {
    // Ignore malformed or relative destinations from a fragment.
  }
}

function randomToken(): string {
  if (typeof globalThis.crypto?.randomUUID === "function") {
    return globalThis.crypto.randomUUID();
  }
  const values = new Uint32Array(4);
  globalThis.crypto.getRandomValues(values);
  return Array.from(values, (value) => value.toString(16).padStart(8, "0")).join("");
}

export function buildVisualizationDocument(
  fragment: string,
  instance: string,
  channelToken: string,
  initialState: Record<string, unknown> | null,
): string {
  const config = JSON.stringify({ instance, channelToken, initialState })
    .replace(/</g, "\\u003c")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<meta http-equiv="Content-Security-Policy" content="${FRAME_CSP}">
<style>${VISUALIZATION_CSS}</style>
</head>
<body>
<script type="application/json" id="arboretum-visualize-config">${config}</script>
<script>${HOST_BRIDGE}</script>
${fragment}
<script>${HOST_RUNTIME}</script>
</body>
</html>`;
}

const RESOURCE_SOURCES = [
  "blob:",
  "data:",
  "https://cdnjs.cloudflare.com",
  "https://cdn.jsdelivr.net",
  "https://esm.sh",
  "https://fonts.bunny.net",
  "https://fonts.googleapis.com",
  "https://fonts.gstatic.com",
  "https://unpkg.com",
  "https://persistent.oaistatic.com/plugins/visualize/",
].join(" ");

const FRAME_CSP = [
  "default-src 'none'",
  `script-src 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' ${RESOURCE_SOURCES}`,
  `style-src 'unsafe-inline' ${RESOURCE_SOURCES}`,
  `img-src ${RESOURCE_SOURCES}`,
  `font-src ${RESOURCE_SOURCES}`,
  `media-src ${RESOURCE_SOURCES}`,
  "worker-src blob:",
  "connect-src blob: data:",
  "frame-src 'none'",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
].join("; ");

const VISUALIZATION_CSS = String.raw`
:root {
  color-scheme: dark;
  --font-size-base: 14px;
  --background: #0f1115; --foreground: #e6e6e6;
  --card: #161922; --card-foreground: #e6e6e6;
  --popover: #1a1f2c; --popover-foreground: #e6e6e6;
  --primary: #d9e2ff; --primary-foreground: #111522;
  --secondary: #242a38; --secondary-foreground: #e6e6e6;
  --muted: #202531; --muted-foreground: #9aa0ad;
  --accent: #2a3354; --accent-foreground: #e6e6e6;
  --destructive: #ff8a80; --border: #3a4050; --input: #343b4a; --ring: #8aabff;
  --blue: #77b7ff; --orange: #f2a65a; --green: #7ad28e; --red: #ff8178;
  --purple: #c39af4; --yellow: #e6c45a;
  --viz-series-1: #77b7ff; --viz-series-2: #f2a65a; --viz-series-3: #7ad28e;
  --viz-series-4: #c39af4; --viz-series-5: #e6c45a; --viz-series-6: #e980b7;
  font-family: Inter, ui-sans-serif, system-ui, sans-serif;
  font-size: var(--font-size-base);
  background: var(--background); color: var(--foreground);
}
* { box-sizing: border-box; }
html, body { margin: 0; min-width: 0; background: var(--background); color: var(--foreground); }
body { padding: 8px; line-height: 1.45; overflow-x: hidden; }
h1, h2, h3, p { margin: 0; }
h1, h2, h3 { font-weight: 500; }
button, input, select, textarea { font: inherit; }
button, a, input, select, textarea { outline-color: var(--ring); }
a { color: var(--blue); }
[hidden] { display: none !important; }
.card { padding: calc(var(--font-size-base) * .8); color: var(--card-foreground); background: var(--card); border-radius: 7px; }
.viz-grid { display: grid; grid-template-columns: repeat(auto-fit,minmax(min(100%,180px),1fr)); gap: calc(var(--font-size-base) * .65); }
.viz-row, .viz-controls { display: flex; align-items: center; flex-wrap: wrap; gap: calc(var(--font-size-base) * .5); }
.viz-controls { align-items: end; }
.viz-stat-value { font-size: calc(var(--font-size-base) * 1.6); font-weight: 500; }
.btn, .nav-link {
  appearance: none; border: 1px solid var(--border); border-radius: 6px;
  padding: .42em .72em; background: var(--secondary); color: var(--secondary-foreground);
  line-height: 1.2; user-select: none;
}
.btn:hover, .nav-link:hover { background: var(--accent); color: var(--accent-foreground); }
.btn[aria-pressed="true"], .btn.is-selected, .btn-primary,
.nav-link.active, .nav-link[aria-selected="true"] { background: var(--primary); color: var(--primary-foreground); border-color: var(--primary); }
.btn-ghost { border-color: transparent; background: transparent; }
.btn-block { width: 100%; }
.btn:disabled, .nav-link:disabled, [aria-disabled="true"] { opacity: .48; }
.nav { display: flex; flex-wrap: wrap; gap: calc(var(--font-size-base) * .35); }
.nav-justified > * { flex: 1; }
.progress { height: 8px; overflow: hidden; border-radius: 999px; background: var(--muted); }
.progress-bar { height: 100%; background: var(--viz-series-1); }
.viz-badge { display: inline-flex; padding: .15em .5em; border-radius: 999px; background: color-mix(in srgb,var(--viz-series-1) 20%,transparent); }
.viz-tile { width: 100%; min-height: 42px; }
.form-label { display: grid; gap: .28em; color: var(--muted-foreground); }
.form-control, .form-select {
  width: 100%; padding: .42em .55em; border: 1px solid var(--input); border-radius: 5px;
  color: var(--foreground); background: var(--background);
}
.form-range { width: 100%; }
.form-check { display: inline-flex; align-items: center; gap: .42em; }
.table-responsive { max-width: 100%; overflow-x: auto; }
.table { width: 100%; border-collapse: collapse; }
.table th, .table td { padding: .48em .55em; border-bottom: 1px solid var(--border); text-align: left; }
.table th { font-weight: 500; color: var(--muted-foreground); }
.table-sm th, .table-sm td { padding: .3em .4em; }
.text-small { font-size: max(11px,calc(var(--font-size-base) * .86)); }
.text-muted { color: var(--muted-foreground); }
.text-destructive { color: var(--destructive); }
.text-end { text-align: end !important; } .text-center { text-align: center !important; }
.text-nowrap { white-space: nowrap; } .tabular-nums { font-variant-numeric: tabular-nums; }
.cursor-interaction, button, summary { cursor: pointer; }
.sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0,0,0,0); white-space: nowrap; border: 0; }
.tooltip {
  position: fixed; z-index: 10000; max-width: min(280px,calc(100vw - 12px));
  padding: 5px 7px; border: 1px solid var(--border); border-radius: 5px;
  background: var(--popover); color: var(--popover-foreground); font-size: 12px;
  line-height: 1.3; pointer-events: none; box-shadow: 0 5px 18px rgba(0,0,0,.35);
}
code, pre { font-family: ui-monospace, monospace; }
svg, canvas, img { max-width: 100%; }
@media (max-width: 480px) {
  body { padding: 6px; }
  .viz-controls { align-items: stretch; }
}
`;

const HOST_BRIDGE = String.raw`
(() => {
  const configNode = document.getElementById('arboretum-visualize-config');
  const config = JSON.parse(configNode?.textContent || '{}');
  configNode?.remove();
  let state = config.initialState ?? null;
  const post = (type, payload) => parent.postMessage({
    source: 'agent-arboretum-visualize', instance: config.instance,
    channelToken: config.channelToken, type, ...payload
  }, '*');
  const normalizeState = (value) => {
    if (value == null || typeof value !== 'object' || Array.isArray(value)) {
      throw new TypeError('Widget state must be a JSON object');
    }
    const stored = { modelContent: null, privateContent: null, ...value };
    const serialized = JSON.stringify(stored, (_key, item) => {
      if (typeof item === 'undefined' || typeof item === 'function' || typeof item === 'symbol' ||
          (typeof item === 'number' && !Number.isFinite(item))) {
        throw new TypeError('Widget state must contain JSON values');
      }
      return item;
    });
    if (new TextEncoder().encode(serialized).length > 16 * 1024) {
      throw new TypeError('Widget state must be at most 16 KiB');
    }
    return JSON.parse(serialized);
  };
  const api = globalThis.openai && typeof globalThis.openai === 'object'
    ? globalThis.openai : {};
  api.widgetState = state;
  api.setWidgetState = async (next) => {
    const value = normalizeState(typeof next === 'function' ? next(state) : next);
    state = value;
    api.widgetState = value;
    globalThis.dispatchEvent(new CustomEvent('openai:set_globals', {
      detail: { globals: { widgetState: value } }
    }));
    post('state', { state: value });
  };
  api.openExternal = async ({ href } = {}) => {
    if (typeof href === 'string' && globalThis.navigator.userActivation?.isActive === true) {
      post('open-external', { href });
    }
  };
  api.sendFollowUpMessage = async () => {};
  Object.defineProperty(api, '__arboretumPostHeight', {
    value: (height) => post('height', { height }), enumerable: false
  });
  globalThis.openai = api;
  document.addEventListener('click', (event) => {
    const anchor = event.target?.closest?.('a[href]');
    if (!anchor) return;
    const href = anchor.getAttribute('href');
    if (!href || href.startsWith('#')) return;
    event.preventDefault();
    if (globalThis.navigator.userActivation?.isActive === true) {
      post('open-external', { href });
    }
  });
})();
`;

const HOST_RUNTIME = String.raw`
(() => {
  const postHeight = () => {
    const height = Math.max(document.body.scrollHeight, document.documentElement.scrollHeight,
      Math.ceil(document.body.getBoundingClientRect().height));
    globalThis.openai?.__arboretumPostHeight?.(height);
  };

  let resizeFrame = 0;
  const scheduleHeight = () => {
    cancelAnimationFrame(resizeFrame);
    resizeFrame = requestAnimationFrame(postHeight);
  };
  new ResizeObserver(scheduleHeight).observe(document.body);
  new MutationObserver(scheduleHeight).observe(document.body, { childList: true, subtree: true, attributes: true });
  addEventListener('load', scheduleHeight, { once: true });
  document.fonts?.ready?.then(scheduleHeight);
  scheduleHeight();

  const selectTab = (selected) => {
    const list = selected.closest('[role="tablist"]');
    if (!list) return;
    const panelId = selected.getAttribute('aria-controls');
    for (const tab of list.querySelectorAll('[role="tab"]')) {
      const active = tab === selected;
      tab.classList.toggle('active', active);
      tab.setAttribute('aria-selected', String(active));
      const id = tab.getAttribute('aria-controls');
      const panel = id && document.getElementById(id);
      if (panel) panel.hidden = id !== panelId;
    }
    scheduleHeight();
  };
  document.addEventListener('click', (event) => {
    const tab = event.target?.closest?.('[role="tablist"] [role="tab"]');
    if (tab && !tab.matches(':disabled,[aria-disabled="true"]')) selectTab(tab);
  });
  document.addEventListener('keydown', (event) => {
    const tab = event.target?.closest?.('[role="tablist"] [role="tab"]');
    if (!tab || !['ArrowLeft','ArrowRight','ArrowUp','ArrowDown','Home','End'].includes(event.key)) return;
    const tabs = [...tab.closest('[role="tablist"]').querySelectorAll('[role="tab"]')]
      .filter((item) => !item.matches(':disabled,[aria-disabled="true"]'));
    const current = tabs.indexOf(tab);
    let next = current;
    if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = tabs.length - 1;
    else if (event.key === 'ArrowRight' || event.key === 'ArrowDown') next = (current + 1) % tabs.length;
    else next = (current + tabs.length - 1) % tabs.length;
    event.preventDefault(); tabs[next].focus(); selectTab(tabs[next]);
  });

  let tooltip = null;
  const closeTooltip = () => { tooltip?.remove(); tooltip = null; };
  const openTooltip = (trigger) => {
    const text = trigger?.getAttribute?.('data-tooltip')?.trim();
    if (!text) return;
    closeTooltip();
    tooltip = document.createElement('div');
    tooltip.className = 'tooltip'; tooltip.setAttribute('role', 'tooltip'); tooltip.textContent = text;
    document.body.appendChild(tooltip);
    const rect = trigger.getBoundingClientRect();
    const tip = tooltip.getBoundingClientRect();
    const left = Math.max(6, Math.min(innerWidth - tip.width - 6, rect.left + rect.width / 2 - tip.width / 2));
    const top = Math.max(6, rect.top - tip.height - 6);
    tooltip.style.left = left + 'px'; tooltip.style.top = top + 'px';
  };
  document.addEventListener('pointerover', (event) => openTooltip(event.target?.closest?.('[data-tooltip]')));
  document.addEventListener('pointerout', (event) => {
    const trigger = event.target?.closest?.('[data-tooltip]');
    if (trigger && !trigger.contains(event.relatedTarget)) closeTooltip();
  });
  document.addEventListener('focusin', (event) => openTooltip(event.target?.closest?.('[data-tooltip]')));
  document.addEventListener('focusout', closeTooltip);
  document.addEventListener('keydown', (event) => { if (event.key === 'Escape') closeTooltip(); });

  const lucideScript = document.createElement('script');
  lucideScript.src = 'https://unpkg.com/lucide@1.17.0/dist/umd/lucide.js';
  lucideScript.async = true;
  lucideScript.addEventListener('load', () => globalThis.lucide?.createIcons({ attrs: { width: 16, height: 16 } }));
  document.head.appendChild(lucideScript);
})();
`;
