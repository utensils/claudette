import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../useAppStore";
import type { PresenceParticipant } from "../../types/presence";

const kim: PresenceParticipant = {
  key: "p-kim",
  author: null,
  chat_session_id: null,
  typing: true,
  in_terminal: false,
};

describe("presenceSlice", () => {
  beforeEach(() => {
    useAppStore.setState({ workspacePresence: {}, presenceSelfKeys: {} });
  });

  it("replaces a workspace's participants", () => {
    const s = useAppStore.getState();
    s.setWorkspacePresence("w1", [kim]);
    s.setWorkspacePresence("w2", [kim]);
    useAppStore.getState().setWorkspacePresence("w1", []);
    expect(useAppStore.getState().workspacePresence).toEqual({ w1: [], w2: [kim] });
  });

  it("keeps one self key per connection", () => {
    const s = useAppStore.getState();
    s.setPresenceSelfKey("conn", "p-me");
    s.setPresenceSelfKey("other", "p-x");
    expect(useAppStore.getState().presenceSelfKeys).toEqual({ conn: "p-me", other: "p-x" });
  });
});
