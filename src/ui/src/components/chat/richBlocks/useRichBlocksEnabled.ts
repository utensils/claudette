import { useAppStore } from "../../../stores/useAppStore";

/**
 * Whether chat draws ```metrics / ```chart / ```table / ```status fences as
 * data blocks. Backed by the `rich_blocks_enabled` app setting (absent = on),
 * which App.tsx hydrates into the settings slice once at boot and the
 * Settings → Appearance toggle updates, so code blocks read the store rather
 * than each issuing its own Tauri call. True until hydration says otherwise.
 * When off, those fences render as ordinary code blocks.
 */
export function useRichBlocksEnabled(): boolean {
  return useAppStore((s) => s.richBlocksEnabled);
}
