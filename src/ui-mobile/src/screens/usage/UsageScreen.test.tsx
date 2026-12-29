import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { BASELINE_FEATURES, USAGE_BY_MODEL_FEATURE, USAGE_FEATURE } from "../../client";
import { DESKTOP_FEATURES } from "../../client/mockHost";

import { MACHINE, setup } from "../../test/harness";
import { planLimits, USAGE_SUMMARY } from "../../dev/fixtures";
import { resetsIn, UsageScreen } from "./UsageScreen";
import i18n from "../../i18n";

const ui = () => <UsageScreen machine={MACHINE} onPairAgain={vi.fn()} />;
const tile = (label: string) => screen.getByText(label).closest("div") as HTMLElement;

describe("states", () => {
  it("says it is connecting while the host's features are unknown", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Connecting" })).toBeInTheDocument();
  });

  it("asks for a desktop update when the host has no usage summary", async () => {
    const { host, renderUi } = await setup({ features: BASELINE_FEATURES.slice() });
    renderUi(ui());
    expect(await screen.findByText("Update Claudette on your desktop")).toBeInTheDocument();
    expect(host.rpcCalls("get_usage_summary")).toHaveLength(0);
  });

  it("shows today's cost, sessions, success and tokens", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByText("$41.20")).toBeInTheDocument();
    expect(within(tile("Sessions")).getByText("9")).toBeInTheDocument();
    expect(within(tile("Success")).getByText("78%")).toBeInTheDocument();
    expect(within(tile("Tokens")).getByText("1.2M")).toBeInTheDocument();
  });

  it("shows a loading notice while the host has not answered, then the content", async () => {
    const { host, renderUi } = await setup();
    const held = host.hold("get_usage_summary");
    renderUi(ui());
    expect(await screen.findByText(/Asking .* for the latest/)).toBeInTheDocument();
    host.release("get_usage_summary");
    held.forEach((h) => h.reject("stop"));
  });

  it("shows what it loaded again after a trip away and a dropped link, with its own 'last updated'", async () => {
    const { host, renderUi } = await setup();
    const first = renderUi(ui());
    await screen.findByText("Sessions");
    first.unmount();
    act(() => host.drop("saved-1"));
    renderUi(ui());
    expect(await screen.findByText("Sessions")).toBeInTheDocument();
    expect(screen.queryByText(/Nothing loaded yet/)).not.toBeInTheDocument();
    expect(screen.getByText(/Last updated/)).toBeInTheDocument();
  });

  it("shows the reason and a retry when the summary does not load", async () => {
    let fail = true;
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("get_usage_summary", () => {
          if (fail) throw "The database is locked";
          return USAGE_SUMMARY;
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("The database is locked")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("$41.20")).toBeInTheDocument();
  });

  it("labels Today as the desktop's day", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByText("Today is Studio's calendar day.")).toBeInTheDocument();
  });

  it("shows a dash, not 0%, when the host sends no success rate", async () => {
    const range = { cost_usd: 1, sessions: 2, input_tokens: 3, output_tokens: 4, cache_hit_rate: 0 };
    const { renderUi } = await setup({ configure: (h) => h.reply("get_usage_summary", () => ({ today: range, "30d": range })) });
    renderUi(ui());
    await screen.findByText("$1.00");
    expect(within(tile("Success")).getByText("\u2014")).toBeInTheDocument();
    expect(screen.queryByText("0%")).not.toBeInTheDocument();
  });

  it("reports a reply it cannot read instead of showing zeros", async () => {
    const { renderUi } = await setup({ configure: (h) => h.reply("get_usage_summary", () => ({ nonsense: true })) });
    renderUi(ui());
    expect(await screen.findByText("The desktop sent usage in a form this phone cannot read.")).toBeInTheDocument();
  });

  it("keeps the numbers with 'last updated' offline and shows new ones after a reconnect", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("$41.20");
    act(() => host.drop("saved-1"));
    expect(await screen.findByText(/Last updated/)).toBeInTheDocument();
    expect(screen.getByText("$41.20")).toBeInTheDocument();
    host.reply("get_usage_summary", () => ({ ...USAGE_SUMMARY, today: { ...USAGE_SUMMARY.today, cost_usd: 55.5 } }));
    act(() => host.reconnect("saved-1"));
    expect(await screen.findByText("$55.50")).toBeInTheDocument();
  });
});

describe("role", () => {
  it.each(["viewer", "collaborator", "approver", "operator"])("tells a %s that usage is for the owner and asks for nothing", async (role) => {
    const { host, renderUi } = await setup({ role });
    renderUi(ui());
    expect(await screen.findByText("Usage is for the owner")).toBeInTheDocument();
    expect(host.rpcCalls("get_usage_summary")).toHaveLength(0);
  });

  it("shows the owner the numbers", async () => {
    const { renderUi } = await setup({ role: "owner" });
    renderUi(ui());
    expect(await screen.findByText("$41.20")).toBeInTheDocument();
  });

  it("learns a refused role and then says usage is for the owner", async () => {
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("get_usage_summary", () => {
          throw "Forbidden: get_usage_summary needs the Owner role; this device is a Collaborator";
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("Usage is for the owner")).toBeInTheDocument();
  });
});

describe("range", () => {
  it("switches between today and 30 days without asking the host again", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("$41.20");
    const calls = host.rpcCalls("get_usage_summary").length;
    await userEvent.click(screen.getByRole("radio", { name: "30 days" }));
    expect(screen.getByText("$812.55")).toBeInTheDocument();
    expect(within(tile("Tokens")).getByText("27.4M")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("radio", { name: "Today" }));
    expect(screen.getByText("$41.20")).toBeInTheDocument();
    expect(host.rpcCalls("get_usage_summary")).toHaveLength(calls);
  });
});

