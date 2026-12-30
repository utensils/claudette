// Roles, mirroring `src/remote_access/mod.rs` (`Role`) and the method table
// in `src/remote_access/methods.rs` (`REMOTE_METHODS`).
//
// The host's `features` describe the host, not this phone: a Viewer phone
// on a desktop that serves `plan_approval` still can't approve a plan. A
// host that knows #1203 says the phone's role in the `capabilities` reply
// (`roleFromReply`), and the client gates on it at once. An older host
// doesn't, so the client learns the role from the host's refusal ("this
// device is a Viewer"; see `parseRoleRefusal`). Until then the role is
// `null` and nothing is hidden on role grounds; the first refusal teaches
// it. Either way the host checks every call; hiding is only a courtesy.

export type Role = "viewer" | "collaborator" | "approver" | "operator" | "owner";

/** Lowest first, as `Role::ALL`. */
export const ROLES: readonly Role[] = [
  "viewer",
  "collaborator",
  "approver",
  "operator",
  "owner",
];

export function parseRole(value: string): Role | null {
  const lower = value.trim().toLowerCase();
  return ROLES.find((r) => r === lower) ?? null;
}

export function roleAtLeast(role: Role, required: Role): boolean {
  return ROLES.indexOf(role) >= ROLES.indexOf(required);
}

/**
 * The lowest role that may call each method the typed client sends, copied
 * from `REMOTE_METHODS`. A method missing here is not role-gated by the
 * client (the host still checks).
 */
export const METHOD_ROLE: Readonly<Record<string, Role>> = {
  capabilities: "viewer",
  load_initial_data: "viewer",
  list_chat_sessions: "viewer",
  get_chat_session: "viewer",
  get_chat_snapshot: "viewer",
  load_chat_history: "viewer",
  load_diff_files: "viewer",
  load_file_diff: "viewer",
  load_commit_file_diff: "viewer",
  list_workspaces: "viewer",
  list_workspace_commits: "viewer",
  get_workspace_churn: "viewer",
  get_pr_status: "viewer",
  send_chat_message: "collaborator",
  submit_agent_answer: "collaborator",
  create_chat_session: "collaborator",
  submit_agent_approval: "approver",
  submit_plan_approval: "approver",
  stop_agent: "approver",
  create_workspace: "operator",
  archive_workspace: "operator",
  restore_workspace: "operator",
  create_pull_request: "operator",
  // Usage area (`src/model/capabilities/usage.rs`): account-wide spend and
  // limits are Owner only.
  list_models: "collaborator",
  send_chat_photos: "collaborator",
  get_usage_summary: "owner",
  get_plan_limits: "owner",
  // Factories (`src/model/capabilities/factories.rs`): read by anyone on the
  // whole machine; deciding spends money and merges code, so Owner only.
  factory_portfolio: "viewer",
  factory_get_overview: "viewer",
  factory_task_review_rounds: "viewer",
  factory_owner_action_complete: "owner",
  factory_review_loop_answer: "owner",
};

/** Whether `role` may call `method`. An unknown role allows everything. */
export function roleAllows(role: Role | null, method: string): boolean {
  if (role === null) return true;
  const required = METHOD_ROLE[method];
  return required === undefined || roleAtLeast(role, required);
}

export interface RoleRefusal {
  method: string;
  required: Role | null;
  actual: Role | null;
}

// `AccessDenied::RoleTooLow`'s text:
// "Forbidden: {method} needs the {Required} role; this device is a {Actual}".
// `RunningWithoutApproval` ends the same way, so `actual` is read from
// either.
const ROLE_TOO_LOW = /^Forbidden: (\S+) needs the (\w+) role; this device is an? (\w+)/;
const DEVICE_IS = /this device is an? (\w+)\s*$/;

export function parseRoleRefusal(message: string): RoleRefusal | null {
  const m = ROLE_TOO_LOW.exec(message);
  if (m) {
    return { method: m[1], required: parseRole(m[2]), actual: parseRole(m[3]) };
  }
  if (message.startsWith("Forbidden: ")) {
    const d = DEVICE_IS.exec(message);
    if (d) return { method: "", required: null, actual: parseRole(d[1]) };
  }
  return null;
}
