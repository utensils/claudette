import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "../ui";
import {
  REMOTE_ROLES,
  type PairedDevice,
  type RemoteRole,
} from "../../services/tauri/localServer";
import { formatPairingTime, isRemoteRole } from "./sharePairing";
import styles from "./PairedDevices.module.css";

interface RoleSelectProps {
  value: string;
  onChange: (role: RemoteRole) => void;
  disabled?: boolean;
  ariaLabel: string;
  id?: string;
}

/** Viewer…Owner. A role this build doesn't know shows as itself. */
export function RoleSelect({ value, onChange, disabled, ariaLabel, id }: RoleSelectProps) {
  const { t } = useTranslation("modals");
  return (
    <select
      id={id}
      className={styles.select}
      value={value}
      disabled={disabled}
      aria-label={ariaLabel}
      onChange={(e) => {
        if (isRemoteRole(e.target.value)) onChange(e.target.value);
      }}
    >
      {isRemoteRole(value) ? null : (
        <option value={value} disabled>
          {t("share_role_unknown", { role: value })}
        </option>
      )}
      {REMOTE_ROLES.map((role) => (
        <option key={role} value={role}>
          {t(`share_role_${role}`)}
        </option>
      ))}
    </select>
  );
}

interface PairedDevicesProps {
  devices: PairedDevice[];
  onRoleChange: (device: PairedDevice, role: RemoteRole) => void;
  onRevoke: (device: PairedDevice) => void;
  /** Id of the device with a change in flight. */
  busyId: string | null;
}

/** Devices paired with this machine: role selector and Revoke per row. */
export function PairedDevices({ devices, onRoleChange, onRevoke, busyId }: PairedDevicesProps) {
  const { t, i18n } = useTranslation("modals");
  // Revoking takes a second click on the same row.
  const [confirming, setConfirming] = useState<string | null>(null);

  if (devices.length === 0) {
    return <div className={styles.empty}>{t("share_devices_empty")}</div>;
  }

  return (
    <ul className={styles.list} aria-label={t("share_devices_label")}>
      {devices.map((device) => {
        const busy = busyId === device.id;
        return (
          <li key={device.id} className={styles.row}>
            <div className={styles.who}>
              <div className={styles.name} title={device.name}>
                {device.name}
              </div>
              <div className={styles.meta}>
                {t("share_device_meta", {
                  paired: formatPairingTime(device.created_at, i18n.language),
                  seen: formatPairingTime(device.last_seen, i18n.language),
                })}
              </div>
            </div>
            <RoleSelect
              value={device.role}
              disabled={busy}
              ariaLabel={t("share_device_role_aria", { name: device.name })}
              onChange={(role) => onRoleChange(device, role)}
            />
            <Button
              size="sm"
              variant={confirming === device.id ? "destructive" : "ghost"}
              disabled={busy}
              onClick={() => {
                if (confirming === device.id) {
                  setConfirming(null);
                  onRevoke(device);
                } else {
                  setConfirming(device.id);
                }
              }}
              onBlur={() => setConfirming((id) => (id === device.id ? null : id))}
            >
              {confirming === device.id
                ? t("share_device_revoke_confirm")
                : t("share_device_revoke")}
            </Button>
          </li>
        );
      })}
    </ul>
  );
}
