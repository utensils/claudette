# Claudette rich blocks

A rich block is JSON in a fenced code block whose tag is the block name (```` ```callout ````). Chat draws it as UI. In a Claudette document the same JSON goes in the matching tag, `<cd-callout>` for `callout`, through `src="#id"` naming a `<script type="application/json" id="id">` or a `data` attribute.

Rules for every block:

- Prose stays the answer. Put a sentence before each block saying what it shows; a decision answer may open with its callout.
- One block per answer is the default. A decision answer may carry a callout, a choice and one supporting block. Four is the ceiling.
- A decision the user can make in their own time goes in chat as a `callout` of kind `ask` and a `choice`, with your recommendation in prose, instead of the question tool, which you use for such a decision only when you cannot continue without an answer (every other question still goes through it); the user's pick arrives as a quoted reply.
- Limits are maxima; going past one is an error that names the field. Text is plain (no HTML or Markdown). `null` counts as absent and unknown keys are ignored. Required text must not be blank.
- A path is relative to the workspace: no URL, no absolute path, no `..`.
- A `source` on metrics or chart, and `source.label` on table, is a label saying where the numbers come from. It is shown, never fetched, so it must not look like a URL (`scheme://`, `data:`, `file:`, `mailto:`). A table's string `source` is different: a workspace path the rows are loaded from.
- Invalid JSON in a callout, choice, decision, plan, compare, annotate or code fence stays a plain code block. Invalid JSON in a metrics, chart, table or status fence, and any JSON that breaks a rule, shows an error card naming the field.

## callout

The ask, a risk, a note or a caveat, in one sentence or two. Open a decision answer with a `callout` of kind `ask`.

```
{ "kind": "ask" | "risk" | "note" | "caveat", "text": string, "by"?: string }
```

- `text` at most 400 characters; `by` (a deadline or owner, shown as "by Friday") at most 40.

```json
{ "kind": "ask", "text": "Which cache should we ship behind the flag?", "by": "Friday" }
```

## choice

Two to four options set against the same criteria. The user can press Choose on one, which drafts a reply; it never blocks you. Say which option you recommend in prose too.

```
{ "caption": string, "criteria": [string, ...],
  "options": [{ "id": string, "name": string, "cells": [string, ...], "recommended"?: boolean }, ...] }
```

- `criteria`: 1 to 8. `options`: 2 to 4.
- `id` at most 8 characters, unique within the block. Short ids such as `a`, `b` read best.
- `cells` has exactly one non-blank string per criterion, in the same order (write `-` for an empty cell).
- At most one option has `"recommended": true`.

```json
{
  "caption": "Cache for the search API",
  "criteria": ["p95 latency", "Ops cost", "Effort"],
  "options": [
    { "id": "a", "name": "Redis", "cells": ["4 ms", "Already deployed", "2 days"], "recommended": true },
    { "id": "b", "name": "In-process LRU", "cells": ["1 ms", "None", "1 day"] }
  ]
}
```

## decision

A settled decision, recorded once it is made.

```
{ "decided": string, "because": string, "rejected"?: [string, ...], "revisit_if"?: string, "supersedes"?: string }
```

- `rejected`: at most 6 entries.
- `supersedes`: the id of the document this decision replaces, at most 64 characters. In chat it is display only.

```json
{
  "decided": "Use Redis for the search cache",
  "because": "It is already deployed and meets the 10 ms p95 target",
  "rejected": ["In-process LRU", "Memcached"],
  "revisit_if": "Hit rate stays under 60% for a week"
}
```

## plan

Steps against days or weeks, with a line for today.

```
{ "caption": string, "unit": "day" | "week",
  "steps": [{ "name": string, "start": integer | "Mon".."Sun", "days"?: integer, "weeks"?: integer, "visible"?: boolean }, ...] }
```

- `steps`: 1 to 12.
- `start`: a whole number from 0, the offset from today (unit `day`) or this week (unit `week`); or, with unit `day` only, a weekday name, exactly `Mon`, `Tue`, `Wed`, `Thu`, `Fri`, `Sat` or `Sun`.
- Each step has exactly the length key for its unit: `days` from 1 to 14 for `day`, `weeks` from 1 to 12 for `week`. The other key is an error.
- At most one step has `"visible": true`: the step the user will see happen.

```json
{
  "caption": "Cache rollout",
  "unit": "day",
  "steps": [
    { "name": "Build behind a flag", "start": 0, "days": 3 },
    { "name": "Enable for staff", "start": "Thu", "days": 1, "visible": true },
    { "name": "Enable for everyone", "start": 5, "days": 2 }
  ]
}
```

## compare

Two images, or two text files, side by side or on a slider.

```
{ "before": path, "after": path, "labels"?: [string, string], "alt"?: [string, string], "mode"?: "side" | "slider" }
```

- Both paths are images (png, jpg, jpeg, gif, webp, any case) or both are text files; mixing them is an error at `after`.
- `labels` and `alt` have exactly 2 entries, for before and after. Give `alt` for images.

```json
{
  "before": "screenshots/settings-before.png",
  "after": "screenshots/settings-after.png",
  "labels": ["Before", "After"],
  "alt": ["Settings with the old toggle", "Settings with the new toggle"],
  "mode": "slider"
}
```

## annotate

A screenshot with numbered pins.

```
{ "image": path, "alt"?: string, "pins": [{ "x": number, "y": number, "text": string }, ...] }
```

- `pins`: 1 to 12. `x` and `y` are percentages of the image's width and height, from 0 to 100, measured from the top left.

```json
{
  "image": "screenshots/home.png",
  "alt": "Home page after the redesign",
  "pins": [
    { "x": 12, "y": 8, "text": "Logo is now a link home" },
    { "x": 80, "y": 40, "text": "Sign-in moved into the header" }
  ]
}
```

## code

Lines of a workspace file, pinned to a commit. Cite code with this instead of pasting it.

```
{ "path": path, "commit"?: string, "lines": [from, to], "highlight"?: [from, to], "diff"?: { "from": string } }
```

- `commit` and `diff.from`: 7 to 40 hex digits, no spaces. Give `commit`, so the lines stay what you saw.
- `lines`: 1-based and inclusive, `from` no greater than `to`, at most 200 lines.
- `highlight` lies inside `lines`.
- `diff.from` shows the lines as a diff against that commit.

```json
{ "path": "src/search/cache.rs", "commit": "eb25768c", "lines": [40, 72], "highlight": [55, 60] }
```

## metrics

One to four headline numbers.

```
[tile, ...]  or  { "tiles": [tile, ...], "caption"?: string, "source"?: string, "as_of"?: string }
tile: { "label": string, "value": string | number, "delta"?: string | number,
        "tone"?: "better" | "worse" | "neutral", "series"?: [number, ...] }
```

- Tiles: 1 to 4. `series` (a sparkline): 1 to 60 JSON numbers, not formatted strings.
- `{ "items": [...] }` is also read; give `items` or `tiles`, not both.
- Use the object form to give a `source`. `as_of` at most 40 characters.

```json
{
  "tiles": [
    { "label": "p95 latency", "value": "182 ms", "delta": "-24 ms", "tone": "better", "series": [240, 221, 205, 182] },
    { "label": "Error rate", "value": "0.4%", "delta": "+0.1%", "tone": "worse" }
  ],
  "source": "Grafana, api-prod dashboard",
  "as_of": "2026-12-09 14:00 UTC"
}
```

## chart

A bar or line chart. The title states the finding.

```
{ "type": "bar" | "line", "title"?: string, "caption"?: string, "x": [string | number, ...],
  "series": [{ "name": string, "values": [number, ...], "unit"?: string }, ...],
  "highlight"?: { "x": string | number, "label"?: string }, "source"?: string, "as_of"?: string }
```

- `series`: 1 to 3, each with exactly one value per `x` entry, as JSON numbers. At most 400 points in all.
- `highlight.x` is one of the `x` values.
- `as_of` at most 40 characters.

```json
{
  "type": "bar",
  "title": "Build time halved after caching",
  "x": ["Mon", "Tue", "Wed", "Thu"],
  "series": [{ "name": "Build", "values": [312, 298, 160, 151], "unit": "s" }],
  "highlight": { "x": "Wed", "label": "Cache on" },
  "source": "CI timings, main branch"
}
```

## table

Rows under columns, inline or read from a workspace file.

```
{ "caption"?: string,
  "columns": [{ "key": string, "label"?: string, "unit"?: string, "mono"?: boolean,
                "align"?: "left" | "right", "tone"?: "higher-is-better" | "lower-is-better" }, ...],
  "rows"?: [{ <key>: string | number | boolean | null, ... }, ...],
  "source"?: path | { "label": string },
  "sort"?: { "key": string, "dir"?: "asc" | "desc" }, "limit"?: integer, "as_of"?: string }
```

- `columns`: 1 to 20, keys unique. `tone` is for signed change columns only.
- `rows` is required unless `source` is a path. Inline `rows`: at most 500. Past about 30 rows, use `"source": "path/to/file.csv"` (a workspace `.csv` or `.json` file) instead of `rows`; that path is also the cited source.
- With inline `rows`, cite the source as `"source": { "label": "..." }`. Inline `rows` with a string `source` is an error.
- `sort.key` is a column key. `limit` is a whole number from 1. `as_of` at most 40 characters.

```json
{
  "caption": "Slowest endpoints",
  "columns": [
    { "key": "route", "label": "Route", "mono": true },
    { "key": "p95", "label": "p95", "unit": "ms" },
    { "key": "delta", "label": "Change", "unit": "ms", "tone": "lower-is-better" }
  ],
  "rows": [
    { "route": "/search", "p95": 412, "delta": 48 },
    { "route": "/export", "p95": 388, "delta": -22 }
  ],
  "sort": { "key": "p95", "dir": "desc" },
  "source": { "label": "APM, last 24 hours" }
}
```

## status

A list of named items and their state.

```
{ "items": [{ "name": string, "state": string, "meta"?: string | number }, ...], "caption"?: string }
```

- `items`: 1 to 100. A bare list of items is also read.
- `state`: `done`, `failed`, `running`, `queued`, `needs-you` or `skipped`.

```json
{
  "items": [
    { "name": "Unit tests", "state": "done", "meta": "412 passed" },
    { "name": "Lint", "state": "failed", "meta": "3 errors" },
    { "name": "Deploy preview", "state": "queued" }
  ]
}
```
