import type { CSSProperties, MouseEvent, ReactNode } from "react";
import { C } from "../theme";

/// All buttons in this app are activate-only — they never want keyboard focus
/// or a focus ring. The shared base sets `tabIndex={-1}` and a default
/// `outline: none`; the global `mousedown` preventDefault in `main.tsx` keeps
/// click from focusing them either.
interface BaseProps {
  onClick: () => void;
  disabled?: boolean;
  title?: string;
  style?: CSSProperties;
  children: ReactNode;
}

export function Button({ onClick, disabled, title, style, children }: BaseProps) {
  return (
    <button
      tabIndex={-1}
      onClick={onClick}
      disabled={disabled}
      title={title}
      style={{
        background: disabled ? C.bgRaised : C.accent,
        color: disabled ? C.textFaint : C.text,
        border: `1px solid ${disabled ? C.border : C.borderStrong}`,
        borderRadius: 4,
        padding: "4px 10px",
        fontSize: 12,
        cursor: disabled ? "not-allowed" : "pointer",
        outline: "none",
        ...style,
      }}
    >
      {children}
    </button>
  );
}

interface ChipProps extends BaseProps {
  active?: boolean;
}

/// A small pill-style toggle used by filter bars.
export function Chip({ active, onClick, disabled, title, style, children }: ChipProps) {
  return (
    <button
      tabIndex={-1}
      onClick={onClick}
      disabled={disabled}
      title={title}
      style={{
        background: active ? C.accent : C.bgRaised,
        color: active ? C.text : C.textDim,
        border: `1px solid ${active ? C.borderStrong : C.border}`,
        borderRadius: 4,
        padding: "2px 8px",
        cursor: "pointer",
        fontSize: 12,
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        gap: 4,
        lineHeight: 1.4,
        outline: "none",
        ...style,
      }}
    >
      {children}
    </button>
  );
}

/// Bare button with no default chrome — pass `style` to fully control look.
/// Still tabIndex={-1} and outline: none so it never shows focus.
export function PlainButton({
  onClick,
  disabled,
  title,
  style,
  children,
  onMouseEnter,
  onMouseLeave,
}: BaseProps & {
  onMouseEnter?: (e: MouseEvent<HTMLButtonElement>) => void;
  onMouseLeave?: (e: MouseEvent<HTMLButtonElement>) => void;
}) {
  return (
    <button
      tabIndex={-1}
      onClick={onClick}
      disabled={disabled}
      title={title}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
      style={{ outline: "none", ...style }}
    >
      {children}
    </button>
  );
}
