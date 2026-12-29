import { useContext, useMemo, type ReactNode } from "react";
import { StreamingContext } from "../StreamingContext";
import { CodeBlockCollapsibleContext } from "../codeBlockCollapse";
import { BlockView } from "../../blocks/BlockView";
import { BlockHostProvider } from "../../blocks/host";
import { RichBlockError, RichBlockSkeleton } from "../../blocks/RichBlockFrame";
import { parseRichBlock } from "../../blocks/parse";
import type { RichBlockKind } from "../../blocks/types";
import { useChatBlockHost } from "./chatBlockHost";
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
 * error; once the message is complete it gets the error card. The blocks
 * themselves live in the host-agnostic kit; this is the chat's entry point
 * and supplies their host.
 */
export function RichBlock({ kind, source, fallback }: Props) {
  const enabled = useRichBlocksEnabled();
  const streaming = useContext(StreamingContext);
  const host = useChatBlockHost();
  const result = useMemo(
    () => (enabled ? parseRichBlock(kind, source, { repair: !streaming }) : null),
    [enabled, kind, source, streaming],
  );

  if (!result) return <>{fallback}</>;
  // A code or plan fence that is not a block stays a plain code block (D16).
  if (!result.ok && result.notABlock) return <>{fallback}</>;
  // Inside a block the source toggle shows the whole fence, never collapsed.
  const expanded = (
    <CodeBlockCollapsibleContext.Provider value={false}>{fallback}</CodeBlockCollapsibleContext.Provider>
  );
  return (
    <BlockHostProvider host={host}>
      {result.ok ? (
        <BlockView spec={result.spec} fallback={expanded} />
      ) : streaming ? (
        <RichBlockSkeleton kind={kind} />
      ) : (
        <RichBlockError kind={kind} error={result.error} fallback={expanded} />
      )}
    </BlockHostProvider>
  );
}
