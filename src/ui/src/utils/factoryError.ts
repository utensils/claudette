/** What Tauri puts before the reason when it refuses a command's arguments:
 *  names that mean nothing to a reader. */
const INVOKE_PREFIX = /^invalid args `[^`]*` for command `[^`]*`:\s*/;

/** Text for a rejected factory command: `{ code, message }`, an `Error`, or a string. */
export function factoryErrorMessage(err: unknown): string {
  if (typeof err === "string") return err.replace(INVOKE_PREFIX, "");
  if (err instanceof Error) return err.message;
  if (err && typeof err === "object" && "message" in err) {
    const m = (err as { message: unknown }).message;
    if (typeof m === "string") return m;
  }
  return String(err);
}

/** The stable `code` of a rejected factory command, when it carries one. */
export function factoryErrorCode(err: unknown): string | null {
  if (err && typeof err === "object" && "code" in err) {
    const c = (err as { code: unknown }).code;
    if (typeof c === "string") return c;
  }
  return null;
}
