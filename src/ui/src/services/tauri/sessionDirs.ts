import { invoke } from "@tauri-apps/api/core";
import { viaSession } from "./remoteRouting";

export interface AddSessionDirResult {
  path: string;
  already_present: boolean;
  is_worktree_root: boolean;
  dirs: string[];
}

export interface RemoveSessionDirResult {
  removed: string | null;
  dirs: string[];
}

export function listSessionAdditionalDirs(
  sessionId: string,
): Promise<string[]> {
  return viaSession(sessionId, "list_session_additional_dirs", {}, () =>
    invoke<string[]>("list_session_additional_dirs", { sessionId }),
  );
}

export function addSessionAdditionalDir(
  sessionId: string,
  path: string,
): Promise<AddSessionDirResult> {
  return viaSession(sessionId, "add_session_additional_dir", { path }, () =>
    invoke<AddSessionDirResult>("add_session_additional_dir", {
      sessionId,
      path,
    }),
  );
}

export function removeSessionAdditionalDir(
  sessionId: string,
  path: string,
): Promise<RemoveSessionDirResult> {
  return viaSession(sessionId, "remove_session_additional_dir", { path }, () =>
    invoke<RemoveSessionDirResult>("remove_session_additional_dir", {
      sessionId,
      path,
    }),
  );
}

export function clearSessionAdditionalDirs(sessionId: string): Promise<number> {
  return viaSession(sessionId, "clear_session_additional_dirs", {}, () =>
    invoke<number>("clear_session_additional_dirs", { sessionId }),
  );
}
