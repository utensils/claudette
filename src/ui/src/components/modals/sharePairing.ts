import { REMOTE_ROLES, type RemoteRole } from "../../services/tauri/localServer";

/** Whether `role` is one this build knows (a newer build may write others). */
export function isRemoteRole(role: string | null | undefined): role is RemoteRole {
  return (REMOTE_ROLES as readonly string[]).includes(role ?? "");
}

/** The role a new pairing shows as selected: what the host reports, or
 *  Owner (today's behaviour) when it reports nothing usable. */
export function effectivePairingRole(role: string | null | undefined): RemoteRole {
  return isRemoteRole(role) ? role : "owner";
}

/**
 * A `server.toml` timestamp (`2026-12-09T10:04:00Z`) as a short local date
 * and time. Anything unparseable is shown as stored rather than hidden.
 */
export function formatPairingTime(iso: string, locale: string): string {
  const time = Date.parse(iso);
  if (!iso || Number.isNaN(time)) return iso;
  try {
    return new Intl.DateTimeFormat(locale, {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(new Date(time));
  } catch {
    return new Date(time).toISOString();
  }
}

/** A role's display name for a toast: its translation when this build
 *  knows the role, otherwise the stored spelling. */
export function pairedToastRole(
  role: string,
  roleName: (role: RemoteRole) => string,
): string {
  return isRemoteRole(role) ? roleName(role) : role;
}
