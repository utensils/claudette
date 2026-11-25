import { describe, expect, it } from "vitest";
import i18n, { SUPPORTED_LANGUAGES } from "../i18n";
import { FACTORY_STATUSES, ROLE_KINDS, RUN_STATUSES, TASK_RISKS, TASK_STAGES } from "./factory";

const groups = {
  stage: TASK_STAGES,
  role_kind: ROLE_KINDS,
  run_status: RUN_STATUSES,
  status: FACTORY_STATUSES,
  risk: TASK_RISKS,
} as const;

describe("factory locale namespace", () => {
  it.each(SUPPORTED_LANGUAGES)("%s translates every factory enum value", (lang) => {
    const bundle = i18n.getResourceBundle(lang, "factory") as Record<string, Record<string, string>>;
    expect(bundle, `${lang} has no factory namespace`).toBeTruthy();
    for (const [group, values] of Object.entries(groups)) {
      expect(Object.keys(bundle[group]).sort()).toEqual([...values].sort());
      for (const value of values) expect(bundle[group][value]).toMatch(/\S/);
    }
  });
});
