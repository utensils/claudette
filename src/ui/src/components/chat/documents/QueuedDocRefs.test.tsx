// @vitest-environment happy-dom

// Queued messages and the steering row hold the composed text; they show the
// typed text plus a count of document references, never the raw blocks.

import { composeMessageWithRefs, makeChoiceRef } from "./composerRefs";
import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "../../../i18n";
import type { QueuedMessage } from "../../../stores/useAppStore";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { QueuedMessagesPopover } from "../QueuedMessagesPopover";
import { composeMessageWithDocRefs, DOC_REF_OPEN, parseMessageDocRefs } from "./docRefBlock";
import { rejoinQueuedContent, splitQueuedContent } from "./queuedDocRefs";

const DOC = "3f1c2a4e-9b7d-4c1a-8e2f-0a1b2c3d4e5f";
const REFS = [
  { documentId: DOC, title: "Plan", version: 2, quote: "840 ms" },
  { documentId: DOC, title: "Plan", version: 2, quote: null },
];

function Popover({
  messages,
  onUpdate,
}: {
  messages: QueuedMessage[];
  onUpdate: (id: string, updates: { content: string }) => void;
}) {
  return (
    <QueuedMessagesPopover
      queuedMessages={messages}
      isRemote={false}
      isRunning
      isSteeringQueued={false}
      steerQueuedTooltip=""
      onEditingChange={() => {}}
      onClearQueue={() => {}}
      onRemoveMessage={() => {}}
      onSteerMessage={() => {}}
      onUpdateMessage={onUpdate}
    />
  );
}

async function setTextarea(el: HTMLTextAreaElement, value: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("queued messages with document references", () => {
  afterEach(async () => {
    await cleanupUi();
  });

  it("splits and rejoins without touching the references", () => {
    const content = composeMessageWithDocRefs("why?", REFS);
    expect(splitQueuedContent(content)).toEqual({ text: "why?", refCount: 2 });
    expect(splitQueuedContent("plain")).toEqual({ text: "plain", refCount: 0 });
    expect(parseMessageDocRefs(rejoinQueuedContent(content, "why now?"))).toEqual({
      text: "why now?",
      refs: REFS,
    });
  });

  it("shows the typed text and a reference count, not the blocks", async () => {
    const messages = [
      { id: "q1", content: composeMessageWithDocRefs("why?", REFS) },
      { id: "q2", content: composeMessageWithDocRefs("", REFS.slice(0, 1)) },
    ];
    const { container } = await renderUi(<Popover messages={messages} onUpdate={vi.fn()} />);
    expect(container.textContent).not.toContain(DOC_REF_OPEN);
    expect(container.textContent).not.toContain(DOC);
    const chips = [...container.querySelectorAll('[data-testid="doc-ref-count"]')];
    expect(chips.map((c) => c.textContent)).toEqual([
      i18n.t("documents:ask.refs_count", { count: 2 }),
      i18n.t("documents:ask.refs_count", { count: 1 }),
    ]);
    expect(container.textContent).toContain("why?");
  });

  it("counts a queued mix of documents and choices as references", async () => {
    const pick = makeChoiceRef({ optionId: "B", optionName: "n", caption: "c" })!;
    const messages = [{ id: "q1", content: composeMessageWithRefs("why?", [...REFS, pick]) }];
    const { container } = await renderUi(<Popover messages={messages} onUpdate={vi.fn()} />);
    expect(container.querySelector('[data-testid="doc-ref-count"]')?.textContent).toBe("3 references");
  });

  it("edits only the typed text and keeps the references on save", async () => {
    const onUpdate = vi.fn();
    const messages = [{ id: "q1", content: composeMessageWithDocRefs("why?", REFS) }];
    const { container } = await renderUi(<Popover messages={messages} onUpdate={onUpdate} />);
    const edit = container.querySelector<HTMLButtonElement>(
      `button[aria-label="${i18n.t("chat:edit_queued")}"]`,
    )!;
    await act(async () => edit.click());
    const box = container.querySelector("textarea") as HTMLTextAreaElement;
    expect(box.value).toBe("why?");
    await setTextarea(box, "why exactly?");
    const save = container.querySelector<HTMLButtonElement>(
      `button[aria-label="${i18n.t("chat:save_queued_edit")}"]`,
    )!;
    await act(async () => save.click());
    expect(onUpdate).toHaveBeenCalledTimes(1);
    expect(parseMessageDocRefs(onUpdate.mock.calls[0]![1].content)).toEqual({
      text: "why exactly?",
      refs: REFS,
    });
  });

  it("lets a message with references be saved with its text cleared", async () => {
    const onUpdate = vi.fn();
    const messages = [{ id: "q1", content: composeMessageWithDocRefs("why?", REFS) }];
    const { container } = await renderUi(<Popover messages={messages} onUpdate={onUpdate} />);
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(`button[aria-label="${i18n.t("chat:edit_queued")}"]`)!
        .click(),
    );
    await setTextarea(container.querySelector("textarea") as HTMLTextAreaElement, "");
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(`button[aria-label="${i18n.t("chat:save_queued_edit")}"]`)!
        .click(),
    );
    expect(parseMessageDocRefs(onUpdate.mock.calls[0]![1].content)).toEqual({ text: "", refs: REFS });
  });
});
