import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { cx } from "../../ui/cx";
import { SegmentedControl } from "../../ui/SegmentedControl";
import { describeMap, nameOf } from "./describe";
import { KeepFocus } from "./KeepFocus";
import { MapCanvas } from "./MapCanvas";
import { mapLayout } from "./mapLayout";
import { readWorkflow } from "./model";
import { StepButton } from "./StepButton";
import { StepContent, stepClassName } from "./StepContent";
import { StepGroup, StepList } from "./StepList";
import { stepKey, topology as topologyOf } from "./topology";
import type { MapSlots } from "./types";
import { useMeasured } from "./useMeasured";
import styles from "./WorkflowMap.module.css";

/** The board's column widths. */
const MAIN_WIDTH = 316;
const SIDE_WIDTH = 264;
/** Room for the start marker above the first step. */
const TOP = 36;

export interface WorkflowMapProps extends MapSlots {
  /** A definition as the backend sends it: typed, or raw JSON parsed. */
  definition: unknown;
  /** Leave out to let the component keep the selection itself. */
  selectedStep?: string | null;
  onSelectStep?: (stepId: string) => void;
  /** How wide the map is drawn; null where only the list can be. */
  onMapWidth?: (width: number | null) => void;
  /** Which to show, when the switch is the caller's: none is drawn here. */
  view?: "map" | "list" | "json";
  /** Whether the map can be drawn and fits. */
  onCanDraw?: (can: boolean) => void;
  className?: string;
}

export function WorkflowMap({ definition, selectedStep, onSelectStep, decorateStep, lineTone, lineControl, onMapWidth, view, onCanDraw, className }: WorkflowMapProps) {
  const { t } = useTranslation("workflowMap");
  const model = useMemo(() => readWorkflow(definition), [definition]);
  const topology = useMemo(() => topologyOf(model), [model]);
  const text = useMemo(() => describeMap(t, model, topology), [t, model, topology]);
  const [chosen, setChosen] = useState<"map" | "list">("map");
  const [ownSelection, setOwnSelection] = useState<string | null>(null);
  const [rootRef, measured] = useMeasured(text);

  const selected = selectedStep === undefined ? ownSelection : selectedStep;
  const select = (id: string) => {
    setOwnSelection(id);
    onSelectStep?.(id);
  };

  const side = new Set(topology.side.map((n) => n.key));
  const none = { w: 0, h: 0 };
  const result = mapLayout(topology, {
    node: (key) => measured.sizes.get(key) ?? none,
    label: (id) => (text.labels.has(id) ? (measured.sizes.get(id) ?? none) : null),
    mainWidth: MAIN_WIDTH,
    sideWidth: SIDE_WIDTH,
    top: TOP,
  });
  const narrow = result.layout !== null && measured.width > 0 && result.layout.width > measured.width;
  const canDraw = result.layout !== null && !narrow;
  const showMap = (view ?? chosen) === "map" && canDraw;
  const mapWidth = result.layout?.width ?? null;
  useEffect(() => onMapWidth?.(mapWidth), [mapWidth, onMapWidth]);
  useEffect(() => onCanDraw?.(canDraw), [canDraw, onCanDraw]);

  const decoration = (key: string) => {
    const id = text.steps.get(key)?.id;
    return id == null ? undefined : decorateStep?.(id);
  };
  const startKey = stepKey(model.start);
  const button = (key: string, style?: Parameters<typeof StepButton>[0]["style"]) => {
    const step = text.steps.get(key)!;
    return (
      <StepButton
        key={key}
        step={step}
        decoration={decoration(key)}
        selected={step.id !== null && step.id === selected}
        onSelect={select}
        starts={key === startKey}
        showLeads={!style}
        style={style}
      />
    );
  };

  const name = model.title ?? (model.id ? nameOf(model.id) : t("untitled"));
  const empty = text.steps.size === 0;

  return (
    <div ref={rootRef} className={cx(styles.root, className)} role="group" aria-label={t("map_of", { name })}>
      <KeepFocus>
      {empty ? (
        <p className={styles.note}>{t("empty")}</p>
      ) : (
        <>
          {!result.layout ? (
            <p className={styles.note} role="status">
              {t(`list_only.${result.reason}`)}
            </p>
          ) : view === undefined ? (
            <SegmentedControl
              size="sm"
              className={styles.toggle}
              aria-label={t("view")}
              value={showMap ? "map" : "list"}
              onChange={setChosen}
              options={[
                { value: "map", label: t("view_map"), disabled: narrow },
                { value: "list", label: t("view_list") },
              ]}
            />
          ) : null}
          {showMap ? (
            <>
              <MapCanvas
                layout={result.layout!}
                text={text}
                top={TOP}
                startKey={startKey}
                renderStep={button}
                lineTone={lineTone}
                lineControl={lineControl}
              />
              <StepGroup title={t("unreachable")} keys={topology.lost.map((n) => n.key)} renderItem={(key) => button(key)} />
            </>
          ) : (
            <StepList topology={topology} more={text.more} renderItem={(key) => button(key)} />
          )}
        </>
      )}
      </KeepFocus>
      <div className={styles.measure} aria-hidden="true">
        {/* Nothing to measure where no map can be drawn. */}
        {(topology.problem ? [] : [...topology.main, ...topology.side]).map(({ key }) => {
          const step = text.steps.get(key)!;
          const extra = decoration(key);
          return (
            <div
              key={key}
              data-measure={key}
              className={stepClassName(step, extra)}
              style={{ width: step.look === "end" ? "max-content" : side.has(key) ? SIDE_WIDTH : MAIN_WIDTH }}
            >
              <StepContent step={step} decoration={extra} />
            </div>
          );
        })}
        {[...text.labels].map(([id, label]) => (
          <span key={id} data-measure={id} className={styles.label}>
            {label}
          </span>
        ))}
      </div>
    </div>
  );
}
