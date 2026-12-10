// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../ui/test-render";
import { useAppStore } from "../../stores/useAppStore";
import { makeStatus } from "../relay/relayTestFixtures";
import type { RelaySessionSummary } from "../../types/relay";
import { SEAN, SEAN_FP, makePeople, makeTeamsStatus } from "./peopleFixtures";
import { click, settle } from "./testUtils";

const services = vi.hoisted(() => ({ relayListPeople: vi.fn() }));
vi.mock("../../services/tauri", () => services);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}:${JSON.stringify(opts)}` : key),
  }),
}));

import { WorkspaceConnectedPeople } from "./WorkspaceConnectedPeople";

const session = (workspaces: string[]): RelaySessionSummary => ({
  session_id: "s1",
  guest_device_id: "sean-mac",
  guest_account_id: SEAN,
  device_name: "Sean's Mac",
  device_fingerprint: "f",
  account_fingerprint: SEAN_FP,
  role: "viewer",
  scope: { kind: "granted", workspaces, repositories: [] },
  own_account: false,
  attached: true,
  transport: "pipe",
  started_at_ms: 1,
});

function setWorkspace(remote: string | null) {
  useAppStore.setState({
    workspaces: [{ id: "w1", repository_id: "r1", remote_connection_id: remote, name: "w", status: "Active" }],
  } as unknown as Parameters<typeof useAppStore.setState>[0]);
}

describe("WorkspaceConnectedPeople", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    setWorkspace(null);
  });
  afterEach(cleanupUi);

  it("names how many people see this workspace and opens their controls", async () => {
    const people = makePeople({ connected: [session(["w1"])] });
    services.relayListPeople.mockResolvedValue(people);
    useAppStore.setState({ relayStatus: makeTeamsStatus(), relayPeople: people });
    const { container } = await renderUi(<WorkspaceConnectedPeople workspaceId="w1" />);
    const button = container.querySelector('[data-testid="workspace-connected-people"]');
    expect(button?.textContent).toBe('people_connected:{"count":1}');
    await click(button!);
    await settle();
    expect(services.relayListPeople).toHaveBeenCalled();
    expect(document.querySelector('[data-testid="connected-people"]')).not.toBeNull();
  });

  it("brings its own bar when there is no presence bar to join", async () => {
    const people = makePeople({ connected: [session(["w1"])] });
    useAppStore.setState({ relayStatus: makeTeamsStatus(), relayPeople: people });
    const { container } = await renderUi(<WorkspaceConnectedPeople workspaceId="w1" standalone />);
    const bar = container.querySelector('[data-testid="workspace-connected-bar"]');
    expect(bar?.querySelector('[data-testid="workspace-connected-people"]')).not.toBeNull();
  });

  it("renders nothing when nobody sees it, on a remote workspace, or with the relay off", async () => {
    const people = makePeople({ connected: [session(["w2"])] });
    useAppStore.setState({ relayStatus: makeTeamsStatus(), relayPeople: people });
    expect((await renderUi(<WorkspaceConnectedPeople workspaceId="w1" />)).container.innerHTML).toBe("");
    useAppStore.setState({ relayPeople: makePeople({ connected: [session(["w1"])] }) });
    setWorkspace("remote-1");
    expect((await renderUi(<WorkspaceConnectedPeople workspaceId="w1" />)).container.innerHTML).toBe("");
    setWorkspace(null);
    useAppStore.setState({ relayStatus: makeStatus({ enabled: false, phase: "off" }) });
    expect((await renderUi(<WorkspaceConnectedPeople workspaceId="w1" />)).container.innerHTML).toBe("");
    expect(services.relayListPeople).not.toHaveBeenCalled();
  });
});
