// @vitest-environment happy-dom

import { afterEach, describe, expect, it } from "vitest";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { Meter } from "./Meter";
import { Panel } from "./Panel";

afterEach(cleanupUi);

describe("Panel", () => {
  it("renders the header row and body", async () => {
    const { container } = await renderUi(
      <Panel title="Needs you" glyph={<i data-testid="g" />} count="3" note="oldest 2 h" titleId="p1">
        <p>body</p>
      </Panel>,
    );
    const section = container.querySelector("section")!;
    expect(section.getAttribute("aria-labelledby")).toBe("p1");
    expect(container.querySelector("#p1")!.textContent).toBe("Needs you");
    expect(container.textContent).toContain("3");
    expect(container.textContent).toContain("oldest 2 h");
    expect(container.querySelector("[data-testid=g]")).not.toBeNull();
    expect(container.querySelector("p")!.textContent).toBe("body");
  });
});

describe("Meter", () => {
  it("exposes value, max and label and clamps", async () => {
    const { container, rerender } = await renderUi(<Meter value={3} max={10} label="Budget" />);
    const meter = () => container.querySelector<HTMLElement>("[role=meter]")!;
    expect(meter().getAttribute("aria-label")).toBe("Budget");
    expect(meter().getAttribute("aria-valuenow")).toBe("3");
    expect((meter().firstElementChild as HTMLElement).style.width).toBe("30%");
    await rerender(<Meter value={50} max={10} label="Budget" />);
    expect(meter().getAttribute("aria-valuenow")).toBe("10");
    await rerender(<Meter value={5} max={0} label="Budget" />);
    expect((meter().firstElementChild as HTMLElement).style.width).toBe("0%");
  });
});
