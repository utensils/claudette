import { act, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MobileClient, MobileClientProvider } from "../../client";
import { fixtureHost } from "../../dev/fixtures";
import { FACTORY_REFRESH_DEBOUNCE_MS, FACTORY_REFRESH_MAX_WAIT_MS, useFactoryUpdates, type Touched } from "./useFactoryUpdates";

function Probe({ onTouched }: { onTouched: (t: Touched) => void }) {
  useFactoryUpdates("saved-1", onTouched);
  return null;
}

afterEach(() => vi.useRealTimers());

async function mount() {
  const host = fixtureHost({});
  const client = new MobileClient({ transport: host, foreground: host.foreground });
  await client.start();
  const onTouched = vi.fn();
  render(
    <MobileClientProvider client={client}>
      <Probe onTouched={onTouched} />
    </MobileClientProvider>,
  );
  await act(() => Promise.resolve());
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  return { host, onTouched };
}

describe("useFactoryUpdates", () => {
  it("waits for a quiet moment, then calls once with the factories named", async () => {
    const { host, onTouched } = await mount();
    for (let i = 0; i < 5; i++) host.factoryUpdated("saved-1", i % 2 ? "b" : "a");
    vi.advanceTimersByTime(FACTORY_REFRESH_DEBOUNCE_MS - 1);
    expect(onTouched).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onTouched).toHaveBeenCalledTimes(1);
    expect(onTouched).toHaveBeenCalledWith(new Set(["a", "b"]));
  });

  it("is not starved by a steady stream: it fires within the max wait", async () => {
    const { host, onTouched } = await mount();
    // An event every 400 ms never leaves 500 ms of quiet; the last one is at 3200 ms, and we look at 3600 ms.
    for (let elapsed = 0; elapsed <= FACTORY_REFRESH_MAX_WAIT_MS + 200; elapsed += 400) {
      host.factoryUpdated("saved-1", "a");
      vi.advanceTimersByTime(400);
    }
    expect(onTouched).toHaveBeenCalledTimes(1);
  });
});
