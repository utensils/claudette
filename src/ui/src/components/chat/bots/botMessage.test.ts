import { describe, expect, it } from "vitest";
import { makeChatMessage } from "../../../utils/chatMessage";
import { BOTS_CLOSE, BOTS_OPEN, composeBotMessage, isBotMessage, parseBotMessage } from "./botMessage";
import { placeBotRuns } from "./botRunModel";
import { CHAT, listed, run, WS } from "./fixtures";
import { matchBots, runnableBots } from "./useBotMentionPicker";

const BOTS = [
  { handle: "reviewer", name: "Reviewer" },
  { handle: "mine", name: `</claudette-bots> "x" <b>` },
];

describe("bot messages", () => {
  it("round-trips the text and the bots, whatever their names hold", () => {
    const content = composeBotMessage("why?\n\nreally", BOTS);
    expect(parseBotMessage(content)).toEqual({ body: "why?\n\nreally", bots: BOTS });
    expect(composeBotMessage("why?", [])).toBe("why?");
  });

  it("reads anything but a whole trailing block as a message for the agent", () => {
    const block = `${BOTS_OPEN}\n{"bots":[{"handle":"a","name":"a"}]}\n${BOTS_CLOSE}`;
    expect(isBotMessage(block)).toBe(true);
    for (const text of [
      "hello @reviewer",
      `${block}\n\nmore`,
      `${BOTS_OPEN}\nnot json\n${BOTS_CLOSE}`,
      `${BOTS_OPEN}\n{"bots":[]}\n${BOTS_CLOSE}`,
    ]) {
      expect(isBotMessage(text)).toBe(false);
    }
  });
});

describe("the bots the picker offers", () => {
  it("leaves out every bot that would not start", () => {
    const bots = [
      listed("ok", "Ok"),
      listed("review", "Review", { source: "app", access: "review" }),
      listed("broken", "Broken", { issues: [{ issue: "no_instructions" }] }),
      listed("hidden", "Hidden", { shadowed_by: "app" }),
      listed("repo", "Repo", { source: "repository", approval: "approved" }),
      listed("editor", "Editor", { access: "standard" }),
      listed("off", "Off", { access: null }),
      listed("unread", "Unread", { bot: null }),
    ];
    const list = { bots, repository_problem: null };
    const offered = runnableBots(list);
    expect(offered.map((b) => b.handle)).toEqual(["ok", "review", "editor"]);
    const trusted = runnableBots({ ...list, workspace_trust: "trusted" });
    expect(trusted.map((b) => b.handle)).toEqual(["ok", "review", "repo", "editor"]);
    expect(matchBots(offered, "K", [{ handle: "OK", name: "Ok" }])).toEqual([]);
    expect(matchBots(offered, "rev", []).map((b) => b.handle)).toEqual(["review"]);
  });
});

describe("placing runs in the chat", () => {
  const message = (id: string, createdAt: string) =>
    makeChatMessage({ id, workspaceId: WS, sessionId: CHAT, role: "User", content: id, createdAt });
  const messages = [message("m1", "2026-12-22 09:00:00"), message("m2", "2026-12-22 11:00:00")];

  it("puts a run after the last message before it", () => {
    const placed = placeBotRuns(messages, [run()], false);
    expect(placed.byMessage.get("m1")?.map((r) => r.id)).toEqual(["run-1"]);
    expect(placed.head).toEqual([]);
  });

  it("leaves a run from before the loaded messages to the older page", () => {
    const early = run({ created_at: "2026-12-22T08:00:00.000Z" });
    expect(placeBotRuns(messages, [early], true)).toEqual({ head: [], byMessage: new Map() });
    expect(placeBotRuns(messages, [early], false).head).toEqual([early]);
  });
});
