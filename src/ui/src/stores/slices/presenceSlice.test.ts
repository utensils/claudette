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
    useAppStore.setState({
      workspacePresence: {},
      presenceSelfKeys: {},
      attributingConnections: {},
      sentHereMessageIds: {},
      workspaces: [{ id: "w1" }, { id: "w2" }] as never,
    });
  });

  it("replaces a workspace's participants and frees an empty workspace", () => {
    const s = useAppStore.getState();
    s.setWorkspacePresence("w1", [kim]);
    s.setWorkspacePresence("w2", [kim]);
    useAppStore.getState().setWorkspacePresence("w1", []);
    // Nobody left: the key is gone, not kept as an empty list.
    expect(useAppStore.getState().workspacePresence).toEqual({ w2: [kim] });
  });

  it("ignores presence events for workspaces this window does not know", () => {
    const s = useAppStore.getState();
    for (let i = 0; i < 100; i++) s.receiveWorkspacePresence(`made-up-${i}`, [kim]);
    s.receiveWorkspacePresence("w1", [kim]);
    expect(Object.keys(useAppStore.getState().workspacePresence)).toEqual(["w1"]);
    useAppStore.getState().receiveWorkspacePresence("w1", []);
    expect(useAppStore.getState().workspacePresence).toEqual({});
  });

  it("remembers which hosts record authors and which messages were sent here", () => {
    const s = useAppStore.getState();
    s.markAttributingConnection("conn");
    s.markSentHere("m-1");
    expect(useAppStore.getState().attributingConnections).toEqual({ conn: true });
    expect(useAppStore.getState().sentHereMessageIds).toEqual({ "m-1": true });
  });

  it("keeps one self key per connection", () => {
    const s = useAppStore.getState();
    s.setPresenceSelfKey("conn", "p-me");
    s.setPresenceSelfKey("other", "p-x");
    expect(useAppStore.getState().presenceSelfKeys).toEqual({ conn: "p-me", other: "p-x" });
  });
});
