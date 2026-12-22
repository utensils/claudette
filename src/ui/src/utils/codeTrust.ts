import type { Workspace } from "../types";

/** `EnvSourceInfo.error` for a provider the untrusted-code gate skipped
 *  (`claudette::code_trust::SOURCE_BLOCKED`). */
export const CODE_BLOCKED = "code-blocked";

/**
 * Whether the workspace holds a stranger's code the user has not allowed, so
 * its scripts, env providers and agent config are off. The backend enforces
 * this; the UI only explains it and skips prompts for scripts that won't run.
 *
 * A missing field is a server from before the gate, which never blocks. Any
 * value other than `trusted` counts as untrusted, as in the backend.
 */
export function isCodeUntrusted(ws: Pick<Workspace, "code_trust">): boolean {
  return ws.code_trust != null && ws.code_trust !== "trusted";
}
