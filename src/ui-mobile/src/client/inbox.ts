import { allowOnceOptionId } from "../chat/pending";
import { rememberSession } from "../chat/sessionSettings";
import i18n from "../i18n";
import { RpcFailure, toRpcError, type RpcError } from "./errors";
import type { RpcClient } from "./methods";
import {
  decodeInboxFeed,
  INBOX_METHOD,
  type InboxFeed,
  type NeedsYouItem,
  type RunningItem,
} from "./provisional";
import { createStore, type Store } from "./store";

// The Inbox for one connection. The host's feed is a full snapshot: each
// fetch replaces the last one, it is never merged, so a refetch can't
// duplicate an item. Answering hides an item at once; the overlay of
// answered ids is what keeps a refetch that was already under way from
// bringing it back, and a failed answer just drops the overlay entry, so
// the item shows again if the host still has it.

/** Where the feed comes from and where answers go. A1's RPC, or a fake. */
export interface InboxSource {
  /** The whole feed. Rejects with `RpcFailure`. */
  fetch(): Promise<InboxFeed>;
  /** Answer one item. Rejects with `RpcFailure`. */
  answer(item: NeedsYouItem, answer: InboxAnswer): Promise<void>;
}

export type InboxAnswer =
  | { kind: "question"; answers: Record<string, string>; annotations?: unknown; optionId?: string }
  | { kind: "plan"; approved: boolean; reason?: string }
  | { kind: "permission"; approved: boolean; reason?: string; optionId?: string };

export type AnswerOutcome =
  | { status: "answered" }
  /** Already answered or withdrawn elsewhere: removed. */
  | { status: "gone" }
  /** Not answered; the item is back in the list. */
  | { status: "failed"; error: RpcError };

export interface InboxState {
  /** The last good feed minus the items being answered or just answered. */
  needsYou: NeedsYouItem[];
  running: RunningItem[];
  /** The last good feed as the host sent it; `null` before the first. */
  feed: InboxFeed | null;
  /** When the last good feed arrived (Unix ms). Show it when not connected. */
  updatedAt: number | null;
  loading: boolean;
  /** Why the last fetch failed; the feed above is kept. Cleared by the next good fetch. */
  error: RpcError | null;
  /** Ids with an answer in flight. */
  answering: ReadonlySet<string>;
}

const EMPTY: InboxState = {
  needsYou: [],
  running: [],
  feed: null,
  updatedAt: null,
  loading: false,
  error: null,
  answering: new Set(),
};

/** The feed over A1's RPC. */
export function rpcInboxSource(rpc: RpcClient, connectionId?: string): InboxSource {
  return {
    async fetch() {
      const feed = decodeInboxFeed(await rpc.call(INBOX_METHOD, {}));
      if (!feed) {
        throw new RpcFailure({ kind: "server", message: i18n.t("client_inbox_unreadable") });
      }
      return feed;
    },
    async answer(item, answer) {
      const ids = { chat_session_id: item.chatSessionId, tool_use_id: item.toolUseId };
      switch (answer.kind) {
        case "question":
          await rpc.call("submit_agent_answer", {
            ...ids,
            answers: answer.answers,
            ...(answer.annotations === undefined ? {} : { annotations: answer.annotations }),
            ...(answer.optionId ? { option_id: answer.optionId } : {}),
          });
          return;
        case "plan":
          await rpc.call("submit_plan_approval", {
            ...ids,
            approved: answer.approved,
            reason: answer.reason,
          });
          // An approved plan leaves plan mode: the chat's next message must not put the agent back in it.
          if (answer.approved && connectionId !== undefined) rememberSession(connectionId, item.chatSessionId, { plan: false });
          return;
        case "permission":
          await rpc.call("submit_agent_approval", {
            ...ids,
            approved: answer.approved,
            reason: answer.reason,
            ...(answer.approved ? allowParam(item, answer.optionId) : {}),
          });
          return;
      }
    },
  };
}

/**
 * `option_id` for an Inbox Allow: the option the user chose by name, or the
 * chat's rule (`allowOnceOptionId`) over the options the feed lists. None for
 * an item without options (a non-ACP agent, or an older host), so the host
 * picks.
 */
function allowParam(item: NeedsYouItem, chosen: string | undefined): { option_id?: string } {
  if (item.kind !== "permission") return {};
  const id = chosen ?? allowOnceOptionId(item.permissionOptions);
  return id === null ? {} : { option_id: id };
}

