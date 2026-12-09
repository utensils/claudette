import i18n from "../../../i18n";
import type { ToolActivity } from "../../../stores/useAppStore";
import { docCompactSummary } from "./docCardModel";
import { normalizeDocToolCall } from "./docToolCall";

/** The one-line summary for a `doc_search`, `doc_guide`, `doc_get`,
 *  `doc_versions` or `doc_update_meta` row, read from its result. `null`
 *  for any other tool, or while the call has no result. */
export function documentRowSummary(
  activity: Pick<ToolActivity, "toolName" | "inputJson" | "resultText">,
): string | null {
  const call = normalizeDocToolCall(activity);
  if (!call) return null;
  return docCompactSummary(call, (key, options) => i18n.t(`documents:${key}`, options ?? {}));
}
