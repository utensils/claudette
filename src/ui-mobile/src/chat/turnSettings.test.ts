import { describe, expect, it } from "vitest";
import { hostSettingsOf, inOrder, resolveTurnSettings, sendParams } from "./turnSettings";

// The literals are the ones the host pins in `src/chat_turn_settings.rs`
// (`wire_shape_is_pinned`), so a change on either side fails here or there.
const KNOWN = { plan_mode: true, model: "haiku", backend_id: "anthropic" };
const DEFAULT_MODEL = { plan_mode: false, model: null };
const PLAN_ONLY = { plan_mode: false };

const HAIKU = { backend_id: "anthropic", model: "haiku", label: "haiku", reported: true as const };

describe("hostSettingsOf decodes the snapshot's turn_settings", () => {
  it("reads plan mode, model and backend", () => {
    expect(hostSettingsOf({ turn_settings: KNOWN })).toEqual({ plan: true, model: HAIKU });
  });

  it("keeps the host default (null) apart from unknown (absent)", () => {
    expect(hostSettingsOf({ turn_settings: DEFAULT_MODEL })).toEqual({ plan: false, model: null });
    expect(hostSettingsOf({ turn_settings: PLAN_ONLY })).toEqual({ plan: false });
  });

  it("reads a model without a backend id as a Claude Code model (the standalone server)", () => {
    expect(hostSettingsOf({ turn_settings: { plan_mode: true, model: "haiku" } })).toEqual({ plan: true, model: HAIKU });
  });

  it("is null for an older host, an unknown session or a malformed object", () => {
    expect(hostSettingsOf({ session: {}, messages: [] })).toBeNull();
    expect(hostSettingsOf({ turn_settings: {} })).toBeNull();
    expect(hostSettingsOf({ turn_settings: { plan_mode: "yes", model: 7 } })).toBeNull();
    expect(hostSettingsOf(null)).toBeNull();
  });
});

describe("resolveTurnSettings: per field, tapped > reported > remembered > off/default", () => {
  const T = { backend_id: "anthropic", model: "opus", label: "Opus" }; // tapped
  const R = { backend_id: "codex", model: "gpt-6.2-sol", label: "gpt-6.2-sol", reported: true as const }; // reported
  const M = { backend_id: "anthropic", model: "haiku", label: "Haiku" }; // remembered

  // [tapped, reported, remembered] → expected, for plan mode.
  const planRows: [boolean | undefined, boolean | undefined, boolean | undefined, boolean][] = [
    [true, false, false, true],
    [false, true, true, false],
    [undefined, true, false, true],
    [undefined, false, true, false],
    [undefined, undefined, true, true],
    [undefined, undefined, false, false],
    [undefined, undefined, undefined, false],
  ];
  it.each(planRows)("plan: tapped %s, reported %s, remembered %s → %s", (tapped, reported, remembered, expected) => {
    const r = resolveTurnSettings({
      tapped: tapped === undefined ? {} : { plan: tapped },
      reported: reported === undefined ? {} : { plan: reported },
      remembered: remembered === undefined ? {} : { plan: remembered },
    });
    expect(r.plan).toBe(expected);
  });

  // undefined: field absent; null: the host default.
  type M_ = typeof T | null | undefined;
  const modelRows: [string, M_, M_, M_, M_][] = [
    ["tapped wins over a report", T, R, M, T],
    ["tapped default wins over a report", null, R, M, null],
    ["a report wins over the remembered", undefined, R, M, R],
    ["a reported host default wins over the remembered", undefined, null, M, null],
    ["an absent report field falls to the remembered", undefined, undefined, M, M],
    ["a remembered default", undefined, undefined, null, null],
    ["nothing known: the default", undefined, undefined, undefined, null],
  ];
  it.each(modelRows)("model: %s", (_name, tapped, reported, remembered, expected) => {
    const r = resolveTurnSettings({
      tapped: tapped === undefined ? {} : { model: tapped },
      reported: reported === undefined ? { plan: false } : { plan: false, model: reported },
      remembered: remembered === undefined ? {} : { model: remembered },
    });
    expect(r.model).toEqual(expected);
  });

  it("each field on its own: a tapped plan stays while the report brings a new model", () => {
    expect(
      resolveTurnSettings({ tapped: { plan: true }, reported: { plan: false, model: R }, remembered: { plan: false, model: M } }),
    ).toEqual({ plan: true, model: R });
  });

  it("nothing remembered, plan off on Haiku reported: Haiku is kept (not dropped as an echo)", () => {
    const reported = hostSettingsOf({ turn_settings: { plan_mode: false, model: "haiku", backend_id: "anthropic" } });
    const r = resolveTurnSettings({ tapped: {}, reported, remembered: {} });
    expect(sendParams(r)).toEqual({ model: "haiku", backend_id: "anthropic" });
  });

  it("a remembered model no longer listed is the default; a reported one is kept", () => {
    const none = () => false;
    expect(resolveTurnSettings({ tapped: {}, reported: null, remembered: { model: M }, isListed: none }).model).toBeNull();
    expect(resolveTurnSettings({ tapped: {}, reported: { model: R }, remembered: {}, isListed: none }).model).toEqual(R);
  });

  it("sendParams sends plan only when on and the model with its backend", () => {
    expect(sendParams({ plan: false, model: null })).toEqual({});
    expect(sendParams({ plan: true, model: R })).toEqual({ plan_mode: true, model: "gpt-6.2-sol", backend_id: "codex" });
  });
});

describe("inOrder", () => {
  it("runs tasks for one key one after another, in call order, past a failure", async () => {
    const log: string[] = [];
    let release!: () => void;
    const first = inOrder("k", () => new Promise<void>((r) => (release = () => (log.push("first"), r()))));
    const second = inOrder("k", async () => {
      log.push("second");
      throw new Error("x");
    });
    const third = inOrder("k", async () => void log.push("third"));
    await Promise.resolve();
    expect(log).toEqual([]);
    release();
    await first;
    await expect(second).rejects.toThrow("x");
    await third;
    expect(log).toEqual(["first", "second", "third"]);
  });
});
