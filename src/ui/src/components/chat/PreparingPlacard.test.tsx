// @vitest-environment happy-dom

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";
import { cleanupUi, renderUi } from "../ui/test-render";
import { PreparingPlacard } from "./PreparingPlacard";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(async () => {
  await cleanupUi();
  vi.useRealTimers();
});

describe("PreparingPlacard", () => {
  it("shows the word, then the elapsed time after a second", async () => {
    const { container } = await renderUi(
      <PreparingPlacard label="Preparing fork from main…" />,
    );
    const status = container.querySelector('[role="status"]')!;
    expect(status.textContent).toBe("Preparing fork from main…");
    await act(async () => {
      vi.advanceTimersByTime(1000);
    });
    expect(status.textContent).toBe("Preparing fork from main…1s");
  });

  it("has exactly one live region, and the detail line sits outside it", async () => {
    const { container } = await renderUi(
      <PreparingPlacard label="Preparing workspace in claudette…" detail="brave-otter" />,
    );
    const regions = container.querySelectorAll('[role="status"], [aria-live]');
    expect(regions).toHaveLength(1);
    expect(regions[0].textContent).not.toContain("brave-otter");
    expect(container.textContent).toContain("brave-otter");
  });
});
