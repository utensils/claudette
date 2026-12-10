# Writing a Claudette document

A document is one self-contained HTML file that you save with the `doc_*` tools. Claudette shows it as a card in the chat and opens it in a pane beside the conversation. Call `doc_guide` once per session; it returns this guide, the theme stylesheet (`theme_css`) and the CDN allowlist. You do not need to call it again.

## Tools

All tools are on the `claudette` server (`mcp__claudette__<name>`):

| Tool | Use it to |
|---|---|
| `doc_search` | Find existing documents by `query` and `tags`. It searches the current repository by default (`scope`: `session`, `workspace`, `repo` or `all`). Always run it before creating. |
| `doc_guide` | Fetch this guide, the theme and the allowlist. Once per session. |
| `doc_create` | Save a new document (`title`, `html`, optional `description` and `tags`). |
| `doc_edit` | Change a document with `edits` of exact `old_string` and `new_string`. Preferred for any revision. |
| `doc_replace` | Replace the whole `html`. Only for a genuine rewrite. |
| `doc_get` | Read a document's HTML and metadata, current or a specific `version`, in pages. |
| `doc_versions` | List a document's versions (`number`, `change_summary`). |
| `doc_update_meta` | Change title, description, tags, status or metadata without touching the HTML. |

## Do and don't

Do: open with the answer or the ask; give every number a source; cite code at a commit; write `[PLACEHOLDER]` for what you don't know; use a block before writing markup.

Don't: write raw colours or `<style>` rules that colour with anything but theme tokens; load scripts from other hosts; paste tokens, keys or customer rows; hide the conclusion in a tab or a toggle; invent a component inside the page.

## Format

- One HTML file: `<!doctype html>`, `<html lang="en">`, `<meta charset="utf-8">`, a viewport meta tag, and a `<title>` matching the document title. Inline all CSS in `<style>` and all JavaScript in `<script>`.
- Scripts, stylesheets, fonts and images may load only from these hosts (pin exact versions, for example `https://cdn.jsdelivr.net/npm/chart.js@4.4.4/dist/chart.umd.min.js`):

{{ALLOWLIST}}

  Google Fonts is also allowed (`fonts.googleapis.com` for CSS, `fonts.gstatic.com` for font files). Images may also be `data:` URIs or inline SVG.
- Rich blocks: load the kit with a classic `<script src="claudette-doc://kit/blocks.js"></script>`, never `type="module"` (a module kit does not load), then write `<cd-callout>`, `<cd-chart>` and the other block tags.
- `cd-code`, `cd-compare`, `cd-annotate` and a `cd-table` with a path `source` read workspace files when you save; the content is stored with that version. A file that cannot be stored (no workspace, missing, a `.env` file, over 256 KB, or 2 MB for an image) is a `resource_unavailable` warning. A secret in it refuses the save. Choose in a document puts the pick in the user's chat composer.
- No network calls. `fetch`, XHR, WebSockets and form posts are blocked, so put data in the page, as a JSON literal in a script if it is large.
- The page runs in a sandboxed frame with no cookies or storage. Do not rely on `localStorage`, `alert()` or top-level navigation. Links open in a new tab.
- Keep it lean: under 1 MB is ideal.

## Limits

- HTML: at most 5,000,000 bytes.
- Title: at most 200 characters (trimmed). Description: at most 2000. Change summary: at most 255.
- Tags: at most 40 characters each, trimmed and deduplicated case-insensitively. Passing `tags` replaces the whole list.
- A single `doc_edit` call takes at most 200 edits.
- A document that contains an API key, token, private key or a value from the workspace's `.env` files is refused with `secret_detected` and nothing is saved; refer to secrets by name instead.

## Warnings

Every save returns a `warnings` list (possibly empty). A warning means something in the document will not load, so fix it and save again with `doc_edit`. Warnings are raised for:

- a script, stylesheet, font or image from a host outside the allowlist;
- a resource the document loads (script, stylesheet, font, image) from an `http://` URL (only `https://` loads);
- a resource loaded from a relative URL (documents are self-contained);
- a `data:` or `blob:` URL used for a script or stylesheet;
- an absolute-URL `import` inside an inline module script;
- the block kit loaded as a module (`type="module"` or `import`).

The document is saved anyway; the warning tells you what the reader will miss. Ordinary `<a href>` links are not loaded resources, so they raise no warning. Give them `target="_blank"`. The app asks the reader to confirm the destination before opening any link, so make link text honest about where it goes.

## Use the theme

Paste `theme_css` at the top of your `<style>` and build on its custom properties instead of hard-coding colours. Light values are in `:root`; dark values switch in under `prefers-color-scheme: dark`, so set both a background and a text colour from tokens and dark mode stays readable.

