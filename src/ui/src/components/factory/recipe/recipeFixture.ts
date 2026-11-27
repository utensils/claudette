// A recipe that uses every recipe field, shared by the "Copy as .claudette.json"
// test here and the Rust test that parses `claudetteJson.fixture.json` with
// `config::load_config`. Edit it and regenerate the fixture together.
import type { Recipe } from "../../../types/factory";

const none = { skill: null, command: null, inline: null, builtin: null, append: null };

export const fixtureRecipe: Recipe = {
  guidance: "Prefer the routine role.",
  roles: [
    {
      id: "lead",
      kind: "lead",
      label: "Lead",
      agents: [{ backend_id: "anthropic", model: "opus", effort: "high" }],
      merge: null,
      prompt: { ...none, builtin: "lead" },
      permission: "full",
      timeout_minutes: null,
      fallback: [],
      use_when: "",
    },
    {
      id: "implement",
      kind: "implement",
      label: "Implement",
      agents: [{ backend_id: null, model: null, effort: null }],
      merge: null,
      prompt: { ...none, inline: "Do {{task_title}}.", append: "Run the tests." },
      permission: "standard",
      timeout_minutes: 45,
      fallback: [{ backend_id: "codex", model: null, effort: null }],
      use_when: "A well-specified change.",
    },
    {
      id: "review",
      kind: "review",
      label: "Review",
      agents: [
        { backend_id: "anthropic", model: "sonnet", effort: null },
        { backend_id: "codex", model: "gpt-x", effort: "high" },
      ],
      merge: {
        agent: { backend_id: "anthropic", model: "opus", effort: null },
        prompt: { ...none, builtin: "merge-reviews" },
      },
      prompt: { ...none, command: "review-pr" },
      permission: "review",
      timeout_minutes: 20,
      fallback: [],
      use_when: "Every change.",
    },
    {
      id: "fix",
      kind: "fix",
      label: "Fix",
      agents: [{ backend_id: null, model: null, effort: null }],
      merge: null,
      prompt: { ...none },
      permission: "",
      timeout_minutes: null,
      fallback: [],
      use_when: "After a review asks for changes.",
    },
  ],
};
