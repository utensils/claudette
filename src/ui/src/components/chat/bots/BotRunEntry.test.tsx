// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("./BotRunCard", () => ({ BotRunCard: () => <div data-card="bots" /> }));
vi.mock("../../workflows/run/WorkflowRunCard", () => ({
  WorkflowRunCard: () => <div data-card="workflow" />,
}));

import { BotRunEntry } from "./BotRunEntry";
import { run } from "./fixtures";

describe("BotRunEntry", () => {
  it("keeps the bots' card for a call of bots, and gives a workflow its own", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    const show = async (workflow: ReturnType<typeof run>["workflow"]) => {
      await act(async () =>
        root.render(
          <BotRunEntry
            run={run({ message: null, workflow })}
            toolDisplayMode="grouped"
            searchQuery=""
            resolveFilePath={() => null}
            openFile={() => false}
          />,
        ),
      );
      return [...host.querySelectorAll("[data-card]")].map((c) => c.getAttribute("data-card"));
    };
    expect(await show(null)).toEqual(["bots"]);
    expect(await show({ source: "app", id: "w", title: null, definition: {} as never })).toEqual(["workflow"]);
    await act(async () => root.unmount());
  });
});
