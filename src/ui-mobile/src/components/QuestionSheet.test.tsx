import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { AgentQuestion } from "../client";
import { QuestionSheet } from "./QuestionSheet";

// The desktop's payloads for the same input, from AgentQuestionCard.tsx
// (single-question card, `submitAll`) and the host's answer handling:
// an optional question left empty goes as "", a required one is never empty.

const REQUIRED: AgentQuestion = {
  question: "Where should card fingerprints live?",
  header: "Storage",
  options: [
    { label: "Provider vault metadata", description: null },
    { label: "Our own table", description: null },
  ],
  multiSelect: false,
  optional: false,
};
const NOTES: AgentQuestion = { question: "Anything else we should know?", header: "Notes", options: [], multiSelect: false, optional: true };
const SECOND_NOTES: AgentQuestion = { ...NOTES, question: "Any deadline?" };

function open(questions: AgentQuestion[]) {
  const onSubmit = vi.fn(async () => null);
  const onClose = vi.fn();
  render(<QuestionSheet open questions={questions} onSubmit={onSubmit} onClose={onClose} />);
  return { onSubmit, onClose };
}
const press = (name: string) => userEvent.click(screen.getByRole("button", { name }));

describe("optional questions", () => {
  it("marks an optional question with an Optional chip", () => {
    open([NOTES]);
    expect(screen.getByText("Optional")).toBeInTheDocument();
  });

  it("does not mark a required question", () => {
    open([REQUIRED]);
    expect(screen.queryByText("Optional")).not.toBeInTheDocument();
  });

  it("can send an optional question with nothing chosen: one empty string under its text", async () => {
    const { onSubmit } = open([NOTES]);
    expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
    await press("Send");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith({ "Anything else we should know?": "" });
  });

  it("Skip on an optional question sends the same empty string", async () => {
    const { onSubmit } = open([NOTES]);
    await press("Skip");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith({ "Anything else we should know?": "" });
  });

  it("sends every question as an empty string when all are optional and all are left empty", async () => {
    const { onSubmit } = open([NOTES, SECOND_NOTES]);
    await press("Next");
    await press("Send");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith({ "Anything else we should know?": "", "Any deadline?": "" });
  });

  it("sends an answered required question with the skipped optional one as an empty string", async () => {
    const { onSubmit } = open([REQUIRED, NOTES]);
    await press("Provider vault metadata");
    await press("Next");
    await press("Send");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith({
      "Where should card fingerprints live?": "Provider vault metadata",
      "Anything else we should know?": "",
    });
  });

  it("sends a typed answer to an optional question as typed", async () => {
    const { onSubmit } = open([NOTES]);
    await userEvent.click(screen.getByRole("button", { name: /Something else/ }));
    await userEvent.type(screen.getByRole("textbox", { name: "Your answer" }), "  Ship it Friday ");
    await press("Send");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith({ "Anything else we should know?": "Ship it Friday" });
  });
});

describe("required questions are unchanged", () => {
  it("cannot go on with nothing chosen", () => {
    open([REQUIRED]);
    expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
  });

  it("skipping the only required question tells the agent the prompt was dismissed", async () => {
    const { onSubmit } = open([REQUIRED]);
    await press("Skip");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith({ __dismissed: "User dismissed the prompt without responding." });
  });

  it("skipping a required question and leaving the optional one empty is still a dismissal", async () => {
    const { onSubmit } = open([REQUIRED, NOTES]);
    await press("Skip");
    await press("Send");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith({ __dismissed: "User dismissed the prompt without responding." });
  });

  it("leaves a skipped required question out when another one is answered", async () => {
    const { onSubmit } = open([REQUIRED, { ...REQUIRED, question: "Which retention rule applies?" }]);
    await press("Skip");
    await press("Provider vault metadata");
    await press("Send");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith({ "Which retention rule applies?": "Provider vault metadata" });
  });

  it("sends nothing until the user presses Send", () => {
    const { onSubmit, onClose } = open([NOTES]);
    expect(onSubmit).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("a permission asked as a question", () => {
  const ASK: AgentQuestion = {
    question: "Go on?",
    header: null,
    options: [
      { label: "Allow", description: null, optionId: "once", kind: "allow_once" },
      { label: "Allow", description: null, optionId: "always", kind: "allow_always" },
      { label: "Fine", description: null, optionId: "odd", kind: "something_new" },
    ],
    multiSelect: false,
    optional: false,
  };

  it("says which options last, and sends the id of the one chosen", async () => {
    const { onSubmit } = open([ASK]);
    expect(screen.getByRole("button", { name: "Allow" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "May cover later requests: Fine" })).toBeInTheDocument();
    await press("Always allow: Allow");
    await press("Send");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith({ "Go on?": "Allow" }, "always"));
  });

  it("sends no id for typed text", async () => {
    const { onSubmit } = open([ASK]);
    await userEvent.click(screen.getByRole("button", { name: /Something else/ }));
    await userEvent.type(screen.getByRole("textbox"), "Not now");
    await press("Send");
    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith({ "Go on?": "Not now" }));
  });
});
