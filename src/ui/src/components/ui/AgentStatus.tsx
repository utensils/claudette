import { useTranslation } from "react-i18next";
import {
  AgentStatusGlyph,
  GLYPH_CELLS,
  RING_ORDER,
  type AgentStatusProps,
  type AgentStatusSize,
  type AgentStatusState,
} from "./AgentStatusGlyph";

export { GLYPH_CELLS, RING_ORDER };
export type { AgentStatusProps, AgentStatusSize, AgentStatusState };

const LABEL_KEY = {
  running: "agent_status_running",
  "needs-you": "agent_status_needs_you",
  plan: "agent_status_plan",
  done: "agent_status_done",
  stopped: "agent_status_stopped",
  idle: "agent_status_idle",
  waiting: "agent_status_waiting",
  sleeping: "agent_status_sleeping",
} as const satisfies Record<AgentStatusState, string>;

/**
 * The pixel glyph for an agent's state (see `AgentStatusGlyph`), labelled
 * with the localized state name unless `label` is given.
 */
export function AgentStatus({ label, ...rest }: AgentStatusProps) {
  const { t } = useTranslation("common");
  return <AgentStatusGlyph {...rest} label={label ?? t(LABEL_KEY[rest.state])} />;
}
