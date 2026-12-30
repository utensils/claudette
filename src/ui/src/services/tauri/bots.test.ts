import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve()));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { newBot } from "../../components/settings/bots/botModel";
import {
  approveRepositoryBot,
  createBot,
  deleteBot,
  getBot,
  listBots,
  revokeRepositoryBotApproval,
  updateBot,
} from "./bots";

beforeEach(() => invoke.mockClear());

describe("bot commands", () => {
  it("sends the names and arguments `commands/bots.rs` declares", async () => {
    const bot = newBot();
    await listBots(null);
    await listBots("r1", "w1");
    await getBot("sec", "r1");
    await createBot(bot);
    await updateBot("sec", bot);
    await deleteBot("sec");
    await approveRepositoryBot("r1", "sec", "f00", "review");
    await revokeRepositoryBotApproval("r1", "sec");
    expect(invoke.mock.calls).toEqual([
      ["list_bots", { repositoryId: null, workspaceId: null }],
      ["list_bots", { repositoryId: "r1", workspaceId: "w1" }],
      ["get_bot", { handle: "sec", repositoryId: "r1" }],
      ["create_bot", { bot }],
      ["update_bot", { handle: "sec", bot }],
      ["delete_bot", { handle: "sec" }],
      ["approve_repository_bot", { repositoryId: "r1", handle: "sec", fingerprint: "f00", access: "review" }],
      ["revoke_repository_bot_approval", { repositoryId: "r1", handle: "sec" }],
    ]);
  });
});
