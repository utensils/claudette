// Shared helpers for the import dialog's tests.
import { act } from "react";
import type { BundleImportPreview, BundleImportResult } from "../../../types/bundle";

export function makePreview(over: Partial<BundleImportPreview> = {}): BundleImportPreview {
  const preview = {
    bots: [],
    workflows: [],
    recipe_templates: [],
    factories: [],
    unreadable: [],
    has_errors: false,
    unreadable_repositories: [],
    ...over,
  };
  const { bots, workflows, recipe_templates, factories } = preview;
  return {
    total_items: bots.length + workflows.length + recipe_templates.length + factories.length,
    ...preview,
  };
}

export function makeResult(over: Partial<BundleImportResult> = {}): BundleImportResult {
  return {
    imported_bots: [],
    skipped_bots: [],
    imported_workflows: [],
    skipped_workflows: [],
    imported_recipe_templates: [],
    skipped_recipe_templates: [],
    factory_blueprints: [],
    warnings: [],
    ...over,
  };
}

export async function wait(ms: number) {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

export const field = <T extends HTMLElement>(name: string) =>
  document.querySelector<T>(`[data-field="${name}"]`);

export const clickField = (name: string) => act(async () => field(name)!.click());

export async function pasteBundle(text: string) {
  const input = field<HTMLTextAreaElement>("bundle-import.json")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** Paste `text` and wait until its preview is asked for. */
export async function previewBundle(text = "{}") {
  await pasteBundle(text);
  await wait(250);
}
