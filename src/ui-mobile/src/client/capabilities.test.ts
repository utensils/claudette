import { describe, expect, it } from "vitest";
import {
  BASELINE_FEATURES,
  featuresFromReply,
  LEAST_ROLE,
  parseCapabilities,
  REMOTE_PROTOCOL,
  roleFromReply,
} from "./capabilities";

// The same cases as `src/model/capabilities/tests.rs`.
const baseline = () => [...BASELINE_FEATURES];

describe("featuresFromReply", () => {
  it("reads a legacy server's unknown-method error as the baseline", () => {
    expect(featuresFromReply({ ok: false, error: "Unknown method: capabilities" })).toEqual({
      ok: true,
      features: baseline(),
    });
  });

  it("reads a legacy desktop reply without features as the baseline", () => {
    const legacy = {
      protocol: "claudette-ipc",
      version: 1,
      app_version: "0.30.0",
      methods: ["capabilities", "version"],
    };
    expect(featuresFromReply({ ok: true, result: legacy })).toEqual({ ok: true, features: baseline() });
    const parsed = parseCapabilities({ ok: true, result: legacy });
    expect(parsed.ok && parsed.capabilities.remoteProtocol).toBe(0);
    expect(parsed.ok && parsed.capabilities.hostKind).toBeNull();
    expect(parsed.ok && parsed.capabilities.legacy).toBe(true);
  });

  it("does not read other errors as the baseline", () => {
    expect(featuresFromReply({ ok: false, error: "Must authenticate first" })).toEqual({
      ok: false,
      error: "Must authenticate first",
    });
    // The match is exact, as in Rust.
    expect(featuresFromReply({ ok: false, error: "Unknown method: capabilities_v2" }).ok).toBe(false);
  });

  it("keeps a newer host's unknown features and ignores its unknown fields", () => {
    const newer = {
      protocol: "claudette-ws",
      version: 1,
      app_version: "9.9.9",
      methods: [],
      remote_protocol: 7,
      host_kind: "toaster",
      features: ["chat", "teleport"],
      something_new: { x: 1 },
    };
    expect(featuresFromReply({ ok: true, result: newer })).toEqual({
      ok: true,
      features: ["chat", "teleport"],
    });
    const parsed = parseCapabilities({ ok: true, result: newer });
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;
    expect(parsed.capabilities.hostKind).toBe("toaster");
    expect(parsed.capabilities.remoteProtocol).toBe(7);
    // A higher protocol than this client knows reads as the highest it knows.
    expect(parsed.capabilities.effectiveProtocol).toBe(REMOTE_PROTOCOL);
  });

  it("skips non-string features and reads a non-object reply as legacy", () => {
    expect(featuresFromReply({ ok: true, result: { features: ["chat", 3, null, "diff"] } })).toEqual({
      ok: true,
      features: ["chat", "diff"],
    });
    expect(featuresFromReply({ ok: true, result: null })).toEqual({ ok: true, features: baseline() });
  });

  it("keeps the baseline frozen at seven features", () => {
    expect(BASELINE_FEATURES).toEqual([
      "chat",
      "plan_approval",
      "agent_questions",
      "permission_prompts",
      "diff",
      "chat_snapshot",
      "restore_workspace",
    ]);
  });
});

describe("roleFromReply (#1203)", () => {
  it("is unknown for a host that sends no role, so refusals still teach it", () => {
    expect(roleFromReply({ features: ["chat"] })).toBeNull();
    expect(roleFromReply({ features: ["chat"], role: null })).toBeNull();
    expect(roleFromReply(null)).toBeNull();
    const parsed = parseCapabilities({ ok: false, error: "Unknown method: capabilities" });
    expect(parsed.ok && parsed.capabilities.role).toBeNull();
  });

  it("reads every role this client knows", () => {
    for (const role of ["viewer", "collaborator", "approver", "operator", "owner"]) {
      expect(roleFromReply({ role })).toBe(role);
    }
  });

  it("reads a role it doesn't know as the least privilege, never as unknown or owner", () => {
    expect(LEAST_ROLE).toBe("viewer");
    for (const role of ["superuser", "", 3, true, { name: "owner" }, ["owner"]]) {
      expect(roleFromReply({ role })).toBe("viewer");
    }
    const parsed = parseCapabilities({ ok: true, result: { features: ["chat"], role: "admiral" } });
    expect(parsed.ok && parsed.capabilities.role).toBe("viewer");
  });
});
