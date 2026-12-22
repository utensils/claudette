// CSS invariants that can't be exercised in happy-dom (which doesn't run
// real layout or apply CSS Modules). Pin them by reading the source CSS
// and asserting the offending properties are present — brittle to
// reformatting, but worth it because both bugs were silent: the DOM
// looked fine, only `getBoundingClientRect` in a real browser revealed
// the collapse / scrollbar.

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const CSS_DIR = join(__dirname);

function readCss(file: string): string {
  return readFileSync(join(CSS_DIR, file), "utf8");
}

/** Extract the body of a single CSS rule by selector (`.turnEditSummary`).
 *  Greedy match up to the matching closing brace. Throws if not found so
 *  the test fails loudly when a rule is renamed or deleted rather than
 *  silently passing because the search returned an empty string. */
function ruleBody(css: string, selector: string): string {
  const re = new RegExp(
    `${selector.replace(/[.*+?^${}()|[\\]\\\\]/g, "\\$&")}\\s*{([^}]*)}`,
  );
  const match = css.match(re);
  if (!match) throw new Error(`selector ${selector} not found in CSS`);
  return match[1];
}

describe("ChatPanel.module.css invariants", () => {
  // Regression: when `.turnEditSummary` lives inside a flex column whose
  // parent has `overflow: auto` (the messages list), the spec-mandated
  // implicit `min-height: 0` (because the card has its own
  // `overflow: hidden` for rounded corners) shrinks the card to the
  // border height. `scrollHeight` reads ~158px while the rendered box
  // is ~2px — the file list is invisible.
  // See `fix(chat): keep edit summary card from collapsing inside flex column`.
  it("turnEditSummary pins flex-shrink: 0 so the card can't collapse in a flex column", () => {
    const css = readCss("ChatPanel.module.css");
    const body = ruleBody(css, ".turnEditSummary");
    expect(body).toMatch(/flex-shrink:\s*0\s*;/);
    // overflow: hidden is the trigger — verify it's still there so the
    // pairing is intentional and a future drive-by removal of either
    // half is caught.
    expect(body).toMatch(/overflow:\s*hidden\s*;/);
  });

  it("tool-call summaries wrap instead of ellipsizing the command or path", () => {
    const css = readCss("ChatPanel.module.css");
    for (const selector of [".toolSummary", ".agentToolCallSummary", ".inlineEditPath"]) {
      const body = ruleBody(css, selector);
      expect(body).not.toMatch(/text-overflow:\s*ellipsis\s*;/);
      expect(body).toMatch(/white-space:\s*pre-wrap\s*;/);
      expect(body).toMatch(/overflow-wrap:\s*anywhere\s*;/);
    }
  });

  it("expanded tool details wrap long code lines instead of horizontal scrolling", () => {
    const css = readCss("ChatPanel.module.css");
    const body = ruleBody(css, ".toolDetailsCode");
    expect(body).toMatch(/overflow-x:\s*hidden\s*;/);
    expect(body).toMatch(/white-space:\s*pre-wrap\s*;/);
    expect(body).toMatch(/overflow-wrap:\s*anywhere\s*;/);
  });
});

describe("ThinkingBlock.module.css invariants", () => {
  // Regression: inline thinking (Brink Mode / grouping disabled) lives
  // inside the chat scroller. The default `.content` rule caps the
  // box at 400px and adds an inner scrollbar; inline must not nest a
  // second scroll surface inside the chat scroll. See
  // `fix(chat): keep edit summary card ...` — same commit drops the
  // inline scrollbar.
  it("contentInline resets max-height and overflow so it can't introduce a nested scroll", () => {
    const css = readCss("ThinkingBlock.module.css");
    const body = ruleBody(css, ".contentInline");
    expect(body).toMatch(/max-height:\s*none\s*;/);
    expect(body).toMatch(/overflow-y:\s*visible\s*;/);
  });

  it("default content rule still caps height (sanity — only inline opts out)", () => {
    // Pin that the cap on the default boxed variant isn't accidentally
    // removed. Without it, very long thinking dumps would push the
    // turn footer offscreen.
    const css = readCss("ThinkingBlock.module.css");
    const body = ruleBody(css, ".content");
    expect(body).toMatch(/max-height:\s*\d+px\s*;/);
    expect(body).toMatch(/overflow-y:\s*auto\s*;/);
  });
});

describe("AgentQuestionCard.module.css invariants", () => {
  it("selected question options keep their selected styling while hovered", () => {
    const css = readCss("AgentQuestionCard.module.css");
    const hoverBody = ruleBody(css, ".option:hover");
    const selectedHoverMatch = css.match(
      /\.option\.optionSelected,\s*\.option\.optionSelected:hover\s*{([^}]*)}/,
    );
    if (!selectedHoverMatch) {
      throw new Error("selected option hover rule not found in CSS");
    }
    const selectedHoverBody = selectedHoverMatch[1];

    expect(hoverBody).toMatch(/background:\s*rgba\(var\(--accent-primary-rgb\),\s*0\.05\)\s*;/);
    expect(selectedHoverBody).toMatch(/border-color:\s*var\(--accent-primary\)\s*;/);
    expect(selectedHoverBody).toMatch(/background:\s*rgba\(var\(--accent-primary-rgb\),\s*0\.16\)\s*;/);
  });
});

