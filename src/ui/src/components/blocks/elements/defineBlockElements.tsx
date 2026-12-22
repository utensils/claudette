/**
 * The block kit as custom elements for documents (rich blocks D3, D12):
 * `cd-callout`, `cd-choice`, ... `cd-status`. Each is a thin `HTMLElement`
 * that mounts the shared React component in its own shadow root with
 * `createRoot` when connected and unmounts it when removed.
 *
 * Shadow DOM, not scoped light DOM: the page is agent-written, and only a
 * shadow root keeps its CSS (`div { ... }`, `* { color: red }`, `!important`)
 * out of the blocks and the kit's CSS off the page, with no naming
 * convention to rely on. Custom properties still inherit in, which is how a
 * page's `--cd-*` theme reaches the blocks.
 *
 * Where the JSON comes from (spec "Custom-element tags"):
 * - `data="{...}"`;
 * - `src="#id"`, naming a `<script type="application/json" id="id">`
 *   anywhere in the document, before or after the tag;
 * - `cd-callout` also takes `kind`, optional `by`, and its text content.
 *
 * Tags may come before or after the kit's script, or be added later. While
 * the document is still parsing, a block whose data is not there yet draws
 * its "drawing" placeholder rather than an error; once parsing is done a
 * missing source is an error drawn in place, and a JSON script that turns
 * up later still fills it. Editing the JSON script redraws the block.
 */
import { createRoot, type Root } from "react-dom/client";
import { BlockView } from "../BlockView";
import { SpecError } from "../fields";
import { BlockHostProvider, type BlockHost } from "../host";
import { parseRichBlock } from "../parse";
import { parseCode, parsePlan } from "../parseDecisions";
import { RichBlockError, RichBlockSkeleton } from "../RichBlockFrame";
import { type ParseResult, type RichBlockKind, type RichBlockSpec } from "../types";
import { dispatchChoice, hasParentFrame } from "./documentChoice";
import { createDocumentBlockHost } from "./documentHost";
import { readInjectedResources, type DocumentBlockResources } from "./documentResources";
import { shadowStylesheet, type KitTheme } from "./shadowStyles";
import { makeTranslate } from "./translate";

/** `cd-<kind>` for every kind the kit draws, written out so the build checks
 *  (`scripts/check-kit.mjs`, `src-tauri/build.rs`) can find each name. */
export const BLOCK_TAGS: ReadonlyArray<readonly [string, RichBlockKind]> = [
  ["cd-metrics", "metrics"],
  ["cd-chart", "chart"],
  ["cd-table", "table"],
  ["cd-status", "status"],
  ["cd-callout", "callout"],
  ["cd-choice", "choice"],
  ["cd-decision", "decision"],
  ["cd-plan", "plan"],
  ["cd-compare", "compare"],
  ["cd-annotate", "annotate"],
  ["cd-code", "code"],
];

export interface BlockElementOptions {
  /** The kit's CSS modules, as one stylesheet. */
  css: string;
  theme: KitTheme;
  /** The kit's strings (`rich_block_*`, `rich_status_*`) from the `en` locale. */
  strings: Readonly<Record<string, string>>;
  now?: () => Date;
  /** Whether Choose is offered in `doc`. Default: when the document is in a
   *  frame (the app's viewer), not when it is a top-level page (an export). */
  canChoose?: (doc: Document) => boolean;
}

/** Where an element's JSON stands. */
export type BlockSource =
  | { state: "pending" }
  | { state: "json"; text: string }
  | { state: "error"; error: string; text: string };

type Translate = BlockHost["t"];

/** Read an element's JSON as the spec says. `parsed` is whether the
 *  document has finished parsing (before that, absent data may still come). */
