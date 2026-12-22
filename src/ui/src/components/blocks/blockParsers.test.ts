import { describe, expect, it } from "vitest";
import { parseRichBlock } from "./parse";
import { planLayout } from "./planLayout";
import type { ChoiceSpec, PlanSpec, RichBlockKind, RichBlockSpec } from "./types";

function parse(kind: RichBlockKind, value: unknown) {
  return parseRichBlock(kind, typeof value === "string" ? value : JSON.stringify(value));
}

function ok<K extends RichBlockSpec["kind"]>(kind: RichBlockKind, value: unknown, _k?: K): RichBlockSpec {
  const r = parse(kind, value);
  if (!r.ok) throw new Error(`expected ok, got ${r.error}`);
  return r.spec;
}

function bad(kind: RichBlockKind, value: unknown, field: string) {
  const r = parse(kind, value);
  expect(r.ok).toBe(false);
  if (r.ok) return;
  expect(r.notABlock).toBeUndefined();
  expect(r.field).toBe(field);
  expect(r.error).toContain(field === "" ? "block" : field.split(".")[0].split("[")[0]);
}

describe("callout", () => {
  it("parses each kind", () => {
    for (const kind of ["ask", "risk", "note", "caveat"]) {
      expect(ok("callout", { kind, text: "x", by: "Friday" })).toMatchObject({ level: kind, by: "Friday" });
    }
  });
  it("names the faulty field", () => {
    bad("callout", { kind: "warn", text: "x" }, "kind");
    bad("callout", { kind: "ask", text: " " }, "text");
    bad("callout", { kind: "ask", text: "x".repeat(401) }, "text");
    bad("callout", { kind: "ask", text: "x", by: "y".repeat(41) }, "by");
    bad("callout", [], "");
  });
  it("accepts text at the limit and ignores unknown keys and null", () => {
    expect(ok("callout", { kind: "note", text: "x".repeat(400), by: null, extra: 1 })).toMatchObject({ level: "note" });
  });
  it("treats a body that is not JSON as not a block (old transcripts stay plain)", () => {
    expect(parse("callout", "Heads up: nope")).toMatchObject({ ok: false, notABlock: true });
  });
  it("treats a broken object body as an error, not plain code", () => {
    expect(parse("callout", "{nope")).toMatchObject({ ok: false, field: "" });
  });
});

const CHOICE = {
  caption: "Missed runs",
  criteria: ["Risk", "Size"],
  options: [
    { id: "A", name: "Skip", cells: ["None", "Docs"] },
    { id: "B", name: "Catch up", cells: ["Low", "180 lines"], recommended: true },
  ],
};

describe("choice", () => {
  it("parses options and the recommended one", () => {
    const spec = ok("choice", CHOICE) as ChoiceSpec;
    expect(spec.options.map((o) => o.recommended)).toEqual([false, true]);
  });
  it("names the faulty field", () => {
    bad("choice", { ...CHOICE, caption: "" }, "caption");
    bad("choice", { ...CHOICE, criteria: [] }, "criteria");
    bad("choice", { ...CHOICE, criteria: Array(9).fill("c") }, "criteria");
    bad("choice", { ...CHOICE, options: [CHOICE.options[0]] }, "options");
    bad("choice", { ...CHOICE, options: Array(5).fill(CHOICE.options[0]) }, "options");
    bad("choice", { ...CHOICE, options: [{ ...CHOICE.options[0], id: "123456789" }, CHOICE.options[1]] }, "options[0].id");
    bad("choice", { ...CHOICE, options: [CHOICE.options[0], { ...CHOICE.options[1], id: "A" }] }, "options[1].id");
    bad("choice", { ...CHOICE, options: [CHOICE.options[0], { ...CHOICE.options[1], cells: ["x"] }] }, "options[1].cells");
    bad(
      "choice",
      { ...CHOICE, options: [{ ...CHOICE.options[0], recommended: true }, CHOICE.options[1]] },
      "options[1].recommended",
    );
    bad("choice", { ...CHOICE, options: [CHOICE.options[0], { ...CHOICE.options[1], cells: ["x", 2] }] }, "options[1].cells[1]");
    bad("choice", { ...CHOICE, options: [CHOICE.options[0], { ...CHOICE.options[1], cells: ["x", " "] }] }, "options[1].cells[1]");
    bad("choice", { ...CHOICE, options: [{ ...CHOICE.options[0], name: "" }, CHOICE.options[1]] }, "options[0].name");
    bad("choice", { ...CHOICE, criteria: ["", "Size"] }, "criteria[0]");
    bad("choice", { ...CHOICE, options: ["A", CHOICE.options[1]] }, "options[0]");
    bad("choice", { ...CHOICE, options: [CHOICE.options[0], { ...CHOICE.options[1], recommended: "yes" }] }, "options[1].recommended");
  });
});

