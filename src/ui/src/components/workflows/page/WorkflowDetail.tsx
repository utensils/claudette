import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { writeText as clipboardWriteText } from "@tauri-apps/plugin-clipboard-manager";
import type { ListedBot } from "../../../types/bots";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";
import { Button, Icon, Surface } from "../../ui";
import { readWorkflow, WorkflowMap } from "../map";
import { issueText } from "./issueText";
import { descriptionOf, titleOf } from "./pageModel";
import { StepPanel } from "./StepPanel";
import styles from "./Workflows.module.css";

interface WorkflowDetailProps {
  listed: ListedWorkflow;
  /** As it is shown: translated for a built-in, or whatever of a broken one parses. */
  definition: unknown;
  bots: ListedBot[] | null;
  onBack: () => void;
  onEdit: (listed: ListedWorkflow) => void;
  onDuplicate: (listed: ListedWorkflow) => void;
  onExport: (listed: ListedWorkflow) => void;
  onDelete: (listed: ListedWorkflow) => void;
  /** Open the editor on `definition`, which has another bot in it. */
  onSwapBot: (definition: WorkflowDefinition) => void;
}

/** One workflow: its map, and the selected step in words. */
export function WorkflowDetail(props: WorkflowDetailProps) {
  const { listed, definition, bots, onBack } = props;
  const { t } = useTranslation("workflows");
  const { t: tCommon } = useTranslation("common");
  const model = useMemo(() => readWorkflow(definition), [definition]);
  const [picked, setPicked] = useState<string | null>(null);
  const selected =
    picked !== null && model.steps.has(picked)
      ? picked
      : model.steps.has(model.start)
        ? model.start
        : (model.steps.keys().next().value ?? null);
  const [showJson, setShowJson] = useState(listed.definition === null);
  const [copied, setCopied] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const keep = useRef<HTMLButtonElement>(null);
  const del = useRef<HTMLButtonElement>(null);
  const split = useRef<HTMLDivElement>(null);
  const wasConfirming = useRef(false);

  useEffect(() => heading.current?.focus(), []);
  useEffect(() => {
    if (confirming) keep.current?.focus();
    else if (wasConfirming.current) del.current?.focus();
    wasConfirming.current = confirming;
  }, [confirming]);

  // In a narrow window the panel is held over the bottom of the map: move the
  // chosen step out from under it (its scroll margin says by how much).
  const choose = (id: string) => {
    setPicked(id);
    split.current?.querySelector(`[data-step="${CSS.escape(id)}"]`)?.scrollIntoView({ block: "nearest" });
  };

  // The file as written: never the translated copy.
  const json = listed.definition ? JSON.stringify(listed.definition, null, 2) : (listed.raw_json ?? "");
  const copy = () => {
    void clipboardWriteText(json)
      .catch(() => navigator.clipboard?.writeText(json).catch(() => {}))
      .then(() => setCopied(true));
  };
  const description = descriptionOf(definition);
  const editable = listed.source === "app";

  return (
    <div className={styles.detail} data-testid="workflow-detail">
      <header className={styles.header}>
        <div className={styles.headerText}>
          <button type="button" className={styles.back} data-field="back" onClick={onBack}>
            <Icon name="chevron-left" size={14} />
            {t("title")}
          </button>
          <h1 ref={heading} tabIndex={-1} className={styles.title}>
            {titleOf(definition, listed) || t("untitled")}
          </h1>
          {description && <p className={styles.lead}>{description}</p>}
          <p className={styles.meta}>
            {t(`source.${listed.source}`)}
            {listed.origin_path && <span className={styles.path}> · {listed.origin_path}</span>}
          </p>
          {listed.shadowed_by && (
            <p className={styles.warning}>
              <Icon name="warning" size={14} />
              <span>{t(`overridden.${listed.shadowed_by}`)}</span>
            </p>
          )}
        </div>
        <div className={styles.actions}>
          <Button size="sm" variant="ghost" data-field="json" aria-expanded={showJson} onClick={() => setShowJson((v) => !v)}>
            <Icon name="code" size={14} />
            <span>{showJson ? t("hide_json") : t("view_json")}</span>
          </Button>
          {listed.definition && (
            <>
              <Button size="sm" data-field="export" onClick={() => props.onExport(listed)}>
                {t("export")}
              </Button>
              <Button size="sm" data-field="duplicate" onClick={() => props.onDuplicate(listed)}>
                {t("duplicate")}
              </Button>
            </>
          )}
          {editable &&
            (confirming ? (
              <>
                <Button size="sm" variant="destructive" data-field="delete-confirm" onClick={() => props.onDelete(listed)}>
                  {t("delete_confirm")}
                </Button>
                <Button ref={keep} size="sm" variant="ghost" onClick={() => setConfirming(false)}>
                  {tCommon("cancel")}
                </Button>
              </>
            ) : (
              <Button ref={del} size="sm" variant="ghost" data-field="delete" onClick={() => setConfirming(true)}>
                {t("delete")}
              </Button>
            ))}
          {editable && listed.definition && (
            <Button size="sm" variant="primary" data-field="edit" onClick={() => props.onEdit(listed)}>
              <Icon name="edit" size={14} />
              <span>{t("edit")}</span>
            </Button>
          )}
        </div>
      </header>

      {(listed.issues.length > 0 || listed.definition === null) && (
        <div role="alert" className={styles.problems}>
          <p className={styles.warning}>
            <Icon name="warning" size={14} />
            <span>{t("cannot_use")}</span>
          </p>
          {listed.issues.map((issue, i) => (
            <p key={i} className={styles.reason}>
              {issueText(t, issue)}
            </p>
          ))}
        </div>
      )}

      {model.steps.size > 0 && (
        <div ref={split} className={styles.split}>
          <WorkflowMap
            className={styles.map}
            definition={definition}
            selectedStep={selected}
            onSelectStep={choose}
          />
          {selected !== null && (
            <StepPanel
              definition={definition}
              model={model}
              stepId={selected}
              bots={bots}
              onSwapBot={props.onSwapBot}
              written={listed.definition}
            />
          )}
        </div>
      )}

      {showJson && (
        <Surface className={styles.json}>
          <div className={styles.policyHead}>
            <h2 className={styles.groupTitle}>{t("json_title")}</h2>
            <Button size="sm" variant="ghost" onClick={copy}>
              <Icon name="copy" size={14} />
              <span>{copied ? t("copied") : t("copy_json")}</span>
            </Button>
          </div>
          <pre className={styles.code} tabIndex={0}>
            {json}
          </pre>
        </Surface>
      )}
    </div>
  );
}
