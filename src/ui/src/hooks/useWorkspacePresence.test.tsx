// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../components/ui/test-render";

const services = vi.hoisted(() => ({
  reportLocalPresence: vi.fn(() => Promise.resolve({ workspace_id: "", participants: [] })),
  leaveLocalPresence: vi.fn(() => Promise.resolve()),
  reportRemotePresence: vi.fn(() => Promise.resolve(null)),
  leaveRemotePresence: vi.fn(() => Promise.resolve()),
}));
vi.mock("../services/tauri", () => services);
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));

import { useReportPresence } from "./useWorkspacePresence";

function Reporter(props: { ws: string; chat: string | null; enabled?: boolean }) {
  useReportPresence(props.ws, null, props.chat, props.enabled ?? true);
  return (
    <div data-chat-input>
      <textarea data-testid="composer" />
    </div>
  );
}

function lastReport() {
  const calls = services.reportLocalPresence.mock.calls as unknown as [Record<string, unknown>][];
  return calls[calls.length - 1][0];
}

beforeEach(() => {
  vi.clearAllMocks();
});
afterEach(async () => {
  await cleanupUi();
});

describe("useReportPresence", () => {
  it("reports the new workspace with its own chat, not typing, after a switch", async () => {
    const view = await renderUi(<Reporter ws="w1" chat="chat-1" />);
    expect(lastReport()).toMatchObject({ workspaceId: "w1", chatSessionId: "chat-1", typing: false });

    // Typing in w1.
    const composer = view.container.querySelector("textarea")!;
    await actUi(() => {
      composer.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(lastReport()).toMatchObject({ workspaceId: "w1", typing: true });

    // Switch workspace and chat in one render.
    await view.rerender(<Reporter ws="w2" chat="chat-2" />);
    const reports = (services.reportLocalPresence.mock.calls as unknown as [
      Record<string, unknown>,
    ][]).map(([r]) => r);
    // Nothing ever paired w2 with w1's chat, or carried typing over.
    const leaked = reports.filter(
      (r) => r.workspaceId === "w2" && (r.chatSessionId !== "chat-2" || r.typing || r.inTerminal),
    );
    expect(leaked).toEqual([]);
    expect(lastReport()).toMatchObject({
      workspaceId: "w2",
      chatSessionId: "chat-2",
      typing: false,
      inTerminal: false,
    });
    expect(services.leaveLocalPresence).toHaveBeenCalled();
  });

  it("reports nothing and listens to nothing when not enabled", async () => {
    const add = vi.spyOn(document, "addEventListener");
    const view = await renderUi(<Reporter ws="w1" chat="chat-1" enabled={false} />);
    const composer = view.container.querySelector("textarea")!;
    await actUi(() => {
      composer.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(services.reportLocalPresence).not.toHaveBeenCalled();
    expect(add.mock.calls.filter(([type]) => type === "input")).toEqual([]);
    add.mockRestore();
  });
});
