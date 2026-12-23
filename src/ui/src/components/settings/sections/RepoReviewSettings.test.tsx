// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReviewSettingsInfo } from "../../../services/tauri/reviewSettings";
import type { Model } from "../../chat/modelRegistry";

const backend = vi.hoisted(() => ({
  getReviewSettings: vi.fn(),
  setReviewPrompt: vi.fn(),
  setReviewModel: vi.fn(),
}));

vi.mock("../../../services/tauri/reviewSettings", () => backend);

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) =>
      opts ? `${key}:${Object.values(opts).join(",")}` : key,
  }),
}));

const model = (patch: Partial<Model>): Model => ({
  id: "opus",
  label: "Opus",
  group: "Claude Code",
  extraUsage: false,
  legacy: false,
  contextWindowTokens: 200_000,
  ...patch,
});

vi.mock("../../chat/useModelRegistry", () => ({
  useModelRegistry: () => [
    model({}),
    model({
      id: "goose-1",
      label: "Goose 1",
      providerId: "goose",
      providerLabel: "Goose",
      runtimeHarness: "acp",
    }),
    model({
      id: "gemini",
      label: "Gemini",
      providerId: "antigravity",
      providerLabel: "Antigravity",
      runtimeHarness: "antigravity_acp",
    }),
  ],
}));

import { useAppStore } from "../../../stores/useAppStore";
import { RepoReviewSettings } from "./RepoReviewSettings";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
  true;

const DEFAULT = { text: "Default prompt {title}", source: "default" } as const;
const NO_MODEL = { model: null, backend_id: null, source: "default" } as const;

function info(patch: Partial<ReviewSettingsInfo> = {}): ReviewSettingsInfo {
  return {
    prompt: DEFAULT,
    model: NO_MODEL,
    permission_level: "review",
    session_rules: "RULES",
    without_user: { prompt: DEFAULT, model: NO_MODEL },
    config_problems: [],
    model_issue: null,
    ...patch,
  };
}

let root: Root;
let container: HTMLElement;

async function render(state: ReviewSettingsInfo = info()) {
  backend.getReviewSettings.mockResolvedValue(state);
  await act(async () => root.render(<RepoReviewSettings repoId="r1" />));
}

const textarea = () => container.querySelector("textarea") as HTMLTextAreaElement;
const source = () =>
  container.querySelector('[data-testid="review-prompt-source"]')!.textContent;

function button(label: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find(
    (b) => b.textContent === label,
  );
  if (!found) throw new Error(`no button ${label}`);
  return found;
}

async function click(label: string) {
  await act(async () => button(label).click());
}

