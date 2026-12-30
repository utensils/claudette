// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { BundleImportPreview, BundleImportResult } from "../../../types/bundle";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  previewClaudetteBundleImport: vi.fn<() => Promise<BundleImportPreview>>(),
  applyClaudetteBundleImport: vi.fn<() => Promise<BundleImportResult>>(),
  readBundleFile: vi.fn(async () => ""),
}));

vi.mock("../../../services/tauri", () => mocks);
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(async () => null),
  save: vi.fn(async () => null),
}));

import { BundleImportModal } from "./BundleImportModal";

async function flush(ms = 250) {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

describe("BundleImportModal", () => {
  let host: HTMLDivElement;

  beforeEach(() => {
    vi.clearAllMocks();
    host = document.createElement("div");
    document.body.appendChild(host);
    useAppStore.setState({
      activeModal: null,
      modalData: {},
      settingsOpen: true,
    });
  });

  afterEach(() => {
    host.remove();
  });

  it("previews bundle items, applies import, and opens imported factory blueprint in SetupFactorySheet", async () => {
    const blueprint = {
      name: "Auth Migration",
      goal: "Migrate tokens",
      delivery_mode: "per_task_pr" as const,
      max_workers: 2,
      budget_usd: 10,
      permissions: {
        push_branches: true,
        open_prs: false,
        mark_ready: false,
        merge_after_approval: false,
      },
      recipe: { roles: [], guidance: "Be strict", workflow_lua: "return {}" },
      tasks: [
        {
          title: "Audit tokens",
          spec: "Check edge cases",
          risk: "risky" as const,
          hot_files: ["src/auth.rs"],
          acceptance: ["Tests pass"],
        },
      ],
    };
    mocks.previewClaudetteBundleImport.mockResolvedValue({
      bots: [],
      workflows: [],
      recipe_templates: [],
      factories: [
        {
          name: blueprint.name,
          goal: blueprint.goal,
          task_count: 1,
          has_workflow_lua: true,
          elevated_permissions: ["push_branches"],
          issues: [],
          blueprint,
        },
      ],
      unreadable: [],
      total_items: 1,
      has_errors: false,
      unreadable_repositories: [],
    });
    mocks.applyClaudetteBundleImport.mockResolvedValue({
      imported_bots: [],
      skipped_bots: [],
      imported_workflows: [],
      skipped_workflows: [],
      imported_recipe_templates: [],
      skipped_recipe_templates: [],
      factory_blueprints: [blueprint],
      warnings: [],
    });

    const onClose = vi.fn();
    const root = createRoot(host);
    await act(async () => {
      root.render(<BundleImportModal onClose={onClose} />);
    });

    const textarea = document.body.querySelector<HTMLTextAreaElement>(
      '[data-field="bundle-import.json"]',
    );
    expect(textarea).toBeTruthy();
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(
        HTMLTextAreaElement.prototype,
        "value",
      )?.set;
      setter?.call(textarea, '{"schema":"claudette.bundle","version":1,"factories":[]}');
      textarea?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await flush();

    expect(document.body.querySelector('[data-testid="bundle-import-preview"]')).toBeTruthy();
    expect(document.body.textContent).toContain("Auth Migration");
    expect(document.body.textContent).toContain("Lua policy");

    const applyBtn = document.body.querySelector<HTMLButtonElement>(
      '[data-field="bundle-import.apply"]',
    );
    await act(async () => {
      applyBtn?.click();
    });
    await flush(20);

    const openBlueprintBtn = document.body.querySelector<HTMLButtonElement>(
      '[data-field="bundle-import.open-blueprint"]',
    );
    expect(openBlueprintBtn).toBeTruthy();
    await act(async () => {
      openBlueprintBtn?.click();
    });

    expect(onClose).toHaveBeenCalled();
    expect(useAppStore.getState().settingsOpen).toBe(false);
    expect(useAppStore.getState().activeModal).toBe("createFactory");
    expect(useAppStore.getState().modalData.name).toBe("Auth Migration");

    await act(async () => {
      root.unmount();
    });
  });

  it("names what cannot be read before importing, and imports nothing when that is all", async () => {
    mocks.previewClaudetteBundleImport.mockResolvedValue({
      bots: [],
      workflows: [],
      recipe_templates: [],
      factories: [],
      unreadable: [
        { kind: "workflow", name: "newer-flow", position: 1, issues: ["unknown field `loop`"] },
        { kind: "bot", name: null, position: 2, issues: ["it is not valid"] },
      ],
      total_items: 0,
      has_errors: true,
      unreadable_repositories: [],
    });
    const root = createRoot(host);
    await act(async () => {
      root.render(<BundleImportModal onClose={vi.fn()} />);
    });
    const textarea = document.body.querySelector<HTMLTextAreaElement>(
      '[data-field="bundle-import.json"]',
    );
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(
        textarea,
        "{}",
      );
      textarea?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await flush();

    const group = document.body.querySelector('[data-testid="bundle-import-unreadable"]');
    expect(group?.textContent).toContain("will be skipped (2)");
    expect(group?.textContent).toContain("newer-flow");
    expect(group?.textContent).toContain("unknown field `loop`");
    expect(group?.textContent).toContain("Item 2");
    expect(
      document.body.querySelector<HTMLButtonElement>('[data-field="bundle-import.apply"]')?.disabled,
    ).toBe(true);
    await act(async () => {
      root.unmount();
    });
  });
});
