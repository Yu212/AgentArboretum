import { useQuery } from "@tanstack/react-query";
import { api } from "../api/tauri";
import { Hint } from "../components/Hint";
import { C, MONO } from "../theme";

export function RawView({ nodeId }: { nodeId: string }) {
  const q = useQuery({
    queryKey: ["raw", nodeId],
    queryFn: () => api.getRawSegment(nodeId),
  });
  if (q.isLoading) return <Hint>loading…</Hint>;
  if (q.error) return <Hint tone="error">error: {String(q.error)}</Hint>;
  return (
    <pre
      style={{
        margin: 0,
        fontSize: 11,
        lineHeight: 1.4,
        whiteSpace: "pre-wrap",
        wordBreak: "break-all",
        background: C.bgInput,
        padding: 8,
        borderRadius: 4,
        fontFamily: MONO,
        color: C.textMuted,
      }}
    >
      {q.data ?? ""}
    </pre>
  );
}
