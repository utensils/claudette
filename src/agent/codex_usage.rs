//! Per-turn token usage tracking for Codex app-server threads.
//!
//! Codex emits `thread/tokenUsage/updated` after each internal model call with
//! both `total` (cumulative across the whole thread) and `last` (the single
//! most recent API call). `turn/completed` carries no usage block at all.
//!
//! If we only forward `last` on `MessageDelta`, multi-tool turns overwrite
//! earlier calls' usage before any text message is persisted and silently drop
//! most of the turn's billed tokens. Instead, [`CodexTurnUsageTracker`] tracks
//! the thread-cumulative `total` across turns and emits the per-turn delta on
//! `Result.usage` (with `iterations[0]` set to `last` so the context meter
//! still sees the final API call's context fill).

use serde_json::Value;

use super::{TokenUsage, TokenUsageIteration};

/// Raw normalized token counts from one Codex `TokenUsageBreakdown` object.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodexUsageCounts {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub total_tokens: Option<u64>,
}

impl CodexUsageCounts {
    pub(crate) fn from_breakdown(breakdown: &Value) -> Self {
        let raw_input = breakdown
            .get("inputTokens")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let cached_input = breakdown
            .get("cachedInputTokens")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let output = breakdown
            .get("outputTokens")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let reasoning = breakdown
            .get("reasoningOutputTokens")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let total_tokens = breakdown.get("totalTokens").and_then(Value::as_u64);
        Self {
            input_tokens: raw_input.saturating_sub(cached_input),
            output_tokens: output.saturating_add(reasoning),
            cache_read_tokens: cached_input,
            total_tokens,
        }
    }

    pub(crate) fn into_token_usage(self, model_context_window: Option<u64>) -> TokenUsage {
        TokenUsage {
            total_tokens: self.total_tokens,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: Some(self.cache_read_tokens),
            model_context_window,
            iterations: None,
        }
    }

    fn from_token_usage(u: &TokenUsage) -> Self {
        Self {
            input_tokens: u.input_tokens,
            output_tokens: u.output_tokens,
            cache_read_tokens: u.cache_read_input_tokens.unwrap_or(0),
            total_tokens: u.total_tokens,
        }
    }

    fn saturating_add(self, other: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_add(other.input_tokens),
            output_tokens: self.output_tokens.saturating_add(other.output_tokens),
            cache_read_tokens: self
                .cache_read_tokens
                .saturating_add(other.cache_read_tokens),
            total_tokens: match (self.total_tokens, other.total_tokens) {
                (Some(a), Some(b)) => Some(a.saturating_add(b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            },
        }
    }

    fn is_monotonic_from(self, prev: Self) -> bool {
        self.input_tokens >= prev.input_tokens
            && self.output_tokens >= prev.output_tokens
            && self.cache_read_tokens >= prev.cache_read_tokens
    }

    fn delta_from(self, prev: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_sub(prev.input_tokens),
            output_tokens: self.output_tokens.saturating_sub(prev.output_tokens),
            cache_read_tokens: self
                .cache_read_tokens
                .saturating_sub(prev.cache_read_tokens),
            total_tokens: match (self.total_tokens, prev.total_tokens) {
                (Some(a), Some(b)) if a >= b => Some(a - b),
                _ => None,
            },
        }
    }
}

/// Extract `(last_call_usage, optional_thread_total)` from a
/// `thread/tokenUsage/updated` notification's `params`.
pub(crate) fn parse_codex_token_usage(params: &Value) -> (TokenUsage, Option<CodexUsageCounts>) {
    let token_usage = params.get("tokenUsage").unwrap_or(&Value::Null);
    let total_val = token_usage.get("total");
    let last_val = token_usage
        .get("last")
        .or(total_val)
        .unwrap_or(&Value::Null);
    let model_context_window = token_usage
        .get("modelContextWindow")
        .and_then(Value::as_u64);
    let last = CodexUsageCounts::from_breakdown(last_val).into_token_usage(model_context_window);
    let total = total_val
        .filter(|v| v.is_object())
        .map(CodexUsageCounts::from_breakdown);
    (last, total)
}

/// Accumulates Codex `thread/tokenUsage/updated` notifications across a thread
/// and yields one canonical per-turn `TokenUsage` on `turn/completed`.
#[derive(Debug, Default)]
pub(crate) struct CodexTurnUsageTracker {
    /// Cumulative `tokenUsage.total` at the end of the previous turn.
    turn_start_total: Option<CodexUsageCounts>,
    /// Most recent cumulative `tokenUsage.total` observed during this turn.
    latest_total: Option<CodexUsageCounts>,
    /// Sum of `last` notifications for builds that omit `tokenUsage.total`.
    fallback_sum: Option<CodexUsageCounts>,
    /// Final single-call `last` usage for `iterations[0]` (ContextMeter).
    latest_last: Option<TokenUsage>,
}

impl CodexTurnUsageTracker {
    pub(crate) fn observe(&mut self, last: &TokenUsage, thread_total: Option<CodexUsageCounts>) {
        self.latest_last = Some(last.clone());
        match thread_total {
            Some(total) => {
                self.latest_total = Some(total);
            }
            None => {
                let delta = CodexUsageCounts::from_token_usage(last);
                self.fallback_sum = Some(match self.fallback_sum {
                    Some(acc) => acc.saturating_add(delta),
                    None => delta,
                });
            }
        }
    }

