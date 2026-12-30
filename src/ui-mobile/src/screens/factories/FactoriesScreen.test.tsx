import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { BASELINE_FEATURES, FACTORY_METHOD } from "../../client";
import { APPROVAL_ACTION_ID, CHECKOUT_ID, DOCS_ID, LEAD_ASK_ACTION_ID, LOOP_ASK_ACTION_ID, LOOP_TASK_ID } from "../../client/factoryFixtures";
import { MACHINE, setup } from "../../test/harness";
import { FactoriesScreen } from "./FactoriesScreen";

const ui = () => <FactoriesScreen machine={MACHINE} onPairAgain={vi.fn()} />;
const settle = (ms: number) => act(() => new Promise<void>((r) => setTimeout(r, ms)));
const COMPLETE = FACTORY_METHOD.completeAction;
const ANSWER = FACTORY_METHOD.answerReviewLoop;
const OVERVIEW = FACTORY_METHOD.overview;

async function openCheckout(options: Parameters<typeof setup>[0] = {}) {
  const s = await setup(options);
  const view = s.renderUi(ui());
  await userEvent.click(await screen.findByRole("button", { name: "Open factory: Checkout revamp" }));
  await screen.findByText("Approve: Saved payment methods");
  return { ...s, view };
}
const card = (name: RegExp | string) => screen.getByRole("group", { name }) as HTMLElement;

describe("states", () => {
  it("says it is connecting while the host's features are unknown", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Connecting" })).toBeInTheDocument();
  });

  it("asks for a desktop update when the host does not advertise factories, and calls no factory method", async () => {
    const { host, renderUi } = await setup({ features: BASELINE_FEATURES.slice() });
    renderUi(ui());
    expect(await screen.findByText("Update Claudette on your desktop")).toBeInTheDocument();
    expect(host.rpcCalls().filter((c) => c.method.startsWith("factory_"))).toHaveLength(0);
  });

  it("lists the factories with what needs the owner, progress and spend", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    const checkout = await screen.findByRole("button", { name: "Open factory: Checkout revamp" });
    expect(within(checkout).getByText("3 need you")).toBeInTheDocument();
    expect(within(checkout).getByText("3 of 14 tasks done")).toBeInTheDocument();
    expect(within(checkout).getByText("$28.52 of $60.00")).toBeInTheDocument();
    const docs = screen.getByRole("button", { name: "Open factory: Docs refresh" });
    expect(within(docs).getByText("Paused")).toBeInTheDocument();
    expect(within(docs).getByText("$4.10 spent, no budget set")).toBeInTheDocument();
    // "Today" is the phone's own midnight.
    expect(String(host.rpcCalls(FACTORY_METHOD.portfolio)[0].params.since)).toMatch(/T00:00:00[+-]\d\d:\d\d$/);
  });

  it("says there are no factories", async () => {
    const { renderUi } = await setup({ configure: (h) => h.reply(FACTORY_METHOD.portfolio, () => ({ rows: [], needs_you_total: 0 })) });
    renderUi(ui());
    expect(await screen.findByText("No factories yet")).toBeInTheDocument();
  });

  it("shows the reason and a retry when the list does not load", async () => {
    let fail = true;
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply(FACTORY_METHOD.portfolio, () => {
          if (fail) throw "The database is locked";
          return h.factories.portfolio();
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("The database is locked")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: "Open factory: Checkout revamp" })).toBeInTheDocument();
  });

  it("keeps the list with 'last updated' when the connection drops, and after a trip away", async () => {
    const { host, renderUi, view } = await openCheckoutList();
    act(() => host.drop("saved-1"));
    expect(await screen.findByText(/Last updated/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open factory: Checkout revamp" })).toBeInTheDocument();
    view.unmount();
    renderUi(ui());
    expect(await screen.findByRole("button", { name: "Open factory: Checkout revamp" })).toBeInTheDocument();
    expect(screen.queryByText(/Nothing loaded yet/)).not.toBeInTheDocument();
  });

  async function openCheckoutList() {
    const s = await setup();
    const view = s.renderUi(ui());
    await screen.findByRole("button", { name: "Open factory: Checkout revamp" });
    return { ...s, view };
  }
});

