import { parseRole, type Role } from "./access";
import { asRecord, num, str, strings } from "./decode";

// The capability handshake, ported from `src/model/capabilities/mod.rs`.
// The client calls `capabilities` once per connection (and after every
// reconnect) and gates each feature on the reply's `features`.

/**
 * A relayed session's role changed (`ROLE_CHANGED_EVENT` in
 * `src/relay/session/mod.rs`); the client asks `capabilities` again.
 */
export const RELAY_ROLE_CHANGED_EVENT = "relay-role-changed";

/** The remote contract version this client knows (`REMOTE_PROTOCOL`). */
export const REMOTE_PROTOCOL = 1;

/** A legacy headless server's answer to `capabilities` (`LEGACY_UNKNOWN_METHOD`). */
export const LEGACY_UNKNOWN_METHOD = "Unknown method: capabilities";

/** The baseline feature strings (`feature::*` in Rust). */
export const FEATURE = {
  chat: "chat",
  planApproval: "plan_approval",
  agentQuestions: "agent_questions",
  permissionPrompts: "permission_prompts",
  diff: "diff",
  chatSnapshot: "chat_snapshot",
  restoreWorkspace: "restore_workspace",
} as const;

/**
 * What every v0.29-or-later host supports: what the client assumes of a
 * host that answers the legacy way. Frozen at these seven, as in Rust.
 */
export const BASELINE_FEATURES: readonly string[] = [
  FEATURE.chat,
  FEATURE.planApproval,
  FEATURE.agentQuestions,
  FEATURE.permissionPrompts,
  FEATURE.diff,
  FEATURE.chatSnapshot,
  FEATURE.restoreWorkspace,
];

/** The outcome of a `capabilities` call: its `result`, or its error text. */
export type CapabilitiesReply = { ok: true; result: unknown } | { ok: false; error: string };

export type FeaturesOutcome = { ok: true; features: string[] } | { ok: false; error: string };

/**
 * `features_from_reply`:
 * - a reply with a `features` list: its strings, unknown ones included;
 * - a reply without one (legacy desktop), or exactly the error
 *   `Unknown method: capabilities` (legacy headless server): the baseline;
 * - any other error: returned; the host's features are unknown.
 */
export function featuresFromReply(reply: CapabilitiesReply): FeaturesOutcome {
  if (!reply.ok) {
    return reply.error === LEGACY_UNKNOWN_METHOD
      ? { ok: true, features: [...BASELINE_FEATURES] }
      : { ok: false, error: reply.error };
  }
  const features = asRecord(reply.result)?.features;
  return {
    ok: true,
    features: Array.isArray(features) ? strings(features) : [...BASELINE_FEATURES],
  };
}

/** A host's capabilities as the client uses them. */
export interface HostCapabilities {
  /** `"claudette-ipc"` (desktop) or `"claudette-ws"` (headless server); `null` from a legacy server. */
  protocol: string | null;
  appVersion: string | null;
  /** `"desktop"`, `"server"`, or a newer kind; `null` from a legacy host. */
  hostKind: string | null;
  /** As sent; `0` from a legacy host. */
  remoteProtocol: number;
  /** What the client acts on: a higher version than it knows reads as the highest it knows. */
  effectiveProtocol: number;
  /** The host answered the legacy way: baseline features only. */
  legacy: boolean;
  features: ReadonlySet<string>;
  /**
   * This phone's role on the host, from the reply's `role` (#1203); see
   * `roleFromReply`. `null` from a host that predates it: the client then
   * learns the role from refusals. Advisory: the host checks every call.
   */
  role: Role | null;
}

/** The least privilege this client knows, for a role it can't read. */
export const LEAST_ROLE: Role = "viewer";

/**
 * The reply's `role`:
 * - absent or `null` (a host that predates it): `null`, role unknown;
 * - a role this client knows: that role;
 * - anything else (a role a newer host added, a non-string): the lowest
 *   role this client knows, never "unknown", which would hide nothing.
 */
export function roleFromReply(result: unknown): Role | null {
  const obj = asRecord(result);
  const raw = obj?.role;
  if (raw === undefined || raw === null) return null;
  return (typeof raw === "string" && parseRole(raw)) || LEAST_ROLE;
}

/** Read a `capabilities` outcome, or the error that leaves it unknown. */
export function parseCapabilities(
  reply: CapabilitiesReply,
): { ok: true; capabilities: HostCapabilities } | { ok: false; error: string } {
  const outcome = featuresFromReply(reply);
  if (!outcome.ok) return outcome;
  const obj = reply.ok ? asRecord(reply.result) : null;
  const remoteProtocol = (obj && num(obj, "remote_protocol")) ?? 0;
  return {
    ok: true,
    capabilities: {
      protocol: obj ? str(obj, "protocol") : null,
      appVersion: obj ? str(obj, "app_version") : null,
      hostKind: obj ? str(obj, "host_kind") : null,
      remoteProtocol,
      effectiveProtocol: Math.min(remoteProtocol, REMOTE_PROTOCOL),
      legacy: !Array.isArray(obj?.features),
      features: new Set(outcome.features),
      role: roleFromReply(obj),
    },
  };
}
