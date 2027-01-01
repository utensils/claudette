// @vitest-environment happy-dom

// Every way a message leaves the chat panel: a message with a bot pill starts
// bots and never reaches the chat's agent, and any other message never starts
// a bot. The composer, the queue and its drain are real; only the Tauri IPC
// and the parts of the panel around them are replaced.

import type { WorkspaceEditor } from "../../../types/workflowRuns";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../../../i18n";
import { useQueuedMessageAutoDispatch } from "../../../hooks/useQueuedMessageAutoDispatch";
import { useAppStore } from "../../../stores/useAppStore";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { ChatPanel } from "../ChatPanel";
import { BOTS_OPEN, composeBotMessage, parseBotMessage } from "./botMessage";
import { editorBlocking } from "./workspaceTurn";
import { CHAT, listed, run, runAgent, session, workspace, WS } from "./fixtures";

type Args = Record<string, unknown>;
const mocks = vi.hoisted(() => ({
  invoke: vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<object>()),
  invoke: mocks.invoke,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock("../../shared/WorkspacePanelHeader", () => ({ WorkspacePanelHeader: () => null }));
vi.mock("../SessionTabs", () => ({ SessionTabs: () => null }));
vi.mock("../ChatSearchBar", () => ({ ChatSearchBar: () => null }));
vi.mock("../OverlayScrollbar", () => ({ OverlayScrollbar: () => null }));

const REVIEWER = { handle: "reviewer", name: "Reviewer" };
let startBot: (args: Args) => Promise<unknown>;
/** The bot that edits files, as the backend knows it. */
let editor: WorkspaceEditor | null;
const FIXER = { run_id: "run-9", session_id: "tab-fixer", bot: "Fixer", kind: "bot" as const };
const setEditor = (next: typeof editor) =>
  act(async () => {
    editor = next;
    useAppStore.getState().setWorkspaceEditor(WS, next);
  });
/** Holds the settings a pinned prompt writes before it is sent. */
let savePin: () => Promise<void>;
const PIN = {
  id: 1, repo_id: null, display_name: "Ship", prompt: "pinned text", auto_send: true,
  plan_mode: null, fast_mode: true, thinking_enabled: null, chrome_enabled: null,
  new_session: false, model: null, model_provider: null, sort_order: 0, created_at: "",
};

function App() {
  useQueuedMessageAutoDispatch();
  return <ChatPanel />;
}

const calls = (cmd: string) =>
  mocks.invoke.mock.calls.filter(([c]) => c === cmd).map(([, args]) => args as Args);
/** What reached the chat's agent, by any command. */
const toAgent = () => [...calls("send_chat_message"), ...calls("steer_queued_chat_message")];
const toBots = () => calls("start_bot_run").map((a) => a.input as { message: string; handles: string[] });
const queue = () => useAppStore.getState().queuedMessages[CHAT] ?? [];
const status = (agent_status: "Idle" | "Running", id = CHAT) =>
  act(async () => useAppStore.getState().updateChatSession(id, { agent_status }));

async function settle() {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });
}
const box = () => document.querySelector("textarea[data-chat-input]") as HTMLTextAreaElement;
async function type(value: string, el = box()) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(el, value);
    el.selectionStart = el.selectionEnd = value.length;
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
async function press(key: string, init: KeyboardEventInit = {}) {
  await act(async () => {
    box().dispatchEvent(
      new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }),
    );
  });
}
async function click(label: string) {
  const button = [...document.querySelectorAll("button")].find(
    (b) => b.getAttribute("aria-label") === label || b.textContent === label,
  );
  if (!button) throw new Error(`no button "${label}"`);
  await act(async () => button.click());
}
async function mention(query = "@reviewer") {
  await type(query);
  await settle();
  await press("Enter");
}
async function open(agent: "Idle" | "Running" = "Idle") {
  await status(agent);
  const view = await renderUi(<App />);
  await settle();
  return view;
}

