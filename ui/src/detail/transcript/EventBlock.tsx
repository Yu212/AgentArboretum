import { useMemo, useState } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { C, MONO } from "../../theme";
import { DEFAULT_OPEN, keyMeta, type MergedEvent } from "./merge";

export function EventBlock({
  merged,
  renderMarkdown,
}: {
  merged: MergedEvent;
  renderMarkdown: boolean;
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
          {bits.markdownText &&
            (renderMarkdown ? (
              <MarkdownBlock text={bits.markdownText} />
            ) : (
              <PreBlock text={bits.markdownText} />
            ))}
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

interface RenderBits {
  markdownText?: string;
  bodyText?: string;
  toolBits?: {
    name?: string;
    callId?: string;
    args?: unknown;
    output?: string;
    exit?: number | null;
    durationMs?: number | null;
    interrupted?: boolean;
  };
  imageBits?: { dataUrl: string }[];
}

function collectRenderBits(merged: MergedEvent): RenderBits {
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

function headerSuffix(merged: MergedEvent, bits: RenderBits): string {
  if (merged.family === "tool" && bits.toolBits) {
    const { exit, durationMs, args } = bits.toolBits;
    const parts: string[] = [];
    const preview = argsPreview(args);
    if (preview) parts.push(preview);
    if (exit !== null && exit !== undefined) parts.push(`exit=${exit}`);
    if (durationMs !== null && durationMs !== undefined)
      parts.push(`${durationMs}ms`);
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

function MarkdownBlock({ text }: { text: string }) {
  return (
    <div
      style={{
        fontSize: 13,
        lineHeight: 1.55,
        color: C.text,
        wordBreak: "break-word",
      }}
    >
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          code(props) {
            const { className, children, ...rest } = props as any;
            const inline = !className?.startsWith("language-");
            if (inline) {
              return (
                <code
                  style={{
                    background: C.bgInput,
                    border: `1px solid ${C.border}`,
                    padding: "0 4px",
                    borderRadius: 3,
                    fontSize: 12,
                  }}
                  {...rest}
                >
                  {children}
                </code>
              );
            }
            return (
              <pre
                style={{
                  background: C.bgInput,
                  border: `1px solid ${C.border}`,
                  padding: 8,
                  borderRadius: 4,
                  margin: "6px 0",
                  fontSize: 12,
                  overflow: "auto",
                }}
              >
                <code {...rest}>{children}</code>
              </pre>
            );
          },
          a({ children, href }) {
            return (
              <a href={href} target="_blank" rel="noreferrer" style={{ color: C.link }}>
                {children}
              </a>
            );
          },
          p({ children }) {
            return <p style={{ margin: "2px 0" }}>{children}</p>;
          },
          ul({ children }) {
            return <ul style={{ margin: "2px 0 2px 18px", padding: 0 }}>{children}</ul>;
          },
          ol({ children }) {
            return <ol style={{ margin: "2px 0 2px 18px", padding: 0 }}>{children}</ol>;
          },
          blockquote({ children }) {
            return (
              <blockquote
                style={{
                  borderLeft: `3px solid ${C.border}`,
                  margin: "4px 0",
                  padding: "0 8px",
                  color: "#bcc2d0",
                }}
              >
                {children}
              </blockquote>
            );
          },
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
}

function PreBlock({ text, mono }: { text: string; mono?: boolean }) {
  return (
    <pre
      style={{
        margin: 0,
        fontSize: 12,
        lineHeight: 1.45,
        whiteSpace: "pre-wrap",
        wordBreak: "break-word",
        fontFamily: mono ? MONO : "inherit",
        color: C.textMuted,
      }}
    >
      {text}
    </pre>
  );
}

function ToolBits({ bits }: { bits: NonNullable<RenderBits["toolBits"]> }) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
      {bits.args !== undefined && bits.args !== null && <ArgsTable args={bits.args} />}
      {bits.output && (
        <KvBlock label="output">
          <pre
            style={{
              margin: 0,
              fontSize: 11,
              lineHeight: 1.4,
              whiteSpace: "pre-wrap",
              wordBreak: "break-word",
              fontFamily: MONO,
              background: C.bgInput,
              padding: 6,
              borderRadius: 4,
              maxHeight: 280,
              overflow: "auto",
              color: C.textMuted,
            }}
          >
            {bits.output}
          </pre>
        </KvBlock>
      )}
      {bits.callId && (
        <div style={{ fontSize: 10, color: C.textFaint, fontFamily: MONO }}>
          call_id: {bits.callId}
        </div>
      )}
    </div>
  );
}

function ArgsTable({ args }: { args: unknown }) {
  if (typeof args === "string") {
    return (
      <KvBlock label="args">
        <PreBlock text={args} mono />
      </KvBlock>
    );
  }
  if (!args || typeof args !== "object" || Array.isArray(args)) {
    return (
      <KvBlock label="args">
        <PreBlock text={JSON.stringify(args, null, 2)} mono />
      </KvBlock>
    );
  }
  const entries = Object.entries(args as Record<string, unknown>);
  if (entries.length === 0) return null;
  return (
    <div>
      <div style={miniLabel}>args</div>
      <div
        style={{
          display: "grid",
          gridTemplateColumns: "max-content 1fr",
          gap: "2px 8px",
          background: C.bgInput,
          padding: 6,
          borderRadius: 4,
          fontSize: 11,
        }}
      >
        {entries.map(([k, v]) => (
          <ArgRow key={k} name={k} value={v} />
        ))}
      </div>
    </div>
  );
}

function ArgRow({ name, value }: { name: string; value: unknown }) {
  const isStr = typeof value === "string";
  const display = isStr
    ? (value as string)
    : JSON.stringify(value, null, value && typeof value === "object" ? 2 : 0);
  return (
    <>
      <div style={{ color: C.textDim, fontFamily: MONO }}>{name}</div>
      <pre
        style={{
          margin: 0,
          whiteSpace: "pre-wrap",
          wordBreak: "break-word",
          fontFamily: MONO,
          color: C.textMuted,
          maxHeight: 200,
          overflow: "auto",
        }}
      >
        {display}
      </pre>
    </>
  );
}

function ImageBits({ images }: { images: { dataUrl: string }[] }) {
  return (
    <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
      {images.map((img, i) => (
        <img
          key={i}
          src={img.dataUrl}
          alt=""
          style={{
            maxWidth: 200,
            maxHeight: 200,
            objectFit: "contain",
            background: C.bgInput,
            border: `1px solid ${C.border}`,
            borderRadius: 4,
            cursor: "pointer",
          }}
          onClick={() => {
            const w = window.open("", "_blank");
            if (w) {
              w.document.write(
                `<body style="margin:0;background:#000"><img src="${img.dataUrl}" style="max-width:100vw;max-height:100vh;display:block;margin:auto;"/></body>`,
              );
            }
          }}
        />
      ))}
    </div>
  );
}

function KvBlock({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div>
      <div style={miniLabel}>{label}</div>
      {children}
    </div>
  );
}

const miniLabel: React.CSSProperties = {
  fontSize: 10,
  color: C.textDimmer,
  textTransform: "uppercase",
  letterSpacing: 0.5,
  marginBottom: 2,
  fontFamily: MONO,
};
