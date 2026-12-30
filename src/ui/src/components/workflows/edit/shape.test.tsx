// @vitest-environment happy-dom
import "../../../i18n";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

vi.mock("../../../services/tauri", () => ({}));

import { readWorkflow, WorkflowMap } from "../map";
import { EditorPanel } from "./EditorPanel";
import { everyField } from "./fixtures";
import { readJson } from "./json";

type Path = string[];

/** Every place in `value` that holds a value, objects and lists included. */
function places(value: unknown, path: Path = []): Path[] {
  if (typeof value !== "object" || value === null) return [path];
  return [path, ...Object.entries(value).flatMap(([key, inner]) => places(inner, [...path, key]))];
}

const WRONG: unknown[] = [1.5, -1, "x", true, null, [], [1], [null], {}, { a: 1 }, { a: {} }];

function swapped(path: Path, wrong: unknown): unknown {
  if (path.length === 0) return wrong;
  const def = everyField() as unknown as Record<string, unknown>;
  let at = def;
  for (const key of path.slice(0, -1)) at = at[key] as Record<string, unknown>;
  at[path.at(-1)!] = wrong;
  return def;
}

const nothing = () => {};

/** Draw all the editor draws of a definition: the map, and each panel. */
function drawAll(definition: ReturnType<typeof everyField>) {
  const model = readWorkflow(definition);
  renderToStaticMarkup(<WorkflowMap definition={definition} />);
  for (const selected of [null, ...Object.keys(definition.steps)]) {
    renderToStaticMarkup(
      <EditorPanel
        definition={definition}
        model={model}
        selected={selected}
        problems={[]}
        locked={false}
        bots={null}
        apply={nothing}
        onDelete={nothing}
        onAddOnWay={nothing}
        onAddFirst={nothing}
      />,
    );
  }
}

describe("JSON with a wrong type somewhere", () => {
  it("is reported with its line, or else draws", () => {
    let refused = 0;
    for (const path of places(everyField())) {
      for (const wrong of WRONG) {
        const at = `${path.join(".") || "(all)"} = ${JSON.stringify(wrong)}`;
        const read = readJson(JSON.stringify(swapped(path, wrong), null, 2));
        if ("definition" in read) {
          expect(() => drawAll(read.definition), at).not.toThrow();
          continue;
        }
        refused += 1;
        const problem = read.problem;
        expect(problem.kind, at).toBe("shape");
        // Only a fault of the whole text has no line.
        if (path.length > 0) expect(problem.line, at).toEqual(expect.any(Number));
        if (path[0] === "steps" && path.length > 1) expect(problem, at).toMatchObject({ step: path[1] });
      }
    }
    expect(refused).toBeGreaterThan(300);
  }, 30_000);

  it.each([
    ["steps.fix.session", 1],
    ["steps.fix.exhausted", 5],
    ["steps.fix.max_rounds", {}],
    ["defaults.failed.then", 5],
    ["defaults.failed.retry", {}],
  ])("names %s", (path, wrong) => {
    const read = readJson(JSON.stringify(swapped(path.split("."), wrong), null, 2));
    expect("problem" in read && read.problem.kind).toBe("shape");
  });
});
