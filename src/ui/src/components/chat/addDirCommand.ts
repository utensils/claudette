import i18n from "../../i18n";
import type {
  AddSessionDirResult,
  RemoveSessionDirResult,
} from "../../services/tauri/sessionDirs";

export const ADD_DIR_COMMAND_NAME = "add-dir";

export type ParsedAddDirArgs =
  | { kind: "pick_or_list" }
  | { kind: "list" }
  | { kind: "clear" }
  | { kind: "remove"; paths: string[] }
  | { kind: "add"; paths: string[] }
  | { kind: "usage_error" };

/**
 * Detect a standalone `/add-dir` or `@add-dir` invocation at the start of the
 * chat input. Returns the prefix and raw argument tail, or `null` if the input
 * is not an add-dir command.
 */
export function parseLeadingAddDir(
  input: string,
): { prefix: "/" | "@"; args: string } | null {
  const trimmed = input.trimStart();
  const match = trimmed.match(/^([/@])add-dir(?:\s+([\s\S]*))?$/i);
  if (!match) return null;
  const prefix = match[1] as "/" | "@";
  return { prefix, args: match[2] ?? "" };
}

/**
 * Split a command argument string into paths while preserving single-quoted,
 * double-quoted, and backslash-escaped spaces.
 */
export function splitShellPaths(raw: string): string[] {
  const tokens: string[] = [];
  let current = "";
  let quote: "'" | '"' | null = null;
  let escaping = false;

  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i];
    if (escaping) {
      current += ch;
      escaping = false;
      continue;
    }
    if (ch === "\\" && quote !== "'") {
      const next = raw[i + 1];
      if (next === " " || next === '"' || next === "'" || next === "\\") {
        escaping = true;
        continue;
      }
      current += ch;
      continue;
    }
    if (quote !== null) {
      if (ch === quote) {
        quote = null;
      } else {
        current += ch;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (/\s/.test(ch)) {
      if (current.length > 0) {
        tokens.push(current);
        current = "";
      }
      continue;
    }
    current += ch;
  }

  if (current.length > 0) {
    tokens.push(current);
  }
  return tokens;
}

/** Parse the argument tail of `/add-dir` or `@add-dir`. */
export function parseAddDirArgs(args: string): ParsedAddDirArgs {
  const tokens = splitShellPaths(args.trim());
  if (tokens.length === 0) {
    return { kind: "pick_or_list" };
  }
  const head = tokens[0].toLowerCase();
  if ((head === "list" || head === "ls") && tokens.length === 1) {
    return { kind: "list" };
  }
  if ((head === "clear" || head === "reset") && tokens.length === 1) {
    return { kind: "clear" };
  }
  if (head === "remove" || head === "rm" || head === "del") {
    const paths = tokens.slice(1);
    return paths.length > 0
      ? { kind: "remove", paths }
      : { kind: "usage_error" };
  }
  return { kind: "add", paths: tokens };
}

/**
 * Check whether an `@` mention query should surface the `@add-dir` action in
 * the mention picker. Matches non-empty queries that match `add-dir` (e.g.
 * `@add`, `@add-`, `@add-dir`, `@dir`).
 */
export function matchesAddDirMention(query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return false;
  return ADD_DIR_COMMAND_NAME.includes(q);
}

/**
 * Shorten an absolute directory path for compact composer chips while keeping
 * enough context to distinguish sibling repos (last two path segments).
 */
export function formatShortDirName(dirPath: string): string {
  const normalized = dirPath.replace(/[\\/]+$/, "");
  if (!normalized) return dirPath;
  const parts = normalized.split(/[\\/]/).filter(Boolean);
  if (parts.length <= 2) return normalized;
  return parts.slice(-2).join("/");
}

export interface AddDirExecutorDeps {
  sessionId: string | null;
  listDirs: (sessionId: string) => Promise<string[]>;
  addDir: (sessionId: string, path: string) => Promise<AddSessionDirResult>;
  removeDir: (
    sessionId: string,
    path: string,
  ) => Promise<RemoveSessionDirResult>;
  clearDirs: (sessionId: string) => Promise<number>;
  setSessionDirs: (sessionId: string, dirs: string[]) => void;
  addLocalMessage: (text: string) => void;
  /** Optional native OS directory picker; returns chosen paths or empty/null on cancel. */
  pickDirectories?: () => Promise<string[] | null>;
}

