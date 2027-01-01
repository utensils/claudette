import i18n from "../i18n";
import { parseRoleRefusal, type Role } from "./access";
import { asRecord, str } from "./decode";
import { isAlreadyDecidedMessage } from "./factories";
import { isNoLongerPendingMessage } from "./provisional";

// Every way a typed RPC call fails, as one union. `send_rpc` rejects with
// B1's object `{kind: "offline", connection_id, message}` when the link is
// not up (the request was not sent), and with a bare string for anything
// the host said; the strings are classified here so screens can branch on
// `kind` instead of matching text.

export type RpcError =
  /** Not sent: the connection is not up. Nothing is queued. */
  | { kind: "offline"; connectionId: string; message: string }
  /** The host refused this device. `actual` is this phone's role, when the
   *  refusal says it. */
  | { kind: "forbidden"; message: string; required: Role | null; actual: Role | null }
  /** The host does not serve the method (an older host). */
  | { kind: "unknown_method"; method: string; message: string }
  /** The item was already answered or withdrawn (A1, provisional text). */
  | { kind: "no_longer_pending"; message: string }
  /** A factory decision was already made, here or elsewhere: refetch, don't retry. */
  | { kind: "already_decided"; message: string }
  /** Any other host error, or a reply the client could not read. */
  | { kind: "server"; message: string };

/** What a typed call rejects with. `error` is the classified failure. */
export class RpcFailure extends Error {
  readonly error: RpcError;
  constructor(error: RpcError) {
    super(error.message);
    this.name = "RpcFailure";
    this.error = error;
  }
}

const UNKNOWN_METHOD = /^Unknown method: (\S+)/;

/** Classify whatever `send_rpc` (or any command) rejected with. */
export function toRpcError(raw: unknown): RpcError {
  if (raw instanceof RpcFailure) return raw.error;
  const obj = asRecord(raw);
  if (obj && str(obj, "kind") === "offline") {
    return {
      kind: "offline",
      connectionId: str(obj, "connection_id") ?? "",
      message: str(obj, "message") ?? i18n.t("client_not_connected"),
    };
  }
  const message =
    typeof raw === "string"
      ? raw
      : raw instanceof Error
        ? raw.message
        : (obj && str(obj, "message")) ?? String(raw);
  const unknown = UNKNOWN_METHOD.exec(message);
  if (unknown) return { kind: "unknown_method", method: unknown[1], message };
  if (message.startsWith("Forbidden: ")) {
    const refusal = parseRoleRefusal(message);
    return {
      kind: "forbidden",
      message,
      required: refusal?.required ?? null,
      actual: refusal?.actual ?? null,
    };
  }
  if (isNoLongerPendingMessage(message)) return { kind: "no_longer_pending", message };
  if (isAlreadyDecidedMessage(message)) return { kind: "already_decided", message };
  return { kind: "server", message };
}

// What the phone's own storage layer says (src-mobile's secret_storage.rs and
// android.rs), wrapped in whichever command failed on it.
const STORAGE_FAILURES = [
  ["could not be saved to the phone's storage", "storage_not_saved"],
  ["the store's file could not be read", "storage_not_read"],
  ["Android's secure storage did not answer", "storage_no_answer"],
] as const;

/**
 * Text for an error of any shape. Old screens used `String(e)`, which
 * renders B1's offline object as `[object Object]`.
 */
export function errorMessage(e: unknown): string {
  const { message } = toRpcError(e);
  const storage = STORAGE_FAILURES.find(([text]) => message.includes(text));
  return storage ? i18n.t(storage[1]) : message;
}
