// @vitest-environment happy-dom

import { act, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { submitAgentAnswer } from "../../services/tauri";
import { PendingControlCards } from "./PendingControlCards";

vi.mock("../../services/tauri", async (original) => ({
  ...(await original<typeof import("../../services/tauri")>()),
  submitAgentAnswer: vi.fn(async () => {}),
}));

it("answers a permission asked as a question with the option's id", async () => {
  const options = [{ label: "Go", optionId: "always", kind: "allow_always" }];
  const props = {
    activeSessionId: "s1",
    pendingQuestion: { sessionId: "s1", toolUseId: "q", questions: [{ question: "Go on?", options }] },
    clearAgentQuestion: vi.fn(),
    setError: vi.fn(),
  } as unknown as ComponentProps<typeof PendingControlCards>;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<PendingControlCards {...props} />));
  const button = [...container.querySelectorAll("button")].find((b) => b.textContent?.includes("Go"))!;
  await act(async () => button.click());
  expect(submitAgentAnswer).toHaveBeenCalledWith("s1", "q", { "Go on?": "Go" }, undefined, "always");
  await act(async () => root.unmount());
});
