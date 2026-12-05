// Test-only helper: mount a React tree into happy-dom with act().
// Not exported from index.ts.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mounted: { root: Root; container: HTMLElement }[] = [];

export async function renderUi(node: ReactNode): Promise<{
  container: HTMLElement;
  rerender: (next: ReactNode) => Promise<void>;
}> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mounted.push({ root, container });
  await act(async () => root.render(node));
  return {
    container,
    rerender: async (next) => {
      await act(async () => root.render(next));
    },
  };
}

export async function cleanupUi(): Promise<void> {
  for (const { root, container } of mounted.splice(0)) {
    await act(async () => root.unmount());
    container.remove();
  }
}

export async function actUi(fn: () => void): Promise<void> {
  await act(async () => fn());
}
