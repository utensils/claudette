/**
 * Characters that change how text looks without showing themselves: bidi
 * embeddings, overrides, isolates and marks, zero-width spaces and joiners
 * (not U+200D, which builds emoji), soft hyphens, and C0/C1 controls other
 * than tab and line breaks. A pill shows each as `⟨U+XXXX⟩` so a quote or
 * title cannot visually misstate its content; the prompt keeps the exact
 * text.
 */
const INVISIBLE =
  // eslint-disable-next-line no-control-regex -- matching controls is the point
  /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u00ad\u061c\u180e\u200b\u200c\u200e\u200f\u202a-\u202e\u2060-\u2064\u2066-\u206f\ufeff\ufff9-\ufffb]/g;

/** `ch` as `⟨U+XXXX⟩`. */
const codePoint = (ch: string) =>
  `\u27e8U+${ch.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}\u27e9`;

export function revealInvisible(text: string): string {
  return text.replace(INVISIBLE, codePoint);
}

/**
 * What `revealInvisible` leaves: U+200D outside an emoji, Unicode line and
 * paragraph separators, fillers, variation selectors 17 to 256 and tag
 * characters. The first group is a joiner that builds an emoji, which stays.
 */
const ALSO_HIDDEN =
  /(\p{Extended_Pictographic}(?:\ufe0f|[\u{1f3fb}-\u{1f3ff}])?\u200d(?=\p{Extended_Pictographic}))|\u200d|[\u2028\u2029\u115f\u1160\u3164\uffa0]|[\u{e0000}-\u{e0fff}]/gu;

/**
 * `revealInvisible` for text the reader decides about, such as an import from
 * someone else: it reveals every character that does not show, also those some
 * scripts use.
 */
export function revealHidden(text: string): string {
  return revealInvisible(text).replace(ALSO_HIDDEN, (ch, emoji?: string) => emoji ?? codePoint(ch));
}
