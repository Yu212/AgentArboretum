import { C, MONO } from "../theme";

export interface ScanProgress {
  done: number;
  total: number;
  current: string;
}

export function ScanProgressBar({ progress }: { progress: ScanProgress }) {
  const pct = progress.total > 0 ? (progress.done / progress.total) * 100 : 0;
  const tail = progress.current.split("/").slice(-2).join("/");
  return (
    <div
      style={{
        flexShrink: 0,
        background: C.bg,
        borderBottom: `1px solid ${C.border}`,
        padding: "4px 12px",
        display: "flex",
        alignItems: "center",
        gap: 12,
        fontSize: 11,
        color: C.textDim,
      }}
    >
      <span>
        Indexing {progress.done}/{progress.total}
      </span>
      <div
        style={{
          flex: 1,
          height: 4,
          background: C.bgRaised,
          borderRadius: 2,
          overflow: "hidden",
        }}
      >
        <div
          style={{
            width: `${pct}%`,
            height: "100%",
            background: "#4a6cb8",
            transition: "width 0.2s",
          }}
        />
      </div>
      <span
        style={{
          maxWidth: 360,
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
          color: C.textFaint,
          fontFamily: MONO,
        }}
      >
        {tail}
      </span>
    </div>
  );
}
