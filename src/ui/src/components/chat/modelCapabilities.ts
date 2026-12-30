/** Built-in Claude models with fast mode on the Anthropic API. */
const FAST_SUPPORTED_MODELS = new Set([
  "claude-opus-5-5", "claude-opus-5", "claude-opus-4-8", "claude-opus-4-8[1m]",
  "claude-fable-5-2", "claude-mythos-5-2",
]);

/** Models that support the "xhigh" effort level. */
const XHIGH_EFFORT_MODELS = new Set([
  "opus", "claude-opus-5-6", "claude-opus-5-5", "claude-opus-5",
  "claude-opus-4-8", "claude-opus-4-8[1m]", "claude-opus-4-7", "claude-opus-4-7[1m]",
  "sonnet", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-sonnet-5",
  "claude-fable-5-2", "claude-fable-5-1", "claude-fable-5", "claude-fable-5[1m]",
  "claude-mythos-5-2", "claude-mythos-5-1",
]);

/** Built-in models with effort controls all offer Max. */
const EFFORT_SUPPORTED_MODELS = new Set([
  ...XHIGH_EFFORT_MODELS,
  "claude-opus-4-6", "claude-opus-4-6[1m]", "claude-sonnet-4-6", "claude-sonnet-4-6[1m]",
]);

export function isFastSupported(model: string): boolean {
  return FAST_SUPPORTED_MODELS.has(model);
}

export function isEffortSupported(model: string): boolean {
  return EFFORT_SUPPORTED_MODELS.has(model);
}

export function isXhighEffortAllowed(model: string): boolean {
  return XHIGH_EFFORT_MODELS.has(model);
}

export function isMaxEffortAllowed(model: string): boolean {
  return isEffortSupported(model);
}
