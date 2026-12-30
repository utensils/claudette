import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { useRelayStatus } from "../../hooks/useRelayStatus";
import type { RemoteConnectionInfo } from "../../types/remote";
import type { RelayOwnDevice } from "../../types/relay";
import {
  isConnectable,
  otherDevices,
  relayConnectionId,
  relayConnectionName,
  relayConnectErrorText,
  relayErrorText,
  showMyMachines,
  toRelayUiError,
} from "../relay/relayModel";
import { markRelaySessionEnded } from "../relay/relaySessionEnded";
import { RemoteConnectionGroup } from "./RemoteSections";
import { connectRelayDevice, disconnectRelayDevice } from "./relayConnectionActions";
import styles from "./Sidebar.module.css";

/** Rust's `relay-session-ended` event, forwarded from a relayed session. */
const SESSION_ENDED_EVENT = "relay-session-ended";

interface SessionEndedPayload {
  reason?: string;
  remote_connection_id?: string;
}

/** The connection entry a relayed session to `device` is shown under. */
function deviceConnection(device: RelayOwnDevice): RemoteConnectionInfo {
  return {
    id: relayConnectionId(device.device_id),
    name: device.name,
    host: "",
    port: 0,
    session_token: null,
    cert_fingerprint: null,
    auto_connect: false,
    created_at: "",
  };
}

/**
 * "My machines": the relay account's other devices with presence. Opening
 * one connects through the relay and shows its repositories and workspaces
 * like a paired server's. Renders nothing unless this device is enrolled.
 */
export function MyMachines() {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const status = useRelayStatus();
  const activeRemoteIds = useAppStore((s) => s.activeRemoteIds);
  const connectingIds = useAppStore((s) => s.relayConnectingIds);
  const addToast = useAppStore((s) => s.addToast);

  // A device that was removed goes offline, which empties the device list,
  // often before its session's end is announced. Keep the last known names.
  const names = useRef(new Map<string, string>());
  useEffect(() => {
    for (const d of status?.devices ?? []) {
      names.current.set(relayConnectionId(d.device_id), d.name);
    }
  }, [status]);

  useEffect(() => {
    const unlisten = listen<SessionEndedPayload>(SESSION_ENDED_EVENT, (event) => {
      const id = event.payload.remote_connection_id;
      if (!id) return;
      markRelaySessionEnded(id);
      const name =
        relayConnectionName(useAppStore.getState().relayStatus, id) ??
        names.current.get(id) ??
        id;
      const reason = relayErrorText(tSettings, {
        code: event.payload.reason ?? "ended_by_host",
        message: event.payload.reason ?? "",
      });
      useAppStore.getState().addToast(t("my_machines_session_ended", { name, reason }));
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [t, tSettings]);

  // Being removed also shows without an open session: the relay status then
  // carries it. A session that was open reports its own end above; Rust
  // decides that reason (`src/relay/session/own_access.rs`).
  const errorCode = status?.error?.code ?? null;
  const lastErrorCode = useRef<string | null>(null);
  useEffect(() => {
    const previous = lastErrorCode.current;
    lastErrorCode.current = errorCode;
    if (errorCode === "device_revoked" && previous !== errorCode) {
      addToast(relayErrorText(tSettings, { code: errorCode, message: "" }));
    }
  }, [errorCode, addToast, tSettings]);

  if (!showMyMachines(status)) return null;

  const connect = async (device: RelayOwnDevice) => {
    try {
      await connectRelayDevice(device.device_id);
    } catch (e) {
      addToast(
        t("my_machines_connect_failed", {
          name: device.name,
          reason: relayConnectErrorText(tSettings, toRelayUiError(e)),
        }),
      );
    }
  };

  const disconnect = async (device: RelayOwnDevice) => {
    try {
      await disconnectRelayDevice(device.device_id);
    } catch (e) {
      addToast(t("remote_action_failed", { error: String(e) }));
    }
  };

  return (
    <div className={styles.remoteSection} data-testid="my-machines">
      <div className={`${styles.repoHeader} ${styles.remoteHeader}`}>
        <span className={`${styles.repoName} ${styles.sectionLabel}`}>{t("my_machines_section")}</span>
      </div>
      {otherDevices(status).map((device) => {
        const conn = deviceConnection(device);
        const reachable = isConnectable(device);
        return (
          <RemoteConnectionGroup
            key={device.device_id}
            conn={conn}
            isActive={activeRemoteIds.includes(conn.id)}
            isConnecting={connectingIds.includes(device.device_id)}
            isReconnecting={false}
            onConnect={() => void connect(device)}
            onDisconnect={() => void disconnect(device)}
            onCancelReconnect={() => undefined}
            connectDisabled={!reachable}
            connectTitle={
              !device.online
                ? t("my_machines_offline")
                : reachable
                  ? t("my_machines_connect", { name: device.name })
                  : t("my_machines_not_connectable")
            }
          />
        );
      })}
    </div>
  );
}
