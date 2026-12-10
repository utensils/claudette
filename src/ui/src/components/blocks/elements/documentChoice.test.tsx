// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import {
  MAX_CHOICE_CAPTION_LENGTH as COMPOSER_CAPTION,
  MAX_CHOICE_ID_LENGTH as COMPOSER_ID,
  MAX_CHOICE_NAME_LENGTH as COMPOSER_NAME,
} from "../../chat/documents/composerRefs";
import { defineBlockElements, parseDocumentBlock } from "./defineBlockElements";
import {
  CHOICE_EVENT,
  MAX_CHOICE_CAPTION_LENGTH,
  MAX_CHOICE_ID_LENGTH,
  MAX_CHOICE_NAME_LENGTH,
  clipChoiceText,
  dispatchChoice,
  hasParentFrame,
} from "./documentChoice";
import { createDocumentBlockHost } from "./documentHost";
import { asResources } from "./documentResources";
import { coralFromAppTheme, type KitTheme } from "./shadowStyles";
import { kitStrings, makeTranslate } from "./translate";
import type { CodeSpec, CompareSpec, AnnotateSpec, TableSpec } from "../types";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const UI_SRC = join(__dirname, "../../..");
const REPO = join(UI_SRC, "../../..");
const read = (path: string) => readFileSync(path, "utf8");
const THEME: KitTheme = {
  documentTheme: read(join(REPO, "src/documents/guide/theme.css")),
  coral: coralFromAppTheme(read(join(UI_SRC, "styles/theme.css"))),
};
const t = makeTranslate(
  kitStrings(JSON.parse(read(join(UI_SRC, "locales/en/chat.json"))) as Record<string, unknown>),
);

describe("resources the Rust resolver wrote", () => {
  // `resolved-resources.json` is what `resources::resolve` produced for
  // `resolved-resources.html` (pinned by a Rust test); here the kit looks
  // up every block of that page in it, keyed as the TypeScript parser reads
  // the block, so the two sides cannot drift.
  const html = read(join(REPO, "src/tests/fixtures/documents/resolved-resources.html"));
  const resources = asResources(JSON.parse(read(join(REPO, "src/tests/fixtures/documents/resolved-resources.json"))));
  const page = new DOMParser().parseFromString(html, "text/html");
  const spec = <T,>(tag: string): T => {
    const el = page.querySelector(tag)!;
    const parsed = parseDocumentBlock(tag.slice(3) as never, el.getAttribute("data")!);
    if (!parsed.ok) throw new Error(parsed.error);
    return parsed.spec as T;
  };

  it("finds every file, image and excerpt a block asks for", async () => {
    expect(resources).not.toBeNull();
    const host = createDocumentBlockHost({ t, resources: async () => resources });
    const code = spec<CodeSpec>("cd-code");
    const x = await host.readCodeExcerpt({
      path: code.path,
      commit: code.commit,
      from: code.from,
      to: code.to,
      diffFrom: code.diffFrom,
    });
    expect(x.lines.map((l) => l.text)).toEqual(["fn a() {}", "fn b() {}"]);
    expect(x.commit).toMatch(/^[0-9a-f]{40}$/);
    const compare = spec<CompareSpec>("cd-compare");
    expect((await host.readTextFile(compare.before)).content).toBe("old\n");
    expect((await host.readTextFile(compare.after)).content).toBe("new\n");
    const annotate = spec<AnnotateSpec>("cd-annotate");
    expect(await host.readImage(annotate.image)).toMatch(/^data:image\/png;base64,/);
    const table = spec<TableSpec>("cd-table");
    expect((await host.readTextFile(table.source!)).content).toContain("Mon,120");
  });
});

