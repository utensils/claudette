import type { IconName } from "../ui";

export type FileGlyph = Extract<
  IconName,
  | "file"
  | "file-text"
  | "file-code"
  | "file-data"
  | "file-image"
  | "file-audio"
  | "file-video"
  | "file-archive"
  | "file-sheet"
  | "file-diff"
>;

const BY_EXTENSION = new Map<string, FileGlyph>();
function assign(glyph: FileGlyph, extensions: string): void {
  for (const ext of extensions.split(" ")) BY_EXTENSION.set(ext, glyph);
}

assign("file-text", "md mdx markdown txt rst adoc org rtf log");
assign(
  "file-code",
  "ts tsx mts cts js jsx mjs cjs rs go py rb java kt kts swift c h cc cpp cxx hpp cs php lua sh bash zsh fish ps1 bat cmd sql css scss sass less html htm vue svelte astro dart scala ex exs erl hs ml clj r jl zig nix tf proto graphql gql",
);
assign(
  "file-data",
  "json jsonc json5 yaml yml toml ini cfg conf env xml plist properties editorconfig lock ndjson jsonl",
);
assign("file-image", "png jpg jpeg gif webp avif bmp ico icns svg tif tiff heic");
assign("file-audio", "mp3 wav flac ogg oga m4a aac opus aiff");
assign("file-video", "mp4 mov mkv webm avi m4v wmv");
assign("file-archive", "zip tar gz tgz bz2 xz zst 7z rar jar war dmg iso");
assign("file-sheet", "csv tsv xls xlsx ods numbers parquet");
assign("file-diff", "diff patch");

/** Whole-name matches for files without a useful extension. */
const BY_NAME = new Map<string, FileGlyph>([
  ["dockerfile", "file-code"],
  ["makefile", "file-code"],
  ["justfile", "file-code"],
  ["license", "file-text"],
  ["readme", "file-text"],
  [".gitignore", "file-data"],
  [".gitattributes", "file-data"],
]);

/** Pick the neutral file glyph for a file name (pure; case-insensitive).
 *  Unknown types fall back to the plain `file` glyph. */
export function fileGlyphFor(name: string): FileGlyph {
  const lower = name.toLowerCase();
  const byName = BY_NAME.get(lower);
  if (byName) return byName;
  const dot = lower.lastIndexOf(".");
  // No dot, or a leading dot only (".bashrc"), means no extension.
  if (dot <= 0) return "file";
  return BY_EXTENSION.get(lower.slice(dot + 1)) ?? "file";
}

export function folderGlyphFor(expanded: boolean): "folder" | "folder-open" {
  return expanded ? "folder-open" : "folder";
}
