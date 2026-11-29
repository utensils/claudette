// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { STOP_PENDING_DELAY_MS, STOP_RESEND_AFTER_MS, usePendingStop } from "./usePendingStop";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLElement;
type Result = { pending: boolean; blocked: boolean; run: () => Promise<void> };
let latest: Result;
const seen: boolean[] = [];

function Probe({
  sessionId,
  stop,
  running,
  report,
}: {
  sessionId: string;
  stop: () => void | Promise<void>;
  running: boolean;
  report: (r: Result) => void;
}) {
  report(usePendingStop(sessionId, stop, running));
  return null;
}

async function render(sessionId: string, stop: () => void | Promise<void>, running = true) {
  await act(async () => {
    root.render(
      <Probe
        sessionId={sessionId}
        stop={stop}
        running={running}
        report={(r) => {
          latest = r;
          seen.push(r.pending);
        }}
      />,
    );
  });
}

const advance = async (ms: number) => {
  await act(async () => {
    vi.advanceTimersByTime(ms);
  });
};

describe("usePendingStop", () => {
  beforeEach(() => {
    seen.length = 0;
    container = document.createElement("div");
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    vi.useRealTimers();
  });

  it("never shows pending for an ordinary async stop that settles in a few ms", async () => {
    const stop = vi.fn(() => new Promise<void>((r) => setTimeout(r, 5)));
    await render("s1", stop);
    let running!: Promise<void>;
    await act(async () => {
      running = latest.run();
    });
    expect(latest.pending).toBe(false);
    await act(async () => {
      await running;
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, STOP_PENDING_DELAY_MS + 50));
    });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(seen.every((p) => p === false)).toBe(true);
  });

  it("ignores a second press at once, and shows pending only after the delay", async () => {
    vi.useFakeTimers();
    let finish!: () => void;
    const stop = vi.fn(() => new Promise<void>((r) => (finish = r)));
    await render("s1", stop);
    let first!: Promise<void>;
    await act(async () => {
      first = latest.run();
    });
    await act(async () => {
      await latest.run();
    });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(latest.pending).toBe(false);
    await advance(STOP_PENDING_DELAY_MS);
    expect(latest.pending).toBe(true);
    await act(async () => {
      finish();
      await first;
    });
    expect(latest.pending).toBe(false);
  });

  it("sends another stop once pending has shown for a while, and keeps the spinner", async () => {
    vi.useFakeTimers();
    const finishers: (() => void)[] = [];
    const stop = vi.fn(() => new Promise<void>((r) => finishers.push(r)));
    await render("s1", stop);
    let first!: Promise<void>;
    await act(async () => {
      first = latest.run();
    });
    await advance(STOP_PENDING_DELAY_MS);
    expect(latest.pending && latest.blocked).toBe(true);
    // Shown, but not for long enough: still ignored.
    await advance(STOP_RESEND_AFTER_MS - 1);
    await act(async () => {
      void latest.run();
    });
    expect(stop).toHaveBeenCalledTimes(1);
    await advance(1);
    expect(latest.pending).toBe(true);
    expect(latest.blocked).toBe(false);
    let second!: Promise<void>;
    await act(async () => {
      second = latest.run();
    });
    expect(stop).toHaveBeenCalledTimes(2);
    expect(latest.pending).toBe(true);
    // The second settles first: the first is still in flight.
    await act(async () => {
      finishers[1]();
      await second;
    });
    expect(latest.pending).toBe(true);
    await act(async () => {
      finishers[0]();
      await first;
    });
    expect(latest.pending).toBe(false);
    expect(latest.blocked).toBe(false);
    // The next stop starts blocked again.
    await act(async () => {
      void latest.run();
    });
    await advance(STOP_PENDING_DELAY_MS);
    expect(latest.blocked).toBe(true);
  });

  it("clears when the session stops running, even if the stop never returns", async () => {
    vi.useFakeTimers();
    const stop = vi.fn(() => new Promise<void>(() => {}));
    await render("s1", stop);
    await act(async () => {
      void latest.run();
    });
    await advance(STOP_PENDING_DELAY_MS);
    expect(latest.pending).toBe(true);
    await render("s1", stop, false);
    expect(latest.pending).toBe(false);
    // A later turn can be stopped again.
    await render("s1", stop, true);
    await act(async () => {
      void latest.run();
    });
    expect(stop).toHaveBeenCalledTimes(2);
  });

  it("a stop from an earlier turn that settles late leaves the next turn's stop pending", async () => {
    vi.useFakeTimers();
    const finishers: (() => void)[] = [];
    const stop = vi.fn(() => new Promise<void>((r) => finishers.push(r)));
    await render("s1", stop);
    let old!: Promise<void>;
    await act(async () => {
      old = latest.run();
    });
    // That turn ends without its stop returning; the next turn starts.
    await render("s1", stop, false);
    await render("s1", stop, true);
    await act(async () => {
      void latest.run();
    });
    expect(stop).toHaveBeenCalledTimes(2);
    await advance(STOP_PENDING_DELAY_MS);
    expect(latest.pending).toBe(true);
    await act(async () => {
      finishers[0]();
      await old;
    });
    expect(latest.pending).toBe(true);
    expect(latest.blocked).toBe(true);
  });

  it("shows pending only for the session the stop was pressed in", async () => {
    vi.useFakeTimers();
    let finish!: () => void;
    const stop = vi.fn(() => new Promise<void>((r) => (finish = r)));
    await render("s1", stop);
    let first!: Promise<void>;
    await act(async () => {
      first = latest.run();
    });
    await advance(STOP_PENDING_DELAY_MS);
    await render("s2", stop);
    expect(latest.pending).toBe(false);
    await render("s1", stop);
    expect(latest.pending).toBe(true);
    await act(async () => {
      finish();
      await first;
    });
    expect(latest.pending).toBe(false);
  });

  it("clears pending when the stop fails", async () => {
    vi.useFakeTimers();
    const stop = vi.fn(() => Promise.reject(new Error("boom")));
    await render("s1", stop);
    await act(async () => {
      await latest.run().catch(() => {});
    });
    await advance(STOP_PENDING_DELAY_MS);
    expect(latest.pending).toBe(false);
  });
});