export class InboxStore {
  readonly store: Store<InboxState> = createStore(EMPTY);
  private readonly source: InboxSource;
  private readonly now: () => number;

  private inFlight: Promise<void> | null = null;
  private again = false;
  /** Fetches started. */
  private seq = 0;
  /** Bumped by `reset`: results of older fetches and answers are dropped. */
  private generation = 0;
  private readonly answering = new Map<string, Promise<AnswerOutcome>>();
  /** Answered id -> the last fetch started when the answer landed. A feed
   *  from that fetch or older may still list it, so it stays hidden until a
   *  later fetch arrives. */
  private readonly answered = new Map<string, number>();

  constructor(source: InboxSource, now: () => number = Date.now) {
    this.source = source;
    this.now = now;
  }

  get state(): InboxState {
    return this.store.get();
  }

  /**
   * Make sure a fetch starts at or after this call. Calls while one is in
   * flight are coalesced into one more fetch after it. Never rejects; a
   * failure is in `state.error`.
   */
  refresh(): Promise<void> {
    if (this.inFlight) {
      this.again = true;
      return this.inFlight;
    }
    this.inFlight = this.run();
    return this.inFlight;
  }

  /** A fetch in flight is good enough (foreground); otherwise start one. */
  refreshOrJoin(): Promise<void> {
    return this.inFlight ?? this.refresh();
  }

  /**
   * Answer `id`. It disappears at once and comes back if the answer fails.
   * A second call while the first is in flight returns the same promise,
   * so a double tap sends once.
   */
  answer(id: string, answer: InboxAnswer): Promise<AnswerOutcome> {
    const pending = this.answering.get(id);
    if (pending) return pending;
    const item = this.state.needsYou.find((i) => i.id === id);
    if (!item) return Promise.resolve({ status: "gone" });
    if (item.kind !== answer.kind) {
      return Promise.resolve({
        status: "failed",
        error: { kind: "server", message: i18n.t("client_answer_kind_mismatch") },
      });
    }
    const generation = this.generation;
    const outcome = this.source.answer(item, answer).then(
      (): AnswerOutcome => {
        if (generation === this.generation) this.answered.set(id, this.seq);
        return { status: "answered" };
      },
      (raw: unknown): AnswerOutcome => {
        const error = toRpcError(raw);
        if (error.kind !== "no_longer_pending") return { status: "failed", error };
        if (generation === this.generation) this.answered.set(id, this.seq);
        return { status: "gone" };
      },
    );
    const settled = outcome.finally(() => {
      this.answering.delete(id);
      this.publish({});
    });
    this.answering.set(id, settled);
    this.publish({});
    return settled;
  }

  /** Forget everything (the connection was removed). In-flight results are dropped. */
  reset(): void {
    this.generation += 1;
    this.answered.clear();
    this.again = false;
    this.inFlight = null;
    this.store.set({ ...EMPTY, answering: new Set(this.answering.keys()) });
  }

  private async run(): Promise<void> {
    const generation = this.generation;
    try {
      do {
        this.again = false;
        await this.fetchOnce(generation);
      } while (this.again && generation === this.generation);
    } finally {
      // No await between the loop's last check and here, so a `refresh`
      // can't slip in between and be lost.
      if (generation === this.generation) this.inFlight = null;
    }
  }

  private async fetchOnce(generation: number): Promise<void> {
    const seq = ++this.seq;
    this.publish({ loading: true });
    let feed: InboxFeed;
    try {
      feed = await this.source.fetch();
    } catch (raw) {
      if (generation === this.generation) this.publish({ loading: false, error: toRpcError(raw) });
      return;
    }
    if (generation !== this.generation) return;
    for (const [id, at] of this.answered) if (seq > at) this.answered.delete(id);
    this.publish({ feed, updatedAt: this.now(), loading: false, error: null });
  }

  private publish(patch: Partial<Pick<InboxState, "feed" | "updatedAt" | "loading" | "error">>) {
    this.store.update((prev) => {
      const feed = patch.feed === undefined ? prev.feed : patch.feed;
      const hidden = (i: NeedsYouItem) => this.answering.has(i.id) || this.answered.has(i.id);
      return {
        ...prev,
        ...patch,
        feed,
        needsYou: feed ? feed.needsYou.filter((i) => !hidden(i)) : [],
        running: feed ? feed.running : [],
        answering: new Set(this.answering.keys()),
      };
    });
  }
}
