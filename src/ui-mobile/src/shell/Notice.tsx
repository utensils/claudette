import type { ReactNode } from "react";
import { Card } from "../design";
import { StatusGlyph, type StatusGlyphState } from "../design";
import styles from "./Notice.module.css";

export interface NoticeProps {
  glyph: StatusGlyphState;
  title: string;
  body?: string;
  /** Pill buttons, if the state has a way out. */
  actions?: ReactNode;
}

/** A screen-sized state in one card: connecting, empty, update your desktop, error. */
export function Notice({ glyph, title, body, actions }: NoticeProps) {
  return (
    <Card as="section" className={styles.notice}>
      <StatusGlyph state={glyph} size="lg" decorative />
      <h2 className={styles.title}>{title}</h2>
      {body ? <p className={styles.body}>{body}</p> : null}
      {actions}
    </Card>
  );
}
