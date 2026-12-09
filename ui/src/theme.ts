/// Centralized color tokens. Keep raw hex codes out of components so a theme
/// swap is a one-file edit.
export const C = {
  bg: "#0f1115",
  bgPanel: "#161922",
  bgRaised: "#1a1f2c",
  bgInput: "#0f1115",
  border: "#2a2f3a",
  borderStrong: "#3a4a78",
  borderSubtle: "#1a1f2c",

  text: "#e6e6e6",
  textMuted: "#cbd1de",
  textDim: "#9aa0ad",
  textDimmer: "#7a8295",
  textFaint: "#6f7891",

  accent: "#2a3354",
  link: "#9ad1ff",
  error: "#ff8a80",

  codex: "#4a6cb8",
  claude: "#4a8a7a",
  agy: "#a46f3f",

  user: { fg: "#9ad1ff", bg: "#10202f", border: "#26405a" },
  assistant: { fg: "#bde0c4", bg: "#10231a", border: "#264035" },
  thinking: { fg: "#d0b8e8", bg: "#1d1730", border: "#3a2b58" },
  image: { fg: "#a3d4e0", bg: "#10222a", border: "#264036" },
  compact: { fg: "#c4a45a", bg: "#2a1f0e", border: "#564026" },
  tool: { fg: "#e6c45a", bg: "#26200f", border: "#403a1a" },
  agent: { fg: "#7ab7d2", bg: "#10232b", border: "#285064" },
  side: { fg: "#a45ac4", bg: "#2b1c3a", border: "#3a2b58" },
  rollback: { fg: "#c45a5a", bg: "#3a1c1c", border: "#56262a" },

  ok: "#7ad28e",
} as const;

export const MONO = "ui-monospace, monospace";

export function providerColor(p: string): string {
  if (p === "codex") return C.codex;
  if (p === "claude") return C.claude;
  return C.agy;
}
