// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReviewSettingsInfo } from "../../services/tauri/reviewSettings";

const backend = vi.hoisted(() => ({
  getReviewSettings: vi.fn(),
  getAppSetting: vi.fn(),
}));
vi.mock("../../services/tauri/reviewSettings", () => ({
  getReviewSettings: backend.getReviewSettings,
}));
vi.mock("../../services/tauri/settings", () => ({
  getAppSetting: backend.getAppSetting,
}));
vi.mock("../chat/useModelRegistry", () => {
  const model = (id: string, label: string, over: object = {}) => ({
    id,
    label,
    group: "Claude Code",
    extraUsage: false,
    legacy: false,
    contextWindowTokens: 200_000,
    ...over,
  });
  return {
    useModelRegistry: () => [
      model("claude-opus-4-8", "Opus", { supportsEffort: true }),
      model("local-1", "Local", {
        providerId: "ollama",
        providerLabel: "Ollama",
        supportsEffort: false,
      }),
      model("goose-1", "Goose", { providerId: "goose", runtimeHarness: "acp" }),
    ],
  };
});

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { panelPosition } from "./ReviewOptionsPanel";
import { ReviewSplitButton } from "./ReviewSplitButton";

const NO_MODEL = { model: null, backend_id: null, source: "default" } as const;
const PROMPT = { text: "p", source: "repo" } as const;
const settings: ReviewSettingsInfo = {
  prompt: PROMPT,
  model: NO_MODEL,
  permission_level: "review",
  session_rules: "",
  without_user: { prompt: PROMPT, model: NO_MODEL },
  config_problems: [],
  model_issue: null,
};

const onStart = vi.fn();

beforeEach(() => {
  onStart.mockClear();
  backend.getReviewSettings.mockResolvedValue(settings);
  backend.getAppSetting.mockImplementation(async (key: string) =>
    key === "default_model" ? "claude-opus-4-8" : null,
  );
  useAppStore.setState({ settingsOpen: false, settingsSection: null, settingsFocus: null });
});
afterEach(cleanupUi);

async function render() {
  await renderUi(
    <ReviewSplitButton
      repoId="repo-1"
      pr={{ number: 42, title: "Retry uploads" }}
      label="Review"
      onStart={onStart}
    />,
  );
}

const byLabel = (label: string) =>
  document.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
const arrow = () => byLabel("Review options for #42");
const panel = () => document.querySelector<HTMLElement>('[role="dialog"]');
const inPanel = (text: string) =>
  [...panel()!.querySelectorAll("button")].find((b) => b.textContent === text)!;
const click = (el: HTMLElement) => actUi(() => el.click());
const key = (el: Element, name: string, init: KeyboardEventInit = {}) => {
  const event = new KeyboardEvent("keydown", {
    key: name,
    bubbles: true,
    cancelable: true,
    ...init,
  });
  return actUi(() => void el.dispatchEvent(event)).then(() => event);
};

