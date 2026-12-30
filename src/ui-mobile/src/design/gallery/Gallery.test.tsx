import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Gallery } from "./Gallery";

// Renders every primitive in every state. The setup file fails the test if
// any English i18n key is missing, so this is also the "no raw strings" check.
describe("Gallery", () => {
  it("renders every section", () => {
    render(<Gallery />);
    expect(screen.getAllByRole("heading", { level: 2 }).length).toBeGreaterThanOrEqual(16);
  });

  it("gives every control an accessible name", () => {
    const { container } = render(<Gallery />);
    const controls = container.querySelectorAll<HTMLElement>(
      'button, input, [role="switch"], [role="tab"], [role="radio"]',
    );
    expect(controls.length).toBeGreaterThan(20);
    for (const el of Array.from(controls)) {
      const name = el.getAttribute("aria-label") ?? el.textContent?.trim() ?? "";
      expect(name, el.outerHTML.slice(0, 120)).not.toBe("");
    }
  });

  it("opens and closes the sheet", async () => {
    render(<Gallery />);
    await userEvent.click(screen.getByRole("button", { name: "Open the question sheet" }));
    expect(screen.getByRole("dialog", { name: "Question" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
