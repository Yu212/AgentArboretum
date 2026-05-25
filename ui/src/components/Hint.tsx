import type { ReactNode } from "react";
import { C } from "../theme";

export function Hint({
  children,
  size = 12,
  tone = "dim",
}: {
  children: ReactNode;
  size?: number;
  tone?: "dim" | "error";
}) {
  return (
    <div
      style={{
        color: tone === "error" ? C.error : C.textDim,
        fontSize: size,
      }}
    >
      {children}
    </div>
  );
}
