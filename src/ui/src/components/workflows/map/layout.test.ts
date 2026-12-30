import { describe, expect, it } from "vitest";
import { builtins, loops, twentySteps } from "./fixtures";
import { geometryProblems } from "./geometry";
import { layout, MAX_LANES, type Layout, type Sizes } from "./layout";
import { mapLayout } from "./mapLayout";
import { readWorkflow } from "./model";
import { topology, type Topology } from "./topology";

const shape = (definition: unknown) => topology(readWorkflow(definition));

function sizes(t: Topology, node = () => ({ w: 90, h: 56 }), label = () => ({ w: 70, h: 18 })): Sizes {
  const nodes = new Map([...t.main, ...t.side].map((n) => [n.key, n.step?.kind === "end" ? { w: 80, h: 28 } : node()]));
  const labels = new Map(t.links.map((l) => [l.id, label()]));
  return {
    node: (key) => nodes.get(key)!,
    label: (id) => labels.get(id) ?? null,
    mainWidth: 316,
    sideWidth: 264,
    top: 30,
  };
}

const draw = (definition: unknown) => {
  const t = shape(definition);
  return { t, placed: layout(t, sizes(t)) };
};

const ids = (nodes: Topology["main"]) => nodes.map((n) => n.step?.id ?? "ask_owner");

describe("topology", () => {
  it("runs Plan to PR's main path straight down, with side steps apart", () => {
    const t = shape(builtins.planToPr);
    expect(ids(t.main)).toEqual(["plan", "approve_plan", "implement", "checks", "review", "approve", "open_pr", "done"]);
    expect(ids(t.side)).toEqual(["incorporate", "ask_rounds", "stopped"]);
    expect(t.lost).toEqual([]);
  });

  it("takes the best result that can still reach a done end", () => {
    const t = shape({
      start: "a",
      steps: {
        a: { type: "gate", on: { approve: "b", skip: "c" } },
        b: { type: "end", stage: "backlog" },
        c: { type: "end", stage: "done" },
      },
    });
    expect(ids(t.main)).toEqual(["a", "c"]);
  });

  it("separates a step nothing leads to", () => {
    const t = shape({
      start: "a",
      steps: { a: { type: "gate", on: { approve: "done" } }, done: { type: "end", stage: "done" }, lonely: { type: "gate", on: { approve: "done" } } },
    });
    expect(ids(t.lost)).toEqual(["lonely"]);
    expect(t.links.map((l) => l.from)).not.toContain("s:lonely");
  });

  it("draws no line to a missing target, and counts a failure target as led to", () => {
    const t = shape({
      start: "a",
      defaults: { failed: { retry: 1, then: "rescue" } },
      steps: {
        a: { type: "agents", on: { answered: "nowhere" } },
        rescue: { type: "gate", on: { approve: "a" } },
      },
    });
    expect(t.lost).toEqual([]);
    expect(ids(t.side)).toEqual(["rescue"]);
    expect(t.links.map((l) => [l.from, l.to])).toEqual([["s:rescue", "s:a"]]);
  });

  it("keeps ask_owner apart from a step with a look-alike id", () => {
    const t = shape({
      start: "a:",
      steps: { "a:": { type: "agents", max_rounds: 1, on: { answered: "a:" } } },
    });
    expect([...t.main, ...t.side].map((n) => n.key)).toEqual(["s:a:", "a:"]);
  });

  it("handles step ids that are object property names", () => {
    const { t, placed } = draw(
      JSON.parse(`{"start":"constructor","steps":{
        "constructor":{"type":"gate","on":{"approve":"__proto__","toString":"hasOwnProperty"}},
        "__proto__":{"type":"gate","on":{"approve":"hasOwnProperty"}},
        "hasOwnProperty":{"type":"end","stage":"done"}}}`),
    );
    expect(ids(t.main)).toEqual(["constructor", "__proto__", "hasOwnProperty"]);
    expect(geometryProblems(placed)).toEqual([]);
  });

  it.each([
    ["not a definition", null, "no_start"],
    ["a string", "nope", "no_start"],
    ["no steps", { start: "a", steps: [] }, "no_start"],
    ["an unknown start", { start: "x", steps: { a: { type: "end" } } }, "no_start"],
    ["a step that is not an object", { start: "a", steps: { a: { type: "end" }, b: 4 } }, "malformed"],
    ["an unknown step type", { start: "a", steps: { a: { type: "magic" } } }, "malformed"],
    ["a target that is not a name", { start: "a", steps: { a: { type: "gate", on: { approve: 3 } } } }, "malformed"],
    [
      "too many steps",
      { start: "n0", steps: Object.fromEntries(Array.from({ length: 61 }, (_, i) => [`n${i}`, { type: "end" }])) },
      "too_busy",
    ],
  ])("falls back to a list for %s", (_name, definition, reason) => {
    const t = shape(definition);
    expect(mapLayout(t, sizes(t)).reason).toBe(reason);
  });
});

describe("layouts that are not shown", () => {
  it("lists a workflow that needs too many lanes", () => {
    // Each step leads back to its mirror, so every jump spans the ones inside it.
    const count = 40;
    const steps: Record<string, unknown> = { done: { type: "end", stage: "done" } };
    for (let i = 0; i < count; i++) {
      const next = i + 1 < count ? `n${i + 1}` : "done";
      steps[`n${i}`] = { type: "gate", on: i >= count / 2 ? { approve: next, back: `n${count - 1 - i}` } : { approve: next } };
    }
    const t = shape({ start: "n0", steps });
    expect(layout(t, sizes(t)).lanes).toBeGreaterThan(MAX_LANES);
    expect(mapLayout(t, sizes(t))).toEqual({ layout: null, reason: "too_busy" });
  });

  it("lists a workflow whose layout fails the check", () => {
    const t = shape(builtins.quickReview);
    expect(mapLayout(t, { ...sizes(t), top: -100 })).toEqual({ layout: null, reason: "geometry" });
  });
});

