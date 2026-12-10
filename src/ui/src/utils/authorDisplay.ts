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
  /** The remote workspace's host records authors: it answered a presence
   *  report or sent a presence event. An older host does not, so there a
   *  message without an author is read as this window's, as it always
   *  was, rather than as the host's. */
  hostAttributes: boolean;
}

/** How to show who sent a message or who is present. */
export type AuthorDisplay =
  /** This window's user. */
  | { kind: "you" }
  /** The user at the machine that holds the workspace, seen from a guest. */
  | { kind: "host" }
  /** A device whose name is trustworthy: a paired device, or a device of
   *  the host's own account (from its verified device log). Always shown
   *  with a "device" qualifier, so a device named "You" or "Host" cannot
   *  pass for either. */
  | { kind: "device"; name: string }
  /** Another relay account. `name` is the relay's name for it, which is
   *  not verified; `fingerprint` is the verified identity. */
  | { kind: "person"; name: string | null; fingerprint: string; device: string }
  /** An author of a kind this version does not know (a newer host's). */
  | { kind: "other" };

/** The start of a fingerprint, enough to tell accounts apart at a glance:
 *  its first three groups, or 16 characters if it has none. The same as
 *  the agent's author line (Rust `attribution::short_fingerprint`). */
export function shortFingerprint(fingerprint: string | null | undefined): string {
  const groups = (fingerprint ?? "").trim().split(/\s+/).filter(Boolean);
  return groups.length > 1 ? groups.slice(0, 3).join(" ") : (groups[0] ?? "").slice(0, 16);
}

/** Who `author` is, as seen from `ctx`. `sentHere`: this window sent the
 *  message, whatever the host recorded. A missing author is the user at
 *  the machine that holds the chat: this window's user on a local
 *  workspace, the host's user on a remote one whose host records authors,
 *  and this window's user on an older host (where it always read so). */
export function describeAuthor(
  author: MessageAuthor | null | undefined,
  ctx: AuthorContext,
  sentHere = false,
): AuthorDisplay {
  if (sentHere) return { kind: "you" };
  if (!author) return ctx.remote && ctx.hostAttributes ? { kind: "host" } : { kind: "you" };
  switch (author.kind) {
    case "paired_device":
      return { kind: "device", name: author.device_name ?? "" };
    case "relay": {
      if (ctx.remote && ctx.ownRelayDeviceId && author.device_id === ctx.ownRelayDeviceId) {
        return { kind: "you" };
      }
      if (author.own_account) return { kind: "device", name: author.device_name ?? "" };
      const name = author.display_name?.trim() || null;
      return {
        kind: "person",
        name,
        fingerprint: author.account_fingerprint ?? "",
        device: author.device_name ?? "",
      };
    }
    default:
      // A newer host may send kinds this version does not know.
      return { kind: "other" };
  }
}

/** The participants to show: everyone but this window's own user. On a
 *  local workspace that is the "local" participant; on a remote one, the
 *  key the host gave this window, or a relay author that is this device.
 *  The host's own user is always shown on a remote workspace. */
export function othersPresent(
  participants: readonly PresenceParticipant[],
  ctx: AuthorContext & { selfKey: string | null },
): PresenceParticipant[] {
  return participants.filter((p) => {
    if (!ctx.remote) return p.key !== LOCAL_PRESENCE_KEY;
    if (ctx.selfKey && p.key === ctx.selfKey) return false;
    if (p.key === LOCAL_PRESENCE_KEY) return true;
    return describeAuthor(p.author, { ...ctx, hostAttributes: true }).kind !== "you";
  });
}
