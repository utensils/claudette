import { describe, expect, it } from "vitest";
import { hostSettingsOf, newReport } from "./turnSettings";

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

describe("newReport takes only a report that is new", () => {
  const report = { plan: false, model: HAIKU };

  it("takes a first report", () => {
    expect(newReport(report, null, null)).toEqual(report);
  });

  it("skips one equal to the last seen", () => {
    expect(newReport(report, { plan: false, model: { ...HAIKU, label: "Haiku 4.5" } }, null)).toBeNull();
  });

  it("skips the echo of the phone's own last send", () => {
    expect(newReport(report, { plan: true, model: HAIKU }, { plan: false, model: HAIKU })).toBeNull();
    // Sent with no model: whatever default the host names is the echo.
    expect(newReport(report, null, { plan: false, model: null })).toBeNull();
  });

  it("takes one that differs from both", () => {
    expect(newReport(report, { plan: true, model: HAIKU }, { plan: true, model: HAIKU })).toEqual(report);
  });
});
