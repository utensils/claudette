import { useEffect, useRef, useState } from "react";
import { DocumentFrame } from "../DocumentFrame";
import styles from "./Review.module.css";

/** Mounts the document's frame once its box is near the viewport, so a
 *  side-by-side view never runs a document that is scrolled out of reach.
 *  Without `IntersectionObserver` it mounts at once. */
export function LazyFrame({
  documentId,
  version,
  title,
}: {
  documentId: string;
  version: number;
  title: string;
}) {
  const boxRef = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(typeof IntersectionObserver === "undefined");

  useEffect(() => {
    const box = boxRef.current;
    if (!box || near || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) setNear(true);
      },
      { rootMargin: "200px" },
    );
    observer.observe(box);
    return () => observer.disconnect();
  }, [near]);

  return (
    <div ref={boxRef} className={styles.frameBox}>
      {near && <DocumentFrame documentId={documentId} version={version} title={title} />}
    </div>
  );
}
