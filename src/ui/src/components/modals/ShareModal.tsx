import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import QRCode from "qrcode";
import { useAppStore } from "../../stores/useAppStore";
import {
  resetLocalServerPairing,
  revokeLocalServerDevice,
  setLocalServerDeviceRole,
  setLocalServerPairingRole,
  stopLocalServer,
  type PairedDevice,
  type RemoteRole,
} from "../../services/tauri";
import { refreshLocalServerPairing } from "../../hooks/useLocalServerPairing";
import { Modal } from "./Modal";
import { PairedDevices, RoleSelect } from "./PairedDevices";
import { effectivePairingRole } from "./sharePairing";
import { useCopyToClipboard } from "../../hooks/useCopyToClipboard";
import shared from "./shared.module.css";
import styles from "./ShareModal.module.css";

export function ShareModal() {
  const { t } = useTranslation("modals");
  const { t: tCommon } = useTranslation("common");
  const closeModal = useAppStore((s) => s.closeModal);
  const connectionString = useAppStore((s) => s.localServerConnectionString);
  const setRunning = useAppStore((s) => s.setLocalServerRunning);
  const setConnectionString = useAppStore((s) => s.setLocalServerConnectionString);
  const pairingRole = useAppStore((s) => s.localServerPairingRole);
  const setPairingRole = useAppStore((s) => s.setLocalServerPairingRole);
  const devices = useAppStore((s) => s.localServerDevices);
  const { copied, copy } = useCopyToClipboard();
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);

  useEffect(() => {
    refreshLocalServerPairing().catch((err) =>
      console.error("Failed to load pairing state:", err),
    );
  }, []);

  useEffect(() => {
    // Render the connection string as a QR on the canvas. The `qrcode` lib
    // draws black pixels on a white quiet-zone background, so the QR stays
    // scannable against the dark modal surround without theme tokens.
    // Errors are surfaced to the console rather than the UI because the
    // copy-paste path (already shown above the QR) is the fallback.
    if (!canvasRef.current || !connectionString) return;
    QRCode.toCanvas(canvasRef.current, connectionString, {
      width: 220,
      margin: 2,
      errorCorrectionLevel: "M",
    }).catch((err) => {
      console.error("Failed to render pairing QR:", err);
    });
  }, [connectionString]);

  const addToast = useAppStore((s) => s.addToast);

  const handleStop = async () => {
    try {
      await stopLocalServer();
      setRunning(false);
      setConnectionString(null);
      closeModal();
    } catch (e) {
      addToast(String(e));
    }
  };

  const handleResetPairing = async () => {
    try {
      const info = await resetLocalServerPairing();
      setRunning(info.running);
      setConnectionString(info.connection_string);
      setPairingRole(info.pairing_role);
      addToast(t("share_reset_done"));
      await refreshLocalServerPairing();
    } catch (e) {
      addToast(String(e));
    }
  };

  const handlePairingRole = async (role: RemoteRole) => {
    try {
      const info = await setLocalServerPairingRole(role);
      setConnectionString(info.connection_string);
      setPairingRole(info.pairing_role);
    } catch (e) {
      addToast(String(e));
    }
  };

  const handleDeviceRole = async (device: PairedDevice, role: RemoteRole) => {
    setBusyId(device.id);
    try {
      await setLocalServerDeviceRole(device.id, role);
      addToast(
        t("share_device_role_changed", {
          name: device.name,
          role: t(`share_role_${role}`),
        }),
      );
      await refreshLocalServerPairing();
    } catch (e) {
      addToast(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleRevoke = async (device: PairedDevice) => {
    setBusyId(device.id);
    try {
      await revokeLocalServerDevice(device.id);
      addToast(t("share_device_revoked", { name: device.name }));
      await refreshLocalServerPairing();
    } catch (e) {
      addToast(String(e));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <Modal title={t("share_title")} onClose={closeModal}>
      <div className={shared.field}>
        <label className={shared.label} htmlFor="share-pairing-role">
          {t("share_pairing_role_label")}
        </label>
        <RoleSelect
          id="share-pairing-role"
          value={effectivePairingRole(pairingRole)}
          disabled={!connectionString}
          ariaLabel={t("share_pairing_role_label")}
          onChange={(role) => void handlePairingRole(role)}
        />
        <div className={shared.smallHint}>
          {t(`share_role_desc_${effectivePairingRole(pairingRole)}`)}
        </div>
      </div>
      <div className={shared.field}>
        <label className={shared.label}>{t("share_conn_label")}</label>
        <div className={shared.inputRow}>
          <input
            className={shared.input}
            value={connectionString ?? ""}
            readOnly
            onClick={(e) => (e.target as HTMLInputElement).select()}
          />
          <button
            type="button"
            className={shared.btn}
            onClick={() => void copy(connectionString ?? "")}
            disabled={!connectionString}
          >
            {copied ? tCommon("copied") : tCommon("copy")}
          </button>
        </div>
        <div className={shared.smallHint}>
          {t("share_conn_hint")}
        </div>
      </div>
      {connectionString ? (
        <div className={shared.field}>
          <label className={shared.label}>{t("share_qr_label")}</label>
          <div className={styles.qrFrame}>
            <canvas ref={canvasRef} className={styles.qrCanvas} aria-label={t("share_qr_alt")} />
          </div>
          <div className={shared.smallHint}>{t("share_qr_hint")}</div>
        </div>
      ) : null}
      <div className={shared.field}>
        <label className={shared.label}>{t("share_devices_label")}</label>
        <PairedDevices
          devices={devices}
          busyId={busyId}
          onRoleChange={(device, role) => void handleDeviceRole(device, role)}
          onRevoke={(device) => void handleRevoke(device)}
        />
        <div className={shared.smallHint}>{t("share_devices_hint")}</div>
      </div>
      <div className={shared.field}>
        <div className={shared.smallHint}>{t("share_reset_hint")}</div>
      </div>
      <div className={shared.actions}>
        <button className={shared.btn} onClick={handleResetPairing}>
          {t("share_reset")}
        </button>
        <button className={shared.btn} onClick={handleStop}>
          {t("share_stop")}
        </button>
        <button className={shared.btnPrimary} onClick={closeModal}>
          {tCommon("done")}
        </button>
      </div>
    </Modal>
  );
}
