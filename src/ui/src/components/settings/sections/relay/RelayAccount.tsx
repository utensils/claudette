import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "../../../ui";
import { SettingGroup, SettingRow } from "../../SettingRow";
import {
  relayApproveRequest,
  relayDenyRequest,
  relayRemoveHere,
  relayRevokeDevice,
  relaySignOut,
} from "../../../../services/tauri";
import { toRelayUiError } from "../../../relay/relayModel";
import type { RelayOwnDevice, RelayStatus } from "../../../../types/relay";
import { ConfirmButton } from "./ConfirmButton";
import { Fingerprint } from "./Fingerprint";
import { RelayAddDevice } from "./RelayAddDevice";
import styles from "./RelaySettings.module.css";

type Run = (name: string, action: () => Promise<unknown>) => Promise<boolean>;

/** Sign-out errors that mean the relay will not take this device: offer
 * removing the relay locally instead (D63). */
const REFUSED = new Set(["not_connected", "closed", "device_revoked"]);

const KIND_KEYS = {
  desktop: "relay_device_kind_desktop",
  mobile: "relay_device_kind_mobile",
  server: "relay_device_kind_server",
} as const;

/** An enrolled device: account, requests to approve, devices, add a device. */
export function RelayAccount({ status, run, busy }: { status: RelayStatus; run: Run; busy: string | null }) {
  const { t } = useTranslation("settings");
  const account = status.account;
  // Bumped when Sign out is refused, to reopen the local removal's confirm.
  const [offerRemove, setOfferRemove] = useState(0);

  const signOut = () =>
    void run("sign-out", async () => {
      try {
        await relaySignOut();
      } catch (e) {
        if (REFUSED.has(toRelayUiError(e).code)) setOfferRemove((n) => n + 1);
        throw e;
      }
    });

  const revoke = (device: RelayOwnDevice) =>
    void run(`revoke:${device.device_id}`, () => relayRevokeDevice(device.device_id, "retired"));

  return (
    <>
      {status.requests.length > 0 && (
        <SettingGroup title={t("relay_requests_group")}>
          {status.requests.map((r) => (
            <SettingRow
              key={r.enrolment_id}
              label={r.name}
              description={t("relay_request_desc", { name: r.name })}
              stacked
            >
              <div className={styles.stack} data-testid="relay-request">
                <div>
                  <div className={styles.hint}>{t("relay_request_device_fingerprint")}</div>
                  <Fingerprint value={r.device_fingerprint} large />
                </div>
                <div>
                  <div className={styles.hint}>
                    {t("relay_request_account_fingerprint", { name: r.name })}
                  </div>
                  <Fingerprint value={r.account_fingerprint} />
                </div>
                <span className={styles.inline}>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy !== null}
                    onClick={() => void run(`deny:${r.enrolment_id}`, () => relayDenyRequest(r.enrolment_id, r.device_id))}
                  >
                    {t("relay_request_deny")}
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={busy !== null}
                    onClick={() =>
                      void run(`approve:${r.enrolment_id}`, () => relayApproveRequest(r.enrolment_id, r.device_id))
                    }
                  >
                    {t("relay_request_approve")}
                  </Button>
                </span>
              </div>
            </SettingRow>
          ))}
        </SettingGroup>
      )}

      {account && (
        <SettingGroup title={t("relay_account_group")}>
          {account.display_name && (
            <SettingRow label={t("relay_account_name")}>
              <span className={styles.meta}>{account.display_name}</span>
            </SettingRow>
          )}
          <SettingRow label={t("relay_account_fingerprint")}>
            <Fingerprint value={account.fingerprint} />
          </SettingRow>
          {status.device_fingerprint && (
            <SettingRow label={t("relay_this_device_fingerprint")}>
              <Fingerprint value={status.device_fingerprint} />
            </SettingRow>
          )}
          <SettingRow label={t("relay_sign_out")} description={t("relay_sign_out_desc")}>
            <ConfirmButton
              variant="destructive"
              label={t("relay_sign_out")}
              question={t("relay_sign_out_confirm")}
              disabled={busy !== null}
              onConfirm={signOut}
            />
          </SettingRow>
          <SettingRow
            label={t("relay_remove_here")}
            description={offerRemove > 0 ? t("relay_remove_here_offer") : t("relay_remove_here_desc")}
          >
            <span data-testid="relay-remove-here">
              <ConfirmButton
                key={offerRemove}
                variant="destructive"
                label={t("relay_remove_here")}
                question={t("relay_remove_here_confirm")}
                askFirst={offerRemove > 0}
                disabled={busy !== null}
                onConfirm={() => void run("remove-here", relayRemoveHere)}
              />
            </span>
          </SettingRow>
        </SettingGroup>
      )}

      <SettingGroup title={t("relay_devices_group")}>
        {status.devices.map((d) => (
          <SettingRow
            key={d.device_id}
            label={
              <span className={styles.inline}>
                <span className={`${styles.dot} ${d.online ? styles.dotOnline : ""}`} />
                <span>{d.name}</span>
              </span>
            }
            description={
              <span className={styles.stack}>
                <span>
                  {t(KIND_KEYS[d.kind])} ·{" "}
                  {d.is_self
                    ? t("relay_device_this")
                    : d.online
                      ? t("relay_device_online")
                      : t("relay_device_offline")}
                </span>
                <Fingerprint value={d.fingerprint} />
              </span>
            }
          >
            {!d.is_self && (
              <ConfirmButton
                label={t("relay_device_revoke")}
                question={t("relay_device_revoke_confirm", { name: d.name })}
                disabled={busy !== null}
                onConfirm={() => revoke(d)}
              />
            )}
          </SettingRow>
        ))}
      </SettingGroup>

      <RelayAddDevice ticket={status.ticket} run={run} busy={busy} />
    </>
  );
}
