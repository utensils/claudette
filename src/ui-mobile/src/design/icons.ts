// The stroke icon set the mobile boards use: a subset of the desktop glyphs
// (src/ui/src/components/ui/glyphs/glyphs.json), same 16 grid, same names.
// `icons.drift.test.ts` fails when a path here differs from the desktop's, so
// a glyph redrawn there is redrawn here too. Paths only; stroke, cap and join
// come from `Icon`. A `class="f"` node is filled instead of stroked.
export const ICON_PATHS = {
  "chevron-left": "<path d=\"M10 4l-4 4 4 4\"/>",
  "chevron-right": "<path d=\"M6 4l4 4-4 4\"/>",
  "close": "<path d=\"M4 4l8 8 M12 4l-8 8\"/>",
  "add": "<path d=\"M8 3v10 M3 8h10\"/>",
  "check": "<path d=\"M3 8l3 3 7-7\"/>",
  "more": "<rect class=\"f\" x=\"2.5\" y=\"7\" width=\"2\" height=\"2\"/><rect class=\"f\" x=\"7\" y=\"7\" width=\"2\" height=\"2\"/><rect class=\"f\" x=\"11.5\" y=\"7\" width=\"2\" height=\"2\"/>",
  "search": "<path d=\"M4.25 2.5L9.75 2.5L11.5 4.25L11.5 9.75L9.75 11.5L4.25 11.5L2.5 9.75L2.5 4.25Z\"/><path d=\"M10.5 10.5L14 14\"/>",
  "attach": "<path d=\"M12 7v5l-2 2H7l-2-2V4l2-2h1l2 2v7l-1 1-1-1V6\"/>",
  "voice": "<rect x=\"6\" y=\"2\" width=\"4\" height=\"7\"/><path d=\"M3.5 7v2l2 2.5h5l2-2.5V7 M8 11.5v3\"/>",
  "send": "<path d=\"M8 13.5V3 M3.5 7.5L8 3l4.5 4.5\"/>",
  "stop": "<rect x=\"3\" y=\"3\" width=\"10\" height=\"10\"/>",
  "notify": "<path d=\"M4 11V6l2-3h4l2 3v5l1.5 1.5h-11Z M6.5 14.5h3\"/>",
  "chat": "<path d=\"M2 3h12v8H7l-3 3v-3H2Z\"/>",
  "chat-new": "<path d=\"M2 3h12v8H7l-3 3v-3H2Z\"/><path d=\"M8 5v4 M6 7h4\"/>",
  "file": "<path d=\"M3 2h7l3 3v9H3Z M10 2v3h3\"/>",
  "file-code": "<path d=\"M3 2h7l3 3v9H3Z M10 2v3h3\"/><path d=\"M7 7.5L5.5 9.5 7 11.5 M9 7.5l1.5 2L9 11.5\"/>",
  "file-text": "<path d=\"M3 2h7l3 3v9H3Z M10 2v3h3\"/><path d=\"M5.5 8h5 M5.5 11h3\"/>",
  "folder": "<path d=\"M2 3.5h4l1.5 1.5H14v8.5H2Z\"/>",
  "repository": "<path d=\"M2 3.5h4l1.5 1.5H14v8.5H2Z\"/><rect class=\"f\" x=\"5.5\" y=\"7.5\" width=\"2\" height=\"2\"/><rect class=\"f\" x=\"9.5\" y=\"10\" width=\"2\" height=\"2\"/><path d=\"M6.5 9.5v1.5h3\"/>",
  "terminal": "<path d=\"M2 4l4 4-4 4 M8 12h6\"/>",
  "pause": "<path d=\"M5 3v10 M11 3v10\"/>",
  "warning": "<path d=\"M8 2l6.5 12h-13Z M8 6.5V10\"/><rect class=\"f\" x=\"7.25\" y=\"11.25\" width=\"1.5\" height=\"1.5\"/>",
  "usage": "<path d=\"M2 12.5V9.5L5 6.5h6l3 3v3 M8 11l2.5-2.5\"/>",
  "workflow": "<rect x=\"2\" y=\"2\" width=\"5\" height=\"5\"/><rect x=\"9\" y=\"9\" width=\"5\" height=\"5\"/><path d=\"M4.5 7v4.5H9\"/>",
  "ci-running": "<rect class=\"f\" x=\"2\" y=\"7\" width=\"2\" height=\"2\"/><rect class=\"f\" x=\"7\" y=\"7\" width=\"2\" height=\"2\"/><rect class=\"f\" x=\"12\" y=\"7\" width=\"2\" height=\"2\"/>",
  "pull-request": "<rect class=\"f\" x=\"2.5\" y=\"2\" width=\"3\" height=\"3\"/><rect class=\"f\" x=\"2.5\" y=\"11\" width=\"3\" height=\"3\"/><path d=\"M4 5v6\"/><rect class=\"f\" x=\"10.5\" y=\"11\" width=\"3\" height=\"3\"/><path d=\"M12 11V5.5H7.5 M9 4L7.5 5.5 9 7\"/>",
  "model": "<rect x=\"4\" y=\"4\" width=\"8\" height=\"8\"/><rect class=\"f\" x=\"6.5\" y=\"6.5\" width=\"3\" height=\"3\"/><path d=\"M6 1.5V4 M10 1.5V4 M6 12v2.5 M10 12v2.5 M1.5 6H4 M1.5 10H4 M12 6h2.5 M12 10h2.5\"/>",
} as const satisfies Record<string, string>;

export type IconName = keyof typeof ICON_PATHS;
