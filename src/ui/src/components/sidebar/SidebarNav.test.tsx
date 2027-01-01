// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import "../../i18n";
import i18n from "../../i18n";
import type { ScheduledTask } from "../../services/tauri";
import type { ChatSession } from "../../types/chat";
import { INITIAL_APP_CHAT_STATE } from "../../stores/slices/appChatSlice";
import { useAppStore } from "../../stores/useAppStore";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { SidebarNav } from "./SidebarNav";

function makeTask(overrides: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id: "t1",
    chat_session_id: "s1",
    workspace_id: "w1",
    repository_id: "r1",
    create_new_session: false,
    create_new_workspace: false,
    kind: "cron",
    name: null,
    prompt: "run the tests",
    reason: null,
    fire_at: null,
    cron_expr: "*/5 * * * *",
    recurring: true,
    enabled: true,
    created_at: "2026-10-30T10:00:00Z",
    updated_at: "2026-10-30T10:00:00Z",
    last_fired_at: null,
    next_fire_at: "2026-10-30T10:05:00Z",
    failure_count: 0,
    last_failed_at: null,
    last_error: null,
    disabled_reason: null,
    backend_id: null,
    model: null,
    human_schedule: "Every 5 minutes",
    last_run: null,
    ...overrides,
  };
}

const failing = (id: string) =>
  makeTask({ id, chat_session_id: `session-${id}`, failure_count: 1, last_error: "boom" });

const onDashboard = {
  selectedWorkspaceId: null,
  selectedRepositoryId: null,
  schedulerOpen: false,
  documentsOpen: false,
  workflowsOpen: false,
  botHomeOpen: false,
  claudetteChatOpen: false,
  appChat: { ...INITIAL_APP_CHAT_STATE },
};

let container: HTMLElement;

async function mount() {
  ({ container } = await renderUi(<SidebarNav />));
}

const row = (name: string) =>
  Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
    b.textContent?.startsWith(name),
  );

const currentRows = () =>
  Array.from(container.querySelectorAll('[aria-current="page"]')).map((b) =>
    b.querySelector("span")?.textContent,
  );

