// What the editor's tests share: rendering it and working its controls.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { expect, vi } from "vitest";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";
import type { BotView } from "../page/pageModel";
import { VALIDATE_DELAY_MS } from "./useValidation";
import { WorkflowEditor, type WorkflowEditing } from "./WorkflowEditor";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

export const listedOf = (definition: WorkflowDefinition, revision: string): ListedWorkflow => ({
  source: "app",
  id: definition.id,
  definition,
  raw_json: null,
  issues: [],
  shadowed_by: null,
  origin_path: null,
  revision,
});

export interface Editor {
  host: HTMLDivElement;
  onSaved: ReturnType<typeof vi.fn>;
  onCancel: ReturnType<typeof vi.fn>;
  $: <T extends HTMLElement = HTMLElement>(selector: string) => T | null;
  field: <T extends HTMLElement = HTMLElement>(name: string) => T;
  click: (name: string) => Promise<void>;
  /** Put `value` in a text field or a list. */
  put: (selector: string, value: string) => Promise<void>;
  /** Wait for the core to be asked, and its answer drawn. */
  settle: () => Promise<void>;
  unmount: () => Promise<void>;
}

export async function renderEditor(editing: WorkflowEditing, bots: BotView | null = null): Promise<Editor> {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root: Root = createRoot(host);
  const onSaved = vi.fn();
  const onCancel = vi.fn();
  await act(async () =>
    root.render(
      <WorkflowEditor editing={editing} bots={bots} onSaved={onSaved} onCancel={onCancel} />,
    ),
  );
  const $ = <T extends HTMLElement = HTMLElement>(selector: string) =>
    document.body.querySelector<T>(selector);
  const field = <T extends HTMLElement = HTMLElement>(name: string) => {
    const found = $<T>(`[data-field="${name}"]`);
    expect(found, name).toBeTruthy();
    return found!;
  };
  return {
    host,
    onSaved,
    onCancel,
    $,
    field,
    click: (name) => act(async () => field(name).click()),
    put: (selector, value) =>
      act(async () => {
        const el = $<HTMLInputElement>(selector)!;
        expect(el, selector).toBeTruthy();
        const proto = Object.getPrototypeOf(el) as object;
        Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
        el.dispatchEvent(new Event(el.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
      }),
    settle: () => act(async () => new Promise((r) => setTimeout(r, VALIDATE_DELAY_MS + 40))),
    unmount: async () => {
      await act(async () => root.unmount());
      host.remove();
    },
  };
}
