import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { BotPicture } from "../../../types/bots";
import { IconPicker } from "../../modals/IconPicker";
import { Button, SegmentedControl } from "../../ui";
import { BotPictureView } from "./BotPictureView";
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
  // Hundreds of icons are hundreds of tab stops, so they show only while one is being picked.
  const [picking, setPicking] = useState(false);
  const toggle = useRef<HTMLButtonElement>(null);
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
        <>
          <Button
            ref={toggle}
            size="sm"
            className={styles.start}
            data-field="picture.choose"
            aria-expanded={picking}
            onClick={() => setPicking(!picking)}
          >
            {picture.icon && <BotPictureView picture={picture} />}
            {picture.icon ? t("bots_picture_change", { name: picture.icon }) : t("bots_picture_choose")}
          </Button>
          {picking && (
            // Enter in the picker's search box would otherwise submit the form.
            <div
              onKeyDown={(e) => {
                if (e.key === "Enter" && e.target instanceof HTMLInputElement) e.preventDefault();
              }}
            >
              <IconPicker
                value={picture.icon}
                onChange={(icon) => {
                  onChange({ icon });
                  setPicking(false);
                  toggle.current?.focus();
                }}
              />
            </div>
          )}
        </>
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
