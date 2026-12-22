// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { answerAllowCodeRequest, listeners } = vi.hoisted(() => ({
  answerAllowCodeRequest: vi.fn(),
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, cb: (event: { payload: unknown }) => void) => {
    listeners.set(name, cb);
    return Promise.resolve(() => listeners.delete(name));
  },
}));
vi.mock("../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/tauri")>()),
  answerAllowCodeRequest,
}));

import "../../i18n";
import common from "../../locales/en/common.json";
import en from "../../locales/en/chat.json";
import { useAppStore } from "../../stores/useAppStore";
import { makeWorkspace } from "../sidebar/sidebarTreeFixtures";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { AllowCodeRequestDialog } from "./AllowCodeRequestDialog";

const request = {
  request_id: "r1",
  workspace_id: "w1",
  workspace_name: "review-7",
  head_sha: "aaaaaaa111",
};
const emit = (name: string, payload: unknown) =>
  actUi(() => listeners.get(name)?.({ payload }));
const dialog = () => document.querySelector('[role="dialog"]');
const button = (label: string) =>
  [...document.querySelectorAll("button")].find((b) => b.textContent === label);
const trust = () => useAppStore.getState().workspaces[0].code_trust;

describe("AllowCodeRequestDialog", () => {
  beforeEach(async () => {
    answerAllowCodeRequest.mockReset().mockResolvedValue(true);
    useAppStore.setState({ workspaces: [makeWorkspace("w1", { code_trust: "untrusted" })] });
    await renderUi(<AllowCodeRequestDialog />);
    expect(dialog()).toBeNull();
    await emit("allow-code-requested", request);
  });
  afterEach(cleanupUi);

  it("names the workspace and commit, and starts on Cancel", () => {
    expect(dialog()?.textContent).toContain("review-7");
    expect(dialog()?.textContent).toContain("aaaaaaa");
    expect(document.activeElement).toBe(button(common.cancel));
    expect(answerAllowCodeRequest).not.toHaveBeenCalled();
  });

  it("allows only on the user's click", async () => {
    await actUi(() => button(en.untrusted_code_allow)?.click());
    expect(answerAllowCodeRequest).toHaveBeenCalledWith("r1", true);
    expect(trust()).toBe("trusted");
    expect(dialog()).toBeNull();
  });

  it("declines on Cancel and on Escape", async () => {
    await actUi(() => button(common.cancel)?.click());
    expect(answerAllowCodeRequest).toHaveBeenLastCalledWith("r1", false);
    await emit("allow-code-requested", { ...request, request_id: "r2" });
    await actUi(() => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(answerAllowCodeRequest).toHaveBeenLastCalledWith("r2", false);
    expect(trust()).toBe("untrusted");
    expect(dialog()).toBeNull();
  });

  it("goes away when nobody waits any more", async () => {
    await emit("allow-code-request-closed", { request_id: "another" });
    expect(dialog()).not.toBeNull();
    await emit("allow-code-request-closed", { request_id: "r1" });
    expect(dialog()).toBeNull();
  });

  it("says why allowing failed", async () => {
    answerAllowCodeRequest.mockRejectedValue("The code changed");
    await actUi(() => button(en.untrusted_code_allow)?.click());
    await emit("allow-code-request-closed", { request_id: "r1" });
    expect(trust()).toBe("untrusted");
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("The code changed");
    await actUi(() => button(common.cancel)?.click());
    expect(dialog()).toBeNull();
  });
});
