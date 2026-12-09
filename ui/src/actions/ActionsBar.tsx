import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { api, type Provider } from "../api/tauri";
import { Button } from "../components/Button";
import { Hint } from "../components/Hint";
import { C, MONO } from "../theme";

interface Props {
  provider: Provider;
  sessionId: string;
  cwd: string | null;
  jsonlPath: string;
  /// When set, handoff/Copy operations use this node id; otherwise they apply
  /// to the whole session. Also forwarded to spawn so Fork can auto-rewind
  /// the new tab back to this node.
  nodeId?: string;
  /// True when the focused turn is the session's live tip — Resume needs
  /// this since the CLI's resume always lands on the tip. Fork doesn't:
  /// we drive an auto-rewind for non-tip nodes.
  allowResume: boolean;
}

export function ActionsBar(props: Props) {
  const wez = useQuery({
    queryKey: ["wezterm"],
    queryFn: () => api.checkWezterm(),
    staleTime: Infinity,
  });
  const cwdExists = !!props.cwd;
  const wezOk = wez.data?.available ?? false;
  const canSpawn = cwdExists && wezOk;
  const canFork = props.provider !== "agy";
  const tooltip = !cwdExists
    ? "cwd missing on disk"
    : !wezOk
      ? "wezterm not found on PATH"
      : undefined;

  const [busy, setBusy] = useState<"resume" | "fork" | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [showHandoff, setShowHandoff] = useState(false);

  const spawn = async (kind: "resume" | "fork") => {
    setBusy(kind);
    setStatus(null);
    try {
      const r = await api.spawnSession({
        provider: props.provider,
        kind,
        sessionId: props.sessionId,
        cwd: props.cwd,
        // Only Fork uses the node anchor: the backend synthesises a fork
        // file truncated at that node. Resume always lands on the live tip,
        // so passing a non-tip nodeId would be a lie.
        nodeId: kind === "fork" ? props.nodeId : undefined,
      });
      if (!r.ok) {
        setStatus(`failed: ${r.stderr_tail}`);
      } else if (r.forked_session_id) {
        setStatus(`fork → new session ${r.forked_session_id.slice(0, 8)}…`);
      } else {
        setStatus(`${kind} → new wezterm tab`);
      }
    } catch (e) {
      setStatus(`error: ${e}`);
    } finally {
      setBusy(null);
    }
  };

  const copyPath = async () => {
    try {
      await navigator.clipboard.writeText(props.jsonlPath);
      setStatus("path copied");
    } catch {
      setStatus("copy failed");
    }
  };

  return (
    <div
      style={{
        background: C.bgPanel,
        border: `1px solid ${C.border}`,
        borderRadius: 6,
        padding: 8,
        display: "flex",
        flexDirection: "column",
        gap: 6,
      }}
    >
      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
        {props.allowResume && (
          <Button
            onClick={() => spawn("resume")}
            disabled={!canSpawn || !!busy}
            title={tooltip}
          >
            {busy === "resume" ? "…" : "Resume"}
          </Button>
        )}
        {canFork && (
          <Button
            onClick={() => spawn("fork")}
            disabled={!canSpawn || !!busy}
            title={tooltip}
          >
            {busy === "fork" ? "…" : "Fork from here"}
          </Button>
        )}
        <Button onClick={copyPath}>Copy log path</Button>
        <Button onClick={() => setShowHandoff((v) => !v)}>
          Handoff {showHandoff ? "▾" : "▸"}
        </Button>
      </div>
      {status && (
        <div style={{ fontSize: 11, color: C.textDim }}>{status}</div>
      )}
      {showHandoff && (
        <HandoffBlock
          provider={props.provider}
          targetKind={props.nodeId ? "node" : "session"}
          targetId={props.nodeId ?? props.sessionId}
        />
      )}
    </div>
  );
}

function HandoffBlock(props: {
  provider: Provider;
  targetKind: "session" | "node";
  targetId: string;
}) {
  const peer: Provider = props.provider === "codex" ? "claude" : "codex";
  const q = useQuery({
    queryKey: ["handoff", props.targetKind, props.targetId, peer],
    queryFn: () =>
      api.getHandoff({
        targetKind: props.targetKind,
        targetId: props.targetId,
        peer,
      }),
  });
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    if (!q.data) return;
    try {
      await navigator.clipboard.writeText(q.data.markdown);
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    } catch {
      setCopied(false);
    }
  };
  if (q.isLoading) return <Hint size={11}>building…</Hint>;
  if (q.error) return <Hint size={11}>error: {String(q.error)}</Hint>;
  if (!q.data) return null;
  return (
    <div
      style={{
        background: C.bgInput,
        border: `1px solid ${C.border}`,
        borderRadius: 4,
        padding: 8,
        display: "flex",
        flexDirection: "column",
        gap: 6,
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
        <span style={{ fontSize: 10, color: C.textDimmer, letterSpacing: 0.5 }}>
          PEER: {q.data.peer_provider.toUpperCase()}
        </span>
        <Button
          onClick={copy}
          style={{
            marginLeft: "auto",
            background: copied ? "#2c4036" : "#22293a",
            color: C.textMuted,
            border: `1px solid ${C.border}`,
            padding: "2px 8px",
            fontSize: 11,
          }}
        >
          {copied ? "copied!" : "Copy markdown"}
        </Button>
      </div>
      <pre
        style={{
          margin: 0,
          fontSize: 11,
          lineHeight: 1.4,
          whiteSpace: "pre-wrap",
          wordBreak: "break-word",
          maxHeight: 240,
          overflow: "auto",
          color: C.textMuted,
          fontFamily: MONO,
        }}
      >
        {q.data.markdown}
      </pre>
    </div>
  );
}
