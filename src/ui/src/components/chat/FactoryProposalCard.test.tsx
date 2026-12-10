// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  createFactory: vi.fn(),
  resumeFactory: vi.fn(),
  pauseFactory: vi.fn(),
  completeFactory: vi.fn(),
  archiveFactory: vi.fn(),
  createFactoryTask: vi.fn(),
  getFactoryStatus: vi.fn(),
  dismissFactoryProposal: vi.fn(),
  factorySetupEstimate: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  loadInitialData: vi.fn(),
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) =>
      opts ? `${key}${JSON.stringify(opts)}` : key,
    i18n: { language: "en" },
  }),
}));
vi.mock("../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/tauri")>()),
  ...mocks,
}));

import { useAppStore } from "../../stores/useAppStore";
import type { FactoryProposal, ProposedTask } from "../../types/factory";
import { makeFactory, makeSnapshot, makeTask, makeWorkspace } from "../factory/testFixtures";
import { FactoryProposalCard } from "./FactoryProposalCard";

let root: Root;
let container: HTMLElement;

function task(title: string, risk: ProposedTask["risk"] = null): ProposedTask {
  return { title, spec: "", acceptance: [], risk, depends_on: [], hot_files: [] };
}

function proposal(over: Partial<FactoryProposal> = {}): FactoryProposal {
  return {
    id: "p1",
    chat_session_id: "chat-1",
    workspace_id: "w1",
    repository_id: "repo-1",
    payload: {
      goal: "Revamp checkout",
      name: "Checkout",
      tasks: ["A", "B", "C", "D", "E", "F"].map((t, i) => task(t, i === 1 ? "risky" : null)),
      reason: "They touch separate files.",
      max_workers: 4,
    },
    status: "open",
    factory_id: null,
    created_at: "2026-12-07T10:00:00Z",
    resolved_at: null,
    ...over,
  };
}

const text = () => container.textContent ?? "";
const button = (label: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes(label))!;
async function render(p: FactoryProposal) {
  await act(async () => {
    root.render(<FactoryProposalCard proposal={p} />);
  });
  await act(async () => {
    await Promise.resolve();
  });
}

