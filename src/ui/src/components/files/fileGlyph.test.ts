import { describe, expect, it } from "vitest";
import { fileGlyphFor, folderGlyphFor } from "./fileGlyph";

describe("fileGlyphFor", () => {
  it.each([
    ["Sidebar.tsx", "file-code"],
    ["usage.rs", "file-code"],
    ["tsconfig.json", "file-data"],
    ["config.YAML", "file-data"],
    ["README.md", "file-text"],
    ["hero-mascot.png", "file-image"],
    ["logo.svg", "file-image"],
    ["song.mp3", "file-audio"],
    ["clip.mov", "file-video"],
    ["bundle.tar.gz", "file-archive"],
    ["usage-export.csv", "file-sheet"],
    ["fix.patch", "file-diff"],
    ["Dockerfile", "file-code"],
    ["LICENSE", "file-text"],
    [".gitignore", "file-data"],
    [".bashrc", "file"],
    ["noextension", "file"],
    ["weird.zzz", "file"],
    ["trailingdot.", "file"],
  ])("%s -> %s", (name, glyph) => {
    expect(fileGlyphFor(name)).toBe(glyph);
  });
});

describe("folderGlyphFor", () => {
  it("opens when expanded", () => {
    expect(folderGlyphFor(true)).toBe("folder-open");
    expect(folderGlyphFor(false)).toBe("folder");
  });
});
