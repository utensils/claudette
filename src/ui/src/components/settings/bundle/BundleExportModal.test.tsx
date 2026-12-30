// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ExportSelection } from "../../../types/bundle";
import type { ListedWorkflow, WorkflowList } from "../../../types/workflowDefinitions";
import { starterWorkflow } from "../../workflows/edit/create";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  listWorkflowDefinitions: vi.fn<() => Promise<WorkflowList>>(),
  listBots: vi.fn(async () => ({ bots: [], repository_problem: null, workspace_trust: null })),
  listFactories: vi.fn(async () => []),
  listFactoryRecipeTemplates: vi.fn(async () => []),
  exportClaudetteBundle: vi.fn<(selection: ExportSelection) => Promise<string>>(async () => "{}"),
  writeBundleFile: vi.fn(),
}));

vi.mock("../../../services/tauri", () => mocks);
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn(async () => null) }));

import { BundleExportModal } from "./BundleExportModal";
import { clickField, wait } from "./bundleTestKit";

const listed = (over: Partial<ListedWorkflow>): ListedWorkflow => ({
  source: "app",
  id: "plan-to-pr",
  definition: starterWorkflow([]),
  raw_json: "{}",
  issues: [],
  shadowed_by: null,
  origin_path: null,
  ...over,
});

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

it("exports the overridden row that was picked, not the one that overrides it", async () => {
  mocks.listWorkflowDefinitions.mockResolvedValue({
    workflows: [listed({}), listed({ source: "builtin", shadowed_by: "app" })],
    repository_problem: null,
    repository_lua_workflow: null,
  });
  const builtin = { source: "builtin", id: "plan-to-pr", nth: 0 } as const;
  await act(async () =>
    root.render(<BundleExportModal initialSelection={{ workflows: [builtin] }} onClose={() => {}} />),
  );
  await wait(0);
  const boxes = [...document.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')];
  expect(boxes.map((b) => b.checked)).toEqual([false, true]);
  expect(document.body.textContent).toContain("Overridden by app");
  await clickField("bundle-export.copy");
  expect(mocks.exportClaudetteBundle.mock.calls[0][0].workflows).toEqual([builtin]);
});

it("tells two files of one repository workflow apart", async () => {
  const files = ["a.json", "b.json"].map((name) => `.claudette/workflows/${name}`);
  mocks.listWorkflowDefinitions.mockResolvedValue({
    workflows: files.map((origin_path) => listed({ source: "repository", origin_path })),
    repository_problem: null,
    repository_lua_workflow: null,
  });
  const second = { source: "repository", id: "plan-to-pr", nth: 1 } as const;
  await act(async () =>
    root.render(<BundleExportModal initialSelection={{ workflows: [second] }} onClose={() => {}} />),
  );
  await wait(0);
  const picked = document.querySelector('input[type="checkbox"]:checked')!.closest("label")!;
  expect(picked.textContent).toContain("b.json");
  await clickField("bundle-export.copy");
  expect(mocks.exportClaudetteBundle.mock.calls[0][0].workflows).toEqual([second]);
});
