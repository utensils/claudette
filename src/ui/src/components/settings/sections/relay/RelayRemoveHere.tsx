import { useTranslation } from "react-i18next";
import { SettingRow } from "../../SettingRow";
import { relayRemoveHere } from "../../../../services/tauri";
import { ConfirmButton } from "./ConfirmButton";

type Run = (name: string, action: () => Promise<unknown>) => Promise<boolean>;

/**
 * "Remove relay from this device" (D63): local, behind a confirm. `offer`
 * counts refused sign-outs; each one reopens the confirm with a note on why.
 */
export function RelayRemoveHere({ run, busy, offer = 0 }: { run: Run; busy: string | null; offer?: number }) {
  const { t } = useTranslation("settings");
  return (
    <SettingRow
      label={t("relay_remove_here")}
      description={offer > 0 ? t("relay_remove_here_offer") : t("relay_remove_here_desc")}
    >
      <span data-testid="relay-remove-here">
        <ConfirmButton
          key={offer}
          variant="destructive"
          label={t("relay_remove_here")}
          question={t("relay_remove_here_confirm")}
          askFirst={offer > 0}
          disabled={busy !== null}
          onConfirm={() => void run("remove-here", relayRemoveHere)}
        />
      </span>
    </SettingRow>
  );
}
