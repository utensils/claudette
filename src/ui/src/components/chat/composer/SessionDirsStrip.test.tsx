// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";

const mocks = vi.hoisted(() => ({
  listSessionAdditionalDirs: vi.fn<(sid: string) => Promise<string[]>>(
    async () => [],
  ),
  removeSessionAdditionalDir: vi.fn<
    (
      sid: string,
      path: string,
    ) => Promise<{ removed: string | null; dirs: string[] }>
  >(async () => ({ removed: null, dirs: [] })),
}));

vi.mock("../../../services/tauri/sessionDirs", () => ({
  listSessionAdditionalDirs: mocks.listSessionAdditionalDirs,
  removeSessionAdditionalDir: mocks.removeSessionAdditionalDir,
}));

import { SessionDirsStrip } from "./SessionDirsStrip";

describe("SessionDirsStrip", () => {
  let container: HTMLElement;
  let root: Root;

  beforeEach(() => {
    mocks.listSessionAdditionalDirs.mockReset().mockResolvedValue([]);
    mocks.removeSessionAdditionalDir.mockReset();
    useAppStore.setState({ sessionAdditionalDirs: {} });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  });

  it("renders nothing when session has no additional directories", async () => {
    await act(async () => {
      root.render(<SessionDirsStrip sessionId="sess-1" />);
    });
    expect(mocks.listSessionAdditionalDirs).toHaveBeenCalledWith("sess-1");
    expect(container.firstChild).toBeNull();
  });

  it("renders chips for loaded directories and removes one on click", async () => {
    mocks.listSessionAdditionalDirs.mockResolvedValue([
      "/Users/dev/Projects/shared-lib",
      "/tmp/fixtures",
    ]);
    mocks.removeSessionAdditionalDir.mockResolvedValue({
      removed: "/Users/dev/Projects/shared-lib",
      dirs: ["/tmp/fixtures"],
    });

    await act(async () => {
      root.render(<SessionDirsStrip sessionId="sess-2" />);
    });

    expect(container.textContent).toContain("Projects/shared-lib");
    expect(container.textContent).toContain("/tmp/fixtures");

    const buttons = container.querySelectorAll("button");
    expect(buttons.length).toBe(2);

    await act(async () => {
      buttons[0].click();
    });

    expect(mocks.removeSessionAdditionalDir).toHaveBeenCalledWith(
      "sess-2",
      "/Users/dev/Projects/shared-lib",
    );
    expect(container.textContent).not.toContain("Projects/shared-lib");
    expect(container.textContent).toContain("/tmp/fixtures");
  });
});
