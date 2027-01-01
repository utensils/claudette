import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { writeText as clipboardWriteText } from "@tauri-apps/plugin-clipboard-manager";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";
import { Button, Icon, Surface } from "../../ui";
import { readWorkflow, WorkflowMap, type StepDecoration } from "../map";
import { revealHidden } from "../../../utils/revealInvisible";
import { issueText } from "./issueText";
import { botTrouble, descriptionOf, titleOf, type BotView } from "./pageModel";
import { StepPanel } from "./StepPanel";
import { useBesideMap } from "./useBesideMap";
import styles from "./Workflows.module.css";

const PANEL_WIDTH = 280;

interface WorkflowDetailProps {
  listed: ListedWorkflow;
  /** As it is shown: translated for a built-in, or whatever of a broken one parses. */
  definition: unknown;
  bots: BotView | null;
  onBack: () => void;
  /** Undefined when it cannot be started from here. */
  onRun?: () => void;
  /** Whether its commands may run. */
  approval?: ReactNode;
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
  const { t: tMap } = useTranslation("workflowMap");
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
  // Confirmation is for the version that was shown: a newer one disarms it.
  const [confirmFor, setConfirmFor] = useState<ListedWorkflow | null>(null);
  const confirming = confirmFor === listed;
  const heading = useRef<HTMLHeadingElement>(null);
  const keep = useRef<HTMLButtonElement>(null);
  const del = useRef<HTMLButtonElement>(null);
  const { split, beside, mapStyle, setMapWidth } = useBesideMap(PANEL_WIDTH);
  const wasConfirming = useRef(false);

  useEffect(() => heading.current?.focus(), []);
  // The dock takes its room from the map, which can push the chosen step past
  // the edge: bring it back once the panel is drawn.
  const frame = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (picked === null) return;
    frame.current?.querySelector(`[data-step="${CSS.escape(picked)}"]`)?.scrollIntoView({ block: "nearest" });
  }, [picked]);
  useEffect(() => {
    if (confirming) keep.current?.focus();
    else if (wasConfirming.current) del.current?.focus();
    wasConfirming.current = confirming;
  }, [confirming]);

  // The file as written: never the translated copy.
  const json = listed.definition ? JSON.stringify(listed.definition, null, 2) : (listed.raw_json ?? "");
  const copy = () => {
    void clipboardWriteText(json)
      .catch(() => navigator.clipboard?.writeText(json).catch(() => {}))
      .then(() => setCopied(true));
  };
  const description = descriptionOf(definition);
  const editable = listed.source === "app";

  const panel = selected !== null && (
    <StepPanel
      key={selected}
      definition={definition}
      model={model}
      stepId={selected}
      bots={bots}
      onSwapBot={props.onSwapBot}
      written={listed.definition}
    />
  );

  /** The map's marker for a step that names a bot it cannot use. */
  const decorate = (stepId: string): StepDecoration | undefined => {
    const step = model.steps.get(stepId);
    if (!bots || !step || step.chooser) return undefined;
    const problems = step.agents.flatMap((handle) => {
      const trouble = botTrouble(bots, handle);
      return trouble ? [t(`bot.${trouble}`, { handle: revealHidden(handle) })] : [];
    });
    if (problems.length === 0) return undefined;
    return {
      tone: "problem",
      badge: (
        <span className={styles.stepProblem} title={problems.join(" ")}>
          <Icon name="warning" size={14} />
          <span className={styles.srOnly}>{problems.join(" ")}</span>
        </span>
      ),
    };
  };

  return (
    <div ref={frame} className={styles.detailFrame} data-testid="workflow-detail">
      <div className={styles.scroll}>
        <div className={styles.page}>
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
                {listed.origin_path && <span className={styles.path}> · {revealHidden(listed.origin_path)}</span>}
              </p>
              {props.approval}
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
                    <Button ref={keep} size="sm" variant="ghost" onClick={() => setConfirmFor(null)}>
                      {tCommon("cancel")}
                    </Button>
                  </>
                ) : (
                  <Button ref={del} size="sm" variant="ghost" data-field="delete" onClick={() => setConfirmFor(listed)}>
                    {t("delete")}
                  </Button>
                ))}
              {editable && listed.definition && (
                <Button size="sm" data-field="edit" onClick={() => props.onEdit(listed)}>
                  <Icon name="edit" size={14} />
                  <span>{t("edit")}</span>
                </Button>
              )}
              {props.onRun && (
                <Button size="sm" variant="primary" data-field="run" onClick={props.onRun}>
                  <Icon name="play" size={14} />
                  <span>{t("start.run")}</span>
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
                  {issueText(t, tMap, issue)}
                </p>
              ))}
            </div>
          )}

          {model.steps.size > 0 && (
            <div ref={split} className={styles.split}>
              <div style={mapStyle}>
                <WorkflowMap
                  definition={definition}
                  selectedStep={selected}
                  onSelectStep={setPicked}
                  onMapWidth={setMapWidth}
                  decorateStep={decorate}
                />
              </div>
              {beside && panel}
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
                {revealHidden(json)}
              </pre>
            </Surface>
          )}
        </div>
      </div>
      {!beside && panel && (
        <div className={styles.dock} data-testid="step-dock">
          {panel}
        </div>
      )}
    </div>
  );
}
