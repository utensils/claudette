import type { ModelCyberAccess } from "../../services/tauri/agentBackends";
import type { Model } from "./modelRegistry";

/** `app_settings` key of a chat's own choice. Rust reads it when a turn is
 *  sent (`SESSION_SETTING_PREFIX` in `src/agent/cyber_access.rs`). */
export const daybreakSettingKey = (sessionId: string) => `daybreak:${sessionId}`;

/** What Codex lets a model do with Daybreak:
 *  - `optional`: the user can turn it on and off
 *  - `required`: the model only runs with it
 *  - `not-enrolled`: the account would have to enroll first
 *  - `unsupported`: the model doesn't have it */
export type DaybreakSupport = "optional" | "required" | "not-enrolled" | "unsupported";

const DAYBREAK_PROGRAMS = ["daybreakBlue", "daybreakRed"];

export function daybreakSupport(access: ModelCyberAccess): DaybreakSupport {
  if (access.programs.some((program) => DAYBREAK_PROGRAMS.includes(program))) {
    return access.programs.includes("standard") ? "optional" : "required";
  }
  return access.availability === "enrollmentRequired" ? "not-enrolled" : "unsupported";
}

/** `undefined` when Daybreak doesn't apply: the model doesn't run on Codex,
 *  or Codex didn't say. */
export function modelDaybreakSupport(model: Model | undefined): DaybreakSupport | undefined {
  if (model?.runtimeHarness !== "codex_app_server" || !model.cyberAccess) return undefined;
  return daybreakSupport(model.cyberAccess);
}

export type DaybreakStatus = "on" | "off" | "auto" | Exclude<DaybreakSupport, "optional">;

/** What the chat's next turn runs with. `choice` is the chat's own setting
 *  and `codexDefault` the one saved in the Codex CLI. With neither, OpenAI's
 *  servers decide (`auto`). */
export function daybreakStatus(
  support: DaybreakSupport,
  choice: boolean | null | undefined,
  codexDefault: boolean | null | undefined,
): DaybreakStatus {
  if (support !== "optional") return support;
  const enabled = choice ?? codexDefault;
  if (enabled == null) return "auto";
  return enabled ? "on" : "off";
}
