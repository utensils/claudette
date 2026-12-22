// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const backend = vi.hoisted(() => ({ createReviewWorkspace: vi.fn() }));
vi.mock("../../services/tauri/scm", () => backend);

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { Repository } from "../../types/repository";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { RequiredInputsModal } from "../modals/RequiredInputsModal";
import { startReview } from "./startReview";

const repo = (id: string) =>
  ({
    id,
    name: id,
    required_inputs: [{ type: "string", key: "TICKET", label: "Ticket" }],
  }) as unknown as Repository;

const answer = (number: number) => ({
  outcome: "created",
  workspace: { id: `ws-${number}`, repository_id: "repo-1", name: `review-${number}` },
  link: { workspace_id: `ws-${number}`, repo_id: "repo-1", kind: "pr", number },
  setup_skipped: false,
});

function Host() {
  const open = useAppStore((s) => s.activeModal === "requiredInputs");
  return open ? <RequiredInputsModal /> : null;
}

const button = (label: string) =>
  [...document.querySelectorAll("button")].find((b) => b.textContent === label)!;
const settle = () => actUi(() => new Promise<void>((r) => setTimeout(r, 10)));

async function submit(value: string) {
  const input = document.querySelector<HTMLInputElement>("input")!;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await actUi(() => {
    set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await actUi(() => button("Create workspace").click());
  await settle();
}

const launches = () => useAppStore.getState().reviewLaunches;

beforeEach(() => {
  backend.createReviewWorkspace.mockReset();
  backend.createReviewWorkspace.mockImplementation(async ({ number }) => answer(number));
  useAppStore.setState({
    repositories: [repo("repo-1")],
    reviewLaunches: {},
    reviewSetupSkipped: {},
    workspaces: [],
    workspaceScmLinks: {},
    activeModal: null,
  });
});
afterEach(cleanupUi);

describe("required inputs", () => {
  it("asks two quick clicks one after the other, and sends each its own values", async () => {
    await renderUi(<Host />);
    await actUi(() => {
      void startReview({ repoId: "repo-1", number: 1 });
      void startReview({ repoId: "repo-1", number: 2 });
    });
    await settle();
    expect(backend.createReviewWorkspace).not.toHaveBeenCalled();
    await submit("one");
    await submit("two");
    expect(backend.createReviewWorkspace.mock.calls.map(([a]) => a)).toEqual([
      { repoId: "repo-1", number: 1, inputValues: { TICKET: "one" } },
      { repoId: "repo-1", number: 2, inputValues: { TICKET: "two" } },
    ]);
    expect(launches()).toEqual({});
    expect(useAppStore.getState().activeModal).toBeNull();
  });

  it("ends quietly on cancel, and still asks the next one", async () => {
    await renderUi(<Host />);
    await actUi(() => {
      void startReview({ repoId: "repo-1", number: 1 });
      void startReview({ repoId: "repo-1", number: 2 });
    });
    await settle();
    await actUi(() => button("Cancel").click());
    await settle();
    expect(launches()["repo-1#1"]).toBeUndefined();
    await submit("two");
    expect(backend.createReviewWorkspace).toHaveBeenCalledTimes(1);
    expect(launches()).toEqual({});
  });

  it("does not ask again for a retry, or for a review that has its workspace", async () => {
    await renderUi(<Host />);
    backend.createReviewWorkspace.mockRejectedValueOnce("no network");
    await actUi(() => void startReview({ repoId: "repo-1", number: 1 }));
    await settle();
    await submit("one");
    const failed = launches()["repo-1#1"];
    if (failed?.status !== "failed") throw new Error("expected a failure");
    await actUi(() => startReview(failed.args));
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(backend.createReviewWorkspace).toHaveBeenLastCalledWith(failed.args);

    useAppStore.setState({
      workspaces: [{ id: "ws-3", status: "Active" } as never],
      workspaceScmLinks: {
        "ws-3": { ...answer(3).link, purpose: "review" } as never,
      },
    });
    await actUi(() => startReview({ repoId: "repo-1", number: 3 }));
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(backend.createReviewWorkspace).toHaveBeenLastCalledWith({
      repoId: "repo-1",
      number: 3,
    });
  });

  it("finishes a start whose row has left the page", async () => {
    let resolve!: (r: unknown) => void;
    backend.createReviewWorkspace.mockImplementation(
      () => new Promise((r) => (resolve = r)),
    );
    await renderUi(<Host />);
    await actUi(() => void startReview({ repoId: "repo-1", number: 1 }));
    await settle();
    await submit("one");
    await cleanupUi();
    resolve(answer(1));
    await new Promise((r) => setTimeout(r));
    expect(launches()).toEqual({});
    expect(useAppStore.getState().workspaces.map((w) => w.id)).toEqual(["ws-1"]);
  });
});
