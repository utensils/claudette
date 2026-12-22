import type { BotPicture } from "../../../types/bots";
import { RepoIcon } from "../../shared/RepoIcon";
import { Icon } from "../../ui";
import styles from "./Bots.module.css";

/** A bot's icon or emoji in a fixed box, so an odd value from a repository file cannot spill out of it. */
export function BotPictureView({ picture }: { picture: BotPicture | null }) {
  return (
    <span className={styles.picture} aria-hidden="true">
      {!picture ? (
        <Icon name="sub-agent" />
      ) : "icon" in picture ? (
        <RepoIcon icon={picture.icon} size={16} />
      ) : (
        picture.emoji
      )}
    </span>
  );
}
