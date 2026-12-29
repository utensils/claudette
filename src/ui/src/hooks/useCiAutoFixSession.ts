import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import i18n from "../i18n";
import { isWorkspaceBusyError, loadWorkspaceTurn } from "../components/chat/bots/workspaceTurn";
import { shouldDisable1mContext } from "../components/chat/chatHelpers";
import { getChatSession, sendChatMessage, setAppSetting } from "../services/tauri";
import { useAppStore } from "../stores/useAppStore";
import type { CiCheck } from "../types/plugin";

interface CiAutoFixSessionCreatedPayload {
  workspace_id: string;
  session_id: string;
  prompt: string;
  failed_checks: CiCheck[];
  model: string | null;
  backend_id: string | null;
}

export function useCiAutoFixSession() {
  useEffect(() => {
    let active = true;

    const unlistenPromise = listen<CiAutoFixSessionCreatedPayload>(
      "ci-auto-fix-session-created",
      async (event) => {
        if (!active) return;

        const { workspace_id, session_id, prompt, model, backend_id } =
          event.payload;
        const store = useAppStore.getState();

        try {
          const session = await getChatSession(session_id);
          if (!active) return;

          // Saved before the tab opens: its toolbar loads the model from there,
          // and would replace the one of a prompt that waits for a bot.
          if (model) {
            await setAppSetting(`model:${session_id}`, model);
            if (backend_id) await setAppSetting(`model_provider:${session_id}`, backend_id);
            if (!active) return;
          }

          store.addChatSession(session);
          store.selectSession(workspace_id, session_id);

          const disable1mContext = shouldDisable1mContext(model);
          // Auto-fix sessions intentionally use the backend defaults for
          // permissionLevel / thinkingEnabled / planMode / fastMode rather
          // than inheriting the user's current chat toolbar state. This is
          // a brand-new session triggered by a background poll — there is
          // no per-tab UI state to inherit, and "safe defaults" (full perms
          // off, no plan/fast/thinking forced) is the right baseline for an
          // automated, non-interactive launch. Only model + backend + the
          // 1M-context disable flag are passed; the rest stay at backend
          // defaults so a user enabling e.g. plan mode for their chats
          // doesn't suddenly force every auto-fix into plan mode too.
          await sendChatMessage(
            session_id,
            prompt,
            undefined,
            undefined,
            model ?? undefined,
            undefined,
            undefined,
            undefined,
            undefined,
            undefined,
            disable1mContext || undefined,
            backend_id ?? undefined,
            undefined,
            undefined,
            /* appSent */ true,
          );

          if (active) {
            store.addToast(i18n.t("settings:ci_auto_fix_session_created"));
          }
        } catch (e) {
          if (isWorkspaceBusyError(e)) {
            // A bot edits files there. The prompt goes out when it is done.
            if (model) store.setSelectedModel(session_id, model, backend_id ?? undefined);
            else if (backend_id) store.setSelectedModelProvider(session_id, backend_id);
            const known = await loadWorkspaceTurn(workspace_id);
            store.returnQueuedMessage(session_id, { id: crypto.randomUUID(), content: prompt, appSent: true }, !known);
            return;
          }
          console.error("CI auto-fix session creation failed:", e);
        }
      },
    );

    return () => {
      active = false;
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);
}
