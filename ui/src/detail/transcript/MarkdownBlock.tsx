import { useEffect, useMemo, useRef, useState } from "react";
import ReactMarkdown, { defaultUrlTransform } from "react-markdown";
import rehypeKatex from "rehype-katex";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import { useQuery } from "@tanstack/react-query";
import { api } from "../../api/tauri";
import { C, MONO } from "../../theme";
import { ImageUnavailable, TranscriptImage } from "./TranscriptImage";

/// Markdown renderer styled to match the panel theme. Used for user /
/// assistant / compact-summary text blocks; falls back to `<PreBlock>` when
/// the global toggle is off.
export function MarkdownBlock({
  text,
  renderTex,
  nodeId,
}: {
  text: string;
  renderTex: boolean;
  nodeId: string;
}) {
  const source = renderTex ? normalizeTexDelimiters(text) : text;
  const components = useMemo(() => markdownComponents(nodeId), [nodeId]);
  return (
    <div
      className="math-render"
      style={{
        fontSize: 13,
        lineHeight: 1.55,
        color: C.text,
        wordBreak: "break-word",
      }}
    >
      <ReactMarkdown
        remarkPlugins={renderTex ? [remarkGfm, remarkMath] : [remarkGfm]}
        rehypePlugins={renderTex ? [rehypeKatex] : []}
        components={components}
        urlTransform={(url) =>
          url.startsWith("data:image/") ? url : defaultUrlTransform(url)
        }
      >
        {source}
      </ReactMarkdown>
    </div>
  );
}

/// remark-math understands dollar delimiters. Agent responses also commonly
/// use LaTeX's backslash-parenthesis / backslash-bracket forms, so translate
/// those outside fenced and inline code before handing the text to Markdown.
function normalizeTexDelimiters(text: string): string {
  let fence: { char: string; length: number } | null = null;
  return text
    .split("\n")
    .map((line) => {
      const marker = line.match(/^ {0,3}(`{3,}|~{3,})/);
      if (marker) {
        const run = marker[1];
        if (!fence) fence = { char: run[0], length: run.length };
        else if (run[0] === fence.char && run.length >= fence.length) fence = null;
        return line;
      }
      if (fence) return line;
      return normalizeInlineTexDelimiters(line);
    })
    .join("\n");
}

function normalizeInlineTexDelimiters(line: string): string {
  let out = "";
  let codeTicks = 0;
  for (let i = 0; i < line.length; ) {
    if (line[i] === "`") {
      let end = i + 1;
      while (line[end] === "`") end += 1;
      const run = end - i;
      if (codeTicks === 0) codeTicks = run;
      else if (codeTicks === run) codeTicks = 0;
      out += line.slice(i, end);
      i = end;
      continue;
    }
    const next = line[i + 1];
    if (
      codeTicks === 0 &&
      line[i] === "\\" &&
      line[i - 1] !== "\\" &&
      (next === "(" || next === ")" || next === "[" || next === "]")
    ) {
      out += next === "[" || next === "]" ? "$$" : "$";
      i += 2;
      continue;
    }
    out += line[i];
    i += 1;
  }
  return out;
}

export function PreBlock({ text, mono }: { text: string; mono?: boolean }) {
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

function markdownComponents(nodeId: string) {
  return {
    code(props: any) {
      const { className, children, ...rest } = props;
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
    a({ children, href }: any) {
      return <CopyMarkdownLink href={href}>{children}</CopyMarkdownLink>;
    },
    img({ src, alt }: any) {
      return <MarkdownImage nodeId={nodeId} source={src} alt={alt ?? ""} />;
    },
    p({ children }: any) {
      return <p style={{ margin: "2px 0" }}>{children}</p>;
    },
    ul({ children }: any) {
      return <ul style={{ margin: "2px 0 2px 18px", padding: 0 }}>{children}</ul>;
    },
    ol({ children }: any) {
      return <ol style={{ margin: "2px 0 2px 18px", padding: 0 }}>{children}</ol>;
    },
    blockquote({ children }: any) {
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
  };
}

function CopyMarkdownLink({
  href,
  children,
}: {
  href?: string;
  children: React.ReactNode;
}) {
  const [copied, setCopied] = useState(false);
  const resetTimer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (resetTimer.current !== null) window.clearTimeout(resetTimer.current);
    },
    [],
  );

  return (
    <a
      href={href}
      title={copied ? "Copied URL" : `Copy URL: ${href ?? ""}`}
      style={{ color: copied ? C.ok : C.link, cursor: "copy" }}
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        if (!href) return;
        void copyText(href).then(() => {
          setCopied(true);
          if (resetTimer.current !== null) window.clearTimeout(resetTimer.current);
          resetTimer.current = window.setTimeout(() => setCopied(false), 1200);
        });
      }}
    >
      {children}
    </a>
  );
}

async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return;
  } catch {
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    textarea.select();
    document.execCommand("copy");
    textarea.remove();
  }
}

function MarkdownImage({
  nodeId,
  source,
  alt,
}: {
  nodeId: string;
  source?: string;
  alt: string;
}) {
  const direct = !!source && isDirectImageSource(source);
  const query = useQuery({
    queryKey: ["transcript-image", nodeId, direct ? "direct" : source],
    queryFn: () => api.getTranscriptImage(nodeId, source!),
    enabled: !!source && !direct,
    retry: false,
    staleTime: Infinity,
  });

  if (!source) return <ImageUnavailable source="missing image source" />;
  if (!direct && query.isLoading) {
    return (
      <div style={{ margin: "4px 0", color: C.textDim, fontSize: 10 }}>
        loading image…
      </div>
    );
  }
  if (!direct && query.error) return <ImageUnavailable source={source} />;
  const src = direct ? source : query.data?.data_url;
  if (!src) return null;
  return (
    <span style={{ display: "block", margin: "6px 0" }}>
      <TranscriptImage src={src} alt={alt || source} maxWidth="100%" maxHeight={520} />
    </span>
  );
}

function isDirectImageSource(source: string) {
  return (
    source.startsWith("data:image/") ||
    source.startsWith("https://") ||
    source.startsWith("http://") ||
    source.startsWith("blob:")
  );
}
