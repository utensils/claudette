/**
 * Whether chat draws ```metrics / ```chart / ```table / ```status fences as
 * data blocks. Backed by the `rich_blocks_enabled` app setting (absent = on).
 * When off, those fences render as ordinary code blocks.
 *
 * Placeholder: always on until the settings wiring lands.
 */
export function useRichBlocksEnabled(): boolean {
  return true;
}
