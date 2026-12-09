import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";

const dir = __dirname;

function cssFiles(d: string): string[] {
  return readdirSync(d, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? cssFiles(join(d, e.name)) : e.name.endsWith(".css") ? [join(d, e.name)] : [],
  );
}

interface Rule {
  file: string;
  selector: string;
  body: string;
}

function rules(path: string): Rule[] {
  const css = readFileSync(path, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const out: Rule[] = [];
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    out.push({ file: relative(dir, path), selector: m[1].trim().replace(/\s+/g, " "), body: m[2] });
  }
  return out;
}

const all = cssFiles(dir).flatMap(rules);
const nonTheme = all.filter((r) => r.file !== "theme.css");
const find = (file: string, selector: string): Rule => {
  const rule = all.find((r) => r.file === file && r.selector === selector);
  if (!rule) throw new Error(`no rule ${selector} in ${file}`);
  return rule;
};

describe("coral is reserved for the primary action", () => {
  it("is referenced only by the primary pill, the send button and a switch that is on", () => {
    const users = nonTheme
      .filter((r) => r.body.includes("--accent-primary"))
      .map((r) => `${r.file} ${r.selector}`)
      .sort();
    expect(users).toEqual([
      "PillButton.module.css .primary",
      "SendButton.module.css .send",
      "Switch.module.css .on",
    ]);
  });

  it("has its hex only in the coral and running-status tokens", () => {
    const theme = readFileSync(join(dir, "theme.css"), "utf8");
    const coral = /--accent-primary:\s*(#[0-9a-f]{6})/i.exec(theme)?.[1];
    expect(coral).toBeDefined();
    const lines = theme.split("\n").filter((l) => l.toLowerCase().includes(coral!.toLowerCase()));
    expect(lines.map((l) => l.trim().split(":")[0])).toEqual(["--accent-primary", "--status-running"]);
  });

  it("uses the running-status token only for the pixel glyph", () => {
    const users = nonTheme.filter((r) => r.body.includes("--status-running")).map((r) => r.file);
    expect([...new Set(users)]).toEqual(["StatusGlyph.module.css"]);
  });
});

describe("every tappable primitive is at least 44 by 44pt", () => {
  const TAPPABLE: Array<[string, string, "both" | "height"]> = [
    ["PillButton.module.css", ".pill", "both"],
    ["IconButton.module.css", ".button", "both"],
    ["SendButton.module.css", ".button", "both"],
    ["Switch.module.css", ".button", "both"],
    ["SegmentedControl.module.css", ".segment", "both"],
    ["TabBar.module.css", ".tab", "both"],
    ["GroupedList.module.css", ".row", "height"],
    ["TextInputRow.module.css", ".input", "height"],
  ];
  it.each(TAPPABLE)("%s %s", (file, selector, axes) => {
    const { body } = find(file, selector);
    const sized = (prop: string) =>
      new RegExp(`(?:^|[;\\s])${prop}:\\s*var\\(--tap-min\\)`).test(body);
    expect(sized("min-height") || sized("height")).toBe(true);
    if (axes === "both") expect(sized("min-width") || sized("width")).toBe(true);
  });

  it("defines the minimum as 44px", () => {
    expect(readFileSync(join(dir, "theme.css"), "utf8")).toMatch(/--tap-min:\s*44px/);
  });
});

describe("text follows Dynamic Type", () => {
  // The tab badge is the one fixed size: a badge is an icon-sized mark.
  const FIXED_OK = new Set(["TabBar.module.css .badge"]);
  it("sets no font size in px outside the theme and the tab badge", () => {
    const offenders = nonTheme
      .filter((r) => /font-size:\s*[\d.]+px/.test(r.body) && !FIXED_OK.has(`${r.file} ${r.selector}`))
      .map((r) => `${r.file} ${r.selector}`);
    expect(offenders).toEqual([]);
  });

  it("puts the iOS body font keyword on the root, with a 17px fallback", () => {
    const theme = readFileSync(join(dir, "theme.css"), "utf8");
    expect(theme).toMatch(/@supports \(font: -apple-system-body\)\s*\{\s*:root\s*\{\s*font:\s*-apple-system-body;/);
    expect(theme).toMatch(/:root\s*\{[^}]*font-size:\s*17px;/);
  });
});

describe("text colour", () => {
  it("never uses --text-faint for text (it is below 4.5:1)", () => {
    const offenders = nonTheme
      .filter((r) => /(^|[;\s])color:\s*var\(--text-faint\)/.test(r.body))
      .map((r) => `${r.file} ${r.selector}`);
    expect(offenders).toEqual([]);
  });
});

describe("safe areas", () => {
  it.each([
    ["NavBar.module.css", ".bar", "--safe-top"],
    ["TabBar.module.css", ".bar", "--safe-bottom"],
    ["BottomSheet.module.css", ".sheet", "--safe-bottom"],
    ["Composer.module.css", ".composer", "--safe-bottom"],
  ])("%s %s pads for %s", (file, selector, token) => {
    expect(find(file, selector).body).toContain(`var(${token})`);
  });
});
