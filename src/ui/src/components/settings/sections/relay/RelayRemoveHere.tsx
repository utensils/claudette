import { useTranslation } from "react-i18next";
import { SettingRow } from "../../SettingRow";
import { relayRemoveHere } from "../../../../services/tauri";
import type { RelayRemovalOffer } from "../../../../types/relay";
import { ConfirmButton } from "./ConfirmButton";

type Run = (name: string, action: () => Promise<unknown>) => Promise<boolean>;

const REASON_KEYS = {
  sign_out_unfinished: "relay_remove_here_unfinished",
  refused: "relay_remove_here_refused",
} as const satisfies Record<RelayRemovalOffer, string>;

/**
 * "Remove relay from this device" (D63): local, behind a confirm. The confirm
 * opens by itself, with a note on why, when this device's state offers the
 * removal (`reason`) and after each refused sign-out (counted by `offer`).
 */
export function RelayRemoveHere({
  run,
  busy,
  reason,
  offer = 0,
}: {
  run: Run;
  busy: string | null;
  reason: RelayRemovalOffer | null;
  offer?: number;
}) {
  const { t } = useTranslation("settings");
  const description = reason
    ? t(REASON_KEYS[reason])
    : offer > 0
      ? t("relay_remove_here_offer")
      : t("relay_remove_here_desc");
  return (
    <SettingRow label={t("relay_remove_here")} description={description}>
      <span data-testid="relay-remove-here">
        <ConfirmButton
          key={`${reason ?? ""}:${offer}`}
          variant="destructive"
          label={t("relay_remove_here")}
          question={t("relay_remove_here_confirm")}
          askFirst={reason !== null || offer > 0}
          disabled={busy !== null}
          onConfirm={() => void run("remove-here", relayRemoveHere)}
        />
      </span>
    </SettingRow>
  );
}
