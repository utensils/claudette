import { describe, expect, it } from "vitest";
import {
  effectivePairingRole,
  formatPairingTime,
  isRemoteRole,
  pairedToastRole,
} from "./sharePairing";

describe("isRemoteRole", () => {
  it("accepts the five roles and nothing else", () => {
    for (const role of ["viewer", "collaborator", "approver", "operator", "owner"]) {
      expect(isRemoteRole(role)).toBe(true);
    }
    expect(isRemoteRole("admin")).toBe(false);
    expect(isRemoteRole("Owner")).toBe(false);
    expect(isRemoteRole(null)).toBe(false);
    expect(isRemoteRole(undefined)).toBe(false);
  });
});

describe("effectivePairingRole", () => {
  it("keeps a known role", () => {
    expect(effectivePairingRole("viewer")).toBe("viewer");
  });

  it("falls back to owner, today's behaviour, when the host reports none", () => {
    expect(effectivePairingRole(null)).toBe("owner");
    expect(effectivePairingRole("admin")).toBe("owner");
  });
});

describe("formatPairingTime", () => {
  it("formats a stored timestamp for the locale", () => {
    const formatted = formatPairingTime("2026-12-09T10:04:00Z", "en-US");
    expect(formatted).toMatch(/2026/);
    expect(formatted).not.toBe("2026-12-09T10:04:00Z");
  });

  it("shows an unparseable value as stored", () => {
    expect(formatPairingTime("yesterday", "en-US")).toBe("yesterday");
    expect(formatPairingTime("", "en-US")).toBe("");
  });

  it("survives an invalid locale", () => {
    expect(formatPairingTime("2026-12-09T10:04:00Z", "not a locale!")).toBe(
      "2026-12-09T10:04:00.000Z",
    );
  });
});

describe("pairedToastRole", () => {
  it("translates a known role and shows an unknown one as stored", () => {
    const roleName = (role: string) => `[${role}]`;
    expect(pairedToastRole("viewer", roleName)).toBe("[viewer]");
    expect(pairedToastRole("admin", roleName)).toBe("admin");
  });
});
