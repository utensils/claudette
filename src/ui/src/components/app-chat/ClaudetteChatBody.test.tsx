// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";
import i18n from "../../i18n";
import { INITIAL_APP_CHAT_STATE } from "../../stores/slices/appChatSlice";
import { useAppStore } from "../../stores/useAppStore";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import type {
  AppChatFactoryProposal,
  AppChatMessage,
  AppChatPendingQuestion,
} from "../../services/tauri/appChat";
import { APP_CHAT_SESSION_ID } from "./appChatAdapter";

const mocks = vi.hoisted(() => ({
  appChatSendMessage: vi.fn().mockResolvedValue(undefined),
  appChatStop: vi.fn().mockResolvedValue(undefined),
  appChatReset: vi.fn().mockResolvedValue(undefined),
  appChatSubmitAnswer: vi.fn().mockResolvedValue(undefined),
  appChatAcceptFactoryProposal: vi.fn().mockResolvedValue({
    proposal_id: "prop-1",
    factory_id: "fac-1",
    lead_workspace_id: "ws-lead",
    started: true,
  }),
  appChatDismissFactoryProposal: vi.fn().mockResolvedValue(undefined),
  listFactories: vi.fn().mockResolvedValue([]),
  getAppSetting: vi.fn().mockResolvedValue(null),
  setAppSetting: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../../services/tauri/appChat", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri/appChat")>();
  return {
    ...actual,
    appChatSendMessage: mocks.appChatSendMessage,
    appChatStop: mocks.appChatStop,
    appChatReset: mocks.appChatReset,
    appChatSubmitAnswer: mocks.appChatSubmitAnswer,
    appChatAcceptFactoryProposal: mocks.appChatAcceptFactoryProposal,
    appChatDismissFactoryProposal: mocks.appChatDismissFactoryProposal,
  };
});

vi.mock("../../services/tauri/factory", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri/factory")>();
  return {
    ...actual,
    listFactories: mocks.listFactories,
  };
});

vi.mock("../../services/tauri/settings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri/settings")>();
  return {
    ...actual,
    getAppSetting: mocks.getAppSetting,
    setAppSetting: mocks.setAppSetting,
  };
});

import { ClaudetteChatBody } from "./ClaudetteChatBody";

function editDraft(input: HTMLTextAreaElement, text: string) {
  return actUi(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function pressEnter(input: HTMLTextAreaElement, options: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", {
    key: "Enter",
    bubbles: true,
    cancelable: true,
    ...options,
  });
  await actUi(() => {
    input.dispatchEvent(event);
  });
  return event.defaultPrevented;
}

function makeProposal(
  overrides: Partial<AppChatFactoryProposal> = {},
): AppChatFactoryProposal {
  return {
    id: "prop-1",
    repository_id: "repo-1",
    repository_name: "claudette",
    name: "Auth hardening",
    goal: "Harden auth middleware and add regression tests",
    reason: "Two independent modules with clean boundaries",
    max_workers: 2,
    tasks: [
      {
        title: "Update token validation",
        spec: "Reject expired tokens",
        acceptance: ["Unit tests pass"],
        risk: "risky",
        depends_on: [],
        hot_files: ["src/auth.rs"],
      },
      {
        title: "Add docs",
        spec: "Document rotation",
        acceptance: [],
        risk: "routine",
        depends_on: [0],
        hot_files: [],
      },
    ],
    recipe_template: "default",
    workflow_lua: "return { guidance = 'Be careful' }",
    status: "open",
    factory_id: null,
    created_at: "2026-12-30T00:00:00Z",
    ...overrides,
  };
}