describe("layout", () => {
  it.each(Object.entries({ ...builtins, twentySteps, loops }))("draws %s with nothing crossed", (_name, definition) => {
    const { t, placed } = draw(definition);
    expect(geometryProblems(placed)).toEqual([]);
    expect(placed.nodes).toHaveLength(t.main.length + t.side.length);
    expect(placed.lines).toHaveLength(t.links.length);
    expect(mapLayout(t, sizes(t)).reason).toBeNull();
  });

  it("puts a side step level with the first step leading to it", () => {
    const { placed } = draw(builtins.quickReview);
    expect(placed.nodes.every((n) => n.column === "main")).toBe(true);
    const plan = draw(builtins.planToPr).placed;
    const at = (key: string) => plan.nodes.find((n) => n.key === key)!;
    expect(at("s:incorporate").column).toBe("side");
    expect(at("s:incorporate").y).toBeGreaterThanOrEqual(at("s:checks").y);
    expect(at("s:incorporate").y).toBeLessThan(at("s:review").y);
  });

  it("widens the gutter for longer labels", () => {
    const t = shape(builtins.planToPr);
    const width = (w: number) => layout(t, sizes(t, undefined, () => ({ w, h: 18 }))).width;
    expect(width(120)).toBeGreaterThan(width(60));
  });

  it("is deterministic", () => {
    expect(draw(loops).placed).toEqual(draw(loops).placed);
  });

  it("draws seeded random graphs with nothing crossed", () => {
    let seed = 1;
    const random = (n: number) => {
      seed = (seed * 48271) % 2147483647;
      return seed % n;
    };
    let drawn = 0;
    for (let round = 0; round < 2500; round++) {
      const count = 1 + random(20);
      const names = Array.from({ length: count }, (_, i) => `n${i}`);
      const target = () => {
        const k = random(count + 4);
        return k < count ? names[k] : ["done", "stopped", "ask_owner", "ghost"][k - count];
      };
      const steps: Record<string, unknown> = { done: { type: "end", stage: "done" }, stopped: { type: "end", stage: "backlog" } };
      for (const name of names) {
        const kind = random(3);
        steps[name] =
          kind === 0
            ? { type: "agents", report: "findings", on: { clean: target(), blocking: target() }, ...(random(3) ? {} : { max_rounds: 2, exhausted: target() }) }
            : kind === 1
              ? { type: "command", on: { passed: target(), failed: target() } }
              : { type: "gate", on: Object.fromEntries(["approve", "b", "c", "d"].slice(0, 1 + random(4)).map((o) => [o, target()])) };
      }
      const t = shape({ start: "n0", steps });
      const placed = layout(
        t,
        sizes(
          t,
          () => ({ w: 90, h: 44 + random(50) }),
          () => ({ w: 20 + random(100), h: random(2) ? 16 : 32 }),
        ),
      );
      if (placed.lanes > MAX_LANES) continue;
      drawn++;
      expect(geometryProblems(placed), `graph ${round}`).toEqual([]);
    }
    expect(drawn).toBeGreaterThan(2000);
  });
});

/** The check has to notice each fault, or the tests above prove nothing. */
describe("geometry check", () => {
  const good = () =>
    draw({
      start: "a",
      steps: {
        a: { type: "gate", on: { approve: "b", no: "c" } },
        b: { type: "gate", on: { approve: "done", no: "c" } },
        c: { type: "gate", on: { again: "a" } },
        done: { type: "end", stage: "done" },
      },
    }).placed;
  const broken = (damage: (l: Layout) => void) => {
    const l = good();
    damage(l);
    return geometryProblems(l).join("\n");
  };
  const wires = (l: Layout) => l.lines.filter((line) => !line.drop);

  it("accepts the undamaged layout", () => expect(geometryProblems(good())).toEqual([]));

  it.each<[string, RegExp, (l: Layout) => void]>([
    ["overlapping steps", /steps .* overlap/, (l) => (l.nodes[1].y -= 60)],
    ["a line through a step", /crosses step/, (l) => (wires(l)[0].points = [[0, 40], [400, 40]])],
    ["a line through a label", /crosses the label/, (l) => (wires(l)[0].points = [[320, wires(l)[1].label!.y + 9], [500, wires(l)[1].label!.y + 9]])],
    [
      "a shared stretch",
      /share a stretch/,
      (l) => {
        const [first] = wires(l);
        const other = wires(l).find((w) => w.to !== first.to)!;
        other.points = [[first.points[0][0], first.points[0][1] + 1], [first.points[1][0], first.points[1][1] + 1]];
      },
    ],
    ["overlapping labels", /labels .* overlap/, (l) => (wires(l)[1].label = { ...wires(l)[0].label! })],
    ["a label on a step", /is on step/, (l) => (wires(l)[0].label = { x: 10, y: l.nodes[0].y, w: 20, h: 18 })],
    ["something off the map", /outside the map/, (l) => (l.width -= 100)],
  ])("finds %s", (_name, expected, damage) => {
    expect(broken(damage)).toMatch(expected);
  });
});
