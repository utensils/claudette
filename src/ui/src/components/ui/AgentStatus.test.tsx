// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => `t:${key}` }),
}));

import { AgentStatus, GLYPH_CELLS, RING_ORDER, type AgentStatusState } from "./AgentStatus";
import styles from "./AgentStatus.module.css";
import { cleanupUi, renderUi } from "./test-render";

afterEach(cleanupUi);

const STATES: AgentStatusState[] = ["running", "needs-you", "plan", "done", "stopped", "idle"];

function litPattern(state: AgentStatusState): string {
  return [0, 1, 2, 3, 4, 5, 6, 7, 8]
    .map((i) => ((GLYPH_CELLS[state] as readonly number[]).includes(i) ? "#" : "."))
    .join("");
}

describe("AgentStatus", () => {
  it("draws six shapes that are distinct without colour", () => {
    const shapes = new Set(
      STATES.filter((s) => s !== "idle" && s !== "running").map(litPattern),
    );
    expect(shapes.size).toBe(4);
    expect(litPattern("needs-you")).toBe(".#.###.#."); // plus
    expect(litPattern("plan")).toBe("#.##.##.#"); // two bars
    expect(litPattern("done")).toBe("..##.#.#."); // check
    expect(litPattern("stopped")).toBe("#.#.#.#.#"); // X
    expect(litPattern("idle")).toBe("####.####"); // ring
    // Running and idle share the ring path but differ in motion and colour
    // class; idle has no animated ring cells.
    expect(RING_ORDER).toEqual([0, 1, 2, 5, 8, 7, 6, 3]);
  });

  it.each(STATES)("renders %s as role=img with a localized default label", async (state) => {
    const { container } = await renderUi(<AgentStatus state={state} />);
    const el = container.querySelector('[role="img"]')!;
    expect(el.getAttribute("data-state")).toBe(state);
    expect(el.getAttribute("aria-label")).toMatch(/^t:agent_status_/);
    expect(el.children).toHaveLength(9);
    const lit = Array.from(el.children).filter((c) => c.hasAttribute("data-lit"));
    expect(lit).toHaveLength(GLYPH_CELLS[state].length);
  });

  it("uses the label prop as the accessible name when given", async () => {
    const { container } = await renderUi(<AgentStatus state="running" label="Running · 22s" />);
    expect(container.querySelector('[role="img"]')!.getAttribute("aria-label")).toBe("Running · 22s");
  });

  it("maps size to the cell-size class", async () => {
    const { container } = await renderUi(
      <>
        <AgentStatus state="idle" />
        <AgentStatus state="idle" size="2x" />
      </>,
    );
    const [one, two] = Array.from(container.querySelectorAll('[role="img"]'));
    expect(one.classList.contains(styles.size1x)).toBe(true);
    expect(two.classList.contains(styles.size2x)).toBe(true);
    expect(two.getAttribute("data-size")).toBe("2x");
  });

  it("offsets each running ring cell by its position on the ring", async () => {
    const { container } = await renderUi(<AgentStatus state="running" />);
    const cells = Array.from(container.querySelectorAll<HTMLElement>('[role="img"] > span'));
    RING_ORDER.forEach((cell, step) => {
      expect(cells[cell].classList.contains(styles.ring)).toBe(true);
      expect(cells[cell].style.getPropertyValue("--ring-step")).toBe(String(step));
    });
    // The centre is never part of the snake.
    expect(cells[4].classList.contains(styles.ring)).toBe(false);
    // Top row is tagged for the reduced-motion freeze frame.
    expect([0, 1, 2].every((i) => cells[i].classList.contains(styles.top))).toBe(true);
  });

  it("only the running glyph gets animated ring cells", async () => {
    const { container } = await renderUi(<AgentStatus state="idle" />);
    expect(container.querySelector(`.${styles.ring}`)).toBeNull();
  });
});
