import type { TFunction } from "i18next";
import { lastingOptionLabel } from "./agentOptionName";

/** An option of an agent's question. The id and kind are there when the agent asks a permission as a question. */
export interface QuestionOption {
  label: string;
  description?: string;
  optionId?: string;
  kind?: string;
}

const ONE_REQUEST_KINDS = new Set(["allow_once", "reject_once", "reject_always"]);

/**
 * What a question's option shows. One that can cover later requests too says so
 * in our words first, as an approval's does (D103). The answer sent keeps the
 * agent's own label.
 */
export function questionOptionLabel(t: TFunction<"chat">, option: QuestionOption): string {
  if (option.optionId === undefined || ONE_REQUEST_KINDS.has(option.kind ?? "")) return option.label;
  const ours = option.kind === "allow_always" ? t("agent_approval_always") : t("agent_approval_lasting");
  return lastingOptionLabel(ours, option.label);
}