function formatDirListMessage(dirs: string[]): string {
  if (dirs.length === 0) {
    return i18n.t("chat:slash_add_dir_list_empty");
  }
  const lines = [
    i18n.t("chat:slash_add_dir_list_header"),
    ...dirs.map((d) => `- \`${d}\``),
  ];
  return lines.join("\n");
}

async function addPathsAndReport(
  sessionId: string,
  paths: string[],
  deps: AddDirExecutorDeps,
): Promise<void> {
  const lines: string[] = [];
  for (const rawPath of paths) {
    try {
      const res = await deps.addDir(sessionId, rawPath);
      deps.setSessionDirs(sessionId, res.dirs);
      if (res.is_worktree_root) {
        lines.push(
          i18n.t("chat:slash_add_dir_is_workspace", { path: res.path }),
        );
      } else if (res.already_present) {
        lines.push(i18n.t("chat:slash_add_dir_already", { path: res.path }));
      } else {
        lines.push(i18n.t("chat:slash_add_dir_added", { path: res.path }));
      }
    } catch (err) {
      lines.push(
        i18n.t("chat:slash_failed", {
          command: "/add-dir",
          error: String(err),
        }),
      );
    }
  }
  if (lines.length > 0) {
    deps.addLocalMessage(lines.join("\n"));
  }
}

export async function executeAddDirCommand(
  args: string,
  deps: AddDirExecutorDeps,
): Promise<void> {
  const { sessionId } = deps;
  if (!sessionId) {
    deps.addLocalMessage(i18n.t("chat:slash_add_dir_no_session"));
    return;
  }

  const parsed = parseAddDirArgs(args);

  if (parsed.kind === "usage_error") {
    deps.addLocalMessage(i18n.t("chat:slash_add_dir_usage"));
    return;
  }

  if (parsed.kind === "pick_or_list") {
    if (deps.pickDirectories) {
      try {
        const picked = await deps.pickDirectories();
        if (picked && picked.length > 0) {
          await addPathsAndReport(sessionId, picked, deps);
          return;
        }
      } catch (err) {
        deps.addLocalMessage(
          i18n.t("chat:slash_failed", {
            command: "/add-dir",
            error: String(err),
          }),
        );
        return;
      }
    }
    try {
      const dirs = await deps.listDirs(sessionId);
      deps.setSessionDirs(sessionId, dirs);
      deps.addLocalMessage(formatDirListMessage(dirs));
    } catch (err) {
      deps.addLocalMessage(
        i18n.t("chat:slash_failed", {
          command: "/add-dir",
          error: String(err),
        }),
      );
    }
    return;
  }

  if (parsed.kind === "list") {
    try {
      const dirs = await deps.listDirs(sessionId);
      deps.setSessionDirs(sessionId, dirs);
      deps.addLocalMessage(formatDirListMessage(dirs));
    } catch (err) {
      deps.addLocalMessage(
        i18n.t("chat:slash_failed", {
          command: "/add-dir",
          error: String(err),
        }),
      );
    }
    return;
  }

  if (parsed.kind === "clear") {
    try {
      const count = await deps.clearDirs(sessionId);
      deps.setSessionDirs(sessionId, []);
      if (count === 0) {
        deps.addLocalMessage(i18n.t("chat:slash_add_dir_none_to_clear"));
      } else {
        deps.addLocalMessage(i18n.t("chat:slash_add_dir_cleared", { count }));
      }
    } catch (err) {
      deps.addLocalMessage(
        i18n.t("chat:slash_failed", {
          command: "/add-dir",
          error: String(err),
        }),
      );
    }
    return;
  }

  if (parsed.kind === "remove") {
    const lines: string[] = [];
    for (const rawPath of parsed.paths) {
      try {
        const res = await deps.removeDir(sessionId, rawPath);
        deps.setSessionDirs(sessionId, res.dirs);
        if (res.removed) {
          lines.push(
            i18n.t("chat:slash_add_dir_removed", { path: res.removed }),
          );
        } else {
          lines.push(
            i18n.t("chat:slash_add_dir_not_found", { path: rawPath }),
          );
        }
      } catch (err) {
        lines.push(
          i18n.t("chat:slash_failed", {
            command: "/add-dir",
            error: String(err),
          }),
        );
      }
    }
    if (lines.length > 0) {
      deps.addLocalMessage(lines.join("\n"));
    }
    return;
  }

  await addPathsAndReport(sessionId, parsed.paths, deps);
}
