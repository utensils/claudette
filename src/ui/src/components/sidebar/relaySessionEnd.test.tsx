// @vitest-environment happy-dom

// When a host ends a relayed session, `relay-session-ended` arrives and
// then the pipe closes (`remote-connection-lost`). The user gets one
// toast, with the reason, and nothing reconnects.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { useAppStore } from "../../stores/useAppStore";
import { makeDevice, makeStatus } from "../relay/relayTestFixtures";
import { useRemoteConnectionLifecycle } from "../../hooks/useRemoteConnectionLifecycle";

const services = vi.hoisted(() => ({
  getRelayStatus: vi.fn(),
  listRemoteConnections: vi.fn(() => Promise.resolve([])),
  listActiveRemoteConnections: vi.fn(() => Promise.resolve([])),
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
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
  }),
}));

import { MyMachines } from "./MyMachines";

function App() {
  useRemoteConnectionLifecycle();
  return <MyMachines />;
}

const online = { device_id: "x", connectable: true, app_version: "0.31.0", online_at: 1 };
const status = makeStatus({
  devices: [
    makeDevice({ device_id: "self", name: "This Mac", is_self: true, online }),
    makeDevice({ device_id: "studio", name: "Studio", online }),
  ],
});

function fire(name: string, payload: unknown) {
  const handler = events.handlers.get(name);
  if (!handler) throw new Error(`nobody listens to ${name}`);
  handler({ payload });
}

beforeEach(() => {
  vi.clearAllMocks();
  events.handlers.clear();
  services.getRelayStatus.mockResolvedValue(status);
  useAppStore.setState({
    relayStatus: status,
    relayConnectingIds: [],
    activeRemoteIds: ["relay:studio"],
    reconnectingRemoteIds: [],
    remoteConnections: [],
  });
});
afterEach(async () => {
  await cleanupUi();
});

describe("a host ending a relayed session", () => {
  it("toasts once, with the reason, and does not reconnect", async () => {
    const addToast = vi.fn();
    useAppStore.setState({ addToast });
    await renderUi(<App />);

    await actUi(() => {
      fire("relay-session-ended", { reason: "access_revoked", remote_connection_id: "relay:studio" });
      fire("remote-connection-lost", { connection_id: "relay:studio" });
    });

    expect(addToast).toHaveBeenCalledTimes(1);
    expect(addToast).toHaveBeenCalledWith(expect.stringContaining("my_machines_session_ended"));
    const state = useAppStore.getState();
    expect(state.activeRemoteIds).toEqual([]);
    expect(state.reconnectingRemoteIds).toEqual([]);
  });

  it("still reports a relayed connection that drops on its own", async () => {
    const addToast = vi.fn();
    useAppStore.setState({ addToast });
    await renderUi(<App />);

    await actUi(() => fire("remote-connection-lost", { connection_id: "relay:studio" }));

    expect(addToast).toHaveBeenCalledTimes(1);
    expect(addToast).toHaveBeenCalledWith(expect.stringContaining("remote_connection_lost"));
  });
});