describe("where a chat message goes", () => {
  beforeEach(() => {
    startBot = async () => ({ run_id: "run-1" });
    savePin = async () => {};
    editor = null;
    mocks.invoke.mockReset().mockImplementation(async (cmd, args) => {
      switch (cmd) {
        case "list_bots":
          return {
            bots: [listed("reviewer", "Reviewer"), listed("planner", "Planner")],
            repository_problem: null,
          };
        case "start_bot_run":
          return startBot(args as Args);
        case "get_claude_model_access":
          return { badges: {}, checked_at_ms: null, error: null };
        case "get_workflow_run":
          return run();
        case "load_chat_history_page":
          return { messages: [], attachments: [], has_more: false, total_count: 0 };
        case "list_pinned_prompts_in_scope":
          return (args as Args).repoId === null ? [PIN] : [];
        case "list_slash_commands":
          return [
            { name: "config", description: "", source: "builtin", aliases: [], kind: "settings_route" },
          ];
        case "set_app_setting":
          return savePin();
        case "get_app_setting":
        case "send_chat_message":
          if (editor) throw `workspace_busy: the bot "${editor.bot}" is editing files`;
          return null;
        case "steer_queued_chat_message":
          return null;
        case "get_workspace_turn":
          return editor;
        default:
          return [];
      }
    });
    useAppStore.setState({
      workspaces: [workspace()],
      selectedWorkspaceId: WS,
      sessionsByWorkspace: { [WS]: [session(CHAT), session("chat-2")] },
      selectedSessionIdByWorkspaceId: { [WS]: CHAT },
      sessionsLoadedByWorkspace: { [WS]: true },
      chatMessages: { [CHAT]: [], "chat-2": [] },
      chatDrafts: {},
      workspaceEditors: {},
      composerBots: {},
      composerDocRefs: {},
      pendingAttachmentsBySession: {},
      botsStarting: {},
      composerHistory: {},
      composerDraftRevision: {},
      composerDraftMode: {},
      toasts: [],
      botAnswersSent: {},
      botSendErrors: {},
      workflowRuns: {},
      workflowRunsFailed: {},
      queuedMessages: {},
      queuedMessageAutoDispatchPaused: {},
      queuedMessageEditing: {},
      queuedMessageSteering: {},
    });
  });
  afterEach(cleanupUi);

  it("sends a message with a bot pill to the bot and keeps it in the chat", async () => {
    await open();
    await mention();
    expect(document.querySelector('[data-testid="bot-mention-option"]')).toBeNull();
    await type("Is this safe?");
    await press("Enter");
    await settle();
    expect(toBots()).toMatchObject([
      { workspace_id: WS, chat_session_id: CHAT, message: "Is this safe?", handles: ["reviewer"] },
    ]);
    expect(toAgent()).toEqual([]);
    expect(box().value).toBe("");
    expect(useAppStore.getState().composerBots[CHAT]).toBeUndefined();
    expect(document.body.textContent).toContain("Is this safe?");
    expect(document.querySelector('section[data-state="working"]')).not.toBeNull();
    expect(useAppStore.getState().sessionsByWorkspace[WS]![0]!.agent_status).toBe("Idle");
  });

  it("sends a message without a pill to the chat's agent, as before", async () => {
    await open();
    await type("hello @reviewer there");
    await press("Enter");
    await settle();
    expect(toAgent()).toMatchObject([{ content: "hello @reviewer there" }]);
    expect(toBots()).toEqual([]);
  });

  it("sends text that starts with a slash to the bot when it has a pill", async () => {
    await open();
    await mention();
    await type("/clear is what I ask about");
    await press("Enter");
    await settle();
    expect(toBots()).toMatchObject([{ message: "/clear is what I ask about" }]);
    expect(toAgent()).toEqual([]);
  });

  it("starts the bots once for a double Enter", async () => {
    let finish = (_: unknown) => {};
    startBot = () => new Promise((resolve) => (finish = resolve));
    await open();
    await mention();
    await type("once");
    await act(async () => {
      for (let i = 0; i < 2; i += 1) {
        box().dispatchEvent(
          new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }),
        );
      }
    });
    await press("Enter", { ctrlKey: true });
    expect(box().readOnly).toBe(true);
    await act(async () => finish({ run_id: "run-1" }));
    await settle();
    expect(toBots()).toHaveLength(1);
    expect(toAgent()).toEqual([]);
  });

  it("does not start the bots again when the run cannot be read", async () => {
    const answer = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (cmd, args) => {
      if (cmd === "get_workflow_run") throw { code: "internal", message: "locked" };
      return answer(cmd, args);
    });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await open();
    await mention();
    await type("once");
    await press("Enter");
    await settle();
    expect(toBots()).toHaveLength(1);
    expect(box().value).toBe("");
    expect(document.querySelector('section[data-state="working"]')).not.toBeNull();
    warn.mockRestore();
  });

  it("keeps the message and its pill and says why when the bot does not start", async () => {
    startBot = () => Promise.reject({ code: "bot_edits_alone", message: "raw" });
    await open();
    await mention();
    await type("try this");
    await press("Enter");
    await settle();
    expect(box().value).toBe("try this");
    expect(useAppStore.getState().composerBots[CHAT]).toEqual([REVIEWER]);
    expect(document.body.textContent).toContain(i18n.t("chat:bot_error_edits_alone"));
    expect(toAgent()).toEqual([]);
    expect(queue()).toEqual([]);
  });

  it("names the process of an agent from before a restart", async () => {
    await open();
    await setEditor({ ...FIXER, session_id: "", left: "claude (process 7)" });
    const text = i18n.t("chat:bot_left_notice", { name: "Fixer", process: "claude (process 7)" });
    expect(text).toContain("claude (process 7)");
    expect(document.body.textContent).toContain(text);
    await type("carry on");
    await press("Enter");
    await settle();
    expect(queue().map((m) => m.content)).toEqual(["carry on"]);
  });

  it("queues a message while a bot edits files, says why, and sends it afterwards", async () => {
    await open();
    await setEditor(FIXER);
    expect(document.body.textContent).toContain(i18n.t("chat:bot_editing_notice", { name: "Fixer" }));
    await type("carry on");
    await press("Enter");
    await settle();
    expect(queue().map((m) => m.content)).toEqual(["carry on"]);
    expect(toAgent()).toEqual([]);

    await setEditor(null);
    await settle();
    expect(toAgent().map((a) => a.content)).toEqual(["carry on"]);
    expect(queue()).toEqual([]);
    expect(document.body.textContent).not.toContain("Fixer");
  });

  it("keeps Send off for what waits for the bot, and says why", async () => {
    await open();
    await setEditor(FIXER);
    await type("carry on");
    await press("Enter");
    await act(async () => useAppStore.getState().setQueuedMessageAutoDispatchPaused(CHAT, true));
    const send = () =>
      [...document.querySelectorAll("button")].find((b) => b.className.includes("queuedSteer"))!;
    expect(send().getAttribute("aria-disabled")).toBe("true");
    expect(send().dataset.tooltip).toBe(i18n.t("chat:bot_editing_notice", { name: "Fixer" }));
    await act(async () => send().click());
    await settle();
    expect(queue()).toHaveLength(1);
    expect(toAgent()).toEqual([]);

    await setEditor(null);
    expect(send().hasAttribute("aria-disabled")).toBe(false);
    await act(async () => send().click());
    await settle();
    expect(toAgent().map((a) => a.content)).toEqual(["carry on"]);
  });

  it("leaves Send on for a queued bot message while another bot edits files", async () => {
    await open();
    await act(async () => useAppStore.getState().setQueuedMessageAutoDispatchPaused(CHAT, true));
    await setEditor(FIXER);
    await act(async () =>
      useAppStore.getState().setQueuedMessage(CHAT, composeBotMessage("look", [REVIEWER])),
    );
    const send = [...document.querySelectorAll("button")].find((b) => b.className.includes("queuedSteer"))!;
    expect(send.hasAttribute("aria-disabled")).toBe(false);
    await act(async () => send.click());
    await settle();
    expect(toBots()).toMatchObject([{ message: "look" }]);
  });

  it("sends a message that waited for a bot although the queue was paused", async () => {
    await open("Running");
    await type("queued before Stop");
    await press("Enter");
    // Stop pauses the queue.
    await act(async () => useAppStore.getState().setQueuedMessageAutoDispatchPaused(CHAT, true));
    await status("Idle");
    await setEditor(FIXER);
    await settle();
    expect(queue()).toHaveLength(1);
    await type("carry on");
    await press("Enter");
    await settle();
    expect(queue().map((m) => m.content)).toEqual(["queued before Stop", "carry on"]);
    expect(toAgent()).toEqual([]);

    await setEditor(null);
    await settle();
    await status("Idle");
    await settle();
    expect(toAgent().map((a) => a.content)).toEqual(["queued before Stop", "carry on"]);
    expect(queue()).toEqual([]);
  });

  it("keeps the pause when a message is queued behind a running turn", async () => {
    await open("Running");
    await act(async () => useAppStore.getState().setQueuedMessageAutoDispatchPaused(CHAT, true));
    await setEditor(FIXER);
    await type("later");
    await press("Enter");
    await settle();
    expect(queue()).toHaveLength(1);
    expect(useAppStore.getState().queuedMessageAutoDispatchPaused[CHAT]).toBe(true);
  });

  it("keeps a message the backend refused, and sends it once", async () => {
    await open();
    // The window has not heard of the bot yet.
    editor = FIXER;
    await type("carry on");
    await press("Enter");
    await settle();
    expect(toAgent()).toHaveLength(1);
    expect(queue().map((m) => m.content)).toEqual(["carry on"]);
    expect(useAppStore.getState().chatMessages[CHAT]).toEqual([]);
    const chat = useAppStore.getState().sessionsByWorkspace[WS].find((s) => s.id === CHAT);
    expect(chat?.agent_status).toBe("Idle");

    await setEditor(null);
    await settle();
    expect(toAgent()).toHaveLength(2);
    expect(queue()).toEqual([]);
  });

  it("holds a refused message when nobody can say whose turn it is", async () => {
    await open();
    editor = FIXER;
    const usual = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (cmd, args) => {
      if (cmd === "get_workspace_turn") throw new Error("database is locked");
      return usual(cmd, args);
    });
    await type("carry on");
    await press("Enter");
    await settle();
    expect(toAgent()).toHaveLength(1);
    expect(queue().map((m) => m.content)).toEqual(["carry on"]);
    expect(useAppStore.getState().queuedMessageAutoDispatchPaused[CHAT]).toBe(true);
  });

  it("lets the editing bot's own tab and a read-only bot's go on", async () => {
    const reader = run({ agents: [runAgent("reviewer", {
      chat_session_id: "chat-2",
      bot_config: { bot: { permission: "readonly" } } as never,
    })] });
    useAppStore.setState({
      workflowRuns: { [WS]: [reader] },
      workspaceEditors: { [WS]: { ...FIXER, session_id: "tab-fixer" } },
    });
    const state = useAppStore.getState();
    expect(editorBlocking(state, "chat-2")).toBeNull();
    expect(editorBlocking(state, CHAT)?.bot).toBe("Fixer");
    useAppStore.setState({ workspaceEditors: { [WS]: { ...FIXER, session_id: CHAT } } });
    expect(editorBlocking(useAppStore.getState(), CHAT)).toBeNull();
  });

  it("does not send attachments to a bot, nor the message without them", async () => {
    useAppStore.setState({
      pendingAttachmentsBySession: {
        [CHAT]: [
          { id: "f", filename: "a.txt", media_type: "text/plain", data_base64: "YQ==", size_bytes: 1 },
        ] as never,
      },
    });
    await open();
    await mention();
    await type("see the file");
    await press("Enter");
    await settle();
    expect(toBots()).toEqual([]);
    expect(toAgent()).toEqual([]);
    expect(box().value).toBe("see the file");
    expect(document.body.textContent).toContain(i18n.t("chat:bot_error_attachments"));
  });

  it("queues a bot message while the agent works and then sends it to the bot", async () => {
    await open("Running");
    await mention();
    await type("later");
    await press("Enter");
    await settle();
    expect(toBots()).toEqual([]);
    expect(parseBotMessage(queue()[0]!.content)).toEqual({ body: "later", bots: [REVIEWER] });
    expect(document.body.textContent).not.toContain(BOTS_OPEN);
    await status("Idle");
    await settle();
    expect(toBots()).toMatchObject([{ message: "later", handles: ["reviewer"] }]);
    expect(toAgent()).toEqual([]);
    expect(queue()).toEqual([]);
  });

  it("sends the queue on in order, each message to whom it is for", async () => {
    await open("Running");
    await act(async () => {
      useAppStore.getState().setQueuedMessage(CHAT, composeBotMessage("to the bot", [REVIEWER]));
      useAppStore.getState().setQueuedMessage(CHAT, "to the agent");
    });
    await status("Idle");
    await settle();
    expect(toBots().map((b) => b.message)).toEqual(["to the bot"]);
    expect(toAgent()).toMatchObject([{ content: "to the agent" }]);
  });

  it("sends a queued bot message of a chat in the background to the bot", async () => {
    await open();
    await status("Running", "chat-2");
    await act(async () =>
      useAppStore.getState().setQueuedMessage("chat-2", composeBotMessage("behind", [REVIEWER])),
    );
    await status("Idle", "chat-2");
    await settle();
    expect(toBots()).toMatchObject([{ chat_session_id: "chat-2", message: "behind" }]);
    expect(toAgent()).toEqual([]);
  });

  it("holds a queued message whose bot does not start, with its pill", async () => {
    startBot = () => Promise.reject({ code: "bot_unknown", message: "raw" });
    await open("Running");
    const content = composeBotMessage("later", [REVIEWER]);
    await act(async () => useAppStore.getState().setQueuedMessage(CHAT, content));
    await status("Idle");
    await settle();
    await settle();
    expect(toBots()).toHaveLength(1);
    expect(toAgent()).toEqual([]);
    expect(queue().map((m) => m.content)).toEqual([content]);
    expect(useAppStore.getState().queuedMessageAutoDispatchPaused[CHAT]).toBe(true);
    expect(document.body.textContent).toContain(i18n.t("chat:bot_error_unknown"));
  });

  it.each([{ pill: true }, { pill: false }])(
    "still sends a queued message to whom it is for after it is edited (pill: $pill)",
    async ({ pill }) => {
      await open("Running");
      await act(async () =>
        useAppStore.getState().setQueuedMessage(CHAT, composeBotMessage("first", pill ? [REVIEWER] : [])),
      );
      await click(i18n.t("chat:edit_queued"));
      const edit = [...document.querySelectorAll("textarea")].find((el) => el !== box())!;
      expect(edit.value).toBe("first");
      await type("second", edit);
      await click(i18n.t("chat:save_queued_edit"));
      await status("Idle");
      await settle();
      expect(toBots().map((b) => b.message)).toEqual(pill ? ["second"] : []);
      expect(toAgent().map((a) => a.content)).toEqual(pill ? [] : ["second"]);
    },
  );

  it("does not steer the agent with a queued bot message sent now", async () => {
    await open("Running");
    await act(async () =>
      useAppStore.getState().setQueuedMessage(CHAT, composeBotMessage("now", [REVIEWER])),
    );
    await click(i18n.t("chat:send_message"));
    await settle();
    expect(toBots()).toMatchObject([{ message: "now" }]);
    expect(toAgent()).toEqual([]);
    expect(queue()).toEqual([]);
  });

  it("sends a queued bot message once when it is sent as the agent finishes", async () => {
    await open("Running");
    await act(async () =>
      useAppStore.getState().setQueuedMessage(CHAT, composeBotMessage("now", [REVIEWER])),
    );
    const send = [...document.querySelectorAll("button")].find(
      (b) => b.getAttribute("aria-label") === i18n.t("chat:send_message"),
    )!;
    await act(async () => {
      send.click();
      send.click();
      useAppStore.getState().updateChatSession(CHAT, { agent_status: "Idle" });
    });
    await settle();
    expect(toBots()).toHaveLength(1);
    expect(toAgent()).toEqual([]);
  });

  it("starts the bot at once on Cmd+Enter, without steering the agent", async () => {
    await open("Running");
    await mention();
    await type("right now");
    await press("Enter", { ctrlKey: true });
    await settle();
    expect(toBots()).toMatchObject([{ message: "right now" }]);
    expect(toAgent()).toEqual([]);
    expect(queue()).toEqual([]);
  });

  it("keeps the pill with the draft, and brings it back from the prompt history", async () => {
    await open();
    await mention();
    await type("draft for the bot");
    await act(async () => useAppStore.getState().selectSession(WS, "chat-2"));
    await settle();
    expect(document.querySelector('[data-testid="bot-pill"]')).toBeNull();
    await act(async () => useAppStore.getState().selectSession(WS, CHAT));
    await settle();
    expect(box().value).toBe("draft for the bot");
    expect(useAppStore.getState().composerBots[CHAT]).toEqual([REVIEWER]);
    await press("Enter");
    await settle();
    await press("ArrowUp", { shiftKey: true });
    expect(box().value).toBe("draft for the bot");
    expect(useAppStore.getState().composerBots[CHAT]).toEqual([REVIEWER]);
    await press("ArrowDown", { shiftKey: true });
    expect(useAppStore.getState().composerBots[CHAT]).toBeUndefined();
  });

  describe("after an agent message was recalled from the prompt history and sent", () => {
    const up = () => press("ArrowUp", { shiftKey: true });
    const down = () => press("ArrowDown", { shiftKey: true });
    async function sendToAgent(text: string) {
      await type(text);
      await press("Enter");
      await settle();
      await status("Idle");
    }
    async function resendLast() {
      await up();
      expect(box().value).toBe("for the agent");
      await press("Enter");
      await settle();
    }

    it("brings a new draft back with its pill, and sends it to the bot", async () => {
      await open();
      await sendToAgent("for the agent");
      await resendLast();
      await status("Idle");
      expect(toAgent()).toHaveLength(2);

      await mention();
      await type("check this");
      await up();
      expect(useAppStore.getState().composerBots[CHAT]).toBeUndefined();
      await down();
      expect(box().value).toBe("check this");
      expect(useAppStore.getState().composerBots[CHAT]).toEqual([REVIEWER]);
      await press("Enter");
      await settle();
      expect(toBots()).toMatchObject([{ message: "check this", handles: ["reviewer"] }]);
      expect(toAgent()).toHaveLength(2);
    });

    it("brings a new draft back without the old draft's pill, and sends it to the agent", async () => {
      await open();
      await sendToAgent("for the agent");
      await mention();
      await type("old draft for the bot");
      await resendLast();
      await status("Idle");

      await type("plain draft");
      await up();
      await down();
      expect(box().value).toBe("plain draft");
      expect(useAppStore.getState().composerBots[CHAT]).toBeUndefined();
      await press("Enter");
      await settle();
      expect(toAgent().map((a) => a.content)).toEqual([
        "for the agent",
        "for the agent",
        "plain draft",
      ]);
      expect(toBots()).toEqual([]);
    });

    it("brings the new draft back, not an older one, when the recalled message was queued", async () => {
      await open();
      await sendToAgent("for the agent");
      await status("Running");
      await type("older draft");
      await resendLast();
      expect(queue().map((m) => m.content)).toEqual(["for the agent"]);

      await mention();
      await type("check this");
      await up();
      await down();
      expect(box().value).toBe("check this");
      await press("Enter");
      await settle();
      expect(parseBotMessage(queue()[1]!.content)).toEqual({ body: "check this", bots: [REVIEWER] });
    });
  });

  describe("after the whole draft is replaced", () => {
    const older = () => press("ArrowUp", { shiftKey: true });
    const newer = () => press("ArrowDown", { shiftKey: true });
    const go = async (id: string) => {
      await act(async () => useAppStore.getState().selectSession(WS, id));
      await settle();
    };
    const enter = async () => {
      await press("Enter");
      await settle();
      await status("Idle");
    };
    const received = () => [
      ...toBots().map((b) => `bot: ${b.message}`),
      ...toAgent().map((a) => `agent: ${a.content}`),
    ];
    const pinned = async () => {
      await click("Ship");
      await settle();
      await status("Idle");
    };
    type View = Awaited<ReturnType<typeof open>>;
    interface Way {
      name: string;
      /** Replaces the draft "draft"; a row starts with and without a pill. */
      replace: (view: View) => Promise<void>;
      /** Typed after it, when the way leaves an empty composer. */
      next?: string;
      /** Who gets what the composer then holds. "same": whoever the draft was for. */
      to: "agent" | "bot" | "same";
      text: string;
    }
    const WAYS: Way[] = [
      {
        name: "a rollback",
        replace: async () => {
          await act(async () => useAppStore.getState().setChatInputPrefill("for the agent"));
          await settle();
        },
        to: "agent",
        text: "for the agent",
      },
      { name: "recalling an agent message", replace: older, to: "agent", text: "old agent message" },
      {
        name: "recalling a bot message",
        replace: async () => {
          await older();
          await older();
        },
        to: "bot",
        text: "!old bot message",
      },
      {
        name: "returning from the prompt history",
        replace: async () => {
          await older();
          await older();
          await newer();
          await newer();
        },
        to: "same",
        text: "draft",
      },
      { name: "a send", replace: enter, next: "next", to: "agent", text: "next" },
      {
        name: "a send while the agent works, which queues it",
        replace: async () => {
          await status("Running");
          await enter();
          await settle();
          await status("Idle");
        },
        next: "next",
        to: "agent",
        text: "next",
      },
      { name: "a pinned prompt that sends itself", replace: pinned, next: "next", to: "agent", text: "next" },
      {
        name: "a pinned prompt that sends itself once another chat is shown",
        replace: async () => {
          let saved = () => {};
          savePin = () => new Promise((resolve) => (saved = resolve));
          await click("Ship");
          await go("chat-2");
          await act(async () => saved());
          await settle();
          expect(toAgent().at(-1)).toMatchObject({ content: "pinned text" });
          await go(CHAT);
          await status("Idle");
        },
        next: "next",
        to: "agent",
        text: "next",
      },
      {
        name: "a native slash command",
        replace: async () => {
          await type("/config");
          await enter();
        },
        next: "next",
        to: "agent",
        text: "next",
      },
      {
        name: "a shell command",
        replace: async () => {
          await type("!ls");
          await enter();
        },
        next: "next",
        to: "agent",
        text: "next",
      },
      {
        name: "going to another chat and back",
        replace: async () => {
          await go("chat-2");
          expect(box().value).toBe("");
          await go(CHAT);
        },
        to: "same",
        text: "draft",
      },
      {
        name: "closing the composer and opening it again",
        replace: async (view) => {
          await view.rerender(<></>);
          await view.rerender(<App />);
          await settle();
        },
        to: "same",
        text: "draft",
      },
    ];

    it.each(WAYS.flatMap((way) => [{ ...way, pill: true }, { ...way, pill: false }]))(
      "by $name, sends the new one to whom it is for (pill before: $pill)",
      async ({ replace, next, to, text, pill }) => {
        const view = await open();
        await mention();
        await type("!old bot message");
        await enter();
        await type("old agent message");
        await enter();
        expect(received()).toEqual(["bot: !old bot message", "agent: old agent message"]);

        if (pill) await mention();
        await type("draft");
        await replace(view);
        if (next !== undefined) {
          expect(box().value).toBe("");
          await type(next);
        }
        expect(box().value).toBe(text);

        mocks.invoke.mockClear();
        await enter();
        const bot = to === "bot" || (to === "same" && pill);
        expect(received()).toEqual([`${bot ? "bot" : "agent"}: ${text}`]);
      },
    );

    it("does not lose a rolled-back message when the bots of the last draft start after it", async () => {
      let finish = (_: unknown) => {};
      startBot = () => new Promise((resolve) => (finish = resolve));
      await open();
      await mention();
      await type("draft");
      await press("Enter");
      await act(async () => useAppStore.getState().setChatInputPrefill("for the agent"));
      await act(async () => finish({ run_id: "run-1" }));
      await settle();
      expect(box().value).toBe("for the agent");
      await enter();
      expect(received()).toEqual(["bot: draft", "agent: for the agent"]);
    });
  });

  it.each([
    ["the chat", () => useAppStore.getState().removeChatSession(CHAT)],
    ["its workspace", () => useAppStore.getState().removeWorkspace(WS)],
    ["its repository", () => useAppStore.getState().removeRepository("repo-1")],
  ])("saves no draft while it closes for the removal of %s, so none comes back", async (_, remove) => {
    await open();
    await type("message for the agent");
    await press("Enter");
    await settle();
    await status("Idle");
    await mention();
    await type("!important: check this");
    await press("ArrowUp", { shiftKey: true });
    await press("ArrowDown", { shiftKey: true });
    await act(async () => {
      useAppStore.getState().setBotAnswerSent(CHAT, "run-1", "sending");
      useAppStore.getState().setBotSendError(CHAT, "old error");
      remove();
    });
    await settle();
    const s = useAppStore.getState();
    for (const key of [
      "chatDrafts",
      "composerDraftMode",
      "composerDraftRevision",
      "composerHistory",
      "composerBots",
      "botSendErrors",
      "botAnswersSent",
    ] as const) {
      expect(s[key], key).not.toHaveProperty(CHAT);
    }

    await act(async () =>
      useAppStore.setState({
        workspaces: [workspace()],
        selectedWorkspaceId: WS,
        sessionsByWorkspace: { [WS]: [session(CHAT), session("chat-2")] },
        sessionsLoadedByWorkspace: { [WS]: true },
        selectedSessionIdByWorkspaceId: { [WS]: CHAT },
      }),
    );
    await settle();
    expect(box().value).toBe("");
    expect(document.querySelector('[data-testid="bot-pill"]')).toBeNull();
    // The composer of the resumed chat keeps drafts as before.
    await mention();
    await type("again");
    await act(async () => useAppStore.getState().selectSession(WS, "chat-2"));
    await act(async () => useAppStore.getState().selectSession(WS, CHAT));
    await settle();
    expect(box().value).toBe("again");
    expect(useAppStore.getState().composerBots[CHAT]).toEqual([REVIEWER]);
  });

  it("keeps text that starts with ! as text after its pill was removed", async () => {
    await open();
    await mention();
    await type("!important");
    await act(async () => useAppStore.getState().removeComposerBot(CHAT, "reviewer"));
    await type("!important: this");
    await act(async () => useAppStore.getState().selectSession(WS, "chat-2"));
    await act(async () => useAppStore.getState().selectSession(WS, CHAT));
    await settle();
    expect(box().value).toBe("!important: this");
    await press("Enter");
    await settle();
    expect(toAgent()).toMatchObject([{ content: "!important: this" }]);
  });

  it("does not show a failed start above the draft that replaced the message", async () => {
    let fail = (_: unknown) => {};
    startBot = () => new Promise((_, reject) => (fail = reject));
    await open();
    await mention();
    await type("draft");
    await press("Enter");
    await act(async () => useAppStore.getState().setChatInputPrefill("for the agent"));
    await act(async () => fail({ code: "bot_unknown", message: "raw" }));
    await settle();
    const { botSendErrors, toasts } = useAppStore.getState();
    expect(botSendErrors[CHAT]).toBeUndefined();
    expect(toasts.map((x) => x.message)).toContain(i18n.t("chat:bot_error_unknown"));
    expect(box().value).toBe("for the agent");
  });

  describe("Send to chat while the agent works", () => {
    const sendButton = () =>
      [...document.querySelectorAll("button")].find((b) =>
        [i18n.t("chat:bot_send_to_chat"), i18n.t("chat:bot_sent_to_chat")].includes(b.textContent ?? ""),
      )!;
    async function queueAnswer() {
      useAppStore.setState({
        workflowRuns: {
          [WS]: [
            run({
              status: "done",
              ended_at: "2026-12-22T10:05:00.000Z",
              agents: [runAgent("reviewer", { status: "finished", report: { text: "All good" } })],
            }),
          ],
        },
      });
      await open("Running");
      await click(i18n.t("chat:bot_send_to_chat"));
      expect(queue()).toHaveLength(1);
      expect(sendButton().disabled).toBe(true);
    }

    it("waits for a bot that edits files, and never looks sent before", async () => {
      useAppStore.setState({
        workflowRuns: {
          [WS]: [
            run({
              status: "done",
              ended_at: "2026-12-22T10:05:00.000Z",
              agents: [runAgent("reviewer", { status: "finished", report: { text: "All good" } })],
            }),
          ],
        },
        // An earlier Stop paused the queue.
        queuedMessageAutoDispatchPaused: { [CHAT]: true },
      });
      await open();
      await setEditor(FIXER);
      let shown = 0;
      const stop = useAppStore.subscribe((s) => {
        shown = Math.max(shown, s.chatMessages[CHAT]?.length ?? 0);
      });
      await click(i18n.t("chat:bot_send_to_chat"));
      await settle();
      stop();
      expect(shown).toBe(0);
      expect(toAgent()).toEqual([]);
      expect(queue()).toHaveLength(1);
      expect(sendButton().disabled).toBe(true);

      await setEditor(null);
      await settle();
      expect(toAgent()).toHaveLength(1);
      expect(queue()).toEqual([]);
    });

    it.each([
      ["removed from", () => useAppStore.getState().removeQueuedMessage(CHAT, queue()[0]!.id)],
      ["cleared with", () => useAppStore.getState().clearQueuedMessage(CHAT)],
    ])("offers it again when the answer is %s the queue", async (_, take) => {
      await queueAnswer();
      await act(async () => take());
      expect(sendButton().disabled).toBe(false);
      await act(async () => sendButton().click());
      expect(queue()).toHaveLength(1);
      expect(toAgent()).toEqual([]);
    });

    it("stays used once the queue has sent the answer, also when it was edited", async () => {
      await queueAnswer();
      await act(async () =>
        useAppStore.getState().updateQueuedMessage(CHAT, queue()[0]!.id, { content: "shorter" }),
      );
      expect(sendButton().disabled).toBe(true);
      await status("Idle");
      await settle();
      expect(toAgent()).toMatchObject([{ content: "shorter" }]);
      expect(queue()).toEqual([]);
      expect(sendButton().disabled).toBe(true);
    });

    it("stays used once the answer was sent into the running turn", async () => {
      await queueAnswer();
      await click(i18n.t("chat:steer_queued"));
      await settle();
      expect(calls("steer_queued_chat_message")).toHaveLength(1);
      expect(queue()).toEqual([]);
      expect(sendButton().disabled).toBe(true);
    });

    it("goes back to the queue, and can be taken off it, when that fails", async () => {
      const answer = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (cmd, args) => {
        if (cmd === "steer_queued_chat_message") throw "too late";
        return answer(cmd, args);
      });
      const error = vi.spyOn(console, "error").mockImplementation(() => {});
      await queueAnswer();
      await click(i18n.t("chat:steer_queued"));
      await settle();
      expect(queue()).toHaveLength(1);
      expect(sendButton().disabled).toBe(true);
      await act(async () => useAppStore.getState().clearQueuedMessage(CHAT));
      expect(sendButton().disabled).toBe(false);
      error.mockRestore();
    });

    it("offers it again when the queue could not send the answer", async () => {
      const answer = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (cmd, args) => {
        if (cmd === "send_chat_message") throw "offline";
        return answer(cmd, args);
      });
      const error = vi.spyOn(console, "error").mockImplementation(() => {});
      await queueAnswer();
      await status("Idle");
      await settle();
      expect(queue()).toEqual([]);
      expect(sendButton().disabled).toBe(false);
      error.mockRestore();
    });
  });

  it("does not turn text that starts with ! into a shell command when it has a pill", async () => {
    await open();
    await mention();
    await type("!important: look at this");
    expect(box().value).toBe("!important: look at this");
    await act(async () => useAppStore.getState().selectSession(WS, "chat-2"));
    await act(async () => useAppStore.getState().selectSession(WS, CHAT));
    await settle();
    await press("Enter");
    await settle();
    expect(toBots()).toMatchObject([{ message: "!important: look at this" }]);
    expect(toAgent()).toEqual([]);
  });

  it("says so in the picker when the bots cannot be listed, and Enter still sends", async () => {
    const answer = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (cmd, args) => {
      if (cmd === "list_bots") throw { code: "internal", message: "locked" };
      return answer(cmd, args);
    });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await open();
    await type("ask @rev");
    await settle();
    expect(document.body.textContent).toContain(i18n.t("chat:bot_mention_failed"));
    await press("Enter");
    await settle();
    expect(toAgent()).toMatchObject([{ content: "ask @rev" }]);
    warn.mockRestore();
  });

  describe("a repository's bots", () => {
    const offered = () =>
      [...document.querySelectorAll('[data-testid="bot-mention-option"]')].map((o) => o.textContent);
    const approved = { source: "repository", approval: "approved", access: "review" } as const;
    let trust: string | null | undefined;
    beforeEach(() => {
      const answer = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (cmd, args) => {
        if (cmd !== "list_bots") return answer(cmd, args);
        const { workspaceId } = args as Args;
        return {
          bots: [
            listed("own-look", "Own look"),
            listed("look", "Look", approved),
            listed("new-look", "New look", { ...approved, approval: "needed", access: null }),
            listed("old-look", "Old look", { ...approved, approval: "outdated", access: null }),
          ],
          repository_problem: null,
          workspace_trust: workspaceId === WS ? trust : null,
        };
      });
    });

    it("are offered when approved and the workspace is trusted", async () => {
      trust = "trusted";
      await open();
      await type("@look");
      await settle();
      expect(offered()).toHaveLength(2);
      expect(offered()[1]).toContain("Look");
    });

    it.each(["untrusted", "unknown", null, undefined])(
      "are left out when the workspace's trust is %s",
      async (value) => {
        trust = value;
        await open();
        await type("@look");
        await settle();
        expect(offered()).toHaveLength(1);
        expect(offered()[0]).toContain("Own look");
      },
    );

    it("appear once the owner allows the workspace's code", async () => {
      trust = "untrusted";
      useAppStore.setState({ workspaces: [workspace({ code_trust: "untrusted" })] });
      await open();
      await type("@look");
      await settle();
      expect(offered()).toHaveLength(1);
      trust = "trusted";
      await act(async () => useAppStore.getState().updateWorkspace(WS, { code_trust: "trusted" }));
      await settle();
      expect(offered()).toHaveLength(2);
    });
  });

  describe("the picker while the bots are read", () => {
    const offered = () =>
      [...document.querySelectorAll('[data-testid="bot-mention-option"]')].map((o) => o.textContent);
    const failure = () => document.querySelector('[data-testid="bot-mention-failed"]');
    /** Answers `list_bots` from now on. */
    let answerList: (workspaceId: unknown) => Promise<unknown>;
    const pending = () => new Promise<never>(() => {});
    const listOf = (handle: string) => ({
      bots: [listed(handle, handle)],
      repository_problem: null,
      workspace_trust: "trusted",
    });
    const goTo = async (id: string) => {
      await act(async () => useAppStore.getState().selectWorkspace(id));
      await settle();
    };
    beforeEach(() => {
      const answer = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (cmd, args) =>
        cmd === "list_bots" ? answerList((args as Args).workspaceId) : answer(cmd, args),
      );
      useAppStore.setState({
        workspaces: [workspace(), workspace({ id: "ws-2", name: "Other" })],
        sessionsByWorkspace: {
          [WS]: [session(CHAT)],
          "ws-2": [session("chat-b", { workspace_id: "ws-2" })],
        },
        selectedSessionIdByWorkspaceId: { [WS]: CHAT, "ws-2": "chat-b" },
        sessionsLoadedByWorkspace: { [WS]: true, "ws-2": true },
        chatMessages: { [CHAT]: [], "chat-b": [] },
      });
    });

    it("shows nothing of the last workspace's bots", async () => {
      answerList = async (id) => (id === WS ? listOf("mine") : pending());
      await open();
      await type("@mi");
      await settle();
      expect(offered()).toHaveLength(1);
      await goTo("ws-2");
      await type("@mi");
      await settle();
      expect(calls("list_bots").at(-1)).toMatchObject({ workspaceId: "ws-2" });
      expect(offered()).toEqual([]);
    });

    it("shows nothing of the last workspace's error", async () => {
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      answerList = async (id) => {
        if (id === WS) throw { code: "internal", message: "locked" };
        return pending();
      };
      await open();
      await type("@mi");
      await settle();
      expect(failure()).not.toBeNull();
      await goTo("ws-2");
      await type("@mi");
      await settle();
      expect(calls("list_bots").at(-1)).toMatchObject({ workspaceId: "ws-2" });
      expect(failure()).toBeNull();
      warn.mockRestore();
    });

    it("keeps the list when it opens again in the same workspace", async () => {
      answerList = async () => listOf("mine");
      await open();
      await type("@mi");
      await settle();
      await type("");
      answerList = pending;
      await type("@mi");
      expect(calls("list_bots")).toHaveLength(2);
      expect(offered()).toHaveLength(1);
    });
  });

  it("offers no bots in a remote workspace", async () => {
    useAppStore.setState({ workspaces: [workspace({ remote_connection_id: "remote-1" })] });
    await open();
    await type("@rev");
    await settle();
    expect(document.querySelector('[data-testid="bot-mention-option"]')).toBeNull();
    expect(calls("list_bots")).toEqual([]);
  });
});
