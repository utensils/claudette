// Shared DOM helpers for the People tests.

import { actUi } from "../ui/test-render";

/** Every button whose text is `text`, across the document (modals portal). */
export function buttonsByText(text: string): HTMLButtonElement[] {
  return [...document.querySelectorAll<HTMLButtonElement>("button")].filter(
    (b) => b.textContent?.trim() === text,
  );
}

export function buttonByText(text: string): HTMLButtonElement {
  const b = buttonsByText(text)[0];
  if (!b) throw new Error(`no button "${text}"`);
  return b;
}

export async function click(el: Element): Promise<void> {
  await actUi(() => (el as HTMLElement).click());
}

/** Type into a controlled input the way React sees it. */
export async function typeInto(input: HTMLInputElement, value: string): Promise<void> {
  await actUi(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

export async function choose(select: HTMLSelectElement, value: string): Promise<void> {
  await actUi(() => {
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set?.call(select, value);
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

/** Let pending promises settle inside act. */
export async function settle(): Promise<void> {
  await actUi(() => undefined);
  await actUi(() => undefined);
}