describe("ToolCallGroup.module.css invariants", () => {
  // The grouped tool-call block moved out of ChatPanel.module.css. Like
  // `.turnEditSummary`, it has `overflow: hidden` for its rounded corners
  // inside the messages flex column, so it must not shrink.
  it("the block is a raised surface that can't collapse in a flex column", () => {
    const css = readCss("ToolCallGroup.module.css");
    const body = ruleBody(css, ".turnSummary");
    expect(body).toMatch(/background:\s*var\(--surface-raised\)\s*;/);
    expect(body).toMatch(/border:\s*1px solid var\(--border-subtle\)\s*;/);
    expect(body).toMatch(/flex-shrink:\s*0\s*;/);
    expect(body).toMatch(/overflow:\s*hidden\s*;/);
  });

  it("rows are flat inside the block, divided by hairlines (no card-in-card)", () => {
    const css = readCss("ToolCallGroup.module.css");
    expect(ruleBody(css, ".turnActivities > .row")).toMatch(/border:\s*none\s*;/);
    // ruleBody's escaping doesn't cover `+`, so match this rule directly.
    expect(css).toMatch(
      /\.turnActivities > \.row \+ \.row\s*\{[^}]*border-top:\s*1px solid var\(--border-subtle\)\s*;/,
    );
  });

  it("the moved rules are no longer defined in ChatPanel.module.css", () => {
    const css = readCss("ChatPanel.module.css");
    expect(css).not.toMatch(/^\.turnSummary\s*\{/m);
    expect(css).not.toMatch(/^\.turnActivities\s*\{/m);
  });
});

describe("FactoryProposalCard.module.css invariants", () => {
  // Regression: `.card` sits inside `.messages` (flex column with
  // `overflow-y: auto`) and sets `overflow: hidden` for rounded corners.
  // Without `flex-shrink: 0`, flex shrinks the card below its content
  // height and clips the expand link, facts, and action footer.
  it("pins flex-shrink: 0 on .card so the action footer is never clipped", () => {
    const css = readCss("FactoryProposalCard.module.css");
    const body = ruleBody(css, ".card");
    expect(body).toMatch(/flex-shrink:\s*0\s*;/);
    expect(body).toMatch(/overflow:\s*hidden\s*;/);
  });

  it("uses the warning token for the Risky tag to match the factory UI", () => {
    const css = readCss("FactoryProposalCard.module.css");
    const body = ruleBody(css, ".riskTag");
    expect(body).toMatch(/color:\s*var\(--accent-warning\)\s*;/);
  });
});

// Accent budget: coral marks running state and the one primary action
// (Send). Focus and toolbar on-states in the composer stay neutral, per
// the Chat board.
describe("composer accent budget", () => {
  const CORAL = /accent-primary|accent-text|selected-bg/;

  it("the composer's focus border is neutral, never coral", () => {
    const body = ruleBody(readCss("ChatPanel.module.css"), ".inputArea:focus-within");
    expect(body).toMatch(/border-color:\s*var\(--text-dim\)\s*;/);
    expect(body).not.toMatch(CORAL);
  });

  it("the thinking pill's on-state is a neutral wash with primary text", () => {
    const css = readCss("composer/ReasoningPill.module.css");
    const active = ruleBody(css, ".pillActive");
    expect(active).toMatch(/background:\s*var\(--hover-bg\)\s*;/);
    expect(active).not.toMatch(CORAL);
    for (const selector of [".pillActive .segment", ".menuItemActive", ".menuItemActive:hover"]) {
      expect(ruleBody(css, selector), selector).not.toMatch(CORAL);
    }
    // ruleBody's escaping doesn't cover parentheses, so match this rule directly.
    const activeHover = css.match(
      /\.pillActive \.segment:hover:not\(:disabled\)\s*\{([^}]*)\}/,
    );
    expect(activeHover).not.toBeNull();
    expect(activeHover![1]).not.toMatch(CORAL);
    expect(ruleBody(css, ".pillActive .segment")).toMatch(/color:\s*var\(--text-primary\)\s*;/);
  });

  it("toggles folded into the overflow menu use the same neutral on-state", () => {
    const css = readCss("composer/OverflowMenu.module.css");
    const active = ruleBody(css, ".itemActive");
    expect(active).toMatch(/color:\s*var\(--text-primary\)\s*;/);
    expect(active).not.toMatch(CORAL);
    expect(ruleBody(css, ".itemActive:hover")).not.toMatch(CORAL);
  });
});
