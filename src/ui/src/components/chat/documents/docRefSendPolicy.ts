import type { SlashCommand } from "../../../services/tauri";
import { parseLeadingAddDir } from "../addDirCommand";
import { parseSlashInput, resolveNativeHandler } from "../nativeSlashCommands";

/**
 * Whether a composer send keeps the document pills back for the next
 * message instead of appending their blocks.
 *
 * Commands get no pills: the native dispatcher would read the blocks as the
 * command's arguments (`@add-dir` would take them as paths) and the pills
 * would be gone. It uses the dispatcher's own parsers, so only what the
 * dispatcher treats as a command counts: `/add-dir` or `@add-dir`, or a
 * `/token` that is a native command or one in the workspace's command list.
 * A prompt that merely starts with a path (`/Users/me/a.ts why…`) is a
 * prompt and takes its pills.
 */
export function holdsDocRefsBack(
  input: string,
  mode: "prompt" | "shell",
  commands: readonly SlashCommand[],
): boolean {
  if (mode === "shell") return true;
  if (parseLeadingAddDir(input)) return true;
  const slash = parseSlashInput(input);
  if (!slash) return false;
  if (resolveNativeHandler(slash.token)) return true;
  const token = slash.token.toLowerCase();
  return commands.some(
    (c) =>
      c.name.toLowerCase() === token ||
      (c.aliases ?? []).some((a) => a.toLowerCase() === token),
  );
}
