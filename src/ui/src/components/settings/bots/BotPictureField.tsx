import { useId } from "react";
import { useTranslation } from "react-i18next";
import type { BotPicture } from "../../../types/bots";
import { IconPicker } from "../../modals/IconPicker";
import { SegmentedControl } from "../../ui";
import styles from "./Bots.module.css";

type Kind = "none" | "icon" | "emoji";

const kindOf = (p: BotPicture | null): Kind => (!p ? "none" : "icon" in p ? "icon" : "emoji");

export function BotPictureField({
  picture,
  onChange,
}: {
  picture: BotPicture | null;
  onChange: (next: BotPicture | null) => void;
}) {
  const { t } = useTranslation("settings");
  const id = useId();
  const kind = kindOf(picture);
  return (
    <div className={styles.field} role="group" aria-labelledby={`${id}-label`} data-field="picture">
      <span id={`${id}-label`} className={styles.label}>
        {t("bots_picture")}
      </span>
      <SegmentedControl<Kind>
        size="sm"
        aria-labelledby={`${id}-label`}
        className={styles.segmented}
        value={kind}
        options={[
          { value: "none", label: t("bots_picture_none") },
          { value: "icon", label: t("bots_picture_icon") },
          { value: "emoji", label: t("bots_picture_emoji") },
        ]}
        onChange={(next) => onChange(next === "none" ? null : next === "icon" ? { icon: "" } : { emoji: "" })}
      />
      {picture && "icon" in picture && (
        // Enter in the picker's search box would otherwise submit the form.
        <div
          onKeyDown={(e) => {
            if (e.key === "Enter" && e.target instanceof HTMLInputElement) e.preventDefault();
          }}
        >
          <IconPicker value={picture.icon} onChange={(icon) => onChange({ icon })} />
        </div>
      )}
      {picture && "emoji" in picture && (
        <input
          className={styles.emojiInput}
          data-field="picture.emoji"
          aria-label={t("bots_picture_emoji")}
          value={picture.emoji}
          maxLength={16}
          onChange={(e) => onChange({ emoji: e.target.value })}
        />
      )}
    </div>
  );
}
