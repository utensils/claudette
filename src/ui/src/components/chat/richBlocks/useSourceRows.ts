import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { readWorkspaceFile } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { SpecError } from "../../blocks/fields";
import { rowsFromSource } from "../../blocks/tableData";
import type { TableSpec, TableRow } from "../../blocks/types";

export type SourceRowsState =
  | { status: "inline" }
  | { status: "loading" }
  | { status: "error"; error: string }
  | { status: "ready"; rows: TableRow[]; total: number; fileTruncated: boolean };

/**
 * Rows for a table whose `source` names a workspace file. The chat transcript
 * always shows the selected workspace, so its id is where the file lives.
 * Path safety (no absolute, `..` or URL) is already enforced by the parser.
 */
export function useSourceRows(spec: TableSpec): SourceRowsState {
  const { t } = useTranslation("chat");
  const workspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const { source, columns } = spec;
  const [state, setState] = useState<SourceRowsState>(
    source ? { status: "loading" } : { status: "inline" },
  );

  useEffect(() => {
    if (!source) {
      setState({ status: "inline" });
      return;
    }
    if (!workspaceId) {
      setState({ status: "error", error: t("rich_block_no_workspace", { path: source }) });
      return;
    }
    let cancelled = false;
    setState({ status: "loading" });
    readWorkspaceFile(workspaceId, source)
      .then((file) => {
        if (cancelled) return;
        if (file.is_binary || file.content === null) {
          setState({ status: "error", error: t("rich_block_source_binary", { path: source }) });
          return;
        }
        const { rows, total } = rowsFromSource(source, file.content, columns, file.truncated);
        setState({ status: "ready", rows, total, fileTruncated: file.truncated });
      })
      .catch((e: unknown) => {
        if (cancelled) return;
        const detail = e instanceof SpecError || e instanceof Error ? e.message : String(e);
        setState({
          status: "error",
          error: e instanceof SpecError ? detail : t("rich_block_read_failed", { path: source, error: detail }),
        });
      });
    return () => {
      cancelled = true;
    };
  }, [source, columns, workspaceId, t]);

  return state;
}
