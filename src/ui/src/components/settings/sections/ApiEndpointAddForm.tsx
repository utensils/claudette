import { useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  saveAgentBackend,
  saveAgentBackendSecret,
  testAgentBackend,
  type AgentBackendConfig,
} from "../../../services/tauri/agentBackends";
import { buildApiEndpointBackend, normalizeEndpointUrl } from "../apiEndpoints";
import styles from "../Settings.module.css";

/**
 * The API endpoints card while a new endpoint is being entered: a Base URL
 * and a key become a new endpoint, tested straight away so it arrives with
 * its protocol detected and its models listed.
 *
 * `heading` is the card's title and tab strip, drawn by the card itself so
 * the form sits in the same frame as an existing endpoint's settings.
 * `onDone` reports the id of the endpoint that now exists, if any.
 */
export function ApiEndpointAddForm({
  heading,
  existingIds,
  onSaved,
  onDone,
}: {
  heading: ReactNode;
  existingIds: readonly string[];
  onSaved: (backends: AgentBackendConfig[]) => void;
  onDone: (createdId: string | null) => void;
}) {
  const { t } = useTranslation("settings");
  const [baseUrl, setBaseUrl] = useState("");
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Once the endpoint is stored, a retry after a failed test must update
  // that card rather than add a second one.
  const createdId = useRef<string | null>(null);

  const finish = () => onDone(createdId.current);

  const submit = async () => {
    const url = normalizeEndpointUrl(baseUrl);
    if (!url) {
      setError(t("models_endpoint_add_required"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const next = buildApiEndpointBackend({ baseUrl: url, existingIds });
      if (createdId.current) {
        next.id = createdId.current;
        next.auth_ref = `agent-backend:${next.id}`;
      }
      let saved = await saveAgentBackend(next);
      createdId.current = next.id;
      onSaved(saved);
      const key = secret.trim();
      if (!key) {
        // Without a key there is nothing to test yet; the card takes it later.
        finish();
        return;
      }
      await saveAgentBackendSecret({ backend_id: next.id, value: key });
      try {
        const result = await testAgentBackend(next.id);
        if (result.backends) {
          saved = result.backends;
          onSaved(saved);
        }
        if (!result.ok) {
          setError(t("models_endpoint_add_test_failed", { error: result.message }));
          return;
        }
      } catch (e) {
        setError(t("models_endpoint_add_test_failed", { error: String(e) }));
        return;
      }
      finish();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className={styles.settingRow}
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <div className={styles.settingInfo}>
        {heading}
        <div className={styles.settingDescription}>{t("models_endpoint_add_desc")}</div>
        {error && (
          <div className={styles.backendError} role="alert">
            {error}
          </div>
        )}
        <div className={`${styles.backendForm} ${styles.backendFormPairs}`}>
          <label className={styles.backendField}>
            <span className={styles.backendFieldLabel}>{t("models_backend_base_url")}</span>
            <input
              className={styles.input}
              value={baseUrl}
              autoFocus
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              placeholder="https://example.com/v1"
              onChange={(e) => setBaseUrl(e.target.value)}
            />
          </label>
          <label className={styles.backendField}>
            <span className={styles.backendFieldLabel}>{t("models_backend_secret")}</span>
            <input
              className={styles.input}
              type="password"
              value={secret}
              placeholder={t("models_backend_secret")}
              onChange={(e) => setSecret(e.target.value)}
            />
          </label>
        </div>
      </div>
      <div className={styles.settingControl}>
        <div className={styles.backendActions}>
          <button type="submit" className={styles.iconBtn} disabled={busy}>
            {t("models_endpoint_add_submit")}
          </button>
          <button type="button" className={styles.iconBtn} onClick={finish} disabled={busy}>
            {t(createdId.current ? "models_endpoint_add_close" : "models_endpoint_add_cancel")}
          </button>
        </div>
      </div>
    </form>
  );
}
