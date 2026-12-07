// @vitest-environment happy-dom

import { act, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import { appendToComposerDraft, useComposerAppend } from "./useComposerAppend";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

describe("appendToComposerDraft", () => {
  it("uses the text as-is when the draft is empty", () => {
    expect(appendToComposerDraft("", "Commit")).toBe("Commit");
    expect(appendToComposerDraft("  \n", "Commit")).toBe("Commit");
  });

  it("keeps the draft and adds the text after a blank line", () => {
    expect(appendToComposerDraft("fix the tests", "Commit")).toBe("fix the tests\n\nCommit");
    expect(appendToComposerDraft("draft\n\n", "Commit")).toBe("draft\n\nCommit");
  });
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  useAppStore.setState({ chatInputAppend: null });
});

function Composer({
  initial,
  initialMode = "prompt",
}: {
  initial: string;
  initialMode?: "prompt" | "shell";
}) {
  const [text, setText] = useState(initial);
  const [mode, setMode] = useState<"prompt" | "shell">(initialMode);
  const ref = useRef<HTMLTextAreaElement>(null);
  useComposerAppend(setText, setMode, ref);
  return <textarea ref={ref} value={text} data-mode={mode} readOnly />;
}

async function mount(
  initial: string,
  initialMode: "prompt" | "shell" = "prompt",
): Promise<HTMLTextAreaElement> {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root!.render(<Composer initial={initial} initialMode={initialMode} />));
  return container.querySelector("textarea")!;
}

describe("useComposerAppend", () => {
  it("appends the request to an existing draft and clears it from the store", async () => {
    const ta = await mount("my draft");
    await act(async () => {
      useAppStore.getState().setChatInputAppend("Commit the changes.");
    });
    expect(ta.value).toBe("my draft\n\nCommit the changes.");
    expect(useAppStore.getState().chatInputAppend).toBeNull();
  });

  it("fills an empty composer", async () => {
    const ta = await mount("");
    await act(async () => {
      useAppStore.getState().setChatInputAppend("Commit the changes.");
    });
    expect(ta.value).toBe("Commit the changes.");
  });

  it("returns a shell-mode composer to prompt mode, keeping the draft as text", async () => {
    const ta = await mount("git status", "shell");
    expect(ta.dataset.mode).toBe("shell");
    await act(async () => {
      useAppStore.getState().setChatInputAppend("Commit the changes.");
    });
    expect(ta.dataset.mode).toBe("prompt");
    expect(ta.value).toBe("git status\n\nCommit the changes.");
  });

  it("leaves shell mode when the shell draft is empty", async () => {
    const ta = await mount("", "shell");
    await act(async () => {
      useAppStore.getState().setChatInputAppend("Commit the changes.");
    });
    expect(ta.dataset.mode).toBe("prompt");
    expect(ta.value).toBe("Commit the changes.");
  });
});
