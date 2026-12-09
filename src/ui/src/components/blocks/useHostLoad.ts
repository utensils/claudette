import { useEffect, useState, type DependencyList } from "react";
import { SpecError } from "./fields";
import { useBlockHost } from "./host";

export type HostLoad<T> =
  | { status: "loading" }
  | { status: "error"; error: string }
  | { status: "ready"; value: T };

/**
 * Run a host read when the block mounts or `deps` change. A failure becomes
 * `Couldn't read <path>: <detail>`, unless it is a `SpecError`, whose
 * message is already written for the user.
 */
export function useHostLoad<T>(path: string, load: () => Promise<T>, deps: DependencyList): HostLoad<T> {
  const { t } = useBlockHost();
  const [state, setState] = useState<HostLoad<T>>({ status: "loading" });
  useEffect(() => {
    let cancelled = false;
    setState({ status: "loading" });
    load().then(
      (value) => {
        if (!cancelled) setState({ status: "ready", value });
      },
      (e: unknown) => {
        if (cancelled) return;
        const detail = e instanceof Error ? e.message : String(e);
        setState({
          status: "error",
          error: e instanceof SpecError ? detail : t("rich_block_read_failed", { path, error: detail }),
        });
      },
    );
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
  return state;
}
