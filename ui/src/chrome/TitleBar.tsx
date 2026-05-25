import { getCurrentWindow } from "@tauri-apps/api/window";
import { PlainButton } from "../components/Button";
import { C } from "../theme";

export function TitleBar() {
  const win = getCurrentWindow();
  return (
    <div
      data-tauri-drag-region
      style={{
        height: 22,
        background: "#0b0d12",
        borderBottom: `1px solid ${C.borderSubtle}`,
        display: "flex",
        alignItems: "center",
        padding: "0 8px",
        fontSize: 11,
        color: C.textDimmer,
        userSelect: "none",
        flexShrink: 0,
      }}
    >
      <span data-tauri-drag-region style={{ pointerEvents: "none" }}>
        Agent Arboretum
      </span>
      <div style={{ marginLeft: "auto", display: "flex", gap: 2 }}>
        <WinBtn onClick={() => win.minimize()} title="minimize">
          —
        </WinBtn>
        <WinBtn onClick={() => win.toggleMaximize()} title="maximize">
          ☐
        </WinBtn>
        <WinBtn onClick={() => win.close()} hoverBg="#c45a5a" title="close">
          ×
        </WinBtn>
      </div>
    </div>
  );
}

function WinBtn({
  onClick,
  hoverBg,
  title,
  children,
}: {
  onClick: () => void;
  hoverBg?: string;
  title: string;
  children: React.ReactNode;
}) {
  return (
    <PlainButton
      onClick={onClick}
      title={title}
      onMouseEnter={(e) =>
        (e.currentTarget.style.background = hoverBg ?? C.border)
      }
      onMouseLeave={(e) => (e.currentTarget.style.background = "transparent")}
      style={{
        width: 22,
        height: 18,
        background: "transparent",
        color: C.textDim,
        border: "none",
        borderRadius: 2,
        cursor: "pointer",
        fontSize: 12,
        padding: 0,
        display: "grid",
        placeItems: "center",
      }}
    >
      {children}
    </PlainButton>
  );
}
