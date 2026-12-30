import { describe, expect, it } from "vitest";
import { ICON_PATHS } from "./icons";
import { readDesktop } from "./desktop";

describe("icon set matches the desktop glyphs", () => {
  const desktop = JSON.parse(readDesktop("components/ui/glyphs/glyphs.json")) as Record<
    string,
    { svg: string }
  >;

  it.each(Object.entries(ICON_PATHS))("%s has the desktop's paths", (name, svg) => {
    expect(desktop[name], `no desktop glyph named ${name}`).toBeDefined();
    expect(svg).toBe(desktop[name].svg);
  });
});
