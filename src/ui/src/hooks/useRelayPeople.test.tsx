// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../components/ui/test-render";
import { useAppStore } from "../stores/useAppStore";
import { makeStatus } from "../components/relay/relayTestFixtures";
import { makePeople } from "../components/people/peopleFixtures";
import { JOIN_REQUESTS_EVENT, PEOPLE_REFRESH_MS, useRelayPeople } from "./useRelayPeople";

const services = vi.hoisted(() => ({ relayListPeople: vi.fn() }));
vi.mock("../services/tauri", () => services);
const events = vi.hoisted(() => ({
  handlers: new Map<string, (e: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (e: { payload: unknown }) => void) => {
    events.handlers.set(name, handler);
    return Promise.resolve(() => undefined);
  }),
}));

function Probe() {
  useRelayPeople();
  return null;
}

describe("useRelayPeople", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    events.handlers.clear();
    services.relayListPeople.mockResolvedValue(makePeople());
    useAppStore.setState({ relayPeople: null });
  });
  afterEach(async () => {
    await cleanupUi();
    vi.useRealTimers();
  });

  it("reads, re-reads on a timer and follows join requests while enrolled", async () => {
    useAppStore.setState({ relayStatus: makeStatus() });
    await renderUi(<Probe />);
    expect(services.relayListPeople).toHaveBeenCalledTimes(1);
    await actUi(() => vi.advanceTimersByTime(PEOPLE_REFRESH_MS));
    expect(services.relayListPeople).toHaveBeenCalledTimes(2);
    await actUi(() => undefined);
    const request = { id: "r1" };
    await actUi(() => events.handlers.get(JOIN_REQUESTS_EVENT)?.({ payload: [request] }));
    expect(useAppStore.getState().relayPeople?.join_requests).toEqual([request]);
  });

  it("does nothing while the relay is off", async () => {
    useAppStore.setState({ relayStatus: makeStatus({ enabled: false, phase: "off" }) });
    await renderUi(<Probe />);
    await actUi(() => vi.advanceTimersByTime(PEOPLE_REFRESH_MS * 3));
    expect(services.relayListPeople).not.toHaveBeenCalled();
    expect(events.handlers.size).toBe(0);
  });
});