describe("cost by model", () => {
  const withoutByModel = DESKTOP_FEATURES.filter((f) => f !== USAGE_BY_MODEL_FEATURE);

  it("is hidden on a host that does not advertise it, even if the reply carries rows", async () => {
    const { renderUi } = await setup({ features: withoutByModel });
    renderUi(ui());
    await screen.findByText("$41.20");
    expect(screen.queryByText("By model")).not.toBeInTheDocument();
    expect(screen.queryByText("Opus 5.5")).not.toBeInTheDocument();
  });

  it("shows a chip, cost and share bar per model the host advertises, and the cost with no model", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByText("By model")).toBeInTheDocument();
    expect(screen.getByText("Opus 5.5")).toBeInTheDocument();
    expect(screen.getByText("$26.10")).toBeInTheDocument();
    expect(screen.getByRole("meter", { name: "Share of cost for claude-opus-5-5" })).toHaveAttribute("aria-valuenow", "63");
    expect(screen.getByText("No model recorded")).toBeInTheDocument();
    expect(screen.getByText("$5.30")).toBeInTheDocument();
    // Codex's $0 (an older host leaves its estimate out of the figure) is not shown as free.
    expect(screen.queryByText("gpt-6.2-sol")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("radio", { name: "30 days" }));
    expect(screen.getByText("$502.00")).toBeInTheDocument();
  });

  it("shows a model id it has never seen as the id", async () => {
    const today = { ...USAGE_SUMMARY.today, cost_usd: 1, by_model: [{ model: "acme-reasoner-9", cost_usd: 1, tier: "x" }] };
    const { renderUi } = await setup({ configure: (h) => h.reply("get_usage_summary", () => ({ ...USAGE_SUMMARY, today })) });
    renderUi(ui());
    expect(await screen.findByText("acme-reasoner-9")).toBeInTheDocument();
  });

  it("says there is no breakdown when the host advertises it but sends none", async () => {
    const { renderUi } = await setup({
      configure: (h) => h.reply("get_usage_summary", () => ({ today: { ...USAGE_SUMMARY.today, by_model: undefined }, "30d": USAGE_SUMMARY["30d"] })),
    });
    renderUi(ui());
    expect(await screen.findByText("No model breakdown for this range.")).toBeInTheDocument();
  });
});

describe("plan limits", () => {
  it("shows each window with its meter and reset time, and a provider the desktop has not read", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByText("Claude · Max")).toBeInTheDocument();
    expect(screen.getByRole("meter", { name: "Claude Session (5h)" })).toHaveAttribute("aria-valuenow", "62");
    expect(screen.getByText(/Resets in 1h 4\dm|Resets in 1h 5\dm/)).toBeInTheDocument();
    expect(screen.getByRole("meter", { name: "Codex Weekly" })).toBeInTheDocument();
    expect(screen.getByText("Not read yet. Open Usage on the desktop to load it.")).toBeInTheDocument();
  });

  it("names why a provider is unavailable", async () => {
    const limits = planLimits();
    limits.providers[0] = { ...limits.providers[0], available: false, reason: "not_signed_in", windows: [] };
    limits.providers[1] = { ...limits.providers[1], available: false, reason: "fetch_failed", windows: [] };
    const { renderUi } = await setup({ configure: (h) => h.reply("get_plan_limits", () => limits) });
    renderUi(ui());
    expect(await screen.findByText("Not signed in on the desktop.")).toBeInTheDocument();
    expect(screen.getByText("The desktop could not read it.")).toBeInTheDocument();
  });

  it("marks an exhausted window", async () => {
    const limits = planLimits();
    limits.providers[0].windows[0] = { ...limits.providers[0].windows[0], percent_used: 100, display: "100%", exhausted: true };
    const { renderUi } = await setup({ configure: (h) => h.reply("get_plan_limits", () => limits) });
    renderUi(ui());
    expect(await screen.findByText("Used up")).toBeInTheDocument();
  });

  it("is absent on a host that does not serve plan limits, and the cost still shows", async () => {
    const { host, renderUi } = await setup({ features: [...BASELINE_FEATURES, USAGE_FEATURE.usageSummary] });
    renderUi(ui());
    expect(await screen.findByText("$41.20")).toBeInTheDocument();
    expect(screen.queryByText("Plan limits")).not.toBeInTheDocument();
    expect(host.rpcCalls("get_plan_limits")).toHaveLength(0);
  });

  it("a plan-limits failure leaves the cost and offers a retry", async () => {
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("get_plan_limits", () => {
          throw "boom";
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("Plan limits did not load")).toBeInTheDocument();
    expect(screen.getByText("$41.20")).toBeInTheDocument();
  });

  it("formats reset times", () => {
    const t = i18n.getFixedT("en", "usage");
    expect(resetsIn(t, 1_000, 2_000)).toBe("Reset due");
    expect(resetsIn(t, 45 * 60_000, 0)).toBe("Resets in 45m");
    expect(resetsIn(t, 108 * 60_000, 0)).toBe("Resets in 1h 48m");
    expect(resetsIn(t, (3 * 1440 + 130) * 60_000, 0)).toBe("Resets in 3d 2h");
  });
});