describe("FactoryProposalCard", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.factorySetupEstimate.mockResolvedValue(null);
    mocks.getFactoryStatus.mockResolvedValue(makeSnapshot());
    mocks.getFactory.mockResolvedValue(makeFactory("f9"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [] });
    useAppStore.setState({
      activeModal: null,
      modalData: {},
      factories: [],
      factoryProposals: {},
      workspaces: [],
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("open: goal, the first four tasks with the risky mark, the rest behind see all, the reason, and the promise", async () => {
    await render(proposal());
    expect(text()).toContain("proposal.label");
    expect(text()).toContain("Revamp checkout");
    expect(text()).toContain('proposal.tasks_count{"count":6}');
    expect(container.querySelectorAll("li")).toHaveLength(4);
    expect(text()).toContain("proposal.task_risky");
    expect(text()).toContain("proposal.facts_workers");
    expect(text()).toContain("proposal.facts_recipe");
    expect(text()).toContain('proposal.why{"reason":"They touch separate files."}');
    expect(text()).toContain("proposal.nothing_starts");

    await act(async () => {
      button("proposal.more").click();
    });
    expect(container.querySelectorAll("li")).toHaveLength(6);
  });

  it("shows core's estimate when there is one", async () => {
    mocks.factorySetupEstimate.mockResolvedValue({
      low_usd: 45,
      high_usd: 70,
      low_hours: 6,
      high_hours: 9,
      sample_runs: 3,
    });
    await render(proposal());
    expect(mocks.factorySetupEstimate).toHaveBeenCalledWith("repo-1", 6, 1, 4);
    expect(text()).toContain("proposal.facts_estimate");
  });

  it("Set up factory opens the sheet prefilled with the proposal, and creates nothing", async () => {
    await render(proposal());
    await act(async () => {
      button("proposal.set_up").click();
    });
    const s = useAppStore.getState();
    expect(s.activeModal).toBe("createFactory");
    expect(s.modalData).toMatchObject({
      repoId: "repo-1",
      goal: "Revamp checkout",
      name: "Checkout",
      proposalId: "p1",
      sourceChatSessionId: "chat-1",
      maxWorkers: 4,
    });
    expect((s.modalData.tasks as ProposedTask[]).map((t) => t.title)).toEqual(["A", "B", "C", "D", "E", "F"]);
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });

  it("Keep working here dismisses the proposal and the card shows the dismissed state", async () => {
    const dismissed = proposal({ status: "dismissed", resolved_at: "2026-12-07T10:05:00Z" });
    mocks.dismissFactoryProposal.mockResolvedValue(dismissed);
    useAppStore.setState({ factoryProposals: { "chat-1": [proposal()] } });
    await render(proposal());
    await act(async () => {
      button("proposal.keep").click();
    });
    expect(mocks.dismissFactoryProposal).toHaveBeenCalledWith("p1");
    expect(useAppStore.getState().factoryProposals["chat-1"]).toEqual([dismissed]);
    expect(mocks.createFactory).not.toHaveBeenCalled();
    expect(useAppStore.getState().activeModal).toBeNull();
  });

  it("dismissed: muted, no buttons, says the chat kept working", async () => {
    await render(proposal({ status: "dismissed" }));
    expect(text()).toContain("proposal.kept");
    expect(container.querySelectorAll("button")).toHaveLength(0);
    expect(container.querySelector("[data-status=dismissed]")).not.toBeNull();
  });

  it("accepted: links to the factory, and neither of the open buttons is offered", async () => {
    const factory = makeFactory("f9", { lead_workspace_id: "lead-new" });
    mocks.getFactory.mockResolvedValue(factory);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [makeWorkspace("lead-new")] });
    await render(proposal({ status: "accepted", factory_id: "f9" }));
    expect(text()).not.toContain("proposal.set_up");
    expect(text()).not.toContain("proposal.keep");
    await act(async () => {
      button("proposal.open_factory").click();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-new");
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });

  it("no control on the card, in any state, creates, resumes or starts anything: it only opens the sheet", async () => {
    const forbidden = [
      mocks.createFactory,
      mocks.resumeFactory,
      mocks.pauseFactory,
      mocks.completeFactory,
      mocks.archiveFactory,
      mocks.createFactoryTask,
    ];
    const factory = makeFactory("f9", { lead_workspace_id: "lead-new", status: "paused" });
    mocks.getFactory.mockResolvedValue(factory);
    mocks.dismissFactoryProposal.mockResolvedValue(proposal({ status: "dismissed" }));
    mocks.loadInitialData.mockResolvedValue({ workspaces: [makeWorkspace("lead-new")] });
    const openModal = vi.fn();
    useAppStore.setState({ openModal, factories: [factory] });
    const states: FactoryProposal[] = [
      proposal(),
      proposal({ status: "dismissed" }),
      proposal({ status: "accepted", factory_id: "f9" }),
    ];
    for (const p of states) {
      await render(p);
      for (const b of [...container.querySelectorAll<HTMLButtonElement>("button")]) {
        await act(async () => {
          b.click();
        });
        await act(async () => {
          await Promise.resolve();
        });
      }
    }
    for (const fn of forbidden) expect(fn).not.toHaveBeenCalled();
    // Set up factory is the only thing that opens a modal, and only the sheet.
    expect(openModal.mock.calls.map((c) => c[0])).toEqual(["createFactory"]);
  });

  it("accepted: summarises the factory it made, with Open factory", async () => {
    const factory = makeFactory("f9", { name: "Checkout", max_workers: 4, budget_usd: 70, status: "active" });
    mocks.getFactory.mockResolvedValue(factory);
    mocks.listFactoryTasks.mockResolvedValue([makeTask("t1", "f9"), makeTask("t2", "f9")]);
    useAppStore.setState({
      factories: [factory],
      tasksByFactory: { f9: [makeTask("t1", "f9"), makeTask("t2", "f9")] },
      statusByFactory: {},
    });
    await render(proposal({ status: "accepted", factory_id: "f9" }));
    expect(text()).toContain('proposal.started{"name":"Checkout"}');
    expect(text()).toContain('proposal.summary_tasks{"count":2}');
    expect(text()).toContain('proposal.facts_workers{"count":4}');
    expect(text()).toContain('proposal.summary_budget{"amount":"$70"}');
    expect(button("proposal.open_factory")).toBeDefined();
  });

  it("accepted draft: says it was saved as a draft, and omits a budget there is none of", async () => {
    const factory = makeFactory("f9", { name: "Checkout", status: "paused", budget_usd: null });
    mocks.getFactory.mockResolvedValue(factory);
    mocks.getFactoryStatus.mockResolvedValue(makeSnapshot({}, { status: "paused", never_started: true }));
    useAppStore.setState({ factories: [factory], tasksByFactory: {}, statusByFactory: {} });
    await render(proposal({ status: "accepted", factory_id: "f9" }));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(text()).toContain('proposal.saved_draft{"name":"Checkout"}');
    expect(text()).not.toContain("proposal.started");
    expect(text()).not.toContain("summary_budget");
  });
});

describe("upsertFactoryProposal", () => {
  it("replaces a proposal with the same id and keeps order", () => {
    useAppStore.setState({ factoryProposals: {} });
    const a = proposal({ id: "a" });
    const b = proposal({ id: "b" });
    const s = useAppStore.getState();
    s.upsertFactoryProposal(a);
    s.upsertFactoryProposal(b);
    s.upsertFactoryProposal({ ...a, status: "accepted" });
    expect(useAppStore.getState().factoryProposals["chat-1"].map((p) => [p.id, p.status])).toEqual([
      ["a", "accepted"],
      ["b", "open"],
    ]);
  });
});
