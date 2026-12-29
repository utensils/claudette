import { MobileClient } from "../client";
import { DESKTOP_FEATURES, MOCK_SAVED } from "../client/mockHost";
import { CONNECTION_STATE_EVENT, parseConnectionStatus } from "../client/connection";
import { fixtureHost, optionalQuestionSnapshot } from "./fixtures";

/**
 * A client over the mock host, for `?mock=...` in a dev build. Query:
 * `mock=desktop|legacy-desktop`, `link=connected|down|connecting|reconnecting|offline|auth_failed`,
 * `empty=1` (nothing waiting), `role=viewer|collaborator|approver|operator|owner`,
 * `fs=<px>` (root font size: 53 is the largest accessibility size), `hold=<method>` (that call never answers: its loading state),
 * `ask=optional` (the chat's question has an optional follow-up), `pr=existing` (create_pull_request returns the pull request already open), `fail=<method>` (that call fails: its error state), `features=a,b` (advertise these too), `relay=devices`, `end=<reason>` (with `relay=devices`: an opened machine's session ends so after 2 seconds). Dev builds only; `main.tsx` imports this dynamically.
 */
export async function createDevClient(params: URLSearchParams): Promise<MobileClient> {
  const profile = params.get("mock") === "legacy-desktop" ? "legacy-desktop" : "desktop";
  const extra = (params.get("features") ?? "").split(",").filter(Boolean);
  const host = fixtureHost({
    profile,
    empty: params.has("empty"),
    role: params.get("role") ?? undefined,
    features: extra.length > 0 ? [...DESKTOP_FEATURES, ...extra] : undefined,
  });
  if (params.get("ask") === "optional") host.reply("get_chat_snapshot", () => optionalQuestionSnapshot());
  if (params.get("long") === "factory") {
    // A long factory name, a long ask and a big amount: for checking nothing clips.
    const name = "Checkout revamp for the international storefront launch (EU, UK and APAC)";
    host.reply("factory_portfolio", () => {
      const p = host.factories.portfolio();
      return { ...p, rows: p.rows.map((r, i) => (i === 0 ? { ...r, name, spent_usd: 12345.67, budget_usd: 20000 } : r)) };
    });
    host.reply("factory_get_overview", (q) => {
      const o = host.factories.overview(q);
      if (o.name !== "Checkout revamp") return o;
      o.name = name;
      o.spend = { ...o.spend, spent_usd: 12345.67, budget_usd: 20000 };
      o.needs_you = o.needs_you.map((n) =>
        n.kind === "action" && n.task_id === null
          ? { ...n, summary: "Order history pagination failed review twice and the reviewers disagree about the cursor design; move it to implement-risky with a stronger model for the next attempt (+$1,050.25)? Reply with anything the lead should weigh, such as deadlines, owners or constraints." }
          : n,
      );
      return o;
    });
  }
  const fs = params.get("fs");
  if (fs) document.documentElement.style.fontSize = `${Number(fs)}px`;
  const hold = params.get("hold");
  if (hold) host.hold(hold);
  const fail = params.get("fail");
  if (fail) {
    host.reply(fail, () => {
      throw "The desktop could not answer this just now.";
    });
  }
  if (params.get("pr") === "existing") {
    host.reply("create_pull_request", (p) => ({
      created: false,
      pull_request: {
        number: 412,
        title: "Reject stale webhook timestamps and add the verification unit tests for them",
        state: "open",
        url: "https://github.com/utensils/claudette/pull/412",
        author: "",
        branch: "fix/webhook-signature-check-with-a-very-long-branch-name",
        base: String(p.base),
        draft: false,
        ci_status: null,
      },
    }));
  }
  if (params.get("relay") === "devices") {
    host.relay = { supported: true, unsupported_reason: null, relay_url: "https://relay.example.com", enrolled: true, turned_off: false, removed: null, store_name: "the iOS Keychain" };
    host.relayDevices = [
      { device_id: "d1", name: "Studio", kind: "desktop", fingerprint: "ab:cd", is_self: false, online: { connectable: true, app_version: "0.31.0" } },
      { device_id: "d2", name: "MacBook", kind: "desktop", fingerprint: "12:34", is_self: false, online: null },
    ];
    const end = params.get("end");
    if (end !== null) {
      void host.listen(CONNECTION_STATE_EVENT, (raw) => {
        const s = parseConnectionStatus(raw);
        if (s?.state === "connected" && s.connection_id.startsWith("relay:")) setTimeout(() => host.endSession(s.connection_id, end), 2_000);
      });
    }
  }
  host.setSaved([...MOCK_SAVED, { ...MOCK_SAVED[0], id: "saved-2", name: "MacBook", host: "192.168.1.31" }]);
  const client = new MobileClient({ transport: host, foreground: host.foreground });
  await client.start();
  const link = params.get("link") ?? "connected";
  const id = "saved-1";
  if (link === "connected" || link === "offline" || link === "reconnecting") {
    await client.connect(id);
    await new Promise((r) => setTimeout(r, 50));
    if (link === "offline") host.setState(id, { state: "offline", since: Date.now() - 180_000, attempt: 3, next_retry_at: Date.now() + 30_000 }, Date.now() - 180_000);
    if (link === "reconnecting") host.setState(id, { state: "reconnecting", attempt: 2, next_retry_at: Date.now() + 5_000 }, Date.now() - 60_000);
  } else if (link === "down") {
    // Never connected: what a chat opened while the machine is unreachable sees.
    host.setState(id, { state: "offline", since: Date.now() - 60_000, attempt: 2, next_retry_at: Date.now() + 30_000 });
  } else if (link === "connecting") {
    host.setState(id, { state: "connecting" });
  } else if (link === "auth_failed") {
    host.setState(id, { state: "auth_failed", reason: "rejected" });
  }
  // The second saved machine, unreachable.
  host.setState("saved-2", { state: "offline", since: Date.now() - 3 * 3_600_000, attempt: 5, next_retry_at: Date.now() + 60_000 }, Date.now() - 3 * 3_600_000);
  return client;
}
