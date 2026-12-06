// @vitest-environment happy-dom

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";
import { formatElapsed, LoadingLabel } from "./LoadingLabel";
import styles from "./LoadingLabel.module.css";
import { cleanupUi, renderUi } from "./test-render";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(async () => {
  await cleanupUi();
  vi.useRealTimers();
});

async function advance(ms: number) {
  await act(async () => {
    vi.advanceTimersByTime(ms);
  });
}

describe("LoadingLabel", () => {
  it("shows only the word for the first second", async () => {
    const { container } = await renderUi(<LoadingLabel label="Fetching diff" />);
    const root = container.querySelector('[role="status"]')!;
    expect(root.textContent).toBe("Fetching diff");
    await advance(999);
    expect(root.querySelector(`.${styles.elapsed}`)).toBeNull();
  });

  it("appends the elapsed seconds after 1s and updates once a second", async () => {
    const { container } = await renderUi(<LoadingLabel label="Saving" />);
    await advance(1000);
    const elapsed = () => container.querySelector(`.${styles.elapsed}`);
    expect(elapsed()?.textContent).toBe("1s");
    expect(elapsed()?.getAttribute("aria-hidden")).toBe("true");
    await advance(500);
    expect(elapsed()?.textContent).toBe("1s");
    await advance(500);
    expect(elapsed()?.textContent).toBe("2s");
    await advance(63_000);
    expect(elapsed()?.textContent).toBe("1m 05s");
  });

  it("defaults to the common loading word", async () => {
    const { container } = await renderUi(<LoadingLabel />);
    expect(container.querySelector('[role="status"]')!.textContent).toBe("Loading");
  });

  it("stops its timer on unmount", async () => {
    await renderUi(<LoadingLabel />);
    expect(vi.getTimerCount()).toBe(1);
    await cleanupUi();
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("formatElapsed", () => {
  it.each([
    [0, "0s"],
    [9, "9s"],
    [59, "59s"],
    [60, "1m 00s"],
    [125, "2m 05s"],
  ])("%i → %s", (s, out) => {
    expect(formatElapsed(s)).toBe(out);
  });
});
