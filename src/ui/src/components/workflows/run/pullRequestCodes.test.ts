import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import en from "../../../locales/en/workflowRun.json";
import { noPullRequest } from "./pullRequestText";
import type { RunWords } from "./runModel";

/** The values of the constants in a file's `mod code`. */
function codes(path: string): string[] {
  const source = readFileSync(new URL(path, import.meta.url), "utf8");
  const module = /pub mod code \{([\s\S]*?)\n\s*pub const ALL|pub mod code \{([\s\S]*?)\n\}/.exec(source);
  const body = module?.[1] ?? module?.[2] ?? "";
  return [...body.matchAll(/pub const \w+: &str = "(\w+)";/g)].map((m) => m[1]);
}

describe("why there is no pull request", () => {
  it("has words for every code the Rust source has, and no others", () => {
    const rust = [...codes("../../../../../git/push.rs"), ...codes("../../../../../workflow/pull_request.rs")];
    expect(rust).toHaveLength(22);
    const { other, ...known } = en.pull_request.why;
    expect(other).toContain("{{code}}");
    expect(Object.keys(known).sort()).toEqual([...rust].sort());
  });

  it("shows each code its own words, not the ones for an unknown code", () => {
    const t = (key: string) => key;
    const words = { t, tw: t } as unknown as RunWords;
    for (const code of Object.keys(en.pull_request.why).filter((c) => c !== "other")) {
      expect(noPullRequest(words, { history: [] }, code, null).what).toBe(`pull_request.why.${code}`);
    }
  });
});
