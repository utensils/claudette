// @vitest-environment happy-dom
import { useRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { useUndoKeys } from "./useUndoKeys";

const undo = vi.fn();

function Editor() {
  const root = useRef<HTMLDivElement>(null);
  useUndoKeys(root, undo, () => {});
  return <div ref={root} />;
}

const press = () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "z", metaKey: true }));

describe("useUndoKeys", () => {
  afterEach(cleanupUi);

  it("leaves the keys alone while a run's page covers the editor", async () => {
    useAppStore.setState({ workflowsOpen: true, workflowsRunId: null, settingsOpen: false, activeModal: null });
    await renderUi(<Editor />);
    press();
    expect(undo).toHaveBeenCalledTimes(1);
    useAppStore.setState({ workflowsRunId: "run-1" });
    press();
    expect(undo).toHaveBeenCalledTimes(1);
  });
});
