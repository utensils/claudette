import { describe, expect, it } from "vitest";
import { repairJson } from "./jsonRepair";
import { parseRichBlock } from "./parse";

/**
 * The choice block a Gemini agent wrote on Antigravity: option B's `cells`
 * array is never closed (`..."merge worktree"},{`), so it failed to parse and
 * the chat showed raw JSON where the decision should have been.
 */
const UNCLOSED_CELLS =
  '{"caption":"Scope","criteria":["Lead wakes","Lag"],"options":[' +
  '{"id":"opt-a","name":"Core loop","cells":["~1-2","Eliminated"],"recommended":true},' +
  '{"id":"opt-b","name":"Full pipeline","cells":["~0","Eliminated end-to-end"},' +
  '{"id":"opt-c","name":"Rollover","cells":["~1-2 each","Eliminated"]}]}';

describe("repairJson", () => {
  it("inserts a closer the body skipped", () => {
    expect(repairJson('{"a":["x"}')).toBe('{"a":["x"]}');
    expect(JSON.parse(repairJson(UNCLOSED_CELLS) ?? "")).toMatchObject({
      options: [{ id: "opt-a" }, { id: "opt-b", cells: ["~0", "Eliminated end-to-end"] }, { id: "opt-c" }],
    });
  });
  it("closes brackets left open at the end", () => {
    expect(repairJson('{"a":[1,2')).toBe('{"a":[1,2]}');
  });
  it("drops a trailing comma before a closer", () => {
    expect(repairJson('{"a":[1,2,],}')).toBe('{"a":[1,2]}');
    expect(repairJson('{"a":1,')).toBe('{"a":1}');
  });
  it("leaves brackets and commas inside strings alone", () => {
    expect(repairJson('{"a":"x}],\\"y"')).toBe('{"a":"x}],\\"y"}');
  });
  it("gives up on what it cannot fix", () => {
    expect(repairJson('{"a":"unterminated')).toBeNull();
    expect(repairJson('{"a":1}}')).toBeNull();
    expect(repairJson('{"a":1}')).toBeNull();
  });
});

describe("parseRichBlock with repair", () => {
  it("renders the repaired block only when asked to", () => {
    expect(parseRichBlock("choice", UNCLOSED_CELLS)).toMatchObject({ ok: false, field: "" });
    const r = parseRichBlock("choice", UNCLOSED_CELLS, { repair: true });
    expect(r).toMatchObject({ ok: true, spec: { kind: "choice" } });
  });
  it("still validates the repaired value against the schema", () => {
    const r = parseRichBlock("callout", '{"kind":"warn","text":"x"', { repair: true });
    expect(r).toMatchObject({ ok: false, field: "kind" });
  });
  it("keeps D16: repaired non-block code stays plain", () => {
    expect(parseRichBlock("code", "[1, 2", { repair: true })).toMatchObject({ ok: false, notABlock: true });
    expect(parseRichBlock("code", "fn main() {", { repair: true })).toMatchObject({ ok: false, notABlock: true });
  });
});
