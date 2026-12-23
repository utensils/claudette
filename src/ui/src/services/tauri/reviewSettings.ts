import { invoke } from "@tauri-apps/api/core";

/** Which layer a value came from: the user's own setting, the repository's
 *  `.claudette.json`, or the built-in default. */
export type ReviewSettingSource = "settings" | "repo" | "default";

export interface ReviewPromptSetting {
  text: string;
  source: ReviewSettingSource;
}

export interface ReviewModelSetting {
  model: string | null;
  backend_id: string | null;
  source: ReviewSettingSource;
}

export interface ReviewModelIssue {
  code:
    | "backend_unavailable"
    | "backend_disabled"
    | "backend_not_allowed"
    | "model_not_found";
  backend: string;
  message: string;
}

export interface ReviewSettingsInfo {
  prompt: ReviewPromptSetting;
  model: ReviewModelSetting;
  permission_level: string;
  session_rules: string;
  /** What each value falls back to when the user's own is reset. */
  without_user: { prompt: ReviewPromptSetting; model: ReviewModelSetting };
  config_problems: string[];
  model_issue: ReviewModelIssue | null;
}

export function getReviewSettings(repoId: string): Promise<ReviewSettingsInfo> {
  return invoke("get_review_settings", { repoId });
}

/** `null` or blank resets to the repository's prompt or the default. */
export function setReviewPrompt(
  repoId: string,
  prompt: string | null,
): Promise<ReviewSettingsInfo> {
  return invoke("set_review_prompt", { repoId, prompt });
}

/** A `null` model clears both the model and its backend. */
export function setReviewModel(
  repoId: string,
  model: string | null,
  backendId: string | null,
): Promise<ReviewSettingsInfo> {
  return invoke("set_review_model", { repoId, model, backendId });
}

/** Forgets the user's prompt and model. */
export function resetReviewSettings(repoId: string): Promise<ReviewSettingsInfo> {
  return invoke("reset_review_settings", { repoId });
}
