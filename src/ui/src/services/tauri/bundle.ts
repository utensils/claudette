import { invoke } from "@tauri-apps/api/core";
import type {
  BundleImportOptions,
  BundleImportPreview,
  BundleImportResult,
  ExportSelection,
} from "../../types/bundle";

export function exportClaudetteBundle(selection: ExportSelection): Promise<string> {
  return invoke("export_claudette_bundle", { selection });
}

export function previewClaudetteBundleImport(rawJson: string): Promise<BundleImportPreview> {
  return invoke("preview_claudette_bundle_import", { rawJson });
}

export function applyClaudetteBundleImport(
  rawJson: string,
  options?: BundleImportOptions,
): Promise<BundleImportResult> {
  return invoke("apply_claudette_bundle_import", { rawJson, options });
}

export function writeBundleFile(path: string, contents: string): Promise<void> {
  return invoke("write_bundle_file", { path, contents });
}

export function readBundleFile(path: string): Promise<string> {
  return invoke("read_bundle_file", { path });
}
