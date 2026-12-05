// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { SessionStatusIcon, type SessionStatusKind } from "./SessionStatusIcon";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLElement | null = null;

async function render(status: SessionStatusKind, size?: number) {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(<SessionStatusIcon status={status} size={size} />);
  });
  return container;
}

afterEach(async () => {
  await act(async () => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

describe("SessionStatusIcon", () => {
  const cases: [SessionStatusKind["kind"], string, string][] = [
    ["running", "running", "agent_status_running"],
    ["ask", "needs-you", "agent_status_needs_you"],
    ["plan", "plan", "agent_status_plan"],
    ["unread", "done", "agent_status_done"],
    ["stopped", "stopped", "agent_status_stopped"],
    ["idle", "idle", "agent_status_idle"],
  ];

  it.each(cases)("renders the %s kind as the %s pixel glyph", async (kind, state, label) => {
    const el = await render({ kind } as SessionStatusKind);
    const glyph = el.querySelector('[role="img"]');
    expect(glyph).not.toBeNull();
    expect(glyph!.getAttribute("data-state")).toBe(state);
    expect(glyph!.getAttribute("aria-label")).toBe(label);
    // No spinner or lucide circle any more.
    expect(el.querySelector("svg")).toBeNull();
  });

  it("keeps the slot at the requested size and picks the glyph scale from it", async () => {
    const small = await render({ kind: "running" }, 12);
    const slot = small.firstElementChild as HTMLElement;
    expect(slot.style.width).toBe("12px");
    expect(slot.style.height).toBe("12px");
    expect(small.querySelector('[role="img"]')!.getAttribute("data-size")).toBe("1x");
  });

  it("uses 2x cells for large slots", async () => {
    const el = await render({ kind: "idle" }, 24);
    expect(el.querySelector('[role="img"]')!.getAttribute("data-size")).toBe("2x");
  });

  it("defaults to a 14px slot", async () => {
    const el = await render({ kind: "idle" });
    expect((el.firstElementChild as HTMLElement).style.width).toBe("14px");
  });
});
