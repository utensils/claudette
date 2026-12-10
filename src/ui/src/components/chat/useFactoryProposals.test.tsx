// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const handlers = vi.hoisted(() => ({ map: {} as Record<string, (e: { payload: unknown }) => void> }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, cb: (e: { payload: unknown }) => void) => {
    handlers.map[name] = cb;
    return Promise.resolve(() => {});
  }),
}));
const mocks = vi.hoisted(() => ({
  listFactoryProposals: vi.fn(),
  createFactory: vi.fn(),
  resumeFactory: vi.fn(),
  dismissFactoryProposal: vi.fn(),
  factorySetupEstimate: vi.fn(),
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (k: string) => k, i18n: { language: "en" } }),
}));
vi.mock("../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/tauri")>()),
  ...mocks,
}));

import { useAppStore } from "../../stores/useAppStore";
import type { FactoryProposal } from "../../types/factory";
import { FactoryProposalCard } from "./FactoryProposalCard";
import { useFactoryProposals } from "./useFactoryProposals";

function proposal(id: string, chat: string, over: Partial<FactoryProposal> = {}): FactoryProposal {
  return {
    id,
    chat_session_id: chat,
    workspace_id: "w1",
    repository_id: "repo-1",
    payload: { goal: `goal of ${id}`, name: null, tasks: [], reason: "", max_workers: null },
    status: "open",
    factory_id: null,
    created_at: "2026-12-07T10:00:00Z",
    resolved_at: null,
    ...over,
  };
}

/** What a chat shows: its own proposals as cards, fed by the hook. */
function Chat({ sessionId }: { sessionId: string }) {
  useFactoryProposals(sessionId);
  const list = useAppStore((s) => s.factoryProposals[sessionId]) ?? [];
  return (
    <div>
      {list.map((p) => (
        <FactoryProposalCard key={p.id} proposal={p} />
      ))}
    </div>
  );
}

let root: Root;
let container: HTMLElement;
const tick = () =>
  act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
const emit = (name: string, payload: unknown) =>
  act(async () => {
    handlers.map[name]({ payload });
  });

describe("useFactoryProposals", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    handlers.map = {};
    mocks.listFactoryProposals.mockResolvedValue([]);
    mocks.factorySetupEstimate.mockResolvedValue(null);
    useAppStore.setState({ factoryProposals: {}, activeModal: null, modalData: {} });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("reads this chat's proposals on open, so cards survive a reload", async () => {
    mocks.listFactoryProposals.mockResolvedValue([proposal("p1", "chat-1")]);
    await act(async () => {
      root.render(<Chat sessionId="chat-1" />);
    });
    await tick();
    expect(mocks.listFactoryProposals).toHaveBeenCalledWith("chat-1");
    expect(container.textContent).toContain("goal of p1");
  });

  it("an incoming created event only upserts the store: no modal, no service call", async () => {
    await act(async () => {
      root.render(<Chat sessionId="chat-1" />);
    });
    await tick();
    await emit("factory-proposal-created", proposal("p2", "chat-1"));
    expect(container.textContent).toContain("goal of p2");
    expect(useAppStore.getState().factoryProposals["chat-1"].map((p) => p.id)).toEqual(["p2"]);
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(mocks.createFactory).not.toHaveBeenCalled();
    expect(mocks.resumeFactory).not.toHaveBeenCalled();
    expect(mocks.dismissFactoryProposal).not.toHaveBeenCalled();
  });

  it("an updated event changes the card's state in place", async () => {
    await act(async () => {
      root.render(<Chat sessionId="chat-1" />);
    });
    await tick();
    await emit("factory-proposal-created", proposal("p2", "chat-1"));
    await emit("factory-proposal-updated", proposal("p2", "chat-1", { status: "dismissed" }));
    expect(container.querySelectorAll("section")).toHaveLength(1);
    expect(container.querySelector("[data-status=dismissed]")).not.toBeNull();
  });

  it("another chat's proposal is stored under that chat and does not render here", async () => {
    await act(async () => {
      root.render(<Chat sessionId="chat-1" />);
    });
    await tick();
    await emit("factory-proposal-created", proposal("other", "chat-2"));
    expect(container.textContent).not.toContain("goal of other");
    expect(useAppStore.getState().factoryProposals["chat-2"].map((p) => p.id)).toEqual(["other"]);
    expect(useAppStore.getState().factoryProposals["chat-1"] ?? []).toEqual([]);
  });
});
