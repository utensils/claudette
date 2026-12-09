import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/useAppStore";
import {
  LOCAL_SERVER_DEVICE_PAIRED_EVENT,
  LOCAL_SERVER_PAIRING_CHANGED_EVENT,
  getLocalServerStatus,
  listLocalServerDevices,
  type LocalServerPairingChanged,
  type PairedDevice,
} from "../services/tauri";
import { pairedToastRole } from "../components/modals/sharePairing";

/** Reload sharing status, the next pairing's role and the paired devices. */
export async function refreshLocalServerPairing(): Promise<void> {
  const [info, devices] = await Promise.all([
    getLocalServerStatus(),
    listLocalServerDevices(),
  ]);
  const store = useAppStore.getState();
  store.setLocalServerRunning(info.running);
  store.setLocalServerConnectionString(info.connection_string);
  store.setLocalServerPairingRole(info.pairing_role);
  store.setLocalServerDevices(devices);
}

/**
 * Keep the Share modal's connection string and device list current. A
 * pairing uses the connection string up, so the host announces the new one
 * (and any device or role change) with an event.
 */
export function useLocalServerPairing() {
  const { t } = useTranslation("modals");
  useEffect(() => {
    // A new device paired: say who, and with which role.
    const unlistenPaired = listen<PairedDevice>(
      LOCAL_SERVER_DEVICE_PAIRED_EVENT,
      (event) => {
        const { name, role } = event.payload;
        useAppStore.getState().addToast(
          t("share_device_paired", {
            name,
            role: pairedToastRole(role, (known) => t(`share_role_${known}`)),
          }),
        );
      },
    );
    const unlisten = listen<LocalServerPairingChanged>(
      LOCAL_SERVER_PAIRING_CHANGED_EVENT,
      (event) => {
        const store = useAppStore.getState();
        store.setLocalServerConnectionString(event.payload.connection_string);
        listLocalServerDevices()
          .then(store.setLocalServerDevices)
          .catch((err) => console.error("Failed to load paired devices:", err));
      },
    );
    return () => {
      void unlisten.then((fn) => fn());
      void unlistenPaired.then((fn) => fn());
    };
  }, [t]);
}