describe("a factory", () => {
  it("shows the task counts, the budget, the decisions and the runs with role and model", async () => {
    await openCheckout();
    const stages = screen.getByLabelText("Tasks by stage");
    expect(within(stages).getByText("Queued").nextSibling).toHaveTextContent("5");
    expect(within(stages).getByText("In flight").nextSibling).toHaveTextContent("4");
    expect(within(stages).getByText("Approval").nextSibling).toHaveTextContent("1");
    expect(screen.getByRole("meter", { name: "Budget spent" })).toHaveAttribute("aria-valuetext", "$28.52 of $60.00");
    expect(screen.getByText("Webhook signature check")).toBeInTheDocument();
    expect(screen.getByText("Implement (risky)")).toBeInTheDocument();
    expect(screen.getByText("Opus 5.5")).toBeInTheDocument();
    expect(screen.getByText("Address autocomplete")).toBeInTheDocument();
    expect(screen.getByText("11m")).toBeInTheDocument();
    expect(screen.getByText("2 of 4 workers busy")).toBeInTheDocument();
  });

  it("has no budget meter for a factory without a budget, and offers no pause, create or edit", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Open factory: Docs refresh" }));
    expect(await screen.findByText("$4.10 spent, no budget set")).toBeInTheDocument();
    expect(screen.queryByRole("meter")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /pause|resume|create|edit|new factory/i })).not.toBeInTheDocument();
    expect(screen.getByText("Nothing is waiting on you.")).toBeInTheDocument();
  });

  it("goes back to the list", async () => {
    await openCheckout();
    await userEvent.click(screen.getByRole("button", { name: "Back to factories" }));
    expect(await screen.findByRole("button", { name: "Open factory: Docs refresh" })).toBeInTheDocument();
  });

  it("keeps the overview with 'last updated' when the connection drops", async () => {
    const { host } = await openCheckout();
    act(() => host.drop("saved-1"));
    expect(await screen.findByText(/Last updated/)).toBeInTheDocument();
    expect(screen.getByText("Approve: Saved payment methods")).toBeInTheDocument();
  });

  it("shows the reason and a retry when the overview does not load", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    const open = await screen.findByRole("button", { name: "Open factory: Checkout revamp" });
    host.reply(OVERVIEW, () => {
      throw "factory not found";
    });
    await userEvent.click(open);
    expect(await screen.findByText("factory not found")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
  });
});

