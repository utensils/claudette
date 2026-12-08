import type { NeedItem } from "../../../types/factory";

export interface NeedItemExtraProps {
  factoryId: string;
  item: NeedItem;
}

/**
 * Slot under a need's summary for kind-specific detail. The review loop's
 * ask fills it (U4); until then it draws nothing.
 */
export function NeedItemExtra(_props: NeedItemExtraProps) {
  return null;
}
