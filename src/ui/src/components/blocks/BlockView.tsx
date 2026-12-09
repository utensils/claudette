import type { ReactNode } from "react";
import { AnnotateBlock } from "./AnnotateBlock";
import { CalloutBlock } from "./CalloutBlock";
import { ChartBlock } from "./ChartBlock";
import { ChoiceBlock } from "./ChoiceBlock";
import { CodeBlock } from "./CodeBlock";
import { CompareBlock } from "./CompareBlock";
import { DecisionBlock } from "./DecisionBlock";
import { MetricsBlock } from "./MetricsBlock";
import { PlanBlock } from "./PlanBlock";
import { StatusBlock } from "./StatusBlock";
import { TableBlock } from "./TableBlock";
import type { RichBlockSpec } from "./types";

/** Draw a validated spec with its component. `fallback` is the fence as a
 *  plain code block, for the view-source toggle and error cards. */
export function BlockView({ spec, fallback }: { spec: RichBlockSpec; fallback: ReactNode }) {
  switch (spec.kind) {
    case "metrics":
      return <MetricsBlock spec={spec} fallback={fallback} />;
    case "chart":
      return <ChartBlock spec={spec} fallback={fallback} />;
    case "table":
      return <TableBlock spec={spec} fallback={fallback} />;
    case "status":
      return <StatusBlock spec={spec} fallback={fallback} />;
    case "callout":
      return <CalloutBlock spec={spec} />;
    case "choice":
      return <ChoiceBlock spec={spec} fallback={fallback} />;
    case "decision":
      return <DecisionBlock spec={spec} fallback={fallback} />;
    case "plan":
      return <PlanBlock spec={spec} fallback={fallback} />;
    case "compare":
      return <CompareBlock spec={spec} fallback={fallback} />;
    case "annotate":
      return <AnnotateBlock spec={spec} fallback={fallback} />;
    case "code":
      return <CodeBlock spec={spec} fallback={fallback} />;
  }
}
