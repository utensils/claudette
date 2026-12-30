// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { useAppStore } from "../../stores/useAppStore";
import { makeDevice, makeStatus } from "../relay/relayTestFixtures";
import type { RelayStatus } from "../../types/relay";

const services = vi.hoisted(() => ({
  getRelayStatus: vi.fn(),
  relayConnectDevice: vi.fn(),
  disconnectRemote: vi.fn(() => Promise.resolve()),
  forgetRemotePtys: vi.fn(),
  sendRemoteCommand: vi.fn(),
  generateWorkspaceName: vi.fn(),
  connectRemote: vi.fn(),
  pairWithServer: vi.fn(),
  removeRemoteConnection: vi.fn(),
  setRemoteAutoConnect: vi.fn(),
}));
vi.mock("../../services/tauri", () => services);
const events = vi.hoisted(() => ({
  handlers: new Map<string, (e: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (e: { payload: unknown }) => void) => {
    events.handlers.set(name, handler);
    return Promise.resolve(() => undefined);
  }),
}));
vi.mock("../chat/remotePendingControls", () => ({ hydrateConnectionPendingControls: vi.fn() }));
vi.mock("../../hooks/useRemoteConnectionLifecycle", () => ({ stopReconnecting: vi.fn() }));
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
  }),
}));

import { MyMachines } from "./MyMachines";

const online = { device_id: "x", connectable: true, app_version: "0.31.0", online_at: 1 };

async function render(status: RelayStatus) {
  services.getRelayStatus.mockResolvedValue(status);
  useAppStore.setState({ relayStatus: status });
  return (await renderUi(<MyMachines />)).container;
}

const enrolled = makeStatus({
  devices: [
    makeDevice({ device_id: "self", name: "This Mac", is_self: true, online }),
    makeDevice({ device_id: "studio", name: "Studio", online }),
    makeDevice({ device_id: "laptop", name: "Laptop" }),
  ],
});

/** The connect button of a device row, found by its tooltip. */
function connectButton(c: HTMLElement, title: (t: string) => boolean): HTMLButtonElement {
  const button = [...c.querySelectorAll<HTMLButtonElement>("button")].find((b) => title(b.title));
  if (!button) throw new Error("no connect button");
  return button;
}
const studio = (t: string) => t.startsWith("my_machines_connect") && t.includes("Studio");
const laptop = (t: string) => t === "my_machines_offline";

beforeEach(() => {
  vi.clearAllMocks();
  events.handlers.clear();
  useAppStore.setState({
    relayStatus: null,
    relayConnectingIds: [],
    activeRemoteIds: [],
    repositories: [],
    workspaces: [],
  });
});
afterEach(async () => {
  await cleanupUi();
});

describe("MyMachines", () => {
  it("renders nothing while the relay is off or this device is not enrolled", async () => {
    let c = await render(makeStatus({ enabled: false, phase: "off", devices: [] }));
    expect(c.querySelector("[data-testid='my-machines']")).toBeNull();
    await cleanupUi();
    c = await render({ ...enrolled, phase: "signed_out" });
    expect(c.querySelector("[data-testid='my-machines']")).toBeNull();
  });

  it("lists the other devices, online first, without this one", async () => {
    const c = await render(enrolled);
    const text = c.querySelector("[data-testid='my-machines']")?.textContent ?? "";
    expect(text).toContain("my_machines_section");
    expect(text.indexOf("Studio")).toBeLessThan(text.indexOf("Laptop"));
    expect(text).not.toContain("This Mac");
  });

  it("disables connecting to an offline device", async () => {
    const c = await render(enrolled);
    expect(connectButton(c, laptop).disabled).toBe(true);
    expect(connectButton(c, studio).disabled).toBe(false);
  });

  it("connects through the relay and adopts the connection", async () => {
    services.relayConnectDevice.mockResolvedValue({
      connection: { id: "relay:studio", name: "Studio", host: "", port: 0, session_token: null, cert_fingerprint: null, auto_connect: false, created_at: "" },
      initial_data: { repositories: [], workspaces: [], worktree_base_dir: "", default_branches: {}, last_messages: [] },
    });
    const c = await render(enrolled);
    await actUi(() => connectButton(c, studio).click());
    expect(services.relayConnectDevice).toHaveBeenCalledWith("studio");
    expect(useAppStore.getState().activeRemoteIds).toContain("relay:studio");
    expect(useAppStore.getState().relayConnectingIds).toEqual([]);
  });

  it("reports a refused connection with its localized reason", async () => {
    services.relayConnectDevice.mockRejectedValue({ code: "device_log_rollback", message: "rollback" });
    const addToast = vi.fn();
    useAppStore.setState({ addToast });
    const c = await render(enrolled);
    await actUi(() => connectButton(c, studio).click());
    expect(addToast).toHaveBeenCalledWith(expect.stringContaining("relay_error_device_log_rollback"));
    expect(useAppStore.getState().activeRemoteIds).toEqual([]);
  });

  it("blames the relay, not a comparison, when it presents another identity", async () => {
    services.relayConnectDevice.mockRejectedValue({ code: "identity_changed", message: "changed" });
    const addToast = vi.fn();
    useAppStore.setState({ addToast });
    const c = await render(enrolled);
    await actUi(() => connectButton(c, studio).click());
    expect(addToast).toHaveBeenCalledWith(expect.stringContaining("relay_connect_identity_changed"));
  });

  it("announces this device's revocation from the relay status, not session_ended", async () => {
    const addToast = vi.fn();
    useAppStore.setState({ addToast });
    await render(enrolled);
    expect(addToast).not.toHaveBeenCalled();
    await actUi(() =>
      useAppStore.setState({
        relayStatus: {
          ...enrolled,
          phase: "signed_out",
          devices: [],
          error: { code: "device_revoked", message: "revoked" },
        },
      }),
    );
    expect(addToast).toHaveBeenCalledWith("relay_error_device_revoked");
  });

  it("names the machine of a session that ended after this device was removed", async () => {
    const addToast = vi.fn();
    useAppStore.setState({ addToast });
    await render(enrolled);
    // Going offline as removed clears the device list first.
    await actUi(() =>
      useAppStore.setState({
        relayStatus: {
          ...enrolled,
          devices: [],
          error: { code: "device_revoked", message: "revoked" },
        },
      }),
    );
    addToast.mockClear();
    await actUi(() =>
      events.handlers.get("relay-session-ended")?.({
        payload: { reason: "device_revoked", remote_connection_id: "relay:studio" },
      }),
    );
    expect(addToast).toHaveBeenCalledTimes(1);
    expect(addToast).toHaveBeenCalledWith(expect.stringContaining("Studio"));
    expect(addToast).toHaveBeenCalledWith(expect.stringContaining("relay_error_device_revoked"));
  });

  it("announces a session the host ended, with the reason", async () => {
    const addToast = vi.fn();
    useAppStore.setState({ addToast });
    await render(enrolled);
    await actUi(() =>
      events.handlers.get("relay-session-ended")?.({
        payload: { reason: "device_log_unavailable", remote_connection_id: "relay:studio" },
      }),
    );
    expect(addToast).toHaveBeenCalledWith(expect.stringContaining("relay_error_device_log_unavailable"));
    expect(addToast).toHaveBeenCalledWith(expect.stringContaining("Studio"));
  });
});
