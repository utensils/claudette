// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => `t:${key}` }),
}));

import { AgentStatus, GLYPH_CELLS, RING_ORDER, type AgentStatusState } from "./AgentStatus";
import styles from "./AgentStatus.module.css";
import { cleanupUi, renderUi } from "./test-render";
import { readFileSync } from "node:fs";
import { join } from "node:path";

afterEach(cleanupUi);

const STATES: AgentStatusState[] = ["running", "needs-you", "plan", "done", "stopped", "idle", "waiting", "sleeping"];

function litPattern(state: AgentStatusState): string {
  return [0, 1, 2, 3, 4, 5, 6, 7, 8]
    .map((i) => ((GLYPH_CELLS[state] as readonly number[]).includes(i) ? "#" : "."))
    .join("");
}

describe("AgentStatus", () => {
  it("draws eight shapes that are distinct without colour", () => {
    expect(new Set(STATES.map(litPattern)).size).toBe(8);
    expect(litPattern("running")).toBe("###......"); // snake, frozen on the top row
    expect(litPattern("needs-you")).toBe(".#.###.#."); // plus
    expect(litPattern("plan")).toBe("#.##.##.#"); // two bars
    expect(litPattern("done")).toBe("..##.#.#."); // check
    expect(litPattern("stopped")).toBe("#.#.#.#.#"); // X
    expect(litPattern("idle")).toBe("....#...."); // centre pixel
    expect(litPattern("waiting")).toBe(".#..##..."); // two ring cells and the centre
    expect(litPattern("sleeping")).toBe("##.#..##."); // crescent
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

  it("can be decorative (aria-hidden, no role or label)", async () => {
    const { container } = await renderUi(<AgentStatus state="done" decorative />);
    const el = container.firstElementChild!;
    expect(el.getAttribute("aria-hidden")).toBe("true");
    expect(el.getAttribute("role")).toBeNull();
    expect(el.getAttribute("aria-label")).toBeNull();
  });
});

describe("AgentStatus motion CSS", () => {
  const css = readFileSync(join(__dirname, "AgentStatus.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const block = (selector: string, from = 0) => {
    const i = css.indexOf(selector, from);
    expect(i, selector).toBeGreaterThanOrEqual(0);
    return css.slice(css.indexOf("{", i) + 1, css.indexOf("}", i));
  };
  const reduced = css.slice(css.indexOf("@media (prefers-reduced-motion: reduce)"));

  it("steps the running snake once per --pulse-step, 8 steps a loop, no JS timers", () => {
    const ring = block(".running .ring {");
    expect(ring).toMatch(/animation:\s*agentStatusSnake\s+calc\(var\(--pulse-step\)\s*\*\s*8\)\s+step-end\s+infinite/);
    expect(ring).toMatch(/animation-delay:\s*calc\(var\(--pulse-step\)\s*\*\s*\(var\(--ring-step\)\s*-\s*8\)\)/);
    expect(css).toMatch(/@keyframes agentStatusSnake\s*\{/);
  });

  it("blinks needs-you every 1.6s", () => {
    expect(block(".needsYou .on {")).toMatch(/animation:\s*agentStatusBlink\s+1\.6s/);
  });

  it("never animates waiting, with or without reduced motion", () => {
    // Every rule in the file, including those nested in @media blocks.
    const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].filter(([, sel]) => /\.waiting\b/.test(sel));
    expect(rules.length).toBeGreaterThan(0);
    for (const [, , body] of rules) expect(body).not.toMatch(/animation/);
    expect(css).not.toMatch(/\.waiting[^{]*\.ring/);
  });

  it("freezes running on its top row and holds needs-you steady under reduced motion", () => {
    expect(reduced.length).toBeGreaterThan(0);
    expect(reduced).toMatch(/\.running \.ring\s*\{[^}]*animation:\s*none/);
    expect(reduced).toMatch(/\.running \.ring\.top\s*\{[^}]*opacity:\s*1/);
    expect(reduced).toMatch(/\.needsYou \.on\s*\{[^}]*animation:\s*none/);
  });
});
