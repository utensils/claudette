import type { SVGProps } from "react";
import { cx } from "./cx";
import { GLYPHS, type IconName } from "./glyphs.generated";
import styles from "./Icon.module.css";

export type { IconName } from "./glyphs.generated";

/** 16 in toolbars and menus, 14 in rows and the file tree, 12 only for CI
 *  check marks next to mono text. */
export type IconSize = 16 | 14 | 12;

export interface IconProps
  extends Omit<SVGProps<SVGSVGElement>, "name" | "children" | "width" | "height" | "viewBox" | "ref"> {
  name: IconName;
  size?: IconSize;
  /** Accessible name. Without it the glyph is decorative (`aria-hidden`). */
  label?: string;
}

/** A Claudette chrome glyph (see `glyphs/glyphs.json`). Colour comes from
 *  `currentColor`: `--text-muted` at rest, `--text-primary` on hover or
 *  selected; never coral. */
export function Icon({ name, size = 16, label, className, ...rest }: IconProps) {
  const a11y = label
    ? { role: "img" as const, "aria-label": label }
    : { "aria-hidden": true as const };
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="square"
      strokeLinejoin="miter"
      focusable="false"
      data-icon={name}
      {...a11y}
      {...rest}
      className={cx(styles.icon, className)}
    >
      {GLYPHS[name].map((node, i) => {
        const paint = node.fill ? { fill: "currentColor", stroke: "none" } : undefined;
        return "d" in node ? (
          <path key={i} d={node.d} {...paint} />
        ) : (
          <rect key={i} x={node.x} y={node.y} width={node.w} height={node.h} {...paint} />
        );
      })}
    </svg>
  );
}
