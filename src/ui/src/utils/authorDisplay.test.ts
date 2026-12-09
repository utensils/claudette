import { describe, expect, it } from "vitest";
import type { MessageAuthor } from "../types/chat";
import type { PresenceParticipant } from "../types/presence";
import { describeAuthor, othersPresent, shortFingerprint } from "./authorDisplay";

const kim: MessageAuthor = {
  kind: "relay",
  account_id: "acct-kim",
  account_fingerprint: "12345 67890 11111 22222 33333 44444",
  device_id: "dev-kim",
  device_name: "Kim's laptop",
  display_name: "Kim",
  own_account: false,
};

const local = { remote: false, ownRelayDeviceId: "dev-me" };
const remote = { remote: true, ownRelayDeviceId: "dev-me" };

function participant(key: string, author: MessageAuthor | null): PresenceParticipant {
  return { key, author, chat_session_id: null, typing: false, in_terminal: false };
}

describe("describeAuthor", () => {
  it("reads a missing author as the user at the machine holding the chat", () => {
    expect(describeAuthor(null, local)).toEqual({ kind: "you" });
    expect(describeAuthor(undefined, local)).toEqual({ kind: "you" });
    // On a guest, the host's user, never "you".
    expect(describeAuthor(null, remote)).toEqual({ kind: "host" });
  });

  it("names another account by fingerprint, with the relay name as a label", () => {
    expect(describeAuthor(kim, local)).toEqual({
      kind: "person",
      name: "Kim",
      fingerprint: kim.kind === "relay" ? kim.account_fingerprint : "",
      device: "Kim's laptop",
    });
    const nameless = { ...kim, display_name: "  " } as MessageAuthor;
    expect(describeAuthor(nameless, local)).toMatchObject({ kind: "person", name: null });
  });

  it("recognises this device's own messages on a remote machine", () => {
    const mine = { ...kim, device_id: "dev-me" } as MessageAuthor;
    expect(describeAuthor(mine, remote)).toEqual({ kind: "you" });
    // On the host, the same author is someone else.
    expect(describeAuthor(mine, local).kind).toBe("person");
  });

  it("names trusted devices by their device name", () => {
    expect(describeAuthor({ kind: "paired_device", device_name: "Pixel" }, local)).toEqual({
      kind: "device",
      name: "Pixel",
    });
    const ownDevice = { ...kim, own_account: true } as MessageAuthor;
    expect(describeAuthor(ownDevice, local)).toEqual({ kind: "device", name: "Kim's laptop" });
  });
});

describe("othersPresent", () => {
  const everyone = [participant("local", null), participant("p-kim", kim)];

  it("leaves out the local user on a local workspace", () => {
    expect(othersPresent(everyone, { ...local, selfKey: null }).map((p) => p.key)).toEqual([
      "p-kim",
    ]);
  });

  it("leaves out this window on a remote workspace, and keeps the host's user", () => {
    expect(othersPresent(everyone, { ...remote, selfKey: "p-kim" }).map((p) => p.key)).toEqual([
      "local",
    ]);
    const me = participant("p-me", { ...kim, device_id: "dev-me" } as MessageAuthor);
    expect(
      othersPresent([...everyone, me], { ...remote, selfKey: null }).map((p) => p.key),
    ).toEqual(["local", "p-kim"]);
  });
});

describe("shortFingerprint", () => {
  it("keeps the first two groups", () => {
    expect(shortFingerprint("12345 67890 11111 22222")).toBe("12345 67890");
    expect(shortFingerprint("abcdefghijklmnop")).toBe("abcdefghijk");
  });
});
