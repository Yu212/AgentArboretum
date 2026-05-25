import { C, MONO } from "../../theme";
import { PreBlock } from "./MarkdownBlock";

export interface ToolBitsData {
  name?: string;
  callId?: string;
  args?: unknown;
  output?: string;
  exit?: number | null;
  durationMs?: number | null;
  interrupted?: boolean;
}

export function ToolBits({ bits }: { bits: ToolBitsData }) {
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

export function ImageBits({ images }: { images: { dataUrl: string }[] }) {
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
          onClick={() => openInNewWindow(img.dataUrl)}
        />
      ))}
    </div>
  );
}

function openInNewWindow(dataUrl: string) {
  const w = window.open("", "_blank");
  if (!w) return;
  w.document.write(
    `<body style="margin:0;background:#000"><img src="${dataUrl}" style="max-width:100vw;max-height:100vh;display:block;margin:auto;"/></body>`,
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
