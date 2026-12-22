// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const allowWorkspaceCode = vi.hoisted(() => vi.fn());
vi.mock("../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/tauri")>()),
  allowWorkspaceCode,
}));

import "../../i18n";
import en from "../../locales/en/chat.json";
import { useAppStore } from "../../stores/useAppStore";
import type { Workspace } from "../../types";
import { makeWorkspace } from "../sidebar/sidebarTreeFixtures";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { UntrustedCodeBanner } from "./UntrustedCodeBanner";

const CHAT_LOCALES = import.meta.glob<Record<string, string>>("../../locales/*/chat.json", {
  eager: true,
  import: "default",
});
const SETTINGS_LOCALES = import.meta.glob<Record<string, string>>(
  "../../locales/*/settings.json",
  { eager: true, import: "default" },
);

async function render(overrides: Partial<Workspace>) {
  useAppStore.setState({
    workspaces: [makeWorkspace("w1", overrides)],
    workspaceEnvironmentRetryNonce: {},
  });
  const { container } = await renderUi(<UntrustedCodeBanner workspaceId="w1" />);
  return { container, button: () => container.querySelector("button") };
}

const stored = () => useAppStore.getState().workspaces[0].code_trust;
const envRetries = () => useAppStore.getState().workspaceEnvironmentRetryNonce["w1"] ?? 0;

describe("UntrustedCodeBanner", () => {
  beforeEach(() => {
    allowWorkspaceCode.mockReset().mockResolvedValue(true);
  });
  afterEach(cleanupUi);

  it("shows nothing for trusted code or a server without the field", async () => {
    for (const code_trust of ["trusted", undefined] as const) {
      const { container } = await render({ code_trust });
      expect(container.innerHTML).toBe("");
    }
  });

  it("explains the block and offers a focusable button", async () => {
    const { container, button } = await render({ code_trust: "untrusted" });
    expect(container.textContent).toContain(en.untrusted_code_message);
    expect(button()?.textContent).toBe(en.untrusted_code_allow);
    button()?.focus();
    expect(document.activeElement).toBe(button());
  });

  it("treats a value it does not know as untrusted", async () => {
    const { button } = await render({ code_trust: "later" as Workspace["code_trust"] });
    expect(button()).not.toBeNull();
  });

  it("allows the code, resolves the environment again and goes away", async () => {
    const { container, button } = await render({ code_trust: "untrusted" });
    await actUi(() => button()?.click());
    expect(allowWorkspaceCode).toHaveBeenCalledWith("w1");
    expect(stored()).toBe("trusted");
    expect(envRetries()).toBe(1);
    expect(container.innerHTML).toBe("");
  });

  it("leaves a paired server's environment to the server", async () => {
    const { button } = await render({ code_trust: "untrusted", remote_connection_id: "c1" });
    await actUi(() => button()?.click());
    expect(stored()).toBe("trusted");
    expect(envRetries()).toBe(0);
  });

  it("stays, with the reason, when allowing fails", async () => {
    allowWorkspaceCode.mockRejectedValue("disk full");
    const { container, button } = await render({ code_trust: "untrusted" });
    await actUi(() => button()?.click());
    expect(stored()).toBe("untrusted");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("disk full");
    expect(button()?.disabled).toBe(false);
  });

  it("has its strings in every locale", () => {
    const keys = ["label", "message", "allow", "allow_failed"].map((k) => `untrusted_code_${k}`);
    expect(Object.keys(CHAT_LOCALES)).toHaveLength(7);
    for (const [path, strings] of Object.entries(CHAT_LOCALES)) {
      for (const key of keys) expect(strings[key], `${path} ${key}`).toBeTruthy();
      expect(strings.untrusted_code_allow_failed).toContain("{{error}}");
    }
    for (const [path, strings] of Object.entries(SETTINGS_LOCALES)) {
      expect(strings.env_panel_state_code_blocked, path).toBeTruthy();
    }
  });
});