async function type(value: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(textarea(), value);
    textarea().dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** What a pointer does: the press moves focus unless it is prevented. */
async function press(label: string) {
  await act(async () => {
    const target = button(label);
    const down = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    if (target.dispatchEvent(down)) textarea().blur();
    target.click();
  });
}

async function blur() {
  await act(async () => {
    textarea().focus();
    textarea().blur();
  });
}

beforeEach(() => {
  vi.resetAllMocks();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe("RepoReviewSettings", () => {
  const repoPrompt = { text: "Repo prompt", source: "repo" } as const;

  it("shows the repository's prompt and says where it comes from", async () => {
    await render(info({ prompt: repoPrompt, without_user: { prompt: repoPrompt, model: NO_MODEL } }));
    expect(textarea().value).toBe("Repo prompt");
    expect(source()).toBe("repo_review_prompt_source_repo");
    expect(button("repo_review_reset_repo").disabled).toBe(true);
  });

  it("does not save a teammate's prompt as the user's own on blur", async () => {
    await render(info({ prompt: repoPrompt, without_user: { prompt: repoPrompt, model: NO_MODEL } }));
    await blur();
    await type("Repo prompt");
    await blur();
    expect(backend.setReviewPrompt).not.toHaveBeenCalled();
  });

  it("shows what the user's prompt overrides, and resets to it", async () => {
    const own = { text: "Mine", source: "settings" } as const;
    await render(info({ prompt: own, without_user: { prompt: repoPrompt, model: NO_MODEL } }));
    expect(source()).toBe("repo_review_prompt_source_settings");
    expect(container.querySelector("pre")!.textContent).toBe("Repo prompt");

    backend.setReviewPrompt.mockResolvedValue(
      info({ prompt: repoPrompt, without_user: { prompt: repoPrompt, model: NO_MODEL } }),
    );
    await click("repo_review_reset_repo");
    expect(backend.setReviewPrompt).toHaveBeenCalledWith("r1", null);
    expect(textarea().value).toBe("Repo prompt");
    expect(source()).toBe("repo_review_prompt_source_repo");
  });

  const mine = { text: "Mine", source: "settings" } as const;

  it("stores nothing when the fallback is typed back", async () => {
    await render(info({ prompt: mine }));
    backend.setReviewPrompt.mockResolvedValue(info());
    await type(`${DEFAULT.text}\n`);
    await blur();
    expect(backend.setReviewPrompt).toHaveBeenCalledExactlyOnceWith("r1", null);
  });

  it("does not let pressing Reset or a variable save the draft", async () => {
    await render(info({ prompt: mine }));
    backend.setReviewPrompt.mockResolvedValue(info());
    await act(async () => textarea().focus());
    await type("Draft");
    await press("{number}");
    expect(backend.setReviewPrompt).not.toHaveBeenCalled();
    await press("repo_review_reset_default");
    expect(backend.setReviewPrompt).toHaveBeenCalledExactlyOnceWith("r1", null);
  });

  it("does not save a discarded draft while Reset is pending or after it fails", async () => {
    await render(info({ prompt: mine }));
    let fail: (reason: string) => void = () => {};
    backend.setReviewPrompt.mockReturnValue(
      new Promise((_, reject) => (fail = reject)),
    );
    await type("Draft");
    await click("repo_review_reset_default");
    await blur();
    await act(async () => fail("locked"));
    await blur();
    expect(backend.setReviewPrompt).toHaveBeenCalledExactlyOnceWith("r1", null);
    expect(textarea().value).toBe("Draft");
    expect(container.querySelector('[role="alert"]')!.textContent).toContain("locked");

    backend.setReviewPrompt.mockResolvedValue(info({ prompt: mine }));
    await type("Draft again");
    await blur();
    expect(backend.setReviewPrompt).toHaveBeenLastCalledWith("r1", "Draft again");
  });

  it("moves focus to the box after a Reset from the keyboard", async () => {
    await render(info({ prompt: mine }));
    backend.setReviewPrompt.mockResolvedValue(info());
    button("repo_review_reset_default").focus();
    await click("repo_review_reset_default");
    expect(document.activeElement).toBe(textarea());
  });

  it("drops a save error once a queued save succeeds", async () => {
    await render();
    let fail: (reason: string) => void = () => {};
    backend.setReviewPrompt
      .mockReturnValueOnce(new Promise((_, reject) => (fail = reject)))
      .mockResolvedValue(info({ prompt: mine }));
    await type("First");
    await blur();
    await type("Mine");
    await blur();
    await act(async () => fail("disk full"));
    expect(backend.setReviewPrompt).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("drops a model error once a queued change succeeds", async () => {
    await render();
    let fail: (reason: string) => void = () => {};
    backend.setReviewModel
      .mockReturnValueOnce(new Promise((_, reject) => (fail = reject)))
      .mockResolvedValue(info());
    const pick = async () => {
      await click("repo_review_model_default");
      await act(async () =>
        container.querySelectorAll<HTMLButtonElement>('[role="option"]')[1].click(),
      );
    };
    await pick();
    await pick();
    await act(async () => fail("disk full"));
    expect(backend.setReviewModel).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("words an unavailable default provider without an id", async () => {
    await render(
      info({
        model_issue: { code: "backend_unavailable", backend: "default", message: "english" },
        config_problems: ["bad review block"],
      }),
    );
    expect(container.textContent).toContain("repo_review_issue_default_unavailable");
    expect(container.querySelector('[role="status"]')!.textContent).toBe("bad review block");
  });

  it("saves an edit on blur, and an emptied box as no prompt", async () => {
    await render();
    backend.setReviewPrompt.mockResolvedValue(
      info({ prompt: { text: "Mine", source: "settings" } }),
    );
    await type("Mine");
    await blur();
    expect(backend.setReviewPrompt).toHaveBeenLastCalledWith("r1", "Mine");
    expect(source()).toBe("repo_review_prompt_source_settings");

    backend.setReviewPrompt.mockResolvedValue(info());
    await type("  ");
    await blur();
    expect(backend.setReviewPrompt).toHaveBeenLastCalledWith("r1", null);
    expect(textarea().value).toBe(DEFAULT.text);
  });

  it("keeps the typed text and shows the error when saving fails, then retries", async () => {
    await render();
    backend.setReviewPrompt.mockRejectedValue("disk full");
    await type("Mine");
    await blur();
    expect(textarea().value).toBe("Mine");
    expect(container.querySelector('[role="alert"]')!.textContent).toBe(
      "repo_review_save_failed:disk full",
    );
    expect(source()).toContain("repo_review_unsaved");

    backend.setReviewPrompt.mockResolvedValue(
      info({ prompt: { text: "Mine", source: "settings" } }),
    );
    await blur();
    expect(backend.setReviewPrompt).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("does not replace text typed while a save is in flight", async () => {
    await render();
    let finish: (value: ReviewSettingsInfo) => void = () => {};
    backend.setReviewPrompt.mockReturnValue(
      new Promise<ReviewSettingsInfo>((resolve) => (finish = resolve)),
    );
    await type("First");
    await blur();
    await type("First and more");
    await act(async () => finish(info({ prompt: { text: "First", source: "settings" } })));
    expect(textarea().value).toBe("First and more");
  });

  it("inserts a variable at the cursor and keeps focus", async () => {
    await render();
    await type("ab");
    await act(async () => textarea().focus());
    textarea().setSelectionRange(1, 1);
    await click("{number}");
    expect(textarea().value).toBe("a{number}b");
    expect(textarea().selectionStart).toBe(9);
    expect(document.activeElement).toBe(textarea());
    expect(backend.setReviewPrompt).not.toHaveBeenCalled();
  });

  it("appends a variable when the box never had a cursor", async () => {
    await render();
    textarea().setSelectionRange(0, 0);
    await click("{base}");
    expect(textarea().value).toBe(`${DEFAULT.text}{base}`);
  });

  it("replaces the selection with a variable", async () => {
    await render();
    await type("see HERE now");
    await act(async () => textarea().focus());
    textarea().setSelectionRange(4, 8);
    await click("{url}");
    expect(textarea().value).toBe("see {url} now");
  });

  it("offers no ACP model and picks a model with its backend", async () => {
    await render();
    backend.setReviewModel.mockResolvedValue(info());
    await click("repo_review_model_default");
    const options = [...container.querySelectorAll('[role="option"]')].map((o) => o.textContent);
    expect(options).toEqual(["repo_review_model_default", "Opus"]);
    await act(async () =>
      container.querySelectorAll<HTMLButtonElement>('[role="option"]')[1].click(),
    );
    expect(backend.setReviewModel).toHaveBeenCalledWith("r1", "opus", "anthropic");
  });

  it("shows why the chosen model can't review, and clears it with Default", async () => {
    await render(
      info({
        model: { model: "goose-1", backend_id: "goose", source: "settings" },
        model_issue: { code: "backend_not_allowed", backend: "Goose", message: "english" },
      }),
    );
    expect(container.textContent).toContain("repo_review_issue_backend_not_allowed:Goose");

    backend.setReviewModel.mockResolvedValue(info());
    await click("Goose / Goose 1");
    await act(async () =>
      container.querySelector<HTMLButtonElement>('[role="option"]')!.click(),
    );
    expect(backend.setReviewModel).toHaveBeenCalledWith("r1", null, null);
    expect(container.textContent).not.toContain("repo_review_issue_");
  });

  it("shows the permission and rules without a control", async () => {
    await render();
    expect(container.textContent).toContain("repo_review_permission_review");
    expect(container.querySelector("details pre")!.textContent).toBe("RULES");
    expect(container.querySelector("select")).toBeNull();
  });
});

describe("opened from the project page", () => {
  it("focuses the prompt once it loaded, and uses the request up", async () => {
    useAppStore.setState({ settingsFocus: "review" });
    await render();
    expect(document.activeElement).toBe(textarea());
    expect(useAppStore.getState().settingsFocus).toBeNull();
  });
});
