import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { readWorkspaceFile, readWorkspaceFileBytes } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { SpecError } from "../../blocks/fields";
import type { BlockHost, TranslateParams } from "../../blocks/host";

const IMAGE_MIME: Record<string, string> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
};

/**
 * The transcript's `BlockHost`: files come from the selected workspace,
 * strings from the `chat` namespace, the clipboard from Tauri. Choose,
 * open-in-editor and code excerpts arrive with the chat wiring (the chat-wiring issue) and
 * the code-excerpt command (the code-excerpt issue); until then the blocks that need them
 * hide the control or report the read as unavailable.
 */
export function useChatBlockHost(): BlockHost {
  const { t: translate } = useTranslation("chat");
  // The kit's keys are plain strings (some are built per kind), so the
  // typed-key signature is widened here once.
  const t = translate as unknown as (key: string, params?: TranslateParams) => string;
  const selectedId = useAppStore((s) => s.selectedWorkspaceId);
  // Keyed on the workspace so a mounted block re-reads when it changes.
  return useMemo<BlockHost>(() => {
    const workspaceId = (path: string): string => {
      const id = selectedId;
      // A SpecError shows its message as is, without "Couldn't read …".
      if (!id) throw new SpecError(t("rich_block_no_workspace", { path }));
      return id;
    };
    return {
      t: (key, params) => t(key, params),
      readTextFile: async (path) => {
        const file = await readWorkspaceFile(workspaceId(path), path);
        return { content: file.content, is_binary: file.is_binary, truncated: file.truncated };
      },
      readImage: async (path) => {
        const file = await readWorkspaceFileBytes(workspaceId(path), path);
        const ext = path.slice(path.lastIndexOf(".") + 1).toLowerCase();
        return `data:${IMAGE_MIME[ext] ?? "application/octet-stream"};base64,${file.bytes_b64}`;
      },
      readCodeExcerpt: () => Promise.reject(new Error("code excerpts are not wired into chat yet")),
      now: () => new Date(),
      copyText: (text) => writeText(text),
    };
  }, [t, selectedId]);
}
