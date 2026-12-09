import type { MessageAuthor } from "../types/chat";
import type { PresenceParticipant } from "../types/presence";
import { LOCAL_PRESENCE_KEY } from "../types/presence";

/** Where a chat or workspace is shown from. */
export interface AuthorContext {
  /** The workspace lives on another machine (this window is a guest). */
  remote: boolean;
  /** This device's relay device id, to recognise its own messages on a
   *  remote machine. */
  ownRelayDeviceId: string | null;
}

/** How to show who sent a message or who is present. */
export type AuthorDisplay =
  /** This window's user. */
  | { kind: "you" }
  /** The user at the machine that holds the workspace, seen from a guest. */
  | { kind: "host" }
  /** A device whose name is trustworthy: a paired device, or a device of
   *  the host's own account (from its verified device log). */
  | { kind: "device"; name: string }
  /** Another relay account. `name` is the relay's name for it, which is
   *  not verified; `fingerprint` is the verified identity. */
  | { kind: "person"; name: string | null; fingerprint: string; device: string };

/** The first groups of a fingerprint, enough to tell accounts apart. */
export function shortFingerprint(fingerprint: string): string {
  const groups = fingerprint.trim().split(/\s+/);
  return groups.length > 1 ? groups.slice(0, 2).join(" ") : fingerprint.slice(0, 11);
}

/** Who `author` is, as seen from `ctx`. A missing author is the user at the
 *  machine that holds the chat: this window's user on a local workspace,
 *  the host's user on a remote one. */
export function describeAuthor(
  author: MessageAuthor | null | undefined,
  ctx: AuthorContext,
): AuthorDisplay {
  if (!author) return ctx.remote ? { kind: "host" } : { kind: "you" };
  if (author.kind === "paired_device") return { kind: "device", name: author.device_name };
  if (ctx.remote && ctx.ownRelayDeviceId && author.device_id === ctx.ownRelayDeviceId) {
    return { kind: "you" };
  }
  if (author.own_account) return { kind: "device", name: author.device_name };
  const name = author.display_name?.trim() || null;
  return {
    kind: "person",
    name,
    fingerprint: author.account_fingerprint,
    device: author.device_name,
  };
}

/** The participants to show: everyone but this window's own user. On a
 *  local workspace that is the "local" participant; on a remote one, the
 *  key the host gave this window, or a relay author that is this device. */
export function othersPresent(
  participants: readonly PresenceParticipant[],
  ctx: AuthorContext & { selfKey: string | null },
): PresenceParticipant[] {
  return participants.filter((p) => {
    if (!ctx.remote) return p.key !== LOCAL_PRESENCE_KEY;
    if (ctx.selfKey && p.key === ctx.selfKey) return false;
    return describeAuthor(p.author, ctx).kind !== "you";
  });
}
