import type { SearchSnippet } from "../../../types/documents";
import { snippetSegments } from "./libraryModel";
import styles from "./SnippetText.module.css";

/** A search snippet with its matches marked. Built from React text nodes and
 *  `<mark>` elements only: the snippet is document text, never markup. */
export function SnippetText({ snippet }: { snippet: SearchSnippet }) {
  return (
    <>
      {snippetSegments(snippet.text, snippet.ranges).map((segment, i) =>
        segment.match ? (
          <mark key={i} className={styles.mark}>
            {segment.text}
          </mark>
        ) : (
          segment.text
        ),
      )}
    </>
  );
}
