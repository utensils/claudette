import type { ComponentType } from "react";
import { Icon, type IconName, type IconSize } from "../components/ui";

type FileGlyphProps = { size?: IconSize; className?: string };
type IconComponent = ComponentType<FileGlyphProps>;

const EXT_TO_ICON: Record<string, IconName> = {
  // Code
  ts: "file-code",
  tsx: "file-code",
  js: "file-code",
  jsx: "file-code",
  mjs: "file-code",
  cjs: "file-code",
  py: "file-code",
  rb: "file-code",
  rs: "file-code",
  go: "file-code",
  java: "file-code",
  kt: "file-code",
  swift: "file-code",
  c: "file-code",
  h: "file-code",
  cc: "file-code",
  cpp: "file-code",
  hpp: "file-code",
  cs: "file-code",
  php: "file-code",
  sh: "file-code",
  bash: "file-code",
  zsh: "file-code",
  fish: "file-code",
  lua: "file-code",
  pl: "file-code",
  scala: "file-code",
  dart: "file-code",
  vue: "file-code",
  svelte: "file-code",
  css: "file-code",
  scss: "file-code",
  sass: "file-code",
  less: "file-code",
  html: "file-code",
  htm: "file-code",
  sql: "file-code",
  // JSON
  json: "file-data",
  jsonc: "file-data",
  json5: "file-data",
  // Docs / config (text-shaped)
  md: "file-text",
  markdown: "file-text",
  mdx: "file-text",
  txt: "file-text",
  log: "file-text",
  rst: "file-text",
  adoc: "file-text",
  yaml: "file-text",
  yml: "file-text",
  toml: "file-text",
  ini: "file-text",
  env: "file-text",
  conf: "file-text",
  cfg: "file-text",
  pdf: "file-text",
  // Images
  png: "file-image",
  jpg: "file-image",
  jpeg: "file-image",
  gif: "file-image",
  webp: "file-image",
  svg: "file-image",
  ico: "file-image",
  bmp: "file-image",
  // Archives
  zip: "file-archive",
  tar: "file-archive",
  gz: "file-archive",
  bz2: "file-archive",
  "7z": "file-archive",
  rar: "file-archive",
  // Spreadsheets
  csv: "file-sheet",
  tsv: "file-sheet",
  xlsx: "file-sheet",
  xls: "file-sheet",
  // Audio
  mp3: "file-audio",
  wav: "file-audio",
  flac: "file-audio",
  ogg: "file-audio",
  m4a: "file-audio",
  aac: "file-audio",
  // Video
  mp4: "file-video",
  mov: "file-video",
  mkv: "file-video",
  avi: "file-video",
  webm: "file-video",
};

const IMAGE_EXTS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "svg",
  "ico",
  "bmp",
  "avif",
  "apng",
]);

/** Glyph name for a file, chosen by extension. */
export function getFileIconName(filename: string): IconName {
  const dot = filename.lastIndexOf(".");
  if (dot === -1) return "file";
  const ext = filename.slice(dot + 1).toLowerCase();
  return EXT_TO_ICON[ext] ?? "file";
}

const GLYPH_COMPONENTS = new Map<IconName, IconComponent>();

/** A stable module-level component for the file's glyph (`<Icon size={14} />`). */
export function getFileIcon(filename: string): IconComponent {
  const name = getFileIconName(filename);
  let component = GLYPH_COMPONENTS.get(name);
  if (!component) {
    component = function FileGlyph(props: FileGlyphProps) {
      return <Icon name={name} {...props} />;
    };
    GLYPH_COMPONENTS.set(name, component);
  }
  return component;
}

export function isImagePath(filename: string): boolean {
  const dot = filename.lastIndexOf(".");
  if (dot === -1) return false;
  return IMAGE_EXTS.has(filename.slice(dot + 1).toLowerCase());
}

export function imageMediaType(filename: string): string | null {
  const dot = filename.lastIndexOf(".");
  if (dot === -1) return null;
  const ext = filename.slice(dot + 1).toLowerCase();
  switch (ext) {
    case "png":
      return "image/png";
    case "jpg":
    case "jpeg":
      return "image/jpeg";
    case "gif":
      return "image/gif";
    case "webp":
      return "image/webp";
    case "svg":
      return "image/svg+xml";
    case "ico":
      return "image/x-icon";
    case "bmp":
      return "image/bmp";
    case "avif":
      return "image/avif";
    case "apng":
      return "image/apng";
    default:
      return null;
  }
}
