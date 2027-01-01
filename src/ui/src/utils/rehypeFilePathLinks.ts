/**
 * Rehype plugin that scans text nodes for file paths and rewrites
 * each match as an `<a href="claudettepath:…">` element. The MARKDOWN_COMPONENTS.a
 * override in `markdown.ts` recognises that scheme and routes clicks into a
 * workspace file opener when one is available. The same text pass also
 * wraps bare document URLs for the in-app viewer.
 *
 * Skipped contexts for the text scanner: anywhere already inside `<code>`,
 * `<pre>`, or `<a>`. We don't want to mangle code samples (where slashes are
 * syntactic) or stack up nested anchors when the path was already a real link.
 *
 * Inline-code paths (a `<code>` element whose entire trimmed text is a single
 * recognized file path, e.g. `` `/tmp/foo.csv` ``) get a separate pass: the
 * `<code>` is wrapped in an `<a class="cc-file-path-link" href="…">` so the
 * link styling layers on top of the inline-code background. Block code
 * (inside `<pre>`) is left alone — fenced code samples like `cd /tmp/foo &&
 * ls` would mangle if we linkified them.
 */
import type { Plugin } from "unified";
import type { Element, ElementContent, Root, Text } from "hast";
import { visitParents } from "unist-util-visit-parents";
import { withDocumentLinks } from "./documentLinks";

import {
  detectFileReferences,
  encodeFilePathHref,
  isLikelyRelativeFileReference,
} from "./filePathLinks";

const SKIP_TAGS = new Set(["code", "pre", "a"]);

export const rehypeFilePathLinks: Plugin<[], Root> = () => {
  return (tree) => {
    visitParents(tree, "element", (node: Element) => {
      if (node.tagName !== "a") return;
      const href =
        typeof node.properties?.href === "string" ? node.properties.href : "";
      const text = singleTextChild(node);
      if (!href || !text || !isLikelyRelativeFileReference(text)) return;
      if (!isAutolinkedFileReference(href, text)) return;

      node.properties = {
        ...node.properties,
        href: encodeFilePathHref(text),
        className: mergeClassName(node.properties.className, "cc-file-path-link"),
      };
    });

    visitParents(tree, "element", (node: Element, ancestors) => {
      if (node.tagName !== "code") return;
      // Skip block code (inside <pre>) and code already inside a link.
      // Inline code in prose has no <pre> ancestor — that's the case we
      // want to linkify.
      for (const ancestor of ancestors) {
        if (ancestor.type !== "element") continue;
        const tag = (ancestor as Element).tagName;
        if (tag === "pre" || tag === "a") return;
      }

      const text = singleTextChild(node);
      if (!text) return;

      // Whole-or-nothing: the inline code's text must be a single
      // recognized file path covering the entire (trimmed) content.
      // Anything with surrounding tokens (e.g. `cd /tmp/foo`) is left
      // alone — partial linking inside code would mangle copy-paste.
      const matches = detectFileReferences(text);
      if (matches.length !== 1) return;
      const match = matches[0];
      if (match.start !== 0 || match.end !== text.length) return;

      const parent = ancestors[ancestors.length - 1];
      if (!parent || !("children" in parent)) return;
      const idx = parent.children.indexOf(node);
      if (idx < 0) return;

      const link: Element = {
        type: "element",
        tagName: "a",
        properties: {
          href: encodeFilePathHref(match.path),
          className: ["cc-file-path-link"],
        },
        children: [node],
      };
      parent.children.splice(idx, 1, link);
    });

    visitParents(tree, "text", (node: Text, ancestors) => {
      // unist-util-visit-parents passes the ancestor chain root-first.
      // Any element ancestor that's a code/pre/a means we're inside one
      // of those subtrees and should leave the text alone.
      for (const a of ancestors) {
        if (a.type === "element" && SKIP_TAGS.has((a as Element).tagName)) {
          return;
        }
      }

      const matches = withDocumentLinks(node.value, detectFileReferences(node.value));
      if (matches.length === 0) return;

      const replacement: ElementContent[] = [];
      let cursor = 0;
      for (const m of matches) {
        if (m.start > cursor) {
          replacement.push({
            type: "text",
            value: node.value.slice(cursor, m.start),
          });
        }
        replacement.push({
          type: "element",
          tagName: "a",
          properties: "href" in m
            ? { href: m.href }
            : { href: encodeFilePathHref(m.path), className: ["cc-file-path-link"] },
          children: [{ type: "text", value: "href" in m ? m.href : m.text ?? m.path }],
        });
        cursor = m.end;
      }
      if (cursor < node.value.length) {
        replacement.push({
          type: "text",
          value: node.value.slice(cursor),
        });
      }

      const parent = ancestors[ancestors.length - 1];
      if (!parent || !("children" in parent)) return;
      const idx = parent.children.indexOf(node);
      if (idx < 0) return;
      parent.children.splice(idx, 1, ...replacement);
    });
  };
};

function singleTextChild(node: Element): string | null {
  if (node.children.length !== 1) return null;
  const child = node.children[0];
  return child.type === "text" ? child.value.trim() : null;
}

function isAutolinkedFileReference(href: string, text: string): boolean {
  const normalizedText = text.trim();
  const normalizedHref = href.trim();
  if (normalizedHref === normalizedText) return true;
  return /^https?:\/\//i.test(normalizedHref)
    && normalizedHref.replace(/^https?:\/\//i, "") === normalizedText;
}

function mergeClassName(
  value: unknown,
  className: string,
): string[] {
  const current = Array.isArray(value)
    ? value.filter((item): item is string => typeof item === "string")
    : typeof value === "string"
      ? value.split(/\s+/).filter(Boolean)
      : [];
  return current.includes(className) ? current : [...current, className];
}