describe("decision", () => {
  const D = { decided: "B", because: "no helper", rejected: ["A"], revisit_if: "quit", supersedes: "doc-1" };
  it("parses", () => {
    expect(ok("decision", D)).toMatchObject({ decided: "B", rejected: ["A"], revisitIf: "quit", supersedes: "doc-1" });
    expect(ok("decision", { decided: "B", because: "c" })).toMatchObject({ rejected: [] });
  });
  it("names the faulty field", () => {
    bad("decision", { ...D, decided: "" }, "decided");
    bad("decision", { ...D, because: 3 }, "because");
    bad("decision", { ...D, rejected: Array(7).fill("x") }, "rejected");
    bad("decision", { ...D, rejected: [1] }, "rejected[0]");
    bad("decision", { ...D, revisit_if: 1 }, "revisit_if");
    bad("decision", { ...D, supersedes: 5 }, "supersedes");
    bad("decision", { ...D, supersedes: " " }, "supersedes");
    bad("decision", { ...D, supersedes: "x".repeat(65) }, "supersedes");
  });
});

const PLAN = {
  caption: "This week",
  unit: "day",
  steps: [
    { name: "a", start: "Mon", days: 2 },
    { name: "b", start: 1, days: 1, visible: true },
  ],
};

describe("plan", () => {
  it("parses weekday and offset starts", () => {
    const spec = ok("plan", PLAN) as PlanSpec;
    expect(spec.steps.map((s) => s.start)).toEqual(["Mon", 1]);
    expect(spec.steps.map((s) => s.visible)).toEqual([false, true]);
  });
  it("accepts whole numbers written 1.0", () => {
    expect(ok("plan", '{"caption":"c","unit":"week","steps":[{"name":"a","start":1.0,"weeks":2.0}]}')).toMatchObject({
      unit: "week",
    });
  });
  it("names the faulty field", () => {
    bad("plan", { ...PLAN, unit: "month" }, "unit");
    bad("plan", { ...PLAN, caption: "" }, "caption");
    bad("plan", { ...PLAN, steps: [{ name: "", start: 0, days: 1 }] }, "steps[0].name");
    bad("plan", { ...PLAN, steps: [{ name: "a", start: 0, days: 1, visible: "yes" }] }, "steps[0].visible");
    bad("plan", { ...PLAN, steps: [] }, "steps");
    bad("plan", { ...PLAN, steps: Array(13).fill(PLAN.steps[0]) }, "steps");
    bad("plan", { ...PLAN, steps: [{ name: "a", start: "mon", days: 1 }] }, "steps[0].start");
    bad("plan", { ...PLAN, steps: [{ name: "a", start: -1, days: 1 }] }, "steps[0].start");
    bad("plan", { ...PLAN, steps: [{ name: "a", start: 0.5, days: 1 }] }, "steps[0].start");
    bad("plan", { ...PLAN, unit: "week", steps: [{ name: "a", start: "Mon", weeks: 1 }] }, "steps[0].start");
    bad("plan", { ...PLAN, steps: [{ name: "a", start: 0 }] }, "steps[0].days");
    bad("plan", { ...PLAN, steps: [{ name: "a", start: 0, days: 15 }] }, "steps[0].days");
    bad("plan", { ...PLAN, steps: [{ name: "a", start: 0, days: 0 }] }, "steps[0].days");
    bad("plan", { ...PLAN, steps: [{ name: "a", start: 0, weeks: 1 }] }, "steps[0].weeks");
    bad("plan", { ...PLAN, unit: "week", steps: [{ name: "a", start: 0, days: 1 }] }, "steps[0].days");
    bad("plan", { ...PLAN, unit: "week", steps: [{ name: "a", start: 0, weeks: 13 }] }, "steps[0].weeks");
    bad(
      "plan",
      { ...PLAN, steps: [{ name: "a", start: 0, days: 1, visible: true }, { name: "b", start: 1, days: 1, visible: true }] },
      "steps[1].visible",
    );
  });
});