describe("deciding", () => {
  it("approves a merge with the approval's event id and nothing else", async () => {
    const { host } = await openCheckout();
    await userEvent.click(within(card(/Approve a merge/)).getByRole("button", { name: "Approve merge" }));
    await waitFor(() => expect(host.rpcCalls(COMPLETE)).toHaveLength(1));
    expect(host.rpcCalls(COMPLETE)[0].params).toEqual({ factory_id: CHECKOUT_ID, action_id: APPROVAL_ACTION_ID });
    await waitFor(() => expect(screen.queryByText("Approve: Saved payment methods")).not.toBeInTheDocument());
  });

  it("marks the lead's ask Done without a note", async () => {
    const { host } = await openCheckout();
    await userEvent.click(within(card(/The lead asks/)).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(host.rpcCalls(COMPLETE)).toHaveLength(1));
    expect(host.rpcCalls(COMPLETE)[0].params).toEqual({ factory_id: CHECKOUT_ID, action_id: LEAD_ASK_ACTION_ID });
  });

  it("answers the lead's ask with a Reply note, and cannot send an empty one", async () => {
    const { host } = await openCheckout();
    await userEvent.click(within(card(/The lead asks/)).getByRole("button", { name: "Reply" }));
    const send = await screen.findByRole("button", { name: "Send reply" });
    expect(send).toBeDisabled();
    await userEvent.type(screen.getByRole("textbox", { name: "Your reply" }), "  Yes, move it ");
    await userEvent.click(send);
    await waitFor(() => expect(host.rpcCalls(COMPLETE)).toHaveLength(1));
    expect(host.rpcCalls(COMPLETE)[0].params).toEqual({ factory_id: CHECKOUT_ID, action_id: LEAD_ASK_ACTION_ID, note: "Yes, move it" });
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("answers a review loop's ask with the ask it showed, and never completes it as a plain action", async () => {
    const { host } = await openCheckout();
    const loop = card(/Review loop/);
    expect(within(loop).queryByRole("button", { name: "Done" })).not.toBeInTheDocument();
    await userEvent.click(within(loop).getByRole("button", { name: "Accept as is" }));
    await waitFor(() => expect(host.rpcCalls(ANSWER)).toHaveLength(1));
    expect(host.rpcCalls(ANSWER)[0].params).toEqual({ factory_id: CHECKOUT_ID, task_id: LOOP_TASK_ID, answer: "accept", ask_action_id: LOOP_ASK_ACTION_ID });
    expect(host.rpcCalls(COMPLETE)).toHaveLength(0);
    await waitFor(() => expect(screen.queryByText(/Review loop: 2 rounds done/)).not.toBeInTheDocument());
  });

  it("uses coral for one action on a card: Approve, or the loop's first answer, and none for the lead's ask", async () => {
    await openCheckout();
    const primaries = (el: HTMLElement) => within(el).queryAllByRole("button").filter((b) => b.className.includes("primary"));
    expect(primaries(card(/Approve a merge/)).map((b) => b.textContent)).toEqual(["Approve merge"]);
    expect(primaries(card(/The lead asks/))).toHaveLength(0);
    expect(primaries(card(/Review loop/)).map((b) => b.textContent)).toEqual(["Run another round"]);
  });

  it("shows 'already decided' when another device answered first, and refetches", async () => {
    const { host } = await openCheckout();
    // Another phone approves; this screen still shows the card.
    host.factories.complete({ factory_id: CHECKOUT_ID, action_id: APPROVAL_ACTION_ID }, "other-phone");
    const before = host.rpcCalls(OVERVIEW).length;
    await userEvent.click(within(card(/Approve a merge/)).getByRole("button", { name: "Approve merge" }));
    expect(await screen.findByText(/already decided, so the desktop refused it/)).toBeInTheDocument();
    expect(screen.queryByText("Not sent")).not.toBeInTheDocument();
    await waitFor(() => expect(host.rpcCalls(OVERVIEW).length).toBeGreaterThan(before));
    await waitFor(() => expect(screen.queryByText("Approve: Saved payment methods")).not.toBeInTheDocument());
  });

  it("shows 'already decided' for a review loop round that was answered", async () => {
    const { host } = await openCheckout();
    host.reply(ANSWER, () => {
      throw `the review loop of task ${LOOP_TASK_ID} is not waiting on you: that round was answered already`;
    });
    await userEvent.click(within(card(/Review loop/)).getByRole("button", { name: "Run another round" }));
    expect(await screen.findByText(/already decided, so the desktop refused it/)).toBeInTheDocument();
  });

  it("shows a real failure as a failure: the card stays, nothing is marked done, and it can be tried again", async () => {
    const { host } = await openCheckout();
    host.reply(COMPLETE, () => {
      throw "the database is locked";
    });
    await userEvent.click(within(card(/Approve a merge/)).getByRole("button", { name: "Approve merge" }));
    expect(await within(card(/Approve a merge/)).findByText("the database is locked")).toBeInTheDocument();
    expect(screen.getByText("Not sent")).toBeInTheDocument();
    expect(screen.queryByText("Sent")).not.toBeInTheDocument();
    expect(screen.queryByText("Already decided")).not.toBeInTheDocument();
    expect(within(card(/Approve a merge/)).getByRole("button", { name: "Approve merge" })).toBeEnabled();
  });

  it("treats a button the round did not offer as a failure, not as already decided", async () => {
    const { host } = await openCheckout();
    host.reply(ANSWER, () => {
      throw `the review loop of task ${LOOP_TASK_ID} is not waiting on you: the loop stops after one extra round (then: stop); accept or take it over`;
    });
    await userEvent.click(within(card(/Review loop/)).getByRole("button", { name: "Run another round" }));
    expect(await screen.findByText("Not sent")).toBeInTheDocument();
    expect(screen.queryByText("Already decided")).not.toBeInTheDocument();
  });

  it("sends once on a double tap", async () => {
    const { host } = await openCheckout();
    const held = host.hold(COMPLETE);
    const approve = within(card(/Approve a merge/)).getByRole("button", { name: "Approve merge" });
    fireEvent.click(approve);
    fireEvent.click(approve);
    await settle(50);
    expect(host.rpcCalls(COMPLETE)).toHaveLength(1);
    expect(within(card(/Approve a merge/)).getByRole("button", { name: "Approve merge" })).toBeDisabled();
    held.forEach((h) => h.resolve({}));
    host.release(COMPLETE);
  });

  it("shows a review loop's ask read-only when its rounds could not be read, never as Done", async () => {
    const { renderUi, host } = await setup();
    renderUi(ui());
    const open = await screen.findByRole("button", { name: "Open factory: Checkout revamp" });
    host.reply(FACTORY_METHOD.reviewRounds, () => {
      throw "timed out";
    });
    await userEvent.click(open);
    expect(await screen.findByText("Could not check what this asks. Try again to check.")).toBeInTheDocument();
    expect(within(card(/Review loop: 2 rounds done/)).getAllByRole("button").map((b) => b.textContent)).toEqual(["Try again"]);
    expect(host.rpcCalls(COMPLETE)).toHaveLength(0);
  });
});

describe("review rounds and retry", () => {
  it("shows what the review rounds cost so far on the loop's card", async () => {
    await openCheckout();
    // The fixture's rounds cost 0.62 and 0.55.
    expect(within(card(/Review loop: 2 rounds done/)).getByText("Review rounds so far: $1.17")).toBeInTheDocument();
    expect(within(card(/Approve a merge/)).queryByText(/Review rounds so far/)).not.toBeInTheDocument();
  });

  it("leaves the cost line out when the host reports none", async () => {
    const { renderUi, host } = await setup();
    renderUi(ui());
    const open = await screen.findByRole("button", { name: "Open factory: Checkout revamp" });
    const rounds = host.factories.reviewRounds({ task_id: LOOP_TASK_ID }).map(({ round_cost_usd: _drop, ...r }) => r);
    host.reply(FACTORY_METHOD.reviewRounds, () => rounds);
    await userEvent.click(open);
    await screen.findByText(/Review loop: 2 rounds done/);
    expect(screen.queryByText(/Review rounds so far/)).not.toBeInTheDocument();
  });

  it("retries reading the rounds from the card, then offers the answers", async () => {
    const { renderUi, host } = await setup();
    renderUi(ui());
    const open = await screen.findByRole("button", { name: "Open factory: Checkout revamp" });
    let fail = true;
    host.reply(FACTORY_METHOD.reviewRounds, (p) => {
      if (fail) throw "timed out";
      return host.factories.reviewRounds(p);
    });
    await userEvent.click(open);
    await screen.findByText("Could not check what this asks. Try again to check.");
    fail = false;
    await userEvent.click(within(card(/Review loop: 2 rounds done/)).getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: "Accept as is" })).toBeInTheDocument();
  });

  it("retries a failed refresh while the last data stays", async () => {
    const { host } = await openCheckout();
    let fail = true;
    host.reply(OVERVIEW, (p) => {
      if (fail) throw "The desktop is busy";
      return host.factories.overview(p);
    });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(await screen.findByText("The desktop is busy")).toBeInTheDocument();
    expect(screen.getByText("Approve: Saved payment methods")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText("The desktop is busy")).not.toBeInTheDocument());
  });
});

