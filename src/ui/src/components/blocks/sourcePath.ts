/** `scheme://…`, `data:`, `file:` or `mailto:`. */
export function looksLikeUrl(text: string): boolean {
  const t = text.trim();
  return /^[a-z][a-z0-9+.-]*:\/\//i.test(t) || /^(?:data|file|mailto):/i.test(t);
}

/**
 * Why a table `source` path is refused, or null when it is a plain
 * workspace-relative path. Blocks read workspace files only: absolute paths,
 * `..` segments, home-relative paths and URLs are all errors, so a block can
 * never reach outside the worktree or the network.
 */
export function sourcePathProblem(path: string): string | null {
  const trimmed = path.trim();
  if (trimmed === "") return "is empty";
  if (trimmed.includes("\0")) return "contains an invalid character";
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed) || /^(?:data|file|mailto):/i.test(trimmed)) {
    return "is a URL; use a path inside the workspace";
  }
  const normalized = trimmed.replace(/\\/g, "/");
  if (
    normalized.startsWith("/") ||
    normalized.startsWith("~") ||
    /^[A-Za-z]:/.test(normalized)
  ) {
    return "is absolute; use a path relative to the workspace";
  }
  if (normalized.split("/").some((segment) => segment === "..")) {
    return "leaves the workspace (\"..\")";
  }
  return null;
}