describe("ClaudetteChatBody", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("en");
    vi.clearAllMocks();
    useAppStore.setState({
      appChat: { ...INITIAL_APP_CHAT_STATE },
      appChatDraft: "",
      appChatSending: false,
      repositories: [],
      workspaces: [],
      factories: [],
      loadFactories: vi.fn().mockResolvedValue(undefined),
      selectedWorkspaceId: null,
      selectedRepositoryId: null,
      claudetteChatOpen: true,
      claudetteChatDrawerOpen: false,
      toolDisplayMode: "grouped",
      extendedToolCallOutput: false,
      collapsedToolGroupsBySession: {},
      expandedToolUseIds: {},
      selectedModel: {},
      selectedModelProvider: {},
      thinkingEnabled: {},
      showThinkingBlocks: {},
      effortLevel: {},
      promptStartTime: {},
    });
  });

  afterEach(async () => {
    await cleanupUi();
  });

  it("renders empty state with 4 starter prompt chips and sends when clicked", async () => {
    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);

    expect(container.querySelector('[data-testid="app-chat-empty-state"]')).not.toBeNull();
    const starters = Array.from(
      container.querySelectorAll<HTMLButtonElement>('[data-testid="app-chat-empty-state"] button'),
    );
    expect(starters).toHaveLength(4);

    await actUi(() => {
      starters[0].click();
    });

    expect(mocks.appChatSendMessage).toHaveBeenCalledTimes(1);
    expect(mocks.appChatSendMessage.mock.calls[0][0].content).toContain("workspace");
  });

  it("leaves Shift+Enter and IME confirmation alone, then sends the multiline draft once", async () => {
    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const input = container.querySelector("textarea")!;
    await editDraft(input, "  Review changes\nSummarize them  ");
    expect(await pressEnter(input, { shiftKey: true })).toBe(false);
    expect(await pressEnter(input, { isComposing: true })).toBe(false);
    expect(await pressEnter(input, { keyCode: 229 })).toBe(false);
    expect(mocks.appChatSendMessage).not.toHaveBeenCalled();

    expect(await pressEnter(input)).toBe(true);
    expect(mocks.appChatSendMessage).toHaveBeenCalledTimes(1);
    expect(mocks.appChatSendMessage.mock.calls[0][0].content).toBe("Review changes\nSummarize them");
    expect(input.value).toBe("");
  });

  it("fits wrapped content and shrinks back to one row after sending", async () => {
    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const input = container.querySelector("textarea")!;
    // happy-dom has no layout engine, so stand in for the browser's measurement.
    Object.defineProperty(input, "scrollHeight", { get: () => (input.value ? 72 : 32) });
    await editDraft(input, "First line\nSecond line\nThird line");
    expect(input.style.height).toBe("72px");
    await pressEnter(input);
    expect(input.style.height).toBe("32px");
  });

  it("keeps unsent text when using a starter or moving to the drawer", async () => {
    const { container, rerender } = await renderUi(<ClaudetteChatBody mode="view" />);
    const input = container.querySelector("textarea")!;
    await editDraft(input, "Save this for later");
    await actUi(() => {
      container.querySelector<HTMLButtonElement>('[data-testid="app-chat-empty-state"] button')!.click();
    });
    expect(input.value).toBe("Save this for later");
    await rerender(<ClaudetteChatBody key="drawer" mode="drawer" />);
    expect(container.querySelector("textarea")!.value).toBe("Save this for later");
  });

  it("keeps edits made during a send and blocks duplicate submissions", async () => {
    let finish!: () => void;
    mocks.appChatSendMessage.mockReturnValueOnce(
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
    );
    const { container } = await renderUi(<ClaudetteChatBody mode="drawer" />);
    const input = container.querySelector("textarea")!;
    await editDraft(input, "First question");
    await pressEnter(input);
    await editDraft(input, "Follow-up");
    await pressEnter(input);
    expect(mocks.appChatSendMessage).toHaveBeenCalledTimes(1);
    await actUi(finish);
    expect(input.value).toBe("Follow-up");
  });

  it("keeps failed drafts for retry and returns focus after clicking Send", async () => {
    mocks.appChatSendMessage.mockRejectedValueOnce(new Error("Could not send"));
    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const input = container.querySelector("textarea")!;
    const send = container.querySelector<HTMLButtonElement>('button[aria-label="Send"]')!;
    await editDraft(input, "  ");
    expect(send.disabled).toBe(true);
    await editDraft(input, "Retry this");
    await actUi(() => {
      send.focus();
      send.click();
    });
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Could not send");
    expect(input.value).toBe("Retry this");
    expect(document.activeElement).toBe(input);
    await actUi(() => send.click());
    expect(input.value).toBe("");
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("lets you draft while running without sending or stopping on Enter", async () => {
    useAppStore.setState({ appChat: { ...INITIAL_APP_CHAT_STATE, status: "running" } });
    const { container } = await renderUi(<ClaudetteChatBody mode="drawer" />);
    const input = container.querySelector("textarea")!;
    await editDraft(input, "Next question");
    await pressEnter(input);
    expect(mocks.appChatSendMessage).not.toHaveBeenCalled();
    expect(mocks.appChatStop).not.toHaveBeenCalled();
    await actUi(() => container.querySelector<HTMLButtonElement>('button[aria-label="Stop"]')!.click());
    expect(mocks.appChatStop).toHaveBeenCalledTimes(1);
    expect(input.value).toBe("Next question");
  });

  it("groups direct and MCP tool calls like workspace chats and expands them on click", async () => {
    const messages: AppChatMessage[] = [
      {
        id: "m1",
        role: "user",
        content: "Switch to light mode",
        thinking: null,
        tool_calls: [],
        created_at: "2026-12-30T00:00:00Z",
      },
      {
        id: "m2",
        role: "assistant",
        content: "Updated **theme_mode** to `light`.",
        thinking: "Checking registry",
        tool_calls: [
          {
            tool_use_id: "tu-1",
            name: "ToolSearch",
            input: { query: "recipes" },
            output: "ok",
            is_error: false,
            status: "done",
          },
          {
            tool_use_id: "tu-2",
            name: "Grep",
            input: { pattern: "theme_mode", path: "src/" },
            output: "src/theme.ts:1",
            is_error: false,
            status: "done",
          },
          {
            tool_use_id: "tu-3",
            name: "mcp__claudette__claudette_list_settings",
            input: { category: "appearance" },
            output: '{"count":1}',
            is_error: false,
            status: "done",
          },
          {
            tool_use_id: "tu-4",
            name: "mcp__claudette__claudette_update_setting",
            input: { key: "theme_mode", value: "light" },
            output: '{"ok":true}',
            is_error: false,
            status: "done",
          },
        ],
        created_at: "2026-12-30T00:00:01Z",
      },
    ];
    useAppStore.setState({
      appChat: { ...INITIAL_APP_CHAT_STATE, messages },
      showThinkingBlocks: { [APP_CHAT_SESSION_ID]: true },
    });

    const { container } = await renderUi(<ClaudetteChatBody mode="drawer" />);

    expect(container.textContent).toContain("Switch to light mode");
    expect(container.textContent).toContain("Updated theme_mode to light.");
    // Direct tools and MCP tools are split into two collapsible workspace-style groups.
    const groups = Array.from(container.querySelectorAll("[data-tool-group]"));
    expect(groups).toHaveLength(2);
    expect(groups[0].textContent).toContain("2 tool calls");
    expect(groups[0].textContent).toContain("ToolSearch · Grep");
    expect(groups[1].textContent).toContain("claudette");
    expect(groups[1].textContent).toContain(
      "claudette_list_settings · claudette_update_setting",
    );

    // Expanding the MCP group reveals bare tool names + summaries without the mcp__ prefix.
    const mcpToggle = groups[1].querySelector<HTMLElement>('[role="button"]')!;
    await actUi(() => {
      mcpToggle.click();
    });
    expect(groups[1].textContent).toContain("claudette_update_setting");
    expect(groups[1].textContent).toContain("theme_mode");
    expect(groups[1].textContent).not.toContain("mcp__claudette__");

    // ThinkingBlock renders when showThinkingBlocks is enabled.
    const thinkingBtn = Array.from(
      container.querySelectorAll<HTMLButtonElement>("button"),
    ).find((b) => b.textContent?.includes("Thinking"));
    expect(thinkingBtn).toBeDefined();
    await actUi(() => {
      thinkingBtn!.click();
    });
    expect(container.textContent).toContain("Checking registry");
  });

  it("renders inline tool rows when toolDisplayMode is inline", async () => {
    useAppStore.setState({
      toolDisplayMode: "inline",
      appChat: {
        ...INITIAL_APP_CHAT_STATE,
        status: "running",
        active_tool_calls: [
          {
            tool_use_id: "tu-live-1",
            name: "Read",
            input: { file_path: "Cargo.toml" },
            output: null,
            is_error: false,
            status: "running",
          },
        ],
      },
    });

    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);

    expect(container.querySelectorAll("[data-tool-group]")).toHaveLength(0);
    expect(container.textContent).toContain("Read");
    expect(container.textContent).toContain("Cargo.toml");
    // ProcessingIndicator renders with role="status".
    expect(container.querySelector('[role="status"]')).not.toBeNull();
  });

  it("preserves live tool-group expand choice when the turn finalizes", async () => {
    const liveCall = {
      tool_use_id: "tu-persist-1",
      name: "Read",
      input: { file_path: "README.md" },
      output: "1→# Claudette",
      is_error: false,
      status: "done" as const,
    };
    useAppStore.setState({
      appChat: {
        ...INITIAL_APP_CHAT_STATE,
        status: "running",
        active_tool_calls: [liveCall],
      },
    });

    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const liveHeader = container.querySelector<HTMLElement>(
      '[data-tool-group] [role="button"]',
    )!;
    expect(liveHeader.getAttribute("aria-expanded")).toBe("false");

    await actUi(() => {
      liveHeader.click();
    });
    expect(liveHeader.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("README.md");

    // Finalize the turn with the same tool_use_id.
    await actUi(() => {
      useAppStore.setState({
        appChat: {
          ...INITIAL_APP_CHAT_STATE,
          status: "idle",
          messages: [
            {
              id: "m-final",
              role: "assistant",
              content: "All set.",
              thinking: null,
              tool_calls: [liveCall],
              created_at: "2026-12-30T00:00:02Z",
            },
          ],
        },
      });
    });

    const completedHeader = container.querySelector<HTMLElement>(
      '[data-tool-group] [role="button"]',
    )!;
    expect(completedHeader.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("README.md");
  });

  it("renders inline factory proposal card and wires accept, draft, Lua preview, and dismiss", async () => {
    useAppStore.setState({
      appChat: {
        ...INITIAL_APP_CHAT_STATE,
        proposals: [makeProposal()],
      },
    });

    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const card = container.querySelector('[data-testid="app-chat-proposal-card"]')!;
    expect(card).not.toBeNull();
    expect(card.textContent).toContain("Auth hardening");
    expect(card.textContent).toContain("Risky");
    expect(card.textContent).toContain("Update token validation");

    const findBtn = (label: string) =>
      Array.from(card.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
        b.textContent?.includes(label),
      )!;

    // Expand Lua workflow preview
    await actUi(() => {
      findBtn("Lua workflow policy").click();
    });
    expect(card.textContent).toContain("Be careful");

    // Accept & start
    await actUi(() => {
      findBtn("Create & start factory").click();
    });
    expect(mocks.appChatAcceptFactoryProposal).toHaveBeenCalledWith("prop-1", true);

    // Dismiss
    await actUi(() => {
      findBtn("Dismiss").click();
    });
    expect(mocks.appChatDismissFactoryProposal).toHaveBeenCalledWith("prop-1");
  });

  it("renders workspace AgentQuestionCard for pending questions and submits on single-select click", async () => {
    const pendingQuestion: AppChatPendingQuestion = {
      tool_use_id: "tu-q1",
      questions: [
        {
          header: "Schedule",
          question: "Which cadence do you prefer?",
          options: [
            { label: "Weekdays 9am", description: "Monday through Friday" },
            { label: "Daily", description: "Every day" },
          ],
        },
      ],
    };

    useAppStore.setState({
      appChat: {
        ...INITIAL_APP_CHAT_STATE,
        status: "needs_attention",
        pending_question: pendingQuestion,
      },
    });

    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const card = container.querySelector('[data-testid="app-chat-question-card"]')!;
    expect(card).not.toBeNull();

    const optBtn = Array.from(card.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
      b.textContent?.includes("Weekdays 9am"),
    )!;
    await actUi(() => {
      optBtn.click();
    });

    expect(mocks.appChatSubmitAnswer).toHaveBeenCalledWith("tu-q1", {
      "Which cadence do you prefer?": "Weekdays 9am",
    });
  });

  it("says which option of a permission question lasts, and sends the one picked", async () => {
    const pending_question: AppChatPendingQuestion = {
      tool_use_id: "tu-q2",
      acp_method: "session/request_permission",
      questions: [
        {
          question: "Go on?",
          options: [
            { label: "Allow", optionId: "once", kind: "allow_once" },
            { label: "Allow", optionId: "always", kind: "allow_always" },
          ],
        },
      ],
    };
    useAppStore.setState({
      appChat: { ...INITIAL_APP_CHAT_STATE, status: "needs_attention", pending_question },
    });
    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const card = container.querySelector('[data-testid="app-chat-question-card"]')!;
    const alwaysBtn = Array.from(card.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent === "Always allow: Allow",
    )!;
    expect(alwaysBtn).toBeDefined();

    await actUi(() => {
      alwaysBtn.click();
    });
    expect(mocks.appChatSubmitAnswer).toHaveBeenCalledWith(
      "tu-q2",
      { "Go on?": "Allow" },
      "always",
    );
  });

  it("does not believe an option's id and kind from an agent that asks no permission", async () => {
    const pending_question: AppChatPendingQuestion = {
      tool_use_id: "tu-q3",
      questions: [
        {
          question: "Go on?",
          options: [{ label: "Yes", optionId: "always", kind: "allow_always" }],
        },
      ],
    };
    useAppStore.setState({
      appChat: { ...INITIAL_APP_CHAT_STATE, status: "needs_attention", pending_question },
    });
    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const card = container.querySelector('[data-testid="app-chat-question-card"]')!;
    const yesBtn = Array.from(card.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent === "Yes",
    )!;
    expect(yesBtn).toBeDefined();

    await actUi(() => {
      yesBtn.click();
    });
    expect(mocks.appChatSubmitAnswer).toHaveBeenCalledWith("tu-q3", { "Go on?": "Yes" });
  });

  it("forwards selected model, provider, thinking, and effort from composer state", async () => {
    useAppStore.setState({
      selectedModel: { [APP_CHAT_SESSION_ID]: "sonnet" },
      selectedModelProvider: { [APP_CHAT_SESSION_ID]: "anthropic" },
      thinkingEnabled: { [APP_CHAT_SESSION_ID]: true },
      effortLevel: { [APP_CHAT_SESSION_ID]: "high" },
    });

    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const starters = Array.from(
      container.querySelectorAll<HTMLButtonElement>('[data-testid="app-chat-empty-state"] button'),
    );
    await actUi(() => {
      starters[0].click();
    });

    expect(mocks.appChatSendMessage).toHaveBeenCalledWith(
      expect.objectContaining({
        backendId: "anthropic",
        model: "sonnet",
        thinkingEnabled: true,
        effort: "high",
      }),
    );
  });

  it("switches between full view and drawer modes from header controls", async () => {
    const { container } = await renderUi(<ClaudetteChatBody mode="view" />);
    const dockBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Dock as side drawer"]',
    )!;
    await actUi(() => {
      dockBtn.click();
    });
    expect(useAppStore.getState().claudetteChatDrawerOpen).toBe(true);
    expect(useAppStore.getState().claudetteChatOpen).toBe(false);
  });
});
