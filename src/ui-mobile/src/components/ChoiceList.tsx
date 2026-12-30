import { useTranslation } from "react-i18next";
import { GroupedList, Icon, ListRow } from "../design";

export interface Choice {
  id: string;
  label: string;
  description?: string | null;
}

export interface ChoiceListProps {
  /** Names the list for assistive tech. */
  label: string;
  choices: readonly Choice[];
  selected: ReadonlySet<string>;
  onToggle: (id: string) => void;
}

/**
 * Options in a grouped list: each row is one tap target, the chosen ones show
 * a check that is also spoken ("Selected"). Used for a question's options and
 * for the model picker.
 */
export function ChoiceList({ label, choices, selected, onToggle }: ChoiceListProps) {
  const { t } = useTranslation("common");
  return (
    <GroupedList label={label}>
      {choices.map((c) => (
        <ListRow
          key={c.id}
          title={c.label}
          subtitle={c.description ?? undefined}
          trailing={selected.has(c.id) ? <Icon name="check" size={16} label={t("selected")} /> : undefined}
          onPress={() => onToggle(c.id)}
        />
      ))}
    </GroupedList>
  );
}