    /// Produce the turn's aggregate `TokenUsage` (with `iterations[0]` set to
    /// the final call for ContextMeter) and advance the thread baseline.
    pub(crate) fn finish_turn(&mut self) -> Option<TokenUsage> {
        let last = self.latest_last.take();
        let fallback_sum = self.fallback_sum.take();
        let delta = if let Some(current_total) = self.latest_total.take() {
            let base = self.turn_start_total.unwrap_or_default();
            let d = if current_total.is_monotonic_from(base) {
                current_total.delta_from(base)
            } else {
                // Thread totals reset (e.g. compaction or new thread on same buffer).
                current_total
            };
            self.turn_start_total = Some(current_total);
            d
        } else {
            fallback_sum?
        };

        let model_context_window = last.as_ref().and_then(|u| u.model_context_window);
        let iterations = last.map(|u| {
            vec![TokenUsageIteration {
                total_tokens: u.total_tokens,
                input_tokens: u.input_tokens,
                output_tokens: u.output_tokens,
                cache_creation_input_tokens: u.cache_creation_input_tokens,
                cache_read_input_tokens: u.cache_read_input_tokens,
                model_context_window: u.model_context_window,
            }]
        });

        Some(TokenUsage {
            total_tokens: delta.total_tokens,
            input_tokens: delta.input_tokens,
            output_tokens: delta.output_tokens,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: Some(delta.cache_read_tokens),
            model_context_window,
            iterations,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn multi_call_turn_computes_delta_from_thread_total_and_keeps_last_in_iterations() {
        let mut tracker = CodexTurnUsageTracker::default();

        // Turn 1: two internal tool-use calls.
        let (last1, total1) = parse_codex_token_usage(&json!({
            "tokenUsage": {
                "total": { "totalTokens": 1100, "inputTokens": 1000, "cachedInputTokens": 200, "outputTokens": 80, "reasoningOutputTokens": 20 },
                "last":  { "totalTokens": 1100, "inputTokens": 1000, "cachedInputTokens": 200, "outputTokens": 80, "reasoningOutputTokens": 20 },
                "modelContextWindow": 400000
            }
        }));
        tracker.observe(&last1, total1);

        let (last2, total2) = parse_codex_token_usage(&json!({
            "tokenUsage": {
                "total": { "totalTokens": 2700, "inputTokens": 2500, "cachedInputTokens": 1200, "outputTokens": 160, "reasoningOutputTokens": 40 },
                "last":  { "totalTokens": 1600, "inputTokens": 1500, "cachedInputTokens": 1000, "outputTokens": 80,  "reasoningOutputTokens": 20 },
                "modelContextWindow": 400000
            }
        }));
        tracker.observe(&last2, total2);

        let turn1 = tracker.finish_turn().expect("turn 1 usage");
        // Cumulative turn 1: uncached input 1300 (2500 - 1200), cache_read 1200, output 200
        assert_eq!(turn1.input_tokens, 1300);
        assert_eq!(turn1.cache_read_input_tokens, Some(1200));
        assert_eq!(turn1.output_tokens, 200);
        assert_eq!(turn1.model_context_window, Some(400_000));
        // iterations[0] reflects only the final call (last2) for ContextMeter.
        let iter0 = &turn1.iterations.as_ref().unwrap()[0];
        assert_eq!(iter0.input_tokens, 500);
        assert_eq!(iter0.cache_read_input_tokens, Some(1000));
        assert_eq!(iter0.output_tokens, 100);

        // Turn 2: one call; delta subtracts Turn 1's cumulative total.
        let (last3, total3) = parse_codex_token_usage(&json!({
            "tokenUsage": {
                "total": { "totalTokens": 4800, "inputTokens": 4500, "cachedInputTokens": 3000, "outputTokens": 250, "reasoningOutputTokens": 50 },
                "last":  { "totalTokens": 2100, "inputTokens": 2000, "cachedInputTokens": 1800, "outputTokens": 90,  "reasoningOutputTokens": 10 },
                "modelContextWindow": 400000
            }
        }));
        tracker.observe(&last3, total3);

        let turn2 = tracker.finish_turn().expect("turn 2 usage");
        // Turn 2 uncached input = (4500-3000) - 1300 = 200, cache_read = 3000 - 1200 = 1800, output = 300 - 200 = 100.
        assert_eq!(turn2.input_tokens, 200);
        assert_eq!(turn2.cache_read_input_tokens, Some(1800));
        assert_eq!(turn2.output_tokens, 100);
        assert_eq!(turn2.total_tokens, Some(2100));
    }

    #[test]
    fn sums_last_calls_when_total_is_absent() {
        let mut tracker = CodexTurnUsageTracker::default();
        let (last1, total1) = parse_codex_token_usage(&json!({
            "tokenUsage": {
                "last": { "inputTokens": 500, "cachedInputTokens": 100, "outputTokens": 50 }
            }
        }));
        assert!(total1.is_none());
        tracker.observe(&last1, total1);

        let (last2, total2) = parse_codex_token_usage(&json!({
            "tokenUsage": {
                "last": { "inputTokens": 600, "cachedInputTokens": 400, "outputTokens": 30 }
            }
        }));
        tracker.observe(&last2, total2);

        let turn = tracker.finish_turn().unwrap();
        assert_eq!(turn.input_tokens, 400 + 200);
        assert_eq!(turn.cache_read_input_tokens, Some(100 + 400));
        assert_eq!(turn.output_tokens, 80);
    }

    #[test]
    fn empty_turn_without_usage_returns_none() {
        let mut tracker = CodexTurnUsageTracker::default();
        assert!(tracker.finish_turn().is_none());
    }
}
