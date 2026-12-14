import type { ReactNode } from "react";
import { hasUltrathink, renderUltrathinkText } from "../ultrathink";
import { splitTextWithPastedTokens, type PastedTextBlock } from "./pastedText";
import overlayStyles from "./ComposerHighlightOverlay.module.css";

interface UltrathinkStyleClasses {
  ultrathinkChar: string;
  ultrathinkCharAnimated: string;
}

/**
 * Renders the mirrored text layer behind the composer `<textarea>`, combining
 * subtle token pills for collapsed pasted-text placeholders with `ultrathink`
 * rainbow highlighting while preserving exact character metrics.
 */
export function renderComposerHighlightContent(
  text: string,
  options: {
    pastedBlocks: readonly PastedTextBlock[];
    ultrathinkStyles: UltrathinkStyleClasses;
  },
): ReactNode {
  const segments = splitTextWithPastedTokens(text, options.pastedBlocks);
  const nodes: ReactNode[] = segments.map((segment, index) => {
    if (segment.kind === "pastedToken") {
      return (
        <span
          key={`paste-token-${segment.block.id}-${index}`}
          className={overlayStyles.pastedTextToken}
        >
          {segment.text}
        </span>
      );
    }
    if (!hasUltrathink(segment.text)) {
      return segment.text;
    }
    return (
      <span key={`text-seg-${index}`}>
        {renderUltrathinkText(segment.text, {
          animated: true,
          styles: options.ultrathinkStyles,
        })}
      </span>
    );
  });

  if (text.endsWith("\n")) {
    nodes.push("\u200b");
  }
  return nodes;
}