describe("D16: code and plan fences that are not blocks", () => {
  it.each(["code", "plan"] as const)("%s: plain text, arrays and keyless objects are not blocks", (kind) => {
    for (const body of ["fn main() {}", "[1, 2]", "42", "null", '{"other": 1}', '{"path": null, "steps": null}']) {
      expect(parse(kind, body)).toMatchObject({ ok: false, notABlock: true });
    }
  });
  it("an object with the key is a block, so faults are schema errors", () => {
    expect(parse("code", { path: 5 })).toMatchObject({ ok: false, field: "path" });
    expect(parse("code", { path: 5 })).not.toHaveProperty("notABlock");
    expect(parse("plan", { steps: "x" })).toMatchObject({ ok: false, field: "caption" });
  });
  it.each(["callout", "choice", "decision", "compare", "annotate"] as const)(
    "%s: a body that is not JSON is not a block (old transcripts stay plain)",
    (kind) => {
      for (const body of ["Which one do you prefer?", "[nope", ""]) {
        expect(parse(kind, body)).toMatchObject({ ok: false, notABlock: true });
      }
    },
  );
  it.each(["callout", "choice", "decision", "compare", "annotate"] as const)(
    "%s: a body that opens like an object but is not JSON is an error, not plain code",
    (kind) => {
      for (const body of ["{nope", '  {"kind": "ask", "text": "x"']) {
        const r = parse(kind, body);
        expect(r).toMatchObject({ ok: false, field: "" });
        expect(r).not.toHaveProperty("notABlock");
        if (!r.ok) expect(r.error).toMatch(/^Not valid JSON/);
      }
    },
  );
  it.each(["code", "plan"] as const)("%s: a broken object body stays plain code", (kind) => {
    expect(parse(kind, "{nope")).toMatchObject({ ok: false, notABlock: true });
  });
  it.each(["callout", "choice", "decision", "compare", "annotate", "code", "plan"] as const)(
    "%s: JSON that parses but fails the schema is still a validation error",
    (kind) => {
      const bad = parse(kind, kind === "code" ? { path: 5 } : kind === "plan" ? { steps: "x" } : { nonsense: 1 });
      expect(bad).toMatchObject({ ok: false });
      expect(bad).not.toHaveProperty("notABlock");
    },
  );
  it.each(["metrics", "chart", "table", "status"] as const)(
    "%s: the original kinds keep reporting invalid JSON as an error",
    (kind) => {
      expect(parse(kind, "{")).toMatchObject({ ok: false, field: "" });
      expect(parse(kind, "{")).not.toHaveProperty("notABlock");
    },
  );
});

describe("compare", () => {
  const C = { before: "a.png", after: "b.jpg", labels: ["Old", "New"], alt: ["x", "y"], mode: "slider" };
  it("parses images and text pairs", () => {
    expect(ok("compare", C)).toMatchObject({ media: "image", mode: "slider", labels: ["Old", "New"] });
    expect(ok("compare", { before: "a.rs", after: "b.rs" })).toMatchObject({ media: "text", mode: "side" });
  });
  it("names the faulty field", () => {
    bad("compare", { ...C, before: "../a.png" }, "before");
    bad("compare", { ...C, after: "https://x/b.png" }, "after");
    bad("compare", { ...C, after: "b.txt" }, "after");
    bad("compare", { ...C, labels: ["one"] }, "labels");
    bad("compare", { ...C, alt: ["a", 2] }, "alt[1]");
    bad("compare", { ...C, mode: "swipe" }, "mode");
  });
});

describe("annotate", () => {
  const A = { image: "s.png", alt: "shot", pins: [{ x: 0, y: 100, text: "n" }] };
  it("parses", () => {
    expect(ok("annotate", A)).toMatchObject({ image: "s.png", pins: [{ x: 0, y: 100, text: "n" }] });
  });
  it("names the faulty field", () => {
    bad("annotate", { ...A, image: "/abs.png" }, "image");
    bad("annotate", { ...A, alt: 5 }, "alt");
    bad("annotate", { ...A, pins: [{ x: "5", y: 0, text: "n" }] }, "pins[0].x");
    bad("annotate", { ...A, pins: [] }, "pins");
    bad("annotate", { ...A, pins: Array(13).fill(A.pins[0]) }, "pins");
    bad("annotate", { ...A, pins: [{ x: 101, y: 0, text: "n" }] }, "pins[0].x");
    bad("annotate", { ...A, pins: [{ x: 0, y: -1, text: "n" }] }, "pins[0].y");
    bad("annotate", { ...A, pins: [{ x: 0, y: 0, text: "" }] }, "pins[0].text");
  });
});

