import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, Icon, MenuItem, MenuSection, MenuSurface } from "../../ui";
import type { IconName } from "../../ui/glyphs.generated";
import { resultName } from "../map";
import type { NewStepKind } from "./ops";
import styles from "./Editor.module.css";

const KINDS: readonly { kind: NewStepKind; icon: IconName }[] = [
  { kind: "agents", icon: "sub-agent" },
  { kind: "gate", icon: "person" },
  { kind: "command", icon: "terminal" },
  { kind: "scm", icon: "pull-request" },
];

interface AddStepProps {
  /** Its accessible name: where the step would go. */
  label: string;
  /** The results on this way; with several, one is asked for first. */
  outcomes: readonly (string | null)[];
  onAdd: (kind: NewStepKind, outcomes: readonly (string | null)[]) => void;
  /** A button with words, instead of the round one on a line. */
  text?: string;
  alignRight?: boolean;
  field?: string;
}

/** A button that asks what kind of step to add. */
export function AddStep({ label, outcomes, onAdd, text, alignRight, field = "step.add" }: AddStepProps) {
  const { t } = useTranslation("workflows");
  const { t: tMap } = useTranslation("workflowMap");
  const [open, setOpen] = useState(false);
  const [outcome, setOutcome] = useState<{ value: string | null } | null>(null);
  const anchor = useRef<HTMLSpanElement>(null);
  const close = () => {
    setOpen(false);
    setOutcome(null);
  };

  useEffect(() => {
    if (!open) return;
    const outside = (e: MouseEvent) => {
      if (!anchor.current?.contains(e.target as Node)) close();
    };
    window.addEventListener("mousedown", outside);
    return () => window.removeEventListener("mousedown", outside);
  }, [open]);

  const asking = outcomes.length > 1 && !outcome;
  const toggle = () => (open ? close() : setOpen(true));

  return (
    <span ref={anchor} className={styles.addAnchor}>
      {text ? (
        <Button size="sm" data-field={field} aria-haspopup="menu" aria-expanded={open} onClick={toggle}>
          <Icon name="add" size={14} />
          <span>{text}</span>
        </Button>
      ) : (
        <button
          type="button"
          className={styles.add}
          data-field={field}
          aria-label={label}
          title={label}
          aria-haspopup="menu"
          aria-expanded={open}
          onClick={toggle}
        >
          <Icon name="add" size={12} />
        </button>
      )}
      {open && (
        <MenuSurface
          // Remounted for the second question, so that focus moves to it.
          key={asking ? "result" : "kind"}
          aria-label={label}
          className={`${styles.menu} ${alignRight ? styles.menuRight : ""}`}
          focusOnOpen
          onClose={close}
        >
          <MenuSection title={asking ? t("editor.add_on_which") : t("editor.add_which")}>
            {asking
              ? outcomes.map((value) => (
                  <MenuItem key={value ?? ""} onSelect={() => setOutcome({ value })}>
                    {resultName(tMap, value)}
                  </MenuItem>
                ))
              : KINDS.map(({ kind, icon }) => (
                  <MenuItem
                    key={kind}
                    data-field={`step.add.${kind}`}
                    icon={<Icon name={icon} size={14} />}
                    onSelect={() => {
                      close();
                      onAdd(kind, outcome ? [outcome.value] : outcomes);
                    }}
                  >
                    {t(`editor.kind.${kind}`)}
                  </MenuItem>
                ))}
          </MenuSection>
        </MenuSurface>
      )}
    </span>
  );
}
