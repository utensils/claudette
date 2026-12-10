import { useContext, useMemo } from "react";
import { ChooseAvailableContext } from "./ChooseAvailableContext";
import { useTranslation } from "react-i18next";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { readWorkspaceCodeExcerpt, readWorkspaceFile, readWorkspaceFileBytes } from "../../../services/tauri";
import { focusChatPrompt } from "../../../utils/focusTargets";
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
 * The transcript's `BlockHost`: files and code excerpts come from the
 * selected workspace only (never a URL), strings from the `chat` namespace,
 * the clipboard from Tauri. Choose adds a reply pill to the selected
 * session's composer (the user sends it); open-in-editor opens the in-app
 * file tab at the line.
 */
export function useChatBlockHost(): BlockHost {
  const { t: translate } = useTranslation("chat");
  // The kit's keys are plain strings (some are built per kind), so the
  // typed-key signature is widened here once.
  const t = translate as unknown as (key: string, params?: TranslateParams) => string;
  const selectedId = useAppStore((s) => s.selectedWorkspaceId);
  // False where no composer is on screen to receive a pick (Files tab preview).
  const chooseAvailable = useContext(ChooseAvailableContext);
  const sessionId = useAppStore((s) =>
    s.selectedWorkspaceId ? (s.selectedSessionIdByWorkspaceId[s.selectedWorkspaceId] ?? null) : null,
  );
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
      readCodeExcerpt: async ({ path, commit, from, to, diffFrom }) =>
        readWorkspaceCodeExcerpt(workspaceId(path), path, from, to, { commit, diffFrom }),
      openFile: selectedId
        ? (path, line) => useAppStore.getState().openFileTab(selectedId, path, { startLine: line, endLine: line })
        : undefined,
      choose: sessionId && chooseAvailable
        ? ({ optionId, optionName, caption }) => {
            useAppStore.getState().addComposerChoice(sessionId, { optionId, optionName, caption });
            focusChatPrompt();
          }
        : undefined,
      now: () => new Date(),
      copyText: (text) => writeText(text),
    };
  }, [t, selectedId, sessionId, chooseAvailable]);
}
