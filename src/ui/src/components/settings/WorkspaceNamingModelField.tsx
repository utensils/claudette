import { useTranslation } from "react-i18next";
import type { AgentBackendConfig } from "../../services/tauri";
import { SearchableSelect } from "./SearchableSelect";
import {
  defaultAutoNamingModel,
  namingModelOptionsForBackend,
} from "./workspaceNamingModel";
import styles from "./Settings.module.css";

interface WorkspaceNamingModelFieldProps {
  backend: AgentBackendConfig;
  value: string;
  onChange: (model: string) => void;
  /** Render a `<SearchableSelect>` even before discovery populates models. */
  isDiscoveryBackend?: boolean;
}

export function WorkspaceNamingModelField({
  backend,
  value,
  onChange,
  isDiscoveryBackend = false,
}: WorkspaceNamingModelFieldProps) {
  const { t } = useTranslation("settings");
  const options = namingModelOptionsForBackend(backend, value);
  const autoModel = defaultAutoNamingModel(backend);
  const autoLabel = autoModel
    ? t("models_backend_naming_model_auto_model", { model: autoModel.label })
    : t("models_backend_naming_model_auto");

  const useSelect =
    backend.kind === "anthropic" || isDiscoveryBackend || options.length > 0;

  if (useSelect) {
    const labelId = `${backend.id}-naming-model-label`;
    return (
      <div className={styles.backendField}>
        <span id={labelId} className={styles.backendFieldLabel}>
          {t("models_backend_naming_model")}
        </span>
        <SearchableSelect
          options={options.map((model) => ({
            value: model.id,
            label: model.label,
          }))}
          value={value}
          onChange={onChange}
          autoOption={{ value: "", label: autoLabel }}
          ariaLabelledBy={labelId}
        />
      </div>
    );
  }

  return (
    <label className={styles.backendField}>
      <span className={styles.backendFieldLabel}>
        {t("models_backend_naming_model")}
      </span>
      <input
        className={styles.input}
        value={value}
        placeholder={autoLabel}
        onChange={(e) => onChange(e.target.value)}
      />
    </label>
  );
}