describe("Choose in a document", () => {
  it("uses the composer's caps", () => {
    expect([MAX_CHOICE_ID_LENGTH, MAX_CHOICE_NAME_LENGTH, MAX_CHOICE_CAPTION_LENGTH]).toEqual([
      COMPOSER_ID,
      COMPOSER_NAME,
      COMPOSER_CAPTION,
    ]);
  });

  it("clips text to the caps without control characters or half a surrogate pair", () => {
    expect(clipChoiceText("  a\u0000b\nc ", 10)).toBe("a b c");
    expect(clipChoiceText("abcdef", 4)).toBe("abc…");
    const cut = clipChoiceText(`ab\u{1F600}cd`, 4);
    expect(cut).toBe("ab…");
    expect(cut.length).toBeLessThanOrEqual(4);
  });

  it("dispatches the clipped pick on the document for the bridge", () => {
    const seen: unknown[] = [];
    const listener = (e: Event) => seen.push((e as CustomEvent).detail);
    document.addEventListener(CHOICE_EVENT, listener);
    dispatchChoice(document, { optionId: "B", optionName: "Catch up on wake", caption: "x".repeat(500) });
    document.removeEventListener(CHOICE_EVENT, listener);
    expect(seen).toEqual([
      { optionId: "B", optionName: "Catch up on wake", caption: `${"x".repeat(MAX_CHOICE_CAPTION_LENGTH - 1)}…` },
    ]);
  });

  const choice = JSON.stringify({
    caption: "Missed runs",
    criteria: ["Runs after sleep"],
    options: [
      { id: "A", name: "Skip", cells: ["no"] },
      { id: "B", name: "Catch up", cells: ["yes"], recommended: true },
    ],
  });

  it("is offered only in a frame: not in a top-level page such as an export", () => {
    expect(hasParentFrame(window)).toBe(false);
    expect(hasParentFrame(null)).toBe(false);
    expect(hasParentFrame({ parent: {} } as unknown as Window)).toBe(true);
  });

  it("draws Choose buttons when offered, and a click dispatches the pick", async () => {
    defineBlockElements(window.customElements, {
      css: "",
      theme: THEME,
      strings: {},
      canChoose: () => true,
    });
    const block = document.createElement("cd-choice");
    block.setAttribute("data", choice);
    document.body.appendChild(block);
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    const buttons = block.shadowRoot!.querySelectorAll<HTMLButtonElement>("[data-choose]");
    expect(buttons).toHaveLength(2);
    const seen = vi.fn();
    document.addEventListener(CHOICE_EVENT, (e) => seen((e as CustomEvent).detail), { once: true });
    await act(async () => buttons[1].click());
    expect(seen).toHaveBeenCalledWith({ optionId: "B", optionName: "Catch up", caption: "Missed runs" });
    block.remove();
  });
});

describe("bridge.js", () => {
  const BRIDGE = read(join(REPO, "src/documents/bridge.js"));

  function runBridge() {
    const postMessage = vi.fn();
    const fakeWindow = {
      parent: { postMessage },
      addEventListener: () => {},
      getSelection: () => null,
    };
    const src = BRIDGE.replace(
      "__CLAUDETTE_BRIDGE_CONFIG__",
      JSON.stringify({ documentId: "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f", version: 3 }),
    );
    new Function("window", "requestAnimationFrame", "ResizeObserver", src)(fakeWindow, () => 0, undefined);
    return postMessage;
  }

  it("posts a choice with the document id and version it was injected with", () => {
    const post = runBridge();
    post.mockClear();
    document.dispatchEvent(
      new CustomEvent(CHOICE_EVENT, { detail: { optionId: "B", optionName: "Catch up", caption: "Missed runs" } }),
    );
    expect(post).toHaveBeenCalledWith(
      {
        claudetteDoc: 1,
        kind: "choice",
        documentId: "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f",
        version: 3,
        optionId: "B",
        optionName: "Catch up",
        caption: "Missed runs",
      },
      "*",
    );
  });

  it("posts nothing for a malformed pick", () => {
    const post = runBridge();
    post.mockClear();
    for (const detail of [null, "B", { optionId: 1, optionName: "x", caption: "y" }, { optionId: "B" }]) {
      document.dispatchEvent(new CustomEvent(CHOICE_EVENT, { detail }));
    }
    expect(post).not.toHaveBeenCalled();
  });
});
