import { Component, type ReactNode } from "react";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { log } from "../../../utils/log";
import { Button, Icon } from "../../ui";
import styles from "./Editor.module.css";

interface Props {
  /** A new version of the draft is worth another try. */
  definition: WorkflowDefinition;
  message: string;
  action: string;
  onJson: () => void;
  children: ReactNode;
}

/** Keeps a part of the editor that fails to draw from taking the draft, and the
 *  app, with it: the draft stays, and the JSON view can put it right. */
export class EditorBoundary extends Component<Props, { thrown: boolean }> {
  state = { thrown: false };

  static getDerivedStateFromError() {
    return { thrown: true };
  }

  componentDidCatch(error: Error) {
    log.error("workflow-editor", error.message, undefined, error.stack);
  }

  componentDidUpdate(before: Props) {
    if (this.state.thrown && before.definition !== this.props.definition) this.setState({ thrown: false });
  }

  render() {
    if (!this.state.thrown) return this.props.children;
    return (
      <div role="alert" className={styles.problem} data-testid="editor-failed">
        <Icon name="warning" size={14} />
        <span>{this.props.message}</span>
        <Button size="sm" data-field="editor.failed.json" onClick={this.props.onJson}>
          {this.props.action}
        </Button>
      </div>
    );
  }
}