export function readBlockSource(el: Element, kind: RichBlockKind, parsed: boolean, t: Translate): BlockSource {
  const data = el.getAttribute("data");
  if (data !== null) return { state: "json", text: data };
  const src = el.getAttribute("src");
  if (src !== null) {
    const id = src.trim().startsWith("#") ? src.trim().slice(1) : "";
    if (!id) return { state: "error", error: t("rich_block_doc_bad_src", { src }), text: "" };
    const target = el.ownerDocument.getElementById(id);
    if (!target) {
      return parsed ? { state: "error", error: t("rich_block_doc_src_missing", { id }), text: "" } : { state: "pending" };
    }
    const type = (target.getAttribute("type") ?? "").trim().toLowerCase();
    if (target.localName !== "script" || type !== "application/json") {
      return { state: "error", error: t("rich_block_doc_src_missing", { id }), text: "" };
    }
    return { state: "json", text: target.textContent ?? "" };
  }
  if (kind === "callout" && el.hasAttribute("kind")) {
    const text = (el.textContent ?? "").trim();
    // The parser connects the element before its text arrives.
    if (!text && !parsed) return { state: "pending" };
    const callout: Record<string, string> = { kind: el.getAttribute("kind") ?? "", text };
    const by = el.getAttribute("by");
    if (by !== null) callout.by = by;
    return { state: "json", text: JSON.stringify(callout) };
  }
  if (!parsed) return { state: "pending" };
  return { state: "error", error: t("rich_block_doc_no_data", { tag: el.localName }), text: "" };
}

/**
 * Validate a block's JSON for a document. Like chat, except that a body
 * that is not a block is an error here: chat keeps such fences as code for
 * old transcripts (D16, D26), and a `cd-*` tag has no such past.
 */
export function parseDocumentBlock(kind: RichBlockKind, text: string): ParseResult<RichBlockSpec> {
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch (e) {
    return { ok: false, error: `Not valid JSON: ${e instanceof Error ? e.message : String(e)}`, field: "" };
  }
  const result = parseRichBlock(kind, text);
  if (result.ok || !result.notABlock) return result;
  try {
    return { ok: true, spec: kind === "code" ? parseCode(data) : parsePlan(data) };
  } catch (e) {
    if (e instanceof SpecError) return { ok: false, error: e.message, field: e.field };
    throw e;
  }
}

/** Resolves when `doc` has finished parsing. */
function whenParsed(doc: Document): Promise<void> {
  if (doc.readyState !== "loading") return Promise.resolve();
  return new Promise((resolve) => doc.addEventListener("DOMContentLoaded", () => resolve(), { once: true }));
}

const isParsed = (doc: Document) => doc.readyState !== "loading";

/** The id an element's `src="#id"` names, or `null`. */
function srcId(el: Element): string | null {
  const src = el.getAttribute("src")?.trim() ?? "";
  return el.getAttribute("data") === null && src.startsWith("#") && src.length > 1 ? src.slice(1) : null;
}

/** Define the eleven elements on `registry`. Already-defined tags are left
 *  alone, so loading the kit twice is harmless. */
