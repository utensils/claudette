import { describe, expect, it } from "vitest";
import type { SlashCommand } from "../../../services/tauri";
import { holdsDocRefsBack } from "./docRefSendPolicy";

const CACHED: SlashCommand[] = [
  { name: "review", description: "", source: "project", aliases: ["rv"] },
];

const held = (input: string, mode: "prompt" | "shell" = "prompt") =>
  holdsDocRefsBack(input, mode, CACHED);

describe("holdsDocRefsBack", () => {
  it("holds pills back for a native command", () => {
    expect(held("/compact")).toBe(true);
    expect(held("/compact now")).toBe(true);
  });

  it("holds pills back for a cached command or its alias, any case", () => {
    expect(held("/review this")).toBe(true);
    expect(held("/RV")).toBe(true);
  });

  it("sends pills with a slash that is not a command", () => {
    expect(held("/unknown/path text")).toBe(false);
    expect(held("/Users/me/a.ts why does this fail?")).toBe(false);
    expect(held("/nosuchcommand")).toBe(false);
  });

  it("holds pills back for @add-dir in every form", () => {
    expect(held("@add-dir ../other")).toBe(true);
    expect(held("@add-dir")).toBe(true);
    expect(held("@add-dir clear")).toBe(true);
    expect(held("/add-dir ../other")).toBe(true);
  });

  it("holds pills back in shell-command mode", () => {
    expect(held("ls -la", "shell")).toBe(true);
  });

  it("sends pills with plain text, mentions included", () => {
    expect(held("Is that production?")).toBe(false);
    expect(held("see @src/a.ts")).toBe(false);
    expect(held("")).toBe(false);
  });
});