- Colours: `--cd-bg`, `--cd-surface`, `--cd-text`, `--cd-muted`, `--cd-border`, `--cd-primary`, `--cd-primary-contrast`, `--cd-success`, `--cd-warning`, `--cd-danger`.
- Charts: `--cd-chart-1`, `--cd-chart-2`, `--cd-chart-3`, `--cd-chart-4`, `--cd-chart-5`, used in order. They differ in lightness as well as hue, so they stay distinguishable for colour-blind readers. In JavaScript: `getComputedStyle(document.documentElement).getPropertyValue("--cd-chart-1").trim()`.
- Type and shape: `--cd-font-sans`, `--cd-font-mono`, `--cd-radius`, `--cd-radius-sm`.
- Spacing and layout: `--cd-space-1`, `--cd-space-2`, `--cd-space-3`, `--cd-space-4`, `--cd-space-6`, `--cd-space-8`, `--cd-space-12`, `--cd-measure`, `--cd-page-width`.

The theme is deliberately not Claudette's coral. Coral belongs to the app's own interface, so never use it for primary, charts or decoration. Document content can be colourful: tint stat cards with chart colours (a translucent background with a solid number), and use the primary colour for links and active controls.

Load fonts from Google Fonts in `<head>` if you want Inter and JetBrains Mono; the theme falls back to system fonts without them.

## Layout and components

- One `<h1>`, then `<h2>` and `<h3>` in order. Lead with the answer: a one-paragraph summary or a row of key numbers under the title.
- Body text 16px, line-height 1.5 to 1.7, prose no wider than `--cd-measure`. Wide content may use `--cd-page-width`.
- Responsive down to 360px with no horizontal scrolling: `grid-template-columns: repeat(auto-fit, minmax(220px, 1fr))` for cards, and wrap wide tables in a container with `overflow-x: auto`.

| Need | Use |
|---|---|
| A few key numbers | Stat cards: big number, short label, optional delta |
| A trend | Line chart (Chart.js) |
| Comparing categories | Horizontal bars, sorted by value |
| Exact values | A table with right-aligned numbers |
| A process or architecture | Mermaid diagram |
| A takeaway or decision | A callout with a left border in warning, danger or primary |
| Switching views of the same data | A segmented toggle made of real buttons |
| Long reference material | `<details>` sections |

Skip the chart if a sentence or a three-row table says it better. Give each chart a title that states the takeaway, labelled axes with units, and the numbers in text or a table. Do not pull in a UI framework.

## Accessibility

- Text contrast at least 4.5:1; the theme pairs pass, so check only colours you add.
- Do not convey meaning by colour alone; pair red and green with arrows, labels or icons.
- Controls are real `<button>`s and labelled inputs, keyboard reachable, with a visible focus style.
- Meaningful `alt` text on images; a `<figcaption>` or `aria-label` on charts.
- Respect `prefers-reduced-motion`.

## Revising a document

1. Run `doc_search` first. Update an existing document rather than creating a near-duplicate.
2. Read it with `doc_get` right before you change it, and note its `version`. `doc_get` returns the HTML in pages of 30,000 bytes (`total_bytes`, `truncated`, `next_offset`). Call it again with `offset` set to `next_offset` and `version` set to the version the first page returned, until you have read every page; a later page without `version` is refused. Do not edit from a partial read.
3. Use `doc_edit` with `id`, `base_version` set to that version, `edits` and a real one-line `change_summary` saying what changed and why ("Added p99 to the latency toggle"). Each `old_string` must match the full stored HTML exactly once, byte for byte, as it stands after the previous edit. If any edit fails (`edit_failed`), nothing is saved, and the error gives the 0-based `index` and the number of `matches`: copy the text again and add surrounding context until it is unique.
4. A successful save returns the new `version`; use it as `base_version` for your next change.
5. Leave parts you were not asked to change alone, so the version history stays useful.
6. Use `doc_replace` only for a real rewrite.
7. Change title, description, tags and metadata with `doc_update_meta`, not by editing HTML. It creates no new version.

### Status and metadata

You may set `status` to `draft` or `in-review`. Asking for `accepted` only proposes it; the user accepts. Editing an accepted document returns it to `in-review`. Metadata: `author`, `for`, `reviewers`, `links` and `supersedes`.

### Conflicts

`base_version` must equal the current version. If it does not, you get `version_conflict` and nothing is saved: someone (the user, or another agent) saved a newer version first. The error carries `current_version`, the versions saved since yours (`changes_since`) and a `+N −M` line count (`diff_summary`), but no diff content. Call `doc_get` to read the current version, check whether your change still applies, then retry with the new `base_version`. Never reapply a full replacement over their work.

## Before you save

- Searched for an existing document first.
- Specific title, one-sentence description, a few tags.
- Only allowlisted hosts, pinned versions, no `http://` or relative URLs for loaded resources.
- Looks right at phone width and in dark mode; colours come from tokens.
- Data is current and its source is stated.
- After saving, read the `warnings` and fix any.
