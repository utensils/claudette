// Mirrors the recipe editor commands in `src-tauri/src/commands/factory/recipes.rs`.
import type { PromptSource, Recipe, RecipeAgent, RecipeIssue, ReviewLoop } from "./factory";

/** An app-level recipe saved under a name. The first one is the default for new factories. */
export interface RecipeTemplate {
  name: string;
  recipe: Recipe;
}

/** What an agent in a role would be sent for a sample task. */
export interface PromptPreview {
  text: string;
  /** `{{names}}` that are not variables; they stay as written in `text`. */
  unknown_vars: string[];
}

/** `reviewer`: a review role member's own prompt. */
export type PromptField = "prompt" | "merge" | "reviewer";

/** A skill or command a prompt names that the repository cannot supply (D15). */
export interface PromptProblem {
  role: string;
  field: PromptField;
  issue: "unknown_skill" | "unknown_command";
  name: string;
}

/** A reviewer or the merge run in a review section (`factory.review`). */
export interface ReviewMemberInput {
  /** A backend id; `claude-code` and `claude` mean `anthropic`. */
  agent?: string;
  model?: string;
  effort?: string;
  prompt?: PromptSource;
}

/** The loop in a review section; enum values are plain strings so unknown ones can be reported. */
export interface ReviewLoopInput {
  auto_rounds?: number;
  then?: string;
  blocking?: string[];
  rereview?: string;
  stop_early?: string[];
  fix?: string;
  applies_to?: string;
  described_as?: string;
}

/** `.claudette.json`'s `factory.review`, the editor's payload, and what "Describe it" read. */
export interface ReviewInput {
  reviewers?: ReviewMemberInput[];
  merge?: ReviewMemberInput;
  fix?: string;
  loop?: ReviewLoopInput;
}

/** What a review section changes on the recipe's review role; empty or null leaves it alone. */
export interface ReviewPatch {
  agents: RecipeAgent[];
  merge_agent: RecipeAgent | null;
  merge_prompt: PromptSource | null;
  review_loop: ReviewLoop | null;
}

/** A backend "Describe it" may recognise by id or label. */
export interface DescribeCatalog {
  backends: { id: string; label: string }[];
}

/** One line of what "Describe it" read; `topic` is the loop field, `text` is English. */
export interface DescribeLine {
  topic: string;
  text: string;
}

/** Something the sentence did not say; `default` is preselected in `review`. */
export interface DescribeQuestion {
  field: string;
  text: string;
  options: string[];
  default: string;
}

/** `factory_describe_review_loop`: what a sentence says, normalized. Nothing is saved. */
export interface DescribedReviewLoop {
  review: ReviewInput;
  understood: DescribeLine[];
  open_questions: DescribeQuestion[];
  added: DescribeLine[];
  issues: RecipeIssue[];
  /** Null when nothing was recognised or the result has errors (in `issues`). */
  patch: ReviewPatch | null;
}
