import { Component, lazy, Suspense, type ComponentType, type ErrorInfo, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { log } from "../../utils/log";
import styles from "./FactoryView.module.css";

/** A lazily loaded factory view whose failed load can be retried. */
export type LazyView<P extends object> = ComponentType<P> & { reset: () => void };

/**
 * `React.lazy` with a retry: `React.lazy` keeps a failed import forever, so
 * `reset` swaps in a fresh one for the next render.
 */
export function lazyView<P extends object>(load: () => Promise<ComponentType<P>>): LazyView<P> {
  const make = () => lazy(() => load().then((c) => ({ default: c })));
  let Current = make();
  const View = ((props: P) => <Current {...props} />) as LazyView<P>;
  View.reset = () => {
    Current = make();
  };
  return View;
}

interface BoundaryProps {
  /** The lazy views inside, reset before a retry. */
  views: readonly { reset: () => void }[];
  children: ReactNode;
}

/**
 * Loads `children` (lazy factory views) and keeps a failure to load or
 * render them to this spot, with a retry, instead of the app's root
 * boundary taking down the chat.
 */
export class LazyFactoryView extends Component<BoundaryProps, { error: Error | null }> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    log.error(
      "factory-view",
      error.message || "factory view failed",
      { component_stack: info.componentStack ?? undefined },
      error.stack,
    );
  }

  retry = () => {
    for (const v of this.props.views) v.reset();
    this.setState({ error: null });
  };

  render() {
    if (this.state.error) {
      return (
        <LoadError message={this.state.error.message} onRetry={this.retry} />
      );
    }
    return <Suspense fallback={null}>{this.props.children}</Suspense>;
  }
}

function LoadError({ message, onRetry }: { message: string; onRetry: () => void }) {
  const { t } = useTranslation("common");
  return (
    <div className={styles.errorBox} role="alert" data-factory-view-error="">
      <span>
        {t("error")}: {message}
      </span>
      <button type="button" className={styles.btn} onClick={onRetry}>
        {t("retry")}
      </button>
    </div>
  );
}
