import { afterEach, describe, expect, it, vi } from "vitest";
import { readJson } from "./json";
import { keepLineEndings, syntaxErrorAt } from "./jsonText";

afterEach(() => vi.restoreAllMocks());

describe("where JSON goes wrong", () => {
  const BROKEN: [string, string, number][] = [
    ["a torn object", '{\n  "a": 1\n', 3],
    ["a missing comma", '{\n  "a": 1\n  "b": 2\n}', 3],
    ["a trailing comma", '{\n  "a": [1,\n  ]\n}', 3],
    ["a bare word", '{\n  "a": nope\n}', 2],
    ["an open string", '{\n  "a": "x\n}', 2],
    ["more after the end", "{}\n}", 2],
    ["a key with no quotes", "{\n  a: 1\n}", 2],
  ];

  // Chromium words its message with a position; WebKit, on macOS and Linux, does not.
  describe.each([
    ["WebKit", "JSON Parse error: Expected '}'"],
    ["V8", "Expected ',' or '}' after property value in JSON at position 11 (line 9 column 3)"],
  ])("with the message of %s", (_, message) => {
    it.each(BROKEN)("finds the line of %s", (_, text, line) => {
      vi.spyOn(JSON, "parse").mockImplementationOnce(() => {
        throw new SyntaxError(message);
      });
      expect(readJson(text)).toEqual({ problem: { kind: "syntax", detail: message, line } });
    });
  });

  it("finds nothing in JSON that reads", () => {
    const text = JSON.stringify({ a: [1.5e-3, "\u0001 \" \\", true, null, {}, []], b: -0 }, null, 2);
    expect(syntaxErrorAt(text)).toBeNull();
    expect(syntaxErrorAt("[".repeat(100_000))).toBe(100_000);
  });

  it("agrees with the engine on every cut of a text", () => {
    const text = '{"a":[1.5e-3,"\\u0041\\n",true,null,{}],"b":{"c":-1}}';
    for (let i = 0; i <= text.length; i += 1) {
      for (const cut of [text.slice(0, i), text.slice(i)]) {
        let reads = true;
        try {
          JSON.parse(cut);
        } catch {
          reads = false;
        }
        expect(syntaxErrorAt(cut) === null, cut).toBe(reads);
      }
    }
  });
});

describe("text typed over text with CRLF", () => {
  it("keeps the CRLF a textarea gives back as LF", () => {
    expect(keepLineEndings("a\r\nb", "a\nbc")).toBe("a\r\nbc");
    expect(keepLineEndings("a\nb", "a\nbc")).toBe("a\nbc");
  });
});
