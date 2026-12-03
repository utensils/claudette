import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Plus, Search as SearchIcon, X } from "lucide-react";
import type { AgentBackendConfig } from "../../services/tauri";
import {
  addCustomModels,
  backendModelRows,
  filterModelRows,
  formatContextWindow,
  removeCustomModel,
  setModelsSelected,
} from "./backendModelSelection";
import styles from "./BackendModelList.module.css";

/**
 * The model checklist of a backend card: every model the endpoint reports,
 * each with a box that decides whether it reaches the chat model picker.
 * Everything starts checked, so a short catalog needs no attention, while
 * one with hundreds of models can be cut down with the filter and the bulk
 * actions. Model ids the endpoint doesn't report are added from the footer
 * and sit in the same list, marked as custom.
 */
export function BackendModelList({
  backend,
  onChange,
}: {
  backend: AgentBackendConfig;
  onChange: (patch: Partial<AgentBackendConfig>) => void;
}) {
  const { t } = useTranslation("settings");
  const titleId = useId();
  const listRef = useRef<HTMLUListElement>(null);
  const [query, setQuery] = useState("");
  const [selectedOnly, setSelectedOnly] = useState(false);
  const [adding, setAdding] = useState(false);
  const [draftId, setDraftId] = useState("");

  const rows = backendModelRows(backend);
  const visible = filterModelRows(rows, query, selectedOnly);
  const selectedCount = rows.filter((row) => row.selected).length;
  const visibleIds = visible.map((row) => row.id);
  const allVisibleSelected = visible.every((row) => row.selected);
  // "None" leaves the default model checked, so it has nothing to do once
  // that is the only checked row in view.
  const noneVisibleSelected = visible.every((row) => !row.selected || row.isDefault);

  const setSelected = (ids: readonly string[], selected: boolean) =>
    onChange({ hidden_models: setModelsSelected(backend, ids, selected) });

  const commitCustom = (text: string) => {
    if (!text.trim()) return;
    onChange(addCustomModels(backend, text));
    // Custom rows sit at the top; make sure the new one is in view.
    setQuery("");
    setSelectedOnly(false);
    listRef.current?.scrollTo({ top: 0 });
  };

  const handleDraftChange = (value: string) => {
    // A comma (or a pasted list) commits everything before the last
    // separator and keeps typing whatever follows it.
    const cut = Math.max(value.lastIndexOf(","), value.lastIndexOf("\n"));
    if (cut === -1) {
      setDraftId(value);
      return;
    }
    commitCustom(value.slice(0, cut));
    setDraftId(value.slice(cut + 1).trimStart());
  };

  const closeAdd = () => {
    setAdding(false);
    setDraftId("");
  };

  return (
    <section className={styles.panel} aria-labelledby={titleId}>
      <div className={styles.heading}>
        <span id={titleId} className={styles.title}>
          {t("models_backend_models")}
        </span>
        {rows.length > 0 && (
          <span className={styles.count}>
            {t("models_backend_list_count", {
              shown: selectedCount,
              total: rows.length,
            })}
          </span>
        )}
      </div>

      <div className={styles.box}>
        {rows.length > 0 && (
          <div className={styles.toolbar}>
            <SearchIcon size={14} className={styles.searchIcon} aria-hidden />
            <input
              type="search"
              className={styles.search}
              value={query}
              placeholder={t("models_backend_filter_placeholder", { count: rows.length })}
              aria-label={t("models_backend_filter_placeholder", { count: rows.length })}
              onChange={(e) => setQuery(e.target.value)}
            />
            <div className={styles.actions}>
              <button
                type="button"
                className={styles.textBtn}
                aria-pressed={selectedOnly}
                onClick={() => setSelectedOnly((on) => !on)}
              >
                {t("models_backend_list_selected_only")}
              </button>
              <span className={styles.toolbarRule} aria-hidden />
              <button
                type="button"
                className={styles.textBtn}
                disabled={visible.length === 0 || allVisibleSelected}
                onClick={() => setSelected(visibleIds, true)}
              >
                {t("models_backend_list_select_all")}
              </button>
              <button
                type="button"
                className={styles.textBtn}
                disabled={visible.length === 0 || noneVisibleSelected}
                onClick={() => setSelected(visibleIds, false)}
              >
                {t("models_backend_list_select_none")}
              </button>
            </div>
          </div>
        )}

        {visible.length > 0 ? (
          <ul ref={listRef} className={styles.rows}>
            {visible.map((row) => (
              <li key={row.id} className={styles.item}>
                <label
                  className={`${styles.row}${row.selected ? "" : ` ${styles.rowOff}`}`}
                  title={row.isDefault ? t("models_backend_list_default_hint") : undefined}
                >
                  <input
                    type="checkbox"
                    className={styles.checkInput}
                    checked={row.selected}
                    disabled={row.isDefault}
                    onChange={(e) => setSelected([row.id], e.target.checked)}
                  />
                  <span className={styles.checkBox} aria-hidden>
                    <Check size={12} strokeWidth={3} />
                  </span>
                  <span className={styles.name}>{row.label}</span>
                  {row.isDefault && (
                    <span className={styles.badge}>
                      {t("models_backend_list_default_badge")}
                    </span>
                  )}
                  {row.custom && (
                    <span className={`${styles.badge} ${styles.badgeCustom}`}>
                      {t("models_backend_list_custom_badge")}
                    </span>
                  )}
                  {row.contextWindowTokens !== null && (
                    <span className={styles.context}>
                      {formatContextWindow(row.contextWindowTokens)}
                    </span>
                  )}
                </label>
                {row.custom && (
                  <button
                    type="button"
                    className={styles.remove}
                    aria-label={t("models_backend_list_remove", { id: row.id })}
                    title={t("models_backend_list_remove", { id: row.id })}
                    onClick={() => onChange(removeCustomModel(backend, row.id))}
                  >
                    <X size={14} aria-hidden />
                  </button>
                )}
              </li>
            ))}
          </ul>
        ) : (
          <div className={styles.empty}>
            {rows.length === 0
              ? t("models_backend_list_empty")
              : t("models_backend_filter_no_match")}
          </div>
        )}

        <div className={styles.footer}>
          {adding ? (
            <form
              className={styles.addForm}
              onSubmit={(e) => {
                e.preventDefault();
                commitCustom(draftId);
                setDraftId("");
              }}
            >
              <input
                className={styles.addInput}
                value={draftId}
                autoFocus
                spellCheck={false}
                autoCapitalize="off"
                autoCorrect="off"
                placeholder={t("models_backend_list_add_placeholder")}
                aria-label={t("models_backend_list_add_placeholder")}
                onChange={(e) => handleDraftChange(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    closeAdd();
                  }
                }}
              />
              <button
                type="submit"
                className={styles.addSubmit}
                disabled={!draftId.trim()}
              >
                {t("models_backend_list_add_submit")}
              </button>
              <button type="button" className={styles.textBtn} onClick={closeAdd}>
                {t("models_backend_list_add_done")}
              </button>
            </form>
          ) : (
            <>
              <button
                type="button"
                className={styles.addBtn}
                onClick={() => setAdding(true)}
              >
                <Plus size={14} aria-hidden />
                {t("models_backend_list_add")}
              </button>
              <span className={styles.footerHint}>
                {t("models_backend_list_add_hint")}
              </span>
            </>
          )}
        </div>
      </div>
    </section>
  );
}
