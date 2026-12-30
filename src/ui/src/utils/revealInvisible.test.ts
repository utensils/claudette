import { describe, expect, it } from "vitest";
import { revealHidden, revealInvisible } from "./revealInvisible";

describe("revealHidden", () => {
  it("shows a joiner that builds no emoji, and leaves emoji, letters and line breaks", () => {
    const plain = "👩🏽‍💻 👨‍👩‍👧 ❤️‍🔥 Überprüfung 検証\n\tnext";
    expect(revealHidden(plain)).toBe(plain);
    expect(revealHidden("ma\u200dke 👩\u200dx")).toBe("ma⟨U+200D⟩ke 👩⟨U+200D⟩x");
  });

  it("shows what revealInvisible shows, and tags, fillers and separators", () => {
    expect(revealInvisible("a\u202eb\u200d")).toBe("a⟨U+202E⟩b\u200d");
    expect(revealHidden("a\u202eb\u{e0041}\u3164\u2028")).toBe(
      "a⟨U+202E⟩b⟨U+E0041⟩⟨U+3164⟩⟨U+2028⟩",
    );
  });
});
