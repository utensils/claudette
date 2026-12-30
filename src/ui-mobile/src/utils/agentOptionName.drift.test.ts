import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, it } from "vitest";
import { readDesktop } from "../design/desktop";

it.each(["agentOptionName.ts", "revealInvisible.ts"])("%s is the desktop's, which tests it", (file) => {
  expect(readFileSync(resolve(__dirname, file), "utf8")).toBe(readDesktop(`utils/${file}`));
});