describe("SidebarNav", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("en");
    useAppStore.setState({
      ...onDashboard,
      documentsAvailability: { available: true, reason: null },
      documentsTotalCount: 0,
      openDocument: null,
      scheduledTasks: [],
      sessionsByWorkspace: {},
    });
  });

  afterEach(async () => {
    await cleanupUi();
  });

  it("renders the six rows in order inside a labelled nav", async () => {
    await mount();
    const nav = container.querySelector("nav")!;
    expect(nav.getAttribute("aria-label")).toBe("Pages");
    expect(Array.from(nav.querySelectorAll("button")).map((b) => b.textContent)).toEqual([
      "Dashboard",
      "Claudette Chat",
      "Bots",
      "Documents",
      "Workflows",
      "Scheduled",
    ]);
  });

  describe("highlighting the open page", () => {
    it.each([
      ["the dashboard", {}, ["Dashboard"]],
      ["a project page", { selectedRepositoryId: "r1" }, []],
      ["a workspace", { selectedWorkspaceId: "w1" }, []],
      ["Claudette Chat", { claudetteChatOpen: true }, ["Claudette Chat"]],
      ["Bots", { botHomeOpen: true }, ["Bots"]],
      ["Documents", { documentsOpen: true }, ["Documents"]],
      ["Workflows", { workflowsOpen: true }, ["Workflows"]],
      ["Scheduled", { schedulerOpen: true }, ["Scheduled"]],
      ["Documents over a workspace", { selectedWorkspaceId: "w1", documentsOpen: true }, ["Documents"]],
    ])("on %s", async (_name, state, expected) => {
      useAppStore.setState(state);
      await mount();
      expect(currentRows()).toEqual(expected);
    });
  });

  describe("clicking", () => {
    it("Dashboard goes to the dashboard", async () => {
      useAppStore.setState({ selectedRepositoryId: "r1", schedulerOpen: true });
      await mount();
      await actUi(() => row("Dashboard")!.click());
      const s = useAppStore.getState();
      expect(s.selectedRepositoryId).toBeNull();
      expect(s.schedulerOpen).toBe(false);
      expect(currentRows()).toEqual(["Dashboard"]);
    });

    it("opens Bots, then returns to the selected workspace", async () => {
      useAppStore.setState({ selectedWorkspaceId: "w1" });
      await mount();
      await actUi(() => row("Bots")!.click());
      expect(currentRows()).toEqual(["Bots"]);
      await actUi(() => row("Bots")!.click());
      expect(currentRows()).toEqual([]);
      expect(useAppStore.getState().botHomeOpen).toBe(false);
      expect(useAppStore.getState().selectedWorkspaceId).toBe("w1");
    });

    it("Scheduled opens its page, then closes it", async () => {
      await mount();
      await actUi(() => row("Scheduled")!.click());
      expect(useAppStore.getState().schedulerOpen).toBe(true);
      await actUi(() => row("Scheduled")!.click());
      expect(useAppStore.getState().schedulerOpen).toBe(false);
    });

    it("Documents opens the library, then closes it", async () => {
      await mount();
      await actUi(() => row("Documents")!.click());
      expect(useAppStore.getState().documentsOpen).toBe(true);
      await actUi(() => row("Documents")!.click());
      expect(useAppStore.getState().documentsOpen).toBe(false);
    });

    it("Documents lands on the library, not the last document", async () => {
      useAppStore.setState({ openDocument: { documentId: "d1", version: 2, compareTo: null } });
      await mount();
      await actUi(() => row("Documents")!.click());
      expect(useAppStore.getState().openDocument).toBeNull();
      expect(useAppStore.getState().documentsOpen).toBe(true);
    });

    it("Claudette Chat opens its page, then closes it", async () => {
      await mount();
      await actUi(() => row("Claudette Chat")!.click());
      expect(useAppStore.getState().claudetteChatOpen).toBe(true);
      await actUi(() => row("Claudette Chat")!.click());
      expect(useAppStore.getState().claudetteChatOpen).toBe(false);
    });
  });

  describe("Claudette Chat status", () => {
    it("shows Running while Claudette Chat is active", async () => {
      useAppStore.setState({
        appChat: { ...INITIAL_APP_CHAT_STATE, status: "running" },
      });
      await mount();
      const chatRow = row("Claudette Chat")!;
      expect(chatRow.textContent).toBe("Claudette ChatRunning");
      expect(chatRow.getAttribute("aria-label")).toBe("Claudette Chat, Running");
    });

    it("shows Needs you when Claudette Chat awaits input", async () => {
      useAppStore.setState({
        appChat: { ...INITIAL_APP_CHAT_STATE, status: "needs_attention" },
      });
      await mount();
      const chatRow = row("Claudette Chat")!;
      expect(chatRow.textContent).toBe("Claudette ChatNeeds you");
      expect(chatRow.getAttribute("aria-label")).toBe("Claudette Chat, Needs you");
    });
  });

  describe("Documents count", () => {
    it.each([
      [0, "Documents", "Documents"],
      [4, "Documents4", "Documents, 4 documents"],
      [100, "Documents99+", "Documents, 100 documents"],
    ])("at %i", async (total, text, name) => {
      useAppStore.setState({ documentsTotalCount: total });
      await mount();
      const documents = row("Documents")!;
      expect(documents.textContent).toBe(text);
      expect(documents.getAttribute("aria-label")).toBe(name);
    });

    it("is hidden when documents are unavailable", async () => {
      useAppStore.setState({
        documentsAvailability: { available: false, reason: "unsupported_platform" },
        documentsTotalCount: 4,
      });
      await mount();
      expect(row("Documents")).toBeUndefined();
    });
  });

  describe("Scheduled status", () => {
    const running = {
      w1: [{ id: "s1", agent_status: "Running" } as unknown as ChatSession],
    };

    it("says one needs you", async () => {
      useAppStore.setState({ scheduledTasks: [failing("t1"), makeTask({ id: "t2" })] });
      await mount();
      expect(row("Scheduled")!.textContent).toBe("Scheduled1 needs you");
      expect(row("Scheduled")!.getAttribute("aria-label")).toBe("Scheduled, 1 needs you");
    });

    it("says two need you, even while one is running", async () => {
      useAppStore.setState({
        scheduledTasks: [failing("t1"), failing("t2"), makeTask({ id: "t3" })],
        sessionsByWorkspace: running,
      });
      await mount();
      expect(row("Scheduled")!.textContent).toBe("Scheduled2 need you");
    });

    it("shows the running glyph and Running while a run is in progress", async () => {
      useAppStore.setState({ scheduledTasks: [makeTask()], sessionsByWorkspace: running });
      await mount();
      const scheduled = row("Scheduled")!;
      expect(scheduled.textContent).toBe("ScheduledRunning");
      expect(scheduled.querySelector('[aria-hidden="true"] [aria-hidden="true"]')).not.toBeNull();
      expect(scheduled.getAttribute("aria-label")).toBe("Scheduled, Running");
    });

    it("otherwise shows the number armed", async () => {
      useAppStore.setState({
        scheduledTasks: [makeTask(), makeTask({ id: "t2", kind: "wakeup", recurring: false })],
      });
      await mount();
      expect(row("Scheduled")!.textContent).toBe("Scheduled2");
      expect(row("Scheduled")!.getAttribute("aria-label")).toBe("Scheduled, 2 armed");
    });

    it("shows nothing with nothing armed", async () => {
      useAppStore.setState({ scheduledTasks: [makeTask({ enabled: false })] });
      await mount();
      expect(row("Scheduled")!.textContent).toBe("Scheduled");
      expect(row("Scheduled")!.getAttribute("aria-label")).toBe("Scheduled");
    });
  });
});
