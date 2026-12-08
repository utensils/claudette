import { useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { AgentBackendConfig } from "../../../services/tauri/agentBackends";
import { distinctBackendLabels } from "../../chat/modelRegistry";
import { DEFAULT_OPENAI_API_LABEL } from "../backendApiProtocol";
import { EndpointTabs } from "../EndpointTabs";
import { ApiEndpointAddForm } from "./ApiEndpointAddForm";
import styles from "../Settings.module.css";

/** What the selected endpoint's settings hand back so its tab can rename it. */
export interface EndpointHeadingControls {
  /** The name as currently edited, which may be ahead of what is stored. */
  label: string;
  onRename: (name: string) => void;
}

/** Draws the card's title and tabs; given controls, the selected tab renames. */
export type EndpointHeading = (controls?: EndpointHeadingControls) => ReactNode;

/**
 * The one card for every API endpoint. Endpoints are tabs across its top
 * and the selected one's settings fill the card, so adding a second or a
 * tenth endpoint never adds another card to the page. The plus at the end
 * of the tabs turns the card into the form for a new endpoint.
 *
 * `renderEndpoint` draws the selected endpoint's settings; it is passed in
 * because that renderer lives in `ModelSettings`, which renders this card.
 * It places `heading` at its top and passes it the endpoint's name and a
 * way to change it, since the selected tab is where an endpoint is renamed.
 */
export function ApiEndpointsCard({
  endpoints,
  existingIds,
  canAdd,
  onSaved,
  renderEndpoint,
}: {
  endpoints: readonly AgentBackendConfig[];
  /** Ids of every backend, so a new endpoint's id cannot collide with one. */
  existingIds: readonly string[];
  canAdd: boolean;
  onSaved: (backends: AgentBackendConfig[]) => void;
  renderEndpoint: (endpoint: AgentBackendConfig, heading: EndpointHeading) => ReactNode;
}) {
  const { t } = useTranslation("settings");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  // The tab strip is drawn inside the selected endpoint's settings, which
  // are rebuilt for each endpoint; its scroll position has to outlive that.
  const tabScroll = useRef(0);

  // Until a tab is picked, open on an endpoint that is switched on. A
  // selection whose endpoint has since been removed falls back the same way.
  const selected =
    endpoints.find((endpoint) => endpoint.id === selectedId) ??
    endpoints.find((endpoint) => endpoint.enabled) ??
    endpoints[0];
  if (!selected) return null;

  const heading: EndpointHeading = (controls) => {
    // The selected tab shows the name as it is being edited, so a rename is
    // visible at once rather than after the card's autosave.
    const named = endpoints.map((endpoint) =>
      controls && endpoint.id === selected.id ? { ...endpoint, label: controls.label } : endpoint,
    );
    const display = distinctBackendLabels(named);
    return (
      <>
        <div className={styles.settingLabel}>{t("models_backend_api_endpoints")}</div>
        <EndpointTabs
          tabs={named.map((endpoint) => ({
            id: endpoint.id,
            label: endpoint.label,
            display: display.get(endpoint.id) ?? endpoint.label,
            enabled: endpoint.enabled,
          }))}
          selectedId={selected.id}
          adding={adding}
          canAdd={canAdd}
          scrollMemory={tabScroll}
          rename={
            controls && { fallback: DEFAULT_OPENAI_API_LABEL, onRename: controls.onRename }
          }
          onSelect={(id) => {
            setSelectedId(id);
            setAdding(false);
          }}
          onAdd={() => setAdding(true)}
        />
      </>
    );
  };

  if (adding) {
    return (
      <ApiEndpointAddForm
        heading={heading()}
        existingIds={existingIds}
        onSaved={onSaved}
        onDone={(createdId) => {
          setAdding(false);
          if (createdId) setSelectedId(createdId);
        }}
      />
    );
  }

  return <>{renderEndpoint(selected, heading)}</>;
}
