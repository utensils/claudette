// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { MicroStats } from "./MicroStats";

describe("MicroStats", () => {
  beforeEach(() => {
    useAppStore.setState({
      workspaceMetrics: {
        w1: {
          commitsCount: 3,
          additions: 1234,
          deletions: 56,
          latestSessionTurns: 1,
          totalInputTokens: 9000,
          totalOutputTokens: 3000,
        },
      },
    });
  });
  afterEach(() => cleanupUi());

  it("formats churn with the real minus sign and shared count rules", async () => {
    const { container } = await renderUi(<MicroStats workspaceId="w1" />);
    expect(container.textContent).toContain("+1.2k");
    expect(container.textContent).toContain("−56");
    expect(container.textContent).toContain("12kt");
  });

  it("labels the chip when a label is given", async () => {
    const { container } = await renderUi(<MicroStats workspaceId="w1" label="All time" />);
    const chip = container.querySelector('[role="group"]');
    expect(chip?.getAttribute("aria-label")).toBe("All time");
    expect(chip?.getAttribute("title")).toBe("All time");
  });

  it("has no group role without a label", async () => {
    const { container } = await renderUi(<MicroStats workspaceId="w1" />);
    expect(container.querySelector('[role="group"]')).toBeNull();
  });
});
