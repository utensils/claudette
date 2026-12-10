// Shared helpers for the setup sheet tests: moving between its steps.
import { act } from "react";

export const nextButton = () =>
  document.querySelector<HTMLButtonElement>("button[type=submit]")!;

export async function settleSheet(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
  });
  await act(async () => {
    await Promise.resolve();
  });
}

/** Press the primary footer button ("Next: ..."), letting core's check settle. */
export async function pressNext(): Promise<void> {
  await act(async () => {
    nextButton().click();
  });
  await settleSheet();
}

/** From the first step to Guardrails. */
export async function toGuardrails(): Promise<void> {
  await pressNext();
  await pressNext();
}

export const buttonByText = (label: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => b.textContent === label,
  );

export const byLabel = <T extends HTMLElement>(label: string) =>
  document.querySelector<T>(`[aria-label='${label}']`);
