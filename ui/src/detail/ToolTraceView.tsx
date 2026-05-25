import { useState } from "react";
import type { NodeDetail, ToolEvent } from "../api/tauri";
import { PlainButton } from "../components/Button";
import { Hint } from "../components/Hint";
import { C, MONO } from "../theme";

export function ToolTraceView({ detail }: { detail: NodeDetail }) {
  if (detail.tools.length === 0) {
    return <Hint>(no tool calls in this turn)</Hint>;
  }
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      {detail.tools.map((t, i) => (
        <ToolRow key={i} tool={t} />
      ))}
    </div>
  );
}

function ToolRow({ tool }: { tool: ToolEvent }) {
  const [open, setOpen] = useState(false);
  const statusColor =
    tool.status === "ok"
      ? C.ok
      : tool.status === "error"
        ? "#e08080"
        : C.compact.fg;
  return (
    <div
      style={{
        border: `1px solid ${C.border}`,
        borderRadius: 6,
        background: C.bgPanel,
        overflow: "hidden",
      }}
    >
      <PlainButton
        onClick={() => setOpen(!open)}
        style={{
          background: "transparent",
          color: C.text,
          border: "none",
          padding: "6px 10px",
          width: "100%",
          textAlign: "left",
          cursor: "pointer",
          fontSize: 12,
          display: "flex",
          alignItems: "center",
          gap: 8,
        }}
      >
        <span style={{ width: 10, color: C.textDim }}>{open ? "▾" : "▸"}</span>
        <span
          style={{
            background: statusColor + "33",
            color: statusColor,
            padding: "1px 6px",
            borderRadius: 8,
            fontSize: 10,
            textTransform: "uppercase",
            letterSpacing: 0.5,
          }}
        >
          {tool.status}
        </span>
        <span style={{ fontWeight: 600 }}>{tool.name || "(tool)"}</span>
        {tool.exit_code !== null && (
          <span style={{ color: C.textDim, fontSize: 11 }}>exit={tool.exit_code}</span>
        )}
        {tool.duration_ms !== null && (
          <span style={{ color: C.textDim, fontSize: 11 }}>{tool.duration_ms}ms</span>
        )}
        <span
          style={{
            marginLeft: "auto",
            color: C.textFaint,
            fontSize: 10,
            fontFamily: MONO,
          }}
        >
          {tool.call_id.slice(0, 10)}
        </span>
      </PlainButton>
      {open && (
        <div style={{ padding: "0 10px 10px" }}>
          <Field label="args" value={pretty(tool.args)} />
          <Field label="output" value={tool.output || "(empty)"} />
        </div>
      )}
    </div>
  );
}

function Field({ label, value }: { label: string; value: string }) {
  return (
    <div style={{ marginTop: 6 }}>
      <div
        style={{
          fontSize: 10,
          color: C.textDimmer,
          textTransform: "uppercase",
          letterSpacing: 0.5,
          marginBottom: 2,
        }}
      >
        {label}
      </div>
      <pre
        style={{
          margin: 0,
          fontSize: 11,
          lineHeight: 1.4,
          whiteSpace: "pre-wrap",
          wordBreak: "break-word",
          background: C.bgInput,
          padding: 6,
          borderRadius: 4,
          fontFamily: MONO,
          maxHeight: 260,
          overflow: "auto",
        }}
      >
        {value}
      </pre>
    </div>
  );
}

function pretty(v: unknown): string {
  try {
    return typeof v === "string" ? v : JSON.stringify(v, null, 2);
  } catch {
    return String(v);
  }
}
