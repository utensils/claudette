import { invoke } from "@tauri-apps/api/core";

export type ClaudeArtifactsMode = "prefer_documents" | "agent_chooses" | "artifacts_off";

export type DocumentsUnavailableReason = "platform" | "webview_hardening";

/** Everything Settings → Agents → Documents shows, in one read. */
export interface DocumentsSettings {
  /** The user's toggle. Read this, not availability, for the switch position. */
  enabled: boolean;
  /** False where documents cannot run; the toggle is then disabled. */
  available: boolean;
  unavailable_reason: DocumentsUnavailableReason | null;
  cdn_allowlist: string[];
  default_cdn_allowlist: string[];
  claude_artifacts_mode: ClaudeArtifactsMode;
}

export function getDocumentsSettings(): Promise<DocumentsSettings> {
  return invoke("documents_settings_get");
}

export function setDocumentsEnabled(enabled: boolean): Promise<void> {
  return invoke("documents_set_enabled", { enabled });
}

/** Validated in the core: an invalid host rejects the list and saves nothing.
 *  Resolves with the list as stored (trimmed, lowercased, deduplicated). */
export function setDocumentsCdnAllowlist(hosts: string[]): Promise<string[]> {
  return invoke("documents_set_cdn_allowlist", { hosts });
}

export function setDocumentsClaudeArtifactsMode(mode: ClaudeArtifactsMode): Promise<void> {
  return invoke("documents_set_claude_artifacts_mode", { mode });
}