describe("in flight", () => {
  it("sends once for two taps before React re-renders (the in-flight guard alone)", async () => {
    const { host } = await openCheckout();
    const held = host.hold(COMPLETE);
    const approve = within(card(/Approve a merge/)).getByRole("button", { name: "Approve merge" });
    act(() => {
      approve.click();
      approve.click();
    });
    await settle(50);
    expect(host.rpcCalls(COMPLETE)).toHaveLength(1);
    held.forEach((h) => h.resolve({}));
    host.release(COMPLETE);
  });

  it("keeps the other cards enabled while one decision is in flight", async () => {
    const { host } = await openCheckout();
    const held = host.hold(COMPLETE);
    await userEvent.click(within(card(/The lead asks/)).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(within(card(/The lead asks/)).getByRole("button", { name: "Done" })).toBeDisabled());
    expect(within(card(/Approve a merge/)).getByRole("button", { name: "Approve merge" })).toBeEnabled();
    expect(within(card(/Review loop: 2 rounds done/)).getByRole("button", { name: "Run another round" })).toBeEnabled();
    held.forEach((h) => h.resolve({}));
    host.release(COMPLETE);
  });
});

describe("role", () => {
  it.each(["viewer", "collaborator", "operator"])("shows a %s the decisions read-only", async (role) => {
    const { host } = await openCheckout({ role });
    expect(screen.getAllByText(/View only/).length).toBeGreaterThan(0);
    expect(screen.queryByRole("button", { name: /Approve|Reply|Done|Accept as is|Run another round|Take over/ })).not.toBeInTheDocument();
    expect(screen.getByText("Approve: Saved payment methods")).toBeInTheDocument();
    expect(host.rpcCalls(COMPLETE)).toHaveLength(0);
  });

  it("shows the owner the buttons", async () => {
    await openCheckout({ role: "owner" });
    expect(screen.getByRole("button", { name: "Approve merge" })).toBeInTheDocument();
    expect(screen.queryByText(/View only/)).not.toBeInTheDocument();
  });
});

