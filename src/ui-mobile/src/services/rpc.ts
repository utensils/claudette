import type { MobileClient } from "../client";
import type {
  ActiveConnection,
  EnrolProgress,
  EnrolStarted,
  RelayDevice,
  RelayStatus,
  SignInProgress,
  SignInStarted,
} from "../types";

// Thin wrappers around the relay commands, which only the Relay screen uses.
// They go through `client.command`, so the mock host can stand in for Rust.

export function relayApi(client: MobileClient) {
  const call = <T,>(name: string, args?: Record<string, unknown>) => client.command<T>(name, args);
  // Commands that close the live relayed sessions on the way (with `ends`),
  // even if they then fail: the client must not go on showing one.
  const endingSessions = <T,>(ends: boolean, reply: Promise<T>): Promise<T> =>
    ends ? reply.finally(() => client.removeRelayed()) : reply;
  return {
    relayStatus: () => call<RelayStatus>("relay_status"),
    // `code` absent: `linkOrUrl` is an enrolment link from a QR code.
    // `replace`: remove this phone's current relay enrolment first.
    relayBeginEnrol: (linkOrUrl: string, code?: string, replace = false) =>
      endingSessions(replace, call<EnrolStarted>("relay_begin_enrol", { linkOrUrl, code: code ?? null, replace })),
    relayPollEnrol: () => call<EnrolProgress>("relay_poll_enrol"),
    relayConfirmEnrol: (matches: boolean) => call<EnrolProgress>("relay_confirm_enrol", { matches }),
    relayStartSignIn: (relayUrl: string, replace = false) =>
      endingSessions(replace, call<SignInStarted>("relay_start_sign_in", { relayUrl, replace })),
    relayPollSignIn: () => call<SignInProgress>("relay_poll_sign_in"),
    relayCancel: () => call<void>("relay_cancel"),
    relayDevices: () => call<RelayDevice[]>("relay_devices"),
    relayConnect: (deviceId: string): Promise<ActiveConnection> => client.connectRelayed(deviceId),
    // Turning off keeps the enrolment; turning on resumes it.
    relayTurnOff: () => endingSessions(true, call<void>("relay_turn_off")),
    relayTurnOn: () => call<void>("relay_turn_on"),
    // Remove the relay from this phone (new key next time) so it can be added to an account again.
    relayReset: () => endingSessions(true, call<void>("relay_reset")),
    // Close a live connection without forgetting it.
    disconnect: (id: string) => call<void>("disconnect", { id }),
  };
}
