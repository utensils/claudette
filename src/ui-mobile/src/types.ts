// Shared TS types mirroring the Rust-side serde shapes. Kept narrow —
// only the fields the mobile UI actually renders.

export interface SavedConnection {
  id: string;
  name: string;
  host: string;
  port: number;
  session_token: string;
  fingerprint: string;
  created_at: string;
}

// What the post-connect screens need from a connection: a direct pairing
// (`SavedConnection`) and a relayed session both provide it.
export interface ActiveConnection {
  id: string;
  name: string;
}

// ---------- Relay (#1122) ----------

export interface RelayStatus {
  supported: boolean;
  unsupported_reason: string | null;
  relay_url: string | null;
  // Enrolled and turned on.
  enrolled: boolean;
  // Enrolled but turned off on this phone.
  turned_off: boolean;
  // The enrolment no longer works, and why (key gone, removed from the
  // account, refused by the relay). Remove the relay and add it again.
  removed: string | null;
  // Where this build keeps the relay key, e.g. "the iOS Keychain".
  store_name: string | null;
}

// Whether this phone's secret store can be read (Android can lose the key
// that encrypts it). `lost`: nothing saved can be read again, and
// `secret_storage_reset` clears it so the user can pair and sign in again.
// `unavailable`: it did not open this time and may still be fine; the user
// can have it cleared all the same, after a warning.
export type SecretStorageStatus =
  | { state: "ready" }
  | { state: "lost"; machines: string[]; relay_url: string | null }
  | { state: "unavailable"; reason: "reopen" | "no_answer" };

export interface EnrolStarted {
  relay_url: string;
  device_fingerprint: string;
  expires_in: number;
}

export type EnrolProgress =
  | { state: "pending" }
  | { state: "denied" }
  | { state: "confirm_account"; account_fingerprint: string }
  | { state: "enrolled" }
  // Transient (network, rate limit): keep polling.
  | { state: "retrying"; message: string }
  // The flow ended; start again.
  | { state: "failed"; message: string };

export interface SignInStarted {
  browser_url: string;
  user_code: string;
  expires_in: number;
  interval: number;
}

export type SignInProgress =
  | { state: "pending" }
  | { state: "denied" }
  | ({ state: "enrolling" } & EnrolStarted)
  | { state: "retrying"; message: string }
  | { state: "failed"; message: string };

export interface RelayDevice {
  device_id: string;
  name: string;
  kind: "desktop" | "mobile" | "server";
  fingerprint: string;
  is_self: boolean;
  online: { connectable: boolean; app_version: string | null } | null;
}

export type ScanKind = "pairing" | "relay_enrolment" | "unknown";

export interface PairResult {
  connection: SavedConnection;
}

export interface VersionInfo {
  version: string;
  commit: string | null;
}

// ---------- Server-side wire types ----------
// These are the structurally-minimal subsets the mobile UI consumes
// of the desktop's full models in `src/model/`. Keeping them here
// (rather than re-exporting from the desktop `src/ui/`) avoids
// pulling the whole desktop types tree into the mobile bundle.

export interface Repository {
  id: string;
  name: string;
  path: string;
  base_branch?: string | null;
  default_remote?: string | null;
}

export type WorkspaceStatus = "Active" | "Archived" | "Stopped";

export interface Workspace {
  id: string;
  name: string;
  repository_id: string;
  branch_name: string;
  worktree_path?: string | null;
  status: WorkspaceStatus;
  created_at?: string;
  /** Set by the user: still active, but the host has stopped its background work. */
  sleeping?: boolean;
}

export interface InitialData {
  repositories: Repository[];
  workspaces: Workspace[];
  worktree_base_dir: string;
  /** Per repository id, the branch a new branch starts from, often with its remote ("origin/main"). */
  default_branches?: Record<string, string>;
}

export interface ChatSession {
  id: string;
  workspace_id: string;
  name?: string | null;
  archived: boolean;
  created_at: string;
}

export type ChatRole = "User" | "Assistant" | "System";

export interface ChatMessage {
  id: string;
  workspace_id: string;
  chat_session_id: string;
  role: ChatRole;
  content: string;
  thinking?: string | null;
  cost_usd?: number | null;
  duration_ms?: number | null;
  created_at: string;
  input_tokens?: number | null;
  output_tokens?: number | null;
}