describe("code", () => {
  const C = { path: "src/a.rs", commit: "3f9c2a1", lines: [41, 47], highlight: [43, 44], diff: { from: "abcdef0" } };
  it("parses", () => {
    expect(ok("code", C)).toMatchObject({
      path: "src/a.rs",
      commit: "3f9c2a1",
      from: 41,
      to: 47,
      highlight: { from: 43, to: 44 },
      diffFrom: "abcdef0",
    });
    expect(ok("code", { path: "a", lines: [1, 200] })).toMatchObject({ commit: undefined });
  });
  it("names the faulty field", () => {
    bad("code", { ...C, path: "../x" }, "path");
    bad("code", { ...C, commit: "xyz1234" }, "commit");
    bad("code", { ...C, commit: "abc12" }, "commit");
    bad("code", { ...C, commit: "a".repeat(41) }, "commit");
    bad("code", { ...C, lines: undefined }, "lines");
    bad("code", { ...C, lines: [0, 3] }, "lines[0]");
    bad("code", { ...C, lines: [5, 4] }, "lines[1]");
    bad("code", { ...C, lines: [1, 201], highlight: undefined }, "lines[1]");
    bad("code", { ...C, highlight: [40, 44] }, "highlight[0]");
    bad("code", { ...C, highlight: [43, 48] }, "highlight[1]");
    bad("code", { ...C, diff: { from: "zz" } }, "diff.from");
    bad("code", { ...C, diff: "abcdef0" }, "diff");
    bad("code", { ...C, highlight: [44, 43] }, "highlight[1]");
    bad("code", { ...C, commit: " 3f9c2a1" }, "commit");
    bad("code", { ...C, commit: "3f9c2a1 " }, "commit");
    bad("code", { ...C, diff: { from: " abcdef0" } }, "diff.from");
    bad("code", { ...C, diff: { from: "abcdef0\n" } }, "diff.from");
  });
});

describe("source and as_of", () => {
  const TILES = [{ label: "a", value: 1 }];
  it("metrics accepts a bare array, items, or tiles, with source and as_of", () => {
    expect(ok("metrics", TILES)).not.toHaveProperty("source", "x");
    expect(ok("metrics", TILES)).toMatchObject({ kind: "metrics" });
    expect(ok("metrics", { items: TILES, source: "scheduler_runs", as_of: "Dec 9" })).toMatchObject({
      source: "scheduler_runs",
      asOf: "Dec 9",
    });
    expect(ok("metrics", { tiles: TILES, caption: "c", source: "q" })).toMatchObject({ caption: "c", source: "q" });
  });
  it("metrics rejects items and tiles together at tiles", () => {
    bad("metrics", { items: TILES, tiles: TILES }, "tiles");
  });
  it("metrics with neither items nor tiles fails at tiles", () => {
    bad("metrics", { caption: "c" }, "tiles");
  });
  it("as_of is capped at 40 on every block that takes it", () => {
    const long = "x".repeat(41);
    const chart = { type: "bar", x: ["a"], series: [{ name: "s", values: [1] }] };
    bad("chart", { ...chart, as_of: long }, "as_of");
    bad("table", { columns: [{ key: "a" }], rows: [], as_of: long }, "as_of");
    expect(ok("chart", { ...chart, as_of: "x".repeat(40) })).toMatchObject({ asOf: "x".repeat(40) });
  });
  it("tile faults name the key they were given under", () => {
    bad("metrics", { tiles: [{ value: 1 }] }, "tiles[0].label");
    bad("metrics", [{ value: 1 }], "items[0].label");
  });
  it("a URL-like source is an error", () => {
    for (const source of ["https://x.io", "data:text/plain,x", "file:///etc/passwd", "mailto:a@b.c", "s3://bucket/key"]) {
      bad("metrics", { items: TILES, source }, "source");
    }
    bad("metrics", { items: TILES, as_of: "x".repeat(41) }, "as_of");
    bad("metrics", { items: TILES, source: " " }, "source");
  });
  it("chart takes source and as_of", () => {
    const chart = { type: "bar", x: ["a"], series: [{ name: "s", values: [1] }] };
    expect(ok("chart", { ...chart, source: "ci", as_of: "today" })).toMatchObject({ source: "ci", asOf: "today" });
    bad("chart", { ...chart, source: "http://x" }, "source");
  });
  it("table: a string source is a path, an object source is a citation", () => {
    const cols = [{ key: "a" }];
    expect(ok("table", { columns: cols, source: "data/t.csv", as_of: "Dec 9" })).toMatchObject({
      source: "data/t.csv",
      asOf: "Dec 9",
    });
    expect(ok("table", { columns: cols, rows: [{ a: 1 }], source: { label: "runs table" } })).toMatchObject({
      sourceLabel: "runs table",
      source: undefined,
    });
    bad("table", { columns: cols, rows: [{ a: 1 }], source: "data/t.csv" }, "source");
    bad("table", { columns: cols, rows: [{ a: 1 }], source: { label: "https://x" } }, "source.label");
    bad("table", { columns: cols, rows: [{ a: 1 }], source: {} }, "source.label");
    bad("table", { columns: cols, source: "https://x/t.csv" }, "source");
  });
  it("existing fields report their path", () => {
    bad("chart", { type: "pie" }, "type");
    bad("table", { columns: [{ key: "a" }, { key: "a" }], rows: [] }, "columns[1].key");
  });
});

