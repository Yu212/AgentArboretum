import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { C, MONO } from "../../theme";

/// Markdown renderer styled to match the panel theme. Used for user /
/// assistant / compact-summary text blocks; falls back to `<PreBlock>` when
/// the global toggle is off.
export function MarkdownBlock({ text }: { text: string }) {
  return (
    <div
      style={{
        fontSize: 13,
        lineHeight: 1.55,
        color: C.text,
        wordBreak: "break-word",
      }}
    >
      <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
        {text}
      </ReactMarkdown>
    </div>
  );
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

const components = {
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
    return (
      <a href={href} target="_blank" rel="noreferrer" style={{ color: C.link }}>
        {children}
      </a>
    );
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
