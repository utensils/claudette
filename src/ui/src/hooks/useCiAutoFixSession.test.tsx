// @vitest-environment happy-dom

import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CHAT, session, workspace, WS } from "../components/chat/bots/fixtures";
import { cleanupUi, renderUi } from "../components/ui/test-render";
import { useAppStore } from "../stores/useAppStore";
import { useCiAutoFixSession } from "./useCiAutoFixSession";
import { useQueuedMessageAutoDispatch } from "./useQueuedMessageAutoDispatch";

type Handler = (event: { payload: unknown }) => Promise<void>;
const mocks = vi.hoisted(() => ({
  invoke: vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>(),
  handlers: new Map<string, unknown>(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<object>()),
  invoke: mocks.invoke,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: unknown) => {
    mocks.handlers.set(name, handler);
    return Promise.resolve(() => {});
  }),
}));

const EDITOR = { run_id: "run-1", session_id: "tab-fixer", bot: "Fixer" };
let editor: typeof EDITOR | null;
const sends = () => mocks.invoke.mock.calls.filter(([c]) => c === "send_chat_message").map(([, a]) => a);

function Hooks() {
  useCiAutoFixSession();
  useQueuedMessageAutoDispatch();
  return null;
}

beforeEach(() => {
  editor = EDITOR;
  mocks.invoke.mockReset().mockImplementation(async (cmd) => {
    if (cmd === "get_chat_session") return session(CHAT);
    if (cmd === "get_workspace_turn") return editor;
    if (cmd === "send_chat_message" && editor) throw "workspace_busy: a bot is editing files";
    return null;
  });
  useAppStore.setState({
    workspaces: [workspace()],
    sessionsByWorkspace: { [WS]: [] },
    selectedModel: {},
    selectedModelProvider: {},
    queuedMessages: {},
    queuedMessageAutoDispatchPaused: {},
    workspaceEditors: {},
    workflowRuns: {},
    chatMessages: {},
  });
});
afterEach(cleanupUi);

it.each([null, "gpt-5"])("keeps the backend of a fix that waits for a bot, with model %s", async (model) => {
  await renderUi(<Hooks />);
  const created = mocks.handlers.get("ci-auto-fix-session-created") as Handler;
  await act(async () =>
    created({
      payload: {
        workspace_id: WS, session_id: CHAT, prompt: "Fix CI", failed_checks: [], model, backend_id: "codex",
      },
    }),
  );
  expect(sends()).toHaveLength(1);
  expect(useAppStore.getState().queuedMessages[CHAT]).toHaveLength(1);

  editor = null;
  await act(async () => useAppStore.getState().setWorkspaceEditor(WS, null));
  await act(async () => void (await new Promise((r) => setTimeout(r, 20))));
  expect(sends()).toHaveLength(2);
  expect(sends()[1]).toMatchObject({ content: "Fix CI", backendId: "codex", model });
  // Neither send is the owner's words, also after the wait.
  expect(sends().map((s) => s?.appSent)).toEqual([true, true]);
});

it("saves the model before the tab opens, where its toolbar loads it from", async () => {
  await renderUi(<Hooks />);
  const saved = () =>
    mocks.invoke.mock.calls.filter(([c]) => c === "set_app_setting").map(([, a]) => [a?.key, a?.value]);
  let savedWhenOpened: unknown[] | undefined;
  const stop = useAppStore.subscribe((s) => {
    if (s.sessionsByWorkspace[WS]?.length) savedWhenOpened ??= saved();
  });
  const created = mocks.handlers.get("ci-auto-fix-session-created") as Handler;
  const payload = { workspace_id: WS, session_id: CHAT, prompt: "Fix CI", failed_checks: [] };
  await act(async () => created({ payload: { ...payload, model: "gpt-5", backend_id: "codex" } }));
  stop();
  expect(savedWhenOpened).toEqual([
    [`model:${CHAT}`, "gpt-5"],
    [`model_provider:${CHAT}`, "codex"],
  ]);
});
