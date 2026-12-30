import { describe, expect, it } from "vitest";
import type { TFunction } from "i18next";
import type { RelayStatus } from "../../types/relay";
import {
  connectionLabelKey,
  isConnectable,
  minutesLeft,
  otherDevices,
  relayConnectionId,
  relayConnectionName,
  relayErrorText,
  showMyMachines,
  toRelayUiError,
} from "./relayModel";
import { makeDevice, makeStatus } from "./relayTestFixtures";

const t = ((key: string) => `t:${key}`) as unknown as TFunction<"settings">;

const online = { device_id: "x", connectable: true, app_version: "0.31.0", online_at: 1 };

describe("relay errors", () => {
  it("localizes known codes and falls back to the message", () => {
    expect(relayErrorText(t, { code: "device_log_rollback", message: "x" })).toBe(
      "t:relay_error_device_log_rollback",
    );
    expect(relayErrorText(t, { code: "device_log_unavailable", message: "x" })).toBe(
      "t:relay_error_device_log_unavailable",
    );
  });

  it("localizes every client-side code a user can reach, and names any other code", () => {
    for (const code of [
      "relay_disabled",
      "protocol_error",
      "mismatch",
      "first_contact",
      "database",
      "closed",
      "no_pending_flow",
      "unknown_request",
      "unknown_device",
      "connect_cancelled",
      "invalid_request",
      "request_changed",
      "unknown",
    ]) {
      expect(relayErrorText(t, { code, message: "English" })).toBe(`t:relay_error_${code}`);
    }
    const withArgs = ((key: string, opts?: { code?: string }) =>
      `${key}(${opts?.code ?? ""})`) as unknown as TFunction<"settings">;
    expect(relayErrorText(withArgs, { code: "brand_new", message: "English only" })).toBe(
      "relay_error_other(brand_new)",
    );
  });

  it("accepts any rejection shape", () => {
    expect(toRelayUiError({ code: "timeout", message: "slow" })).toEqual({ code: "timeout", message: "slow" });
    expect(toRelayUiError("boom")).toEqual({ code: "unknown", message: "boom" });
    expect(toRelayUiError({ code: 3 }).code).toBe("unknown");
  });
});

describe("own devices", () => {
  const devices = [
    makeDevice({ device_id: "self", name: "This Mac", is_self: true, online }),
    makeDevice({ device_id: "b", name: "Beta" }),
    makeDevice({ device_id: "a", name: "Alpha" }),
    makeDevice({ device_id: "z", name: "Zed", online }),
  ];

  it("lists other devices, online first, then by name", () => {
    expect(otherDevices(makeStatus({ devices })).map((d) => d.device_id)).toEqual(["z", "a", "b"]);
    expect(otherDevices(null)).toEqual([]);
  });

  it("shows My machines only when enrolled with another device", () => {
    expect(showMyMachines(makeStatus({ devices }))).toBe(true);
    expect(showMyMachines(makeStatus({ devices: [devices[0]] }))).toBe(false);
    expect(showMyMachines(makeStatus({ devices, phase: "signed_out" }))).toBe(false);
    expect(showMyMachines(null)).toBe(false);
  });

  it("needs presence and connectable to connect", () => {
    expect(isConnectable(makeDevice())).toBe(false);
    expect(isConnectable(makeDevice({ online: { ...online, connectable: false } }))).toBe(false);
    expect(isConnectable(makeDevice({ online }))).toBe(true);
  });

  it("names relayed connections by device", () => {
    const status = makeStatus({ devices });
    expect(relayConnectionId("z")).toBe("relay:z");
    expect(relayConnectionName(status, "relay:z")).toBe("Zed");
    expect(relayConnectionName(status, "saved-uuid")).toBeNull();
  });
});

describe("status line", () => {
  it("says when the socket is up but the device list is still being checked", () => {
    expect(connectionLabelKey(makeStatus({ ready: false }))).toBe("relay_connection_verifying");
    expect(connectionLabelKey(makeStatus())).toBe("relay_connection_connected");
    expect(connectionLabelKey(makeStatus({ connection: "reconnecting", ready: false }))).toBe(
      "relay_connection_reconnecting",
    );
    expect(connectionLabelKey(makeStatus({ connection: "refused", ready: false }))).toBe(
      "relay_connection_refused",
    );
    expect(connectionLabelKey(makeStatus({ connection: "offline", ready: false }))).toBe(
      "relay_connection_offline",
    );
  });

  it("says why the relay stopped the socket instead of a bare offline", () => {
    const stopped = (stop_reason: RelayStatus["stop_reason"]) =>
      connectionLabelKey(makeStatus({ connection: "offline", ready: false, stop_reason }));
    expect(stopped("device_revoked")).toBe("relay_stopped_device_revoked");
    expect(stopped("not_enrolled")).toBe("relay_stopped_not_enrolled");
    expect(stopped("sign_in_required")).toBe("relay_stopped_sign_in_required");
    expect(stopped("incompatible")).toBe("relay_stopped_incompatible");
    expect(stopped("other")).toBe("relay_stopped_other");
  });

  it("counts down ticket minutes to the expiry the core stamped", () => {
    expect(minutesLeft(600_000, 0)).toBe(10);
    expect(minutesLeft(600_000, 61_000)).toBe(9);
    expect(minutesLeft(600_000, 599_999)).toBe(1);
    expect(minutesLeft(600_000, 600_000)).toBe(0);
    expect(minutesLeft(600_000, 700_000)).toBe(0);
  });
});
