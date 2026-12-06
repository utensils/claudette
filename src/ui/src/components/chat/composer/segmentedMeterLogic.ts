import i18n from "../../../i18n";

export {
  segmentedBand,
  segmentedColor,
  usageBarColor,
  type SegmentedBand,
} from "./meterBands";

export function stateLabel(ratio: number): string {
  if (ratio < 0.6) return i18n.t("chat:context_state_healthy");
  if (ratio < 0.85) return i18n.t("chat:context_state_filling");
  return i18n.t("chat:context_state_nearing");
}
