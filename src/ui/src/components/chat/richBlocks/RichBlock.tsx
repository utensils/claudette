import { useContext, useMemo, type ReactNode } from "react";
import { StreamingContext } from "../StreamingContext";
import { ChartBlock } from "../../blocks/ChartBlock";
import { MetricsBlock } from "../../blocks/MetricsBlock";
import { RichBlockError, RichBlockSkeleton } from "../../blocks/RichBlockFrame";
import { StatusBlock } from "../../blocks/StatusBlock";
import { TableBlock } from "../../blocks/TableBlock";
import { parseRichBlock } from "../../blocks/parse";
import type { RichBlockKind } from "../../blocks/types";
import { useRichBlocksEnabled } from "./useRichBlocksEnabled";

interface Props {
  kind: RichBlockKind;
  /** The fence body (JSON). */
  source: string;
  /** The same fence rendered as an ordinary code block. */
  fallback: ReactNode;
}

/**
 * A ```metrics / ```chart / ```table / ```status fence drawn as data UI.
 * Off by setting → the plain code block. While the message is still
 * streaming, a body that doesn't validate yet is a skeleton rather than an
 * error; once the message is complete it gets the error card.
 */
export function RichBlock({ kind, source, fallback }: Props) {
  const enabled = useRichBlocksEnabled();
  const streaming = useContext(StreamingContext);
  const result = useMemo(
    () => (enabled ? parseRichBlock(kind, source) : null),
    [enabled, kind, source],
  );

  if (!result) return <>{fallback}</>;
  if (!result.ok) {
    if (streaming) return <RichBlockSkeleton kind={kind} />;
    return <RichBlockError kind={kind} error={result.error} fallback={fallback} />;
  }
  const spec = result.spec;
  switch (spec.kind) {
    case "metrics":
      return <MetricsBlock spec={spec} fallback={fallback} />;
    case "chart":
      return <ChartBlock spec={spec} fallback={fallback} />;
    case "table":
      return <TableBlock spec={spec} fallback={fallback} />;
    case "status":
      return <StatusBlock spec={spec} fallback={fallback} />;
  }
}
