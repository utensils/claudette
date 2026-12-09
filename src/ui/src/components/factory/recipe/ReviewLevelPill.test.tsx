// @vitest-environment happy-dom

import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryRun } from "../../../types/factory";
import { makeRun } from "../testFixtures";
import { ReviewLevelPill, isReviewSession } from "./ReviewLevelPill";
import "./recipeTestKit";

const run = (id: string, over: Partial<FactoryRun>) => makeRun(id, "t1", over);

describe("isReviewSession", () => {
  it("is true for a session that has, or had, a review or merge-review run", () => {
    for (const status of ["running", "completed", "failed", "stopped"] as const) {
      expect(isReviewSession("s1", { f1: [run("r1", { role_kind: "review", chat_session_id: "s1", status })] })).toBe(true);
    }
    expect(isReviewSession("s1", { f1: [run("r1", { role_kind: "merge_review", chat_session_id: "s1" })] })).toBe(true);
  });

  it("is false for other kinds, other sessions and sessions with no run", () => {
    const runs = {
      f1: [
        run("r1", { role_kind: "implement", chat_session_id: "s1" }),
        run("r2", { role_kind: "fix", chat_session_id: "s1" }),
        run("r3", { role_kind: "lead", chat_session_id: "s1" }),
        run("r4", { role_kind: "review", chat_session_id: "other" }),
        run("r5", { role_kind: "review", chat_session_id: null }),
      ],
    };
    expect(isReviewSession("s1", runs)).toBe(false);
    expect(isReviewSession("s1", {})).toBe(false);
  });

  it("looks in every factory", () => {
    expect(
      isReviewSession("s1", {
        f1: [],
        f2: [run("r1", { role_kind: "review", chat_session_id: "s1", factory_id: "f2" })],
      }),
    ).toBe(true);
  });
});

describe("ReviewLevelPill", () => {
  let root: Root;
  let container: HTMLElement;

  beforeEach(() => {
    useAppStore.setState({ runsByFactory: {} });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("shows a fixed Review level with a tooltip in a reviewer's session only", async () => {
    await act(async () => {
      root.render(<ReviewLevelPill sessionId="s1" />);
    });
    expect(container.textContent).toBe("");

    await act(async () => {
      useAppStore.setState({
        runsByFactory: { f1: [run("r1", { role_kind: "review", chat_session_id: "s2" })] },
      });
    });
    expect(container.textContent).toBe("");

    await act(async () => {
      useAppStore.setState({
        runsByFactory: { f1: [run("r1", { role_kind: "review", chat_session_id: "s1" })] },
      });
    });
    const chip = container.querySelector<HTMLElement>('[data-testid="review-level"]')!;
    expect(chip.textContent).toBe("Review");
    expect(chip.title).toContain("limited to the review level");
  });
});