export function defineBlockElements(registry: CustomElementRegistry, options: BlockElementOptions): void {
  const t = makeTranslate(options.strings);
  const stylesheetText = shadowStylesheet(options.css, options.theme);
  const sheets = new WeakMap<Document, CSSStyleSheet>();
  const resourcesByDoc = new WeakMap<Document, Promise<DocumentBlockResources | null>>();
  const hosts = new WeakMap<Document, BlockHost>();
  /** Elements whose `src="#id"` names nothing yet. */
  const waiting = new Set<BlockElement>();
  let watcher: MutationObserver | null = null;

  const hostFor = (doc: Document): BlockHost => {
    let host = hosts.get(doc);
    if (!host) {
      const resources = () => {
        let p = resourcesByDoc.get(doc);
        if (!p) {
          p = whenParsed(doc).then(() => readInjectedResources(doc));
          resourcesByDoc.set(doc, p);
        }
        return p;
      };
      const canChoose = options.canChoose ?? ((d: Document) => hasParentFrame(d.defaultView));
      host = createDocumentBlockHost({
        t,
        resources,
        now: options.now,
        choose: canChoose(doc) ? (request) => dispatchChoice(doc, request) : undefined,
      });
      hosts.set(doc, host);
    }
    return host;
  };

  const adopt = (root: ShadowRoot, doc: Document) => {
    const canAdopt =
      "adoptedStyleSheets" in root &&
      typeof CSSStyleSheet === "function" &&
      typeof CSSStyleSheet.prototype.replaceSync === "function";
    if (canAdopt) {
      try {
        let sheet = sheets.get(doc);
        if (!sheet) {
          sheet = new CSSStyleSheet();
          sheet.replaceSync(stylesheetText);
          sheets.set(doc, sheet);
        }
        root.adoptedStyleSheets = [sheet];
        return;
      } catch {
        // Fall through to a <style> element.
      }
    }
    const style = doc.createElement("style");
    style.textContent = stylesheetText;
    root.appendChild(style);
  };

  /** Redraw a waiting element once the id it names exists (a JSON script
   *  added later), not on every page mutation; stop once none wait. */
  const watch = (doc: Document) => {
    if (watcher || waiting.size === 0) return;
    watcher = new MutationObserver(() => {
      for (const el of [...waiting]) {
        const id = srcId(el);
        if (id === null || doc.getElementById(id)) el.update();
      }
      if (waiting.size === 0) {
        watcher?.disconnect();
        watcher = null;
      }
    });
    watcher.observe(doc, { childList: true, subtree: true });
  };

  class BlockElement extends HTMLElement {
    static kind: RichBlockKind = "callout";
    static observedAttributes = ["data", "src", "kind", "by"];
    private root: Root | null = null;
    private mount: HTMLDivElement | null = null;
    private own: MutationObserver | null = null;
    /** Watches the JSON script `src` resolved to, so edits redraw. */
    private source: { target: Element; observer: MutationObserver } | null = null;

    get kind(): RichBlockKind {
      return (this.constructor as typeof BlockElement).kind;
    }

    connectedCallback() {
      const doc = this.ownerDocument;
      if (!this.shadowRoot) {
        const shadow = this.attachShadow({ mode: "open" });
        adopt(shadow, doc);
      }
      if (!this.root) {
        this.mount = doc.createElement("div");
        this.shadowRoot!.appendChild(this.mount);
        this.root = createRoot(this.mount);
      }
      // Inner text (cd-callout) arrives after the element connects.
      this.own = new MutationObserver(() => this.update());
      this.own.observe(this, { childList: true, characterData: true, subtree: true });
      if (!isParsed(doc)) void whenParsed(doc).then(() => this.update());
      this.update();
    }

    disconnectedCallback() {
      this.own?.disconnect();
      this.own = null;
      this.follow(null);
      waiting.delete(this);
      // A move (disconnect then connect in one task) keeps its root.
      queueMicrotask(() => {
        if (!this.isConnected && this.root) {
          this.root.unmount();
          this.mount?.remove();
          this.root = null;
          this.mount = null;
        }
      });
    }

    attributeChangedCallback() {
      if (this.root) this.update();
    }

    /** Observe `target` (the resolved JSON script), or nothing. */
    private follow(target: Element | null) {
      if (this.source?.target === target) return;
      this.source?.observer.disconnect();
      this.source = null;
      if (!target) return;
      const observer = new MutationObserver(() => this.update());
      observer.observe(target, { childList: true, characterData: true, subtree: true });
      this.source = { target, observer };
    }

    update() {
      if (!this.root || !this.isConnected) return;
      const doc = this.ownerDocument;
      const kind = this.kind;
      const source = readBlockSource(this, kind, isParsed(doc), t);
      const id = srcId(this);
      const target = id === null ? null : doc.getElementById(id);
      this.follow(target);
      if (id !== null && !target) {
        waiting.add(this);
        watch(doc);
      } else {
        waiting.delete(this);
      }
      const fallback = (
        <pre data-cd-source="">
          <code>{source.state === "pending" ? "" : source.text}</code>
        </pre>
      );
      let body;
      if (source.state === "pending") {
        body = <RichBlockSkeleton kind={kind} />;
      } else if (source.state === "error") {
        body = <RichBlockError kind={kind} error={source.error} fallback={fallback} />;
      } else {
        const result = parseDocumentBlock(kind, source.text);
        body = result.ok ? (
          <BlockView spec={result.spec} fallback={fallback} />
        ) : (
          <RichBlockError kind={kind} error={result.error} fallback={fallback} />
        );
      }
      this.root.render(<BlockHostProvider host={hostFor(doc)}>{body}</BlockHostProvider>);
    }
  }

  for (const [tag, kind] of BLOCK_TAGS) {
    if (registry.get(tag)) continue;
    registry.define(
      tag,
      class extends BlockElement {
        static kind = kind;
      },
    );
  }
}
