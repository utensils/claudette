import type { ChatMessage } from "../../types/chat";
import type { FactoryProposal } from "../../types/factory";

/** Millisecond time of a stored timestamp: RFC 3339, or SQLite's `YYYY-MM-DD HH:MM:SS` (UTC). */
export function storedTimeMs(value: string): number {
  const iso = /^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?$/.test(value)
    ? `${value.replace(" ", "T")}Z`
    : value;
  return Date.parse(iso);
}

export interface ProposalPlacement {
  /** Proposals to draw after the message with this id. */
  byMessage: Map<string, FactoryProposal[]>;
  /** Proposals no loaded message follows yet (the turn is still running or its reply is not saved). */
  tail: FactoryProposal[];
}

/**
 * Where each proposal's card goes: after the first assistant message saved at
 * or after the proposal was made (the reply of the turn whose tool call wrote
 * it). A proposal newer than every loaded assistant message, or one whose time
 * cannot be read, goes at the tail.
 */
export function placeProposals(
  messages: readonly ChatMessage[],
  proposals: readonly FactoryProposal[],
): ProposalPlacement {
  const byMessage = new Map<string, FactoryProposal[]>();
  const tail: FactoryProposal[] = [];
  const replies = messages
    .filter((m) => m.role === "Assistant")
    .map((m) => ({ id: m.id, at: storedTimeMs(m.created_at) }));
  for (const proposal of proposals) {
    // Message times are truncated to the second, proposal times are not: floor
    // the proposal's so a reply saved in the same second is not sorted earlier.
    const made = Math.floor(storedTimeMs(proposal.created_at) / 1000) * 1000;
    const reply = Number.isNaN(made) ? undefined : replies.find((r) => r.at >= made);
    if (!reply) {
      tail.push(proposal);
      continue;
    }
    const list = byMessage.get(reply.id);
    if (list) list.push(proposal);
    else byMessage.set(reply.id, [proposal]);
  }
  return { byMessage, tail };
}
