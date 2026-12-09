import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, LoadingLabel } from "../../../ui";
import { SettingGroup, SettingRow } from "../../SettingRow";
import {
  openUrl,
  relayCancelFlow,
  relayConfirmAccount,
  relayRedeem,
  relaySignInWithInvite,
  relayStartOidc,
} from "../../../../services/tauri";
import type { RelayStatus } from "../../../../types/relay";
import { Fingerprint } from "./Fingerprint";
import settingsStyles from "../../Settings.module.css";
import styles from "./RelaySettings.module.css";

type Run = (name: string, action: () => Promise<unknown>) => Promise<boolean>;

/** Sign in or join an account, and the waits that follow. */
export function RelaySignIn({ status, run, busy }: { status: RelayStatus; run: Run; busy: string | null }) {
  const { t } = useTranslation("settings");
  const fingerprint = status.device_fingerprint && (
    <SettingRow label={t("relay_this_device_fingerprint")} description={t("relay_fingerprint_hint")}>
      <Fingerprint value={status.device_fingerprint} />
    </SettingRow>
  );

  if (status.phase === "signing_in" && status.sign_in) {
    const signIn = status.sign_in;
    return (
      <SettingGroup title={t("relay_signing_in_title")}>
        <SettingRow label={t("relay_signing_in_code")}>
          <span className={styles.code} data-testid="relay-user-code">
            {signIn.user_code}
          </span>
        </SettingRow>
        <SettingRow label={<LoadingLabel label={t("relay_signing_in_title")} />}>
          <span className={styles.inline}>
            <Button size="sm" onClick={() => void openUrl(signIn.browser_url)}>
              {t("relay_signing_in_open")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => void run("cancel", relayCancelFlow)}>
              {t("relay_cancel")}
            </Button>
          </span>
        </SettingRow>
      </SettingGroup>
    );
  }

  if (status.phase === "awaiting_approval") {
    return (
      <SettingGroup title={t("relay_awaiting_title")}>
        <SettingRow label={t("relay_awaiting_desc")} stacked>
          {status.device_fingerprint && <Fingerprint value={status.device_fingerprint} large />}
        </SettingRow>
        <SettingRow label={<LoadingLabel label={t("relay_awaiting_title")} />}>
          <Button size="sm" variant="ghost" onClick={() => void run("cancel", relayCancelFlow)}>
            {t("relay_cancel")}
          </Button>
        </SettingRow>
      </SettingGroup>
    );
  }

  if (status.phase === "confirm_account" && status.enrolment?.account_fingerprint) {
    return (
      <SettingGroup title={t("relay_confirm_title")}>
        <SettingRow label={t("relay_confirm_desc")} description={t("relay_fingerprint_hint")} stacked>
          <div className={styles.stack}>
            <Fingerprint value={status.enrolment.account_fingerprint} large />
            <span className={styles.inline}>
            <Button
              variant="destructive"
              size="sm"
              disabled={busy !== null}
              onClick={() => void run("confirm", () => relayConfirmAccount(false))}
            >
              {t("relay_confirm_mismatch")}
            </Button>
            <Button
              variant="primary"
              size="sm"
              disabled={busy !== null}
              onClick={() => void run("confirm", () => relayConfirmAccount(true))}
            >
              {t("relay_confirm_match")}
            </Button>
            </span>
          </div>
        </SettingRow>
      </SettingGroup>
    );
  }

  return (
    <SettingGroup title={t("relay_sign_in_group")}>
      <SettingRow label={t("relay_sign_in_desc")} />
      {fingerprint}
      {status.relay?.features.invite_codes && <InviteForm run={run} busy={busy} />}
      {status.relay?.features.oidc && (
        <SettingRow
          label={t("relay_sign_in_oidc", {
            provider: status.relay.oidc_display_name ?? "SSO",
          })}
          description={t("relay_sign_in_oidc_desc")}
        >
          <Button
            size="sm"
            disabled={busy !== null}
            onClick={() =>
              void run("oidc", async () => {
                const signIn = await relayStartOidc();
                await openUrl(signIn.browser_url);
              })
            }
          >
            {t("relay_sign_in_oidc", { provider: status.relay.oidc_display_name ?? "SSO" })}
          </Button>
        </SettingRow>
      )}
      <JoinForm run={run} busy={busy} />
    </SettingGroup>
  );
}

function InviteForm({ run, busy }: { run: Run; busy: string | null }) {
  const { t } = useTranslation("settings");
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  return (
    <SettingRow label={t("relay_invite_code")} description={t("relay_invite_code_desc")}>
      <form
        className={styles.inline}
        onSubmit={(e) => {
          e.preventDefault();
          void run("invite", () => relaySignInWithInvite(code, name));
        }}
      >
        <input
          className={settingsStyles.input}
          value={code}
          placeholder={t("relay_invite_placeholder")}
          aria-label={t("relay_invite_code")}
          spellCheck={false}
          autoCapitalize="characters"
          onChange={(e) => setCode(e.target.value)}
        />
        <input
          className={settingsStyles.input}
          value={name}
          placeholder={t("relay_display_name_placeholder")}
          aria-label={t("relay_display_name")}
          onChange={(e) => setName(e.target.value)}
        />
        <Button
          type="submit"
          size="sm"
          variant="primary"
          disabled={busy !== null || code.trim() === "" || name.trim() === ""}
        >
          {t("relay_sign_in_invite")}
        </Button>
      </form>
    </SettingRow>
  );
}

function JoinForm({ run, busy }: { run: Run; busy: string | null }) {
  const { t } = useTranslation("settings");
  const [code, setCode] = useState("");
  return (
    <SettingRow label={t("relay_join")} description={t("relay_join_desc")}>
      <form
        className={styles.inline}
        onSubmit={(e) => {
          e.preventDefault();
          void run("join", () => relayRedeem(code));
        }}
      >
        <input
          className={settingsStyles.input}
          value={code}
          placeholder={t("relay_join_placeholder")}
          aria-label={t("relay_join")}
          spellCheck={false}
          onChange={(e) => setCode(e.target.value)}
        />
        <Button type="submit" size="sm" disabled={busy !== null || code.trim() === ""}>
          {t("relay_join_button")}
        </Button>
      </form>
    </SettingRow>
  );
}
