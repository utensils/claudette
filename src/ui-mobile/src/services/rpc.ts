import { invoke } from "@tauri-apps/api/core";
import type {
  ActiveConnection,
  EnrolProgress,
  EnrolStarted,
  RelayDevice,
  RelayStatus,
  SignInProgress,
  SignInStarted,
} from "../types";

// Thin wrappers around the relay commands, which only the Relay screen
// uses. Everything else goes through `client/` (so the mock host can stand in).

// ---------- Relay (#1122) ----------

export function relayStatus(): Promise<RelayStatus> {
  return invoke<RelayStatus>("relay_status");
}

// `code` absent: `linkOrUrl` is an enrolment link from a QR code.
// `replace`: remove this phone's current relay enrolment first.
export function relayBeginEnrol(
  linkOrUrl: string,
  code?: string,
  replace = false,
): Promise<EnrolStarted> {
  return invoke<EnrolStarted>("relay_begin_enrol", {
    linkOrUrl,
    code: code ?? null,
    replace,
  });
}

export function relayPollEnrol(): Promise<EnrolProgress> {
  return invoke<EnrolProgress>("relay_poll_enrol");
}

export function relayConfirmEnrol(matches: boolean): Promise<EnrolProgress> {
  return invoke<EnrolProgress>("relay_confirm_enrol", { matches });
}

export function relayStartSignIn(
  relayUrl: string,
  replace = false,
): Promise<SignInStarted> {
  return invoke<SignInStarted>("relay_start_sign_in", { relayUrl, replace });
}

export function relayPollSignIn(): Promise<SignInProgress> {
  return invoke<SignInProgress>("relay_poll_sign_in");
}

export function relayCancel(): Promise<void> {
  return invoke<void>("relay_cancel");
}

export function relayDevices(): Promise<RelayDevice[]> {
  return invoke<RelayDevice[]>("relay_devices");
}

export function relayConnect(deviceId: string): Promise<ActiveConnection> {
  return invoke<ActiveConnection>("relay_connect", { deviceId });
}

// Turning off keeps the enrolment; turning on resumes it.
export function relayTurnOff(): Promise<void> {
  return invoke<void>("relay_turn_off");
}

export function relayTurnOn(): Promise<void> {
  return invoke<void>("relay_turn_on");
}

// Remove the relay from this phone (new key next time) so it can be
// added to an account again.
export function relayReset(): Promise<void> {
  return invoke<void>("relay_reset");
}

// Close a live connection without forgetting it.
export function disconnect(id: string): Promise<void> {
  return invoke<void>("disconnect", { id });
}
