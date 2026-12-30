import { Component, createRef, type ReactNode } from "react";

/** The map and the list are different elements. When one replaces the other
 *  under a focused step, this focuses the same step again. A class, because
 *  only it can read the page just before React changes it. */
export class KeepFocus extends Component<{ children: ReactNode }> {
  private root = createRef<HTMLDivElement>();

  getSnapshotBeforeUpdate(): string | null {
    const active = document.activeElement;
    if (!(active instanceof HTMLElement) || !this.root.current?.contains(active)) return null;
    return active.dataset.key ?? null;
  }

  componentDidUpdate(_props: unknown, _state: unknown, focused: string | null) {
    if (focused === null || this.root.current?.contains(document.activeElement)) return;
    // Compared, not selected: a step id can hold anything.
    const steps = this.root.current?.querySelectorAll<HTMLElement>("[data-key]") ?? [];
    for (const step of steps) if (step.dataset.key === focused) step.focus();
  }

  render() {
    return <div ref={this.root}>{this.props.children}</div>;
  }
}
