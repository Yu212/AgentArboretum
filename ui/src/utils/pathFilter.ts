const UNSUPPORTED_GLOB = /[\[\]{}]/;

/** Keep frontend validation aligned with the intentionally small Rust glob. */
export function pathPatternError(pattern: string): string | null {
  if (UNSUPPORTED_GLOB.test(pattern)) return "only *, ** and ? wildcards are supported";
  return null;
}

export function compactPath(path: string, components = 2): string {
  const parts = path.split("/").filter(Boolean);
  if (parts.length <= components) return path;
  return `…/${parts.slice(-components).join("/")}`;
}
