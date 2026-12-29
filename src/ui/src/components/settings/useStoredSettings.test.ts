// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from "vitest";

const db = vi.hoisted(() => new Map<string, string>());

vi.mock("../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/tauri")>()),
  getAppSetting: vi.fn((key: string) => Promise.resolve(db.get(key) ?? null)),
  setAppSetting: vi.fn((key: string, value: string) => {
    db.set(key, value);
    return Promise.resolve();
  }),
  listAppSettingsWithPrefix: vi.fn(() => Promise.resolve([...db.entries()])),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { normalizeDefaultsForModel } from "./defaultModelNormalization";
import { findSetting } from "./registry";
import { resetRegistrySetting } from "./useStoredSettings";

describe("normalizeDefaultsForModel", () => {
  it("drops fast mode and effort the new model cannot honour", () => {
    expect(normalizeDefaultsForModel("haiku", undefined, { effort: "high", fastMode: true })).toEqual({
      effort: "auto",
      fastMode: false,
    });
  });

  it("keeps values the model supports", () => {
    expect(normalizeDefaultsForModel("claude-opus-5-5", undefined, { effort: "xhigh", fastMode: true })).toEqual({
      effort: "xhigh",
      fastMode: true,
    });
  });

  it("falls back to auto for a level Claude does not know", () => {
    expect(normalizeDefaultsForModel("opus", undefined, { effort: "default", fastMode: false }).effort).toBe("auto");
  });
});

describe("resetting the default model from search", () => {
  beforeEach(() => db.clear());

  it("goes back to Opus on Claude and normalises effort and fast mode like the picker", async () => {
    // A Codex default carrying an effort level Claude does not know.
    db.set("default_model", "gpt-5-codex");
    db.set("default_agent_backend", "codex");
    db.set("default_effort", "default");
    db.set("default_fast_mode", "true");

    const def = findSetting("default-model");
    if (!def) throw new Error("default-model missing");
    await resetRegistrySetting(def);

    expect(db.get("default_model")).toBe("opus");
    expect(db.get("default_agent_backend")).toBe("anthropic");
    expect(db.get("default_effort")).toBe("auto");
    // The default Opus 5.6 clears fast mode on the Anthropic API.
    expect(db.get("default_fast_mode")).toBe("false");
  });

  it("keeps a Codex effort level that the reset model also accepts", async () => {
    db.set("default_model", "gpt-5-codex");
    db.set("default_agent_backend", "codex");
    db.set("default_effort", "high");

    const def = findSetting("default-model");
    if (!def) throw new Error("default-model missing");
    await resetRegistrySetting(def);

    expect(db.get("default_effort")).toBe("high");
  });
});
