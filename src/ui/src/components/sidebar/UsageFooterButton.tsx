import { Gauge } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";

/** Sidebar footer entry point for the Usage panel (`UsageModal`). */
export function UsageFooterButton({ className }: { className: string }) {
  const { t } = useTranslation("sidebar");
  const openModal = useAppStore((s) => s.openModal);
  const label = t("usage_button");
  return (
    <button
      type="button"
      className={className}
      onClick={() => openModal("usage")}
      title={label}
      aria-label={label}
    >
      <Gauge size={16} />
    </button>
  );
}