async function type(el: HTMLTextAreaElement | HTMLSelectElement, value: string) {
  const proto = Object.getPrototypeOf(el);
  const set = Object.getOwnPropertyDescriptor(proto, "value")!.set!;
  await actUi(() => {
    set.call(el, value);
    el.dispatchEvent(new Event(el.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
  });
}

async function pickModel(label: string) {
  await click(panel()!.querySelector<HTMLElement>('[aria-haspopup="listbox"]')!);
  const option = [...panel()!.querySelectorAll<HTMLElement>('[role="option"]')].find(
    (o) => o.textContent === label,
  )!;
  await click(option);
}

describe("ReviewSplitButton", () => {
  it("starts with the project's settings in one click, asking nothing", async () => {
    await render();
    await click(byLabel("Review (#42)"));
    expect(onStart).toHaveBeenCalledWith({ repoId: "repo-1", number: 42 });
    expect(backend.getReviewSettings).not.toHaveBeenCalled();
    expect(panel()).toBeNull();
  });

  it("swallows a held Enter", async () => {
    await render();
    const event = await key(byLabel("Review (#42)"), "Enter", { repeat: true });
    expect(event.defaultPrevented).toBe(true);
    expect((await key(byLabel("Review (#42)"), "Enter")).defaultPrevented).toBe(false);
  });

  it("leaves held keys in the panel alone", async () => {
    await render();
    await click(arrow());
    const event = await key(panel()!.querySelector("textarea")!, " ", { repeat: true });
    expect(event.defaultPrevented).toBe(false);
  });

  it("opens a panel that says whose prompt runs, and lists no ACP model", async () => {
    await render();
    await click(arrow());
    expect(arrow().getAttribute("aria-expanded")).toBe("true");
    expect(panel()!.textContent).toContain("Review #42");
    expect(panel()!.textContent).toContain("Runs the repository's prompt (.claudette.json)");
    await click(panel()!.querySelector<HTMLElement>('[aria-haspopup="listbox"]')!);
    const options = [...panel()!.querySelectorAll('[role="option"]')].map((o) => o.textContent);
    expect(options).toEqual(["Project default", "Opus", "Ollama / Local"]);
  });

  it("sends only what was changed", async () => {
    await render();
    await click(arrow());
    await click(inPanel("Start review"));
    expect(onStart).toHaveBeenCalledWith({ repoId: "repo-1", number: 42 });
    expect(panel()).toBeNull();
  });

  it("sends the model, effort and note", async () => {
    await render();
    await click(arrow());
    await pickModel("Opus");
    await type(panel()!.querySelector("select")!, "high");
    await type(panel()!.querySelector("textarea")!, "Look at retries.");
    await click(inPanel("Start review"));
    expect(onStart).toHaveBeenCalledWith({
      repoId: "repo-1",
      number: 42,
      model: "claude-opus-4-8",
      backendId: "anthropic",
      effort: "high",
      note: "Look at retries.",
    });
  });

  it("offers effort only for a model that takes it, and drops a stale choice", async () => {
    await render();
    await click(arrow());
    await type(panel()!.querySelector("select")!, "high");
    await pickModel("Ollama / Local");
    expect(panel()!.querySelector("select")).toBeNull();
    await click(inPanel("Start review"));
    expect(onStart).toHaveBeenCalledWith({
      repoId: "repo-1",
      number: 42,
      model: "local-1",
      backendId: "ollama",
    });
  });

  it("focuses the panel only once it can be seen", async () => {
    const seen: string[] = [];
    const focus = HTMLElement.prototype.focus;
    const spy = vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (
      this: HTMLElement,
    ) {
      seen.push(this.closest<HTMLElement>('[role="dialog"]')?.style.visibility ?? "outside");
      focus.call(this);
    });
    await render();
    await click(arrow());
    spy.mockRestore();
    expect(seen).toEqual([""]);
  });

  it("clips the panel only when it has to scroll, so the model list can hang out", async () => {
    // happy-dom lays nothing out: give the panel's body a height.
    let height = 400;
    const spy = vi
      .spyOn(HTMLElement.prototype, "offsetHeight", "get")
      .mockImplementation(() => height);
    await render();
    await click(arrow());
    expect(panel()?.style.overflowY).toBe("visible");

    height = 5000;
    await actUi(() => void window.dispatchEvent(new Event("resize")));
    expect(panel()?.style.overflowY).toBe("auto");
    spy.mockRestore();
  });

  it("closes on Escape and returns focus to the arrow", async () => {
    await render();
    await click(arrow());
    expect(panel()!.contains(document.activeElement)).toBe(true);
    await key(panel()!.querySelector("textarea")!, "Escape");
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(arrow());
  });

  it("closes only the model list on the first Escape", async () => {
    await render();
    await click(arrow());
    await click(panel()!.querySelector<HTMLElement>('[aria-haspopup="listbox"]')!);
    await key(panel()!.querySelector('input[role="combobox"]')!, "Escape");
    expect(panel()).not.toBeNull();
    expect(panel()!.querySelector('[role="listbox"]')).toBeNull();
  });

  it("closes on a click outside, leaving focus alone", async () => {
    await render();
    await click(arrow());
    await actUi(() => void document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    expect(panel()).toBeNull();
    expect(document.activeElement).not.toBe(arrow());
  });

  it("does not trap Tab: tabbing off the end goes back to the arrow", async () => {
    await render();
    await click(arrow());
    const last = inPanel("Start review");
    await actUi(() => last.focus());
    await key(last, "Tab");
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(arrow());
  });

  it("opens project settings at the review section", async () => {
    await render();
    await click(arrow());
    await click(inPanel("Edit project prompt"));
    const s = useAppStore.getState();
    expect([s.settingsSection, s.settingsFocus]).toEqual(["repo:repo-1", "review"]);
    expect(panel()).toBeNull();
  });
});

describe("panelPosition", () => {
  const viewport = { width: 400, height: 600 };
  const size = { width: 340, height: 300 };

  it("goes below the button, right edges aligned", () => {
    expect(panelPosition({ top: 100, bottom: 130, right: 390 }, size, viewport)).toEqual({
      left: 50,
      top: 134,
      maxHeight: 458,
    });
  });

  it("flips above on the last row", () => {
    expect(panelPosition({ top: 540, bottom: 570, right: 390 }, size, viewport).top).toBe(236);
  });

  it("stays inside a narrow window", () => {
    expect(panelPosition({ top: 10, bottom: 40, right: 100 }, size, viewport).left).toBe(8);
  });
});