describe("planLayout", () => {
  const monday = new Date(2026, 11, 7); // Mon 7 Dec 2026
  const wednesday = new Date(2026, 11, 9, 12); // noon: the middle of its column
  const plan = (unit: "day" | "week", steps: PlanSpec["steps"]): PlanSpec => ({ kind: "plan", caption: "c", unit, steps });
  it("weekday starts use a Mon..Sun axis with today inside its column", () => {
    const l = planLayout(plan("day", [{ name: "a", start: "Thu", length: 1, visible: true }]), wednesday);
    expect(l.weekdayAxis).toBe(true);
    expect(l.columns).toBe(5);
    expect(l.bars[0]).toEqual({ startCol: 3, span: 1 });
    expect(l.today).toBeCloseTo(2.5 / 5);
  });
  it("offsets count from today, so the axis starts on today's weekday", () => {
    const l = planLayout(plan("day", [{ name: "a", start: 2, length: 3, visible: false }]), wednesday);
    expect(l.weekdayAxis).toBe(false);
    expect(l.columnIds.slice(0, 3)).toEqual([2, 3, 4]);
    expect(l.bars[0]).toEqual({ startCol: 2, span: 3 });
    expect(l.today).toBeCloseTo(0.5 / 5);
  });
  it("mixed starts convert offsets onto the weekday axis", () => {
    const l = planLayout(
      plan("day", [
        { name: "a", start: "Mon", length: 1, visible: false },
        { name: "b", start: 1, length: 2, visible: false },
      ]),
      monday,
    );
    expect(l.bars[1]).toEqual({ startCol: 1, span: 2 });
  });
  it("week plans lay weeks out from this week and keep today inside the first", () => {
    const l = planLayout(plan("week", [{ name: "a", start: 1, length: 2, visible: false }]), wednesday);
    expect(l.columns).toBe(4);
    expect(l.bars[0]).toEqual({ startCol: 1, span: 2 });
    expect(l.today).toBeGreaterThan(0);
    expect(l.today).toBeLessThan(1 / 4);
  });
  it("places today at the moment of the local day, for days and weeks", () => {
    const early = new Date(2026, 11, 10, 0, 12); // Thu 00:12
    const days = planLayout(plan("day", [{ name: "a", start: "Mon", length: 5, visible: false }]), early);
    expect(days.today).toBeCloseTo((3 + 12 / 1440) / 5, 6);
    const weeks = planLayout(plan("week", [{ name: "a", start: 0, length: 4, visible: false }]), early);
    expect(weeks.today).toBeCloseTo((3 + 12 / 1440) / 7 / 4, 6);
  });
  it("clips a far-off step instead of drawing a huge axis", () => {
    const l = planLayout(plan("day", [{ name: "a", start: 100000, length: 3, visible: false }]), monday);
    expect(l.columns).toBe(60);
    expect(l.bars[0].span).toBe(0);
  });
});
