import { useTranslation } from "react-i18next";
import { LoadingLabelView, LOADING_ELAPSED_STEP_MS, formatElapsed } from "./LoadingLabelView";

export { LOADING_ELAPSED_STEP_MS, formatElapsed };

export interface LoadingLabelProps {
  /** The word to show, e.g. "Fetching diff". Defaults to `common:loading_label`. */
  label?: string;
  className?: string;
}

/** Loading that isn't an agent (fetching a diff, saving): a word, then after
 *  a second the elapsed time in mono. No spinner and no animation; agent work
 *  uses `AgentStatus` instead. */
export function LoadingLabel({ label, className }: LoadingLabelProps) {
  const { t } = useTranslation("common");
  return <LoadingLabelView label={label ?? t("loading_label")} className={className} />;
}