describe("refreshing", () => {
  it("refetches once after a burst of factory-updated events for its factory, and ignores other factories and connections", async () => {
    const { host } = await openCheckout();
    const before = host.rpcCalls(OVERVIEW).length;
    act(() => {
      for (let i = 0; i < 6; i++) host.factoryUpdated("saved-1", CHECKOUT_ID);
      host.factoryUpdated("saved-1", DOCS_ID);
      host.factoryUpdated("saved-2", CHECKOUT_ID);
    });
    await settle(150);
    expect(host.rpcCalls(OVERVIEW)).toHaveLength(before);
    await settle(700);
    expect(host.rpcCalls(OVERVIEW)).toHaveLength(before + 1);
  });

  it("does not refetch for an event about another factory", async () => {
    const { host } = await openCheckout();
    const before = host.rpcCalls(OVERVIEW).length;
    act(() => host.factoryUpdated("saved-1", DOCS_ID));
    await settle(800);
    expect(host.rpcCalls(OVERVIEW)).toHaveLength(before);
  });

  it("refetches the list after an event", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByRole("button", { name: "Open factory: Checkout revamp" });
    const before = host.rpcCalls(FACTORY_METHOD.portfolio).length;
    act(() => host.factoryUpdated("saved-1", DOCS_ID));
    await settle(800);
    expect(host.rpcCalls(FACTORY_METHOD.portfolio)).toHaveLength(before + 1);
  });

  it("refetches on foreground", async () => {
    const { host } = await openCheckout();
    const before = host.rpcCalls(OVERVIEW).length;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await waitFor(() => expect(host.rpcCalls(OVERVIEW)).toHaveLength(before + 1));
  });

  it("refetches on reconnect and shows what changed while it was away", async () => {
    const { host } = await openCheckout();
    act(() => host.drop("saved-1"));
    host.factories.complete({ factory_id: CHECKOUT_ID, action_id: APPROVAL_ACTION_ID }, "other-phone");
    act(() => host.reconnect("saved-1"));
    await waitFor(() => expect(screen.queryByText("Approve: Saved payment methods")).not.toBeInTheDocument());
  });
});
