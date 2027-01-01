import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import type { DaybreakStatus } from "../daybreak";
import { MenuItem } from "./OverflowMenuItem";

const META_KEYS = {
  on: "overflow_on",
  off: "overflow_off",
  auto: "daybreak_auto",
  required: "daybreak_required",
  "not-enrolled": "daybreak_not_enrolled",
  unsupported: "daybreak_unsupported",
} as const satisfies Record<DaybreakStatus, string>;

const TITLE_KEYS = {
  on: "daybreak_tip",
  off: "daybreak_tip",
  auto: "daybreak_auto_tip",
  required: "daybreak_required_tip",
  "not-enrolled": "daybreak_not_enrolled_tip",
  unsupported: "daybreak_unsupported_tip",
} as const satisfies Record<DaybreakStatus, string>;

export function DaybreakMenuItem({
  status,
  onToggle,
  disabled,
}: {
  status: DaybreakStatus;
  onToggle: () => void;
  disabled: boolean;
}) {
  const { t } = useTranslation("chat");
  const canToggle = status === "on" || status === "off" || status === "auto";
  return (
    <MenuItem
      icon={<Icon name="trust" size={14} />}
      label={t("daybreak_label")}
      active={status === "on" || status === "required"}
      meta={t(META_KEYS[status])}
      title={t(TITLE_KEYS[status])}
      onClick={onToggle}
      disabled={disabled || !canToggle}
    />
  );
}
