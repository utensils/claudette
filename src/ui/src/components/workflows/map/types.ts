import type { ReactNode } from "react";

/** What a later page adds to a step: progress, or a problem to fix. */
export interface StepDecoration {
  tone?: "done" | "running" | "problem" | "waiting" | "upcoming";
  /** Sits at the end of the step's box. */
  badge?: ReactNode;
  /** Replaces the step's second line. */
  detail?: string;
  /** The places in the step's list of results that were taken, marked where
   *  no lines are drawn. */
  takenLeads?: number[];
}

export interface LineInfo {
  /** Step ids. Null stands for the built-in `ask_owner` gate. */
  from: string | null;
  to: string | null;
  /** Null stands for the round limit. */
  outcomes: (string | null)[];
  /** A straight drop to the next step, where a step can be added. */
  drop: boolean;
}

export interface MapSlots {
  decorateStep?: (stepId: string) => StepDecoration | undefined;
  /** "idle" is a line not taken, drawn dashed so that taken ones differ by
   *  more than colour. */
  lineTone?: (line: LineInfo) => "done" | "running" | "idle" | undefined;
  /** A control centred on a line. */
  lineControl?: (line: LineInfo) => ReactNode;
}
