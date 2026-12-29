//! Per-turn usage attribution: who did the work for one assistant turn, and
//! what it cost.
//!
//! The chat send loop builds a [`TurnAttributionContext`] from the turn's
//! resolved backend runtime before the agent starts, tells a
//! [`TurnUsageRecorder`] which assistant messages it persists, and calls
//! [`TurnUsageRecorder::finish_turn`] on the harness's `Result` event. That
//! writes one `turn_usage` row keyed by the turn's last assistant message.
//!
//! Cost rule ([`turn_cost`]):
//! - a local backend (Ollama) costs nothing, so no cost is stored even when
//!   the harness reports one;
//! - a cost the harness reports (Claude Code's `total_cost_usd`) is stored
//!   as `reported`;
//! - otherwise a list-price estimate from [`super::pricing::lookup`] is
//!   stored as `estimated` (Codex, Antigravity);
//! - an unknown model, or a turn with no token counts, stores no cost.
//!
//! `chat_messages.cost_usd` is not touched here: estimates live only in
//! `turn_usage`, so `local_aggregate` keeps seeing NULL for unreported rows.

use serde::Serialize;

use crate::agent::{AgentEvent, InnerStreamEvent, StreamEvent, TokenUsage};
use crate::agent_backend::{AgentBackendKind, AgentBackendRuntimeHarness};
use crate::db::Database;
use crate::model::{CostSource, TurnUsage};

/// What the turn ran on, captured when the turn is dispatched.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnAttributionContext {
    pub workspace_id: String,
    pub chat_session_id: String,
    pub repository_id: Option<String>,
    /// `None` when the runtime is the default Claude CLI with inherited
    /// auth (alternative backends off); no backend is invented for it.
    pub backend_id: Option<String>,
    pub backend_kind: Option<AgentBackendKind>,
    pub harness: AgentBackendRuntimeHarness,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Token counts for one turn. Each field is `None` when the harness did not
/// report it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnTokens {
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_creation_tokens: Option<i64>,
}

impl TurnTokens {
    /// The turn-level aggregate of a usage block. Uses the top-level
    /// fields, which Claude Code sums across a turn's model calls, not
    /// `iterations[0]` (the final call only, which the context meter wants).
    pub fn from_usage(usage: &TokenUsage) -> Self {
        Self {
            input_tokens: Some(to_i64(usage.input_tokens)),
            output_tokens: Some(to_i64(usage.output_tokens)),
            cache_read_tokens: usage.cache_read_input_tokens.map(to_i64),
            cache_creation_tokens: usage.cache_creation_input_tokens.map(to_i64),
        }
    }
}

impl TurnTokens {
    /// Field-wise sum; a field stays `None` only when both sides are `None`.
    fn plus(&self, other: &Self) -> Self {
        fn add(a: Option<i64>, b: Option<i64>) -> Option<i64> {
            match (a, b) {
                (None, None) => None,
                _ => Some(a.unwrap_or(0).saturating_add(b.unwrap_or(0))),
            }
        }
        Self {
            input_tokens: add(self.input_tokens, other.input_tokens),
            output_tokens: add(self.output_tokens, other.output_tokens),
            cache_read_tokens: add(self.cache_read_tokens, other.cache_read_tokens),
            cache_creation_tokens: add(self.cache_creation_tokens, other.cache_creation_tokens),
        }
    }
}

fn to_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// What the turn's completion reported, plus what the database knows.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnFacts {
    pub message_id: String,
    pub created_at: String,
    pub tokens: TurnTokens,
    pub reported_cost_usd: Option<f64>,
    pub duration_ms: Option<i64>,
    pub subagent_tokens: Option<i64>,
}

/// Backends that run on the user's hardware and have no per-token cost.
/// Mirrors the guard in [`super::local_aggregate::snapshot_from_locals`].
pub fn is_local_backend(kind: Option<AgentBackendKind>) -> bool {
    matches!(kind, Some(AgentBackendKind::Ollama))
}

/// Whether a harness-reported `total_cost_usd` should be ignored for `kind`.
///
/// Local backends (Ollama) have no marginal per-token cost. Gateway-translated
/// OpenAI-compatible backends run through the Claude CLI, which prices turns
/// using its own Anthropic table (or $0 for unrecognized model ids) — so we
/// ignore its reported figure and estimate from the model's actual token
/// counts via [`super::pricing::lookup`].
pub fn ignore_reported_cost(kind: Option<AgentBackendKind>) -> bool {
    is_local_backend(kind) || kind.is_some_and(AgentBackendKind::needs_gateway)
}

/// The cost to store for a turn and where it came from. See the module docs
/// for the rule. Never guesses: no price and no tokens means no cost.
pub fn turn_cost(
    kind: Option<AgentBackendKind>,
    model: Option<&str>,
    reported_cost_usd: Option<f64>,
    tokens: &TurnTokens,
) -> (Option<f64>, Option<CostSource>) {
    if is_local_backend(kind) {
        return (None, None);
    }
    if !ignore_reported_cost(kind)
        && let Some(cost) = reported_cost_usd
    {
        return (Some(cost), Some(CostSource::Reported));
    }
    if tokens.input_tokens.is_none()
        && tokens.output_tokens.is_none()
        && tokens.cache_read_tokens.is_none()
        && tokens.cache_creation_tokens.is_none()
    {
        return (None, None);
    }
    match model.and_then(super::pricing::lookup) {
        Some(price) => (
            Some(price.cost_with_cache(
                tokens.input_tokens.unwrap_or(0),
                tokens.output_tokens.unwrap_or(0),
                tokens.cache_read_tokens.unwrap_or(0),
                tokens.cache_creation_tokens.unwrap_or(0),
            )),
            Some(CostSource::Estimated),
        ),
        None => (None, None),
    }
}

/// Build the `turn_usage` row for one turn. Pure.
pub fn attribute_turn(ctx: &TurnAttributionContext, facts: &TurnFacts) -> TurnUsage {
    let (cost_usd, cost_source) = turn_cost(
        ctx.backend_kind,
        ctx.model.as_deref(),
        facts.reported_cost_usd,
        &facts.tokens,
    );
    TurnUsage {
        message_id: facts.message_id.clone(),
        chat_session_id: ctx.chat_session_id.clone(),
        workspace_id: ctx.workspace_id.clone(),
        repository_id: ctx.repository_id.clone(),
        backend_id: ctx.backend_id.clone(),
        backend_kind: ctx.backend_kind.and_then(serde_name),
        harness: serde_name(ctx.harness),
        model: ctx.model.clone(),
        effort: ctx.effort.clone(),
        input_tokens: facts.tokens.input_tokens,
        output_tokens: facts.tokens.output_tokens,
        cache_read_tokens: facts.tokens.cache_read_tokens,
        cache_creation_tokens: facts.tokens.cache_creation_tokens,
        subagent_tokens: facts.subagent_tokens,
        cost_usd,
        cost_source,
        duration_ms: facts.duration_ms,
        created_at: facts.created_at.clone(),
    }
}

/// The stored string for a backend kind or harness: its serde name, the same
/// value the settings JSON and the TS mirrors use.
fn serde_name<T: Serialize>(value: T) -> Option<String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => Some(s),
        _ => None,
    }
}

/// Follows one turn and writes its `turn_usage` row on `Result`.
///
/// Feed it, once per event and after the loop has persisted anything for
/// that event, the id of the last assistant message the loop persisted
/// ([`Self::observe`]); then on `Result` call [`Self::finish_turn`]. The
/// messages persisted since the previous `Result` are the turn's messages.
#[derive(Debug, Clone)]
pub struct TurnUsageRecorder {
    ctx: TurnAttributionContext,
    /// The last assistant message id seen, to notice a new one.
    last_seen_message_id: Option<String>,
    /// Assistant messages persisted during the current turn, in order. The
    /// last one anchors the row. Cleared on every `Result`, so a `Result`
    /// with no new message this turn (tool-only turn, Codex compaction)
    /// writes nothing instead of overwriting an earlier turn's row.
    turn_message_ids: Vec<String>,
    /// Shadow of the send loop's `latest_usage`: the last `message_delta`
    /// usage not yet attached to a persisted message. The loop attaches it
    /// to the next message it inserts (so it reaches `chat_messages`) and
    /// drops it on `Result`. Codex can send a call's usage after that
    /// call's message, so the final call's usage is still pending at
    /// `Result`; the Codex row adds it. Cleared when a new message is seen
    /// (it went to `chat_messages`, counted there) and on every `Result`
    /// (counted here, or dropped like the loop does), so it is never
    /// counted twice or carried into the next turn.
    pending_usage: Option<TokenUsage>,
    /// Optional fallback anchor (the turn's user message id) used when a
    /// turn finishes with real usage/cost but persisted no assistant text
    /// message (e.g. a tool-only, AskUserQuestion, or plan-approval turn).
    fallback_anchor_id: Option<String>,
}

impl TurnUsageRecorder {
    pub fn new(ctx: TurnAttributionContext) -> Self {
        Self {
            ctx,
            last_seen_message_id: None,
            turn_message_ids: Vec::new(),
            pending_usage: None,
            fallback_anchor_id: None,
        }
    }

    /// Supply a one-shot fallback anchor message id (typically the triggering
    /// user message) so tool-only turns that report usage or cost are still
    /// attributed instead of silently dropped.
    pub fn with_fallback_anchor(mut self, message_id: impl Into<String>) -> Self {
        self.fallback_anchor_id = Some(message_id.into());
        self
    }

    pub fn context(&self) -> &TurnAttributionContext {
        &self.ctx
    }

    /// Track a `message_delta` usage the way the send loop's `latest_usage`
    /// does. Call for every event, before [`Self::observe`] for that event.
    pub fn observe_event(&mut self, event: &AgentEvent) {
        if let AgentEvent::Stream(StreamEvent::Stream {
            event: InnerStreamEvent::MessageDelta { usage: Some(u) },
        }) = event
        {
            self.pending_usage = Some(u.clone());
        }
    }

    /// Note the loop's current last-persisted assistant message id. A new id
    /// means the loop persisted a message, which took the pending usage.
    pub fn observe(&mut self, last_assistant_message_id: Option<&str>) {
        let Some(id) = last_assistant_message_id else {
            return;
        };
        if self.last_seen_message_id.as_deref() != Some(id) {
            self.last_seen_message_id = Some(id.to_string());
            self.turn_message_ids.push(id.to_string());
            self.pending_usage = None;
        }
    }

    /// One stream event, in a loop that persists assistant messages: note
    /// the event and the loop's last persisted message, and on `Result`
    /// open the database and write the turn's row. Call at the end of each
    /// event's handling, after the loop's own message and cost writes.
    pub fn record_event(
        &mut self,
        db_path: &std::path::Path,
        event: &AgentEvent,
        last_assistant_message_id: Option<&str>,
    ) -> Result<Option<TurnUsage>, String> {
        match self.take_event(event, last_assistant_message_id) {
            Some(pending) => pending.write_to(db_path),
            None => Ok(None),
        }
    }

    /// [`Self::record_event`] without the write: note the event, and on
    /// `Result` hand back the turn's write, to run after the event has been
    /// forwarded. No database access.
    pub fn take_event(
        &mut self,
        event: &AgentEvent,
        last_assistant_message_id: Option<&str>,
    ) -> Option<PendingTurnUsage> {
        self.observe_event(event);
        self.observe(last_assistant_message_id);
        self.take_turn(event)
    }

    /// Forget the current turn without writing (the database was not
    /// reachable). The next turn starts clean.
    pub fn discard_turn(&mut self) {
        self.turn_message_ids.clear();
        self.pending_usage = None;
    }

    /// On a `Result` event, end the turn: the next turn starts clean, and
    /// the returned write, run any time later, stores this turn's row.
    /// `None` when there is nothing to write: not a `Result`, or no
    /// assistant message persisted this turn.
    pub fn take_turn(&mut self, event: &AgentEvent) -> Option<PendingTurnUsage> {
        let AgentEvent::Stream(StreamEvent::Result {
            total_cost_usd,
            duration_ms,
            usage,
            ..
        }) = event
        else {
            return None;
        };
        let mut message_ids = std::mem::take(&mut self.turn_message_ids);
        let pending_usage = self.pending_usage.take();
        if message_ids.is_empty() {
            let has_data = total_cost_usd.is_some() || usage.is_some() || pending_usage.is_some();
            if has_data && let Some(fallback) = self.fallback_anchor_id.take() {
                message_ids.push(fallback);
            } else {
                return None;
            }
        } else {
            self.fallback_anchor_id = None;
        }
        Some(PendingTurnUsage {
            ctx: self.ctx.clone(),
            message_ids,
            pending_usage,
            total_cost_usd: *total_cost_usd,
            duration_ms: *duration_ms,
            usage: usage.clone(),
        })
    }

    /// On a `Result` event, write the usage row for the turn: [`Self::take_turn`]
    /// then [`PendingTurnUsage::write`].
    pub fn finish_turn(
        &mut self,
        db: &Database,
        event: &AgentEvent,
    ) -> rusqlite::Result<Option<TurnUsage>> {
        match self.take_turn(event) {
            Some(pending) => pending.write(db),
            None => Ok(None),
        }
    }
}

/// One finished turn's usage row, not yet written. Taken in stream order by
/// [`TurnUsageRecorder::take_turn`]; the write may run later (after the
/// turn's `Result` has been forwarded) and is idempotent: the row is keyed
/// by the turn's last assistant message.
#[derive(Debug, Clone)]
pub struct PendingTurnUsage {
    ctx: TurnAttributionContext,
    message_ids: Vec<String>,
    pending_usage: Option<TokenUsage>,
    total_cost_usd: Option<f64>,
    duration_ms: Option<i64>,
    usage: Option<TokenUsage>,
}

impl PendingTurnUsage {
    pub fn context(&self) -> &TurnAttributionContext {
        &self.ctx
    }

    /// Open the database at `db_path` and [`Self::write`].
    pub fn write_to(self, db_path: &std::path::Path) -> Result<Option<TurnUsage>, String> {
        let db = Database::open(db_path).map_err(|e| e.to_string())?;
        self.write(&db).map_err(|e| e.to_string())
    }

    /// Write the turn's usage row. Returns the row when one was written, and
    /// `None` when its message is gone.
    ///
    /// Tokens, by harness:
    /// - Codex app-server: `turn/completed` carries no usage. The row sums
    ///   the token columns of the turn's persisted `chat_messages`, the same
    ///   per-message usage the loop already recorded, so the row agrees with
    ///   what the existing meter counts for the turn.
    /// - Claude Code, Antigravity and generic ACP agents: the `Result`
    ///   usage, turn aggregate.
    ///   When the `Result` has no usage (an error or a dropped channel), the
    ///   tokens are NULL and so is the cost. Streaming usage is not a
    ///   fallback for these: the ACP session's `usage_update` reports
    ///   context fill, not turn spend.
    pub fn write(self, db: &Database) -> rusqlite::Result<Option<TurnUsage>> {
        let Some(anchor) = self.message_ids.last() else {
            return Ok(None);
        };
        let Some(created_at) = db.chat_message_created_at(anchor)? else {
            return Ok(None);
        };
        let tokens = match self.ctx.harness {
            AgentBackendRuntimeHarness::CodexAppServer => match &self.usage {
                // Codex's turn-level tracker attaches the cumulative delta from
                // `thread/tokenUsage/updated` (`total`) directly to `Result.usage`.
                // Prefer that over per-message rows so intermediate tool-only
                // calls are never lost.
                Some(u) => TurnTokens::from_usage(u),
                None => {
                    let [input, output, cache_read, cache_creation] =
                        db.chat_message_token_totals(&self.message_ids)?;
                    let persisted = TurnTokens {
                        input_tokens: input,
                        output_tokens: output,
                        cache_read_tokens: cache_read,
                        cache_creation_tokens: cache_creation,
                    };
                    match &self.pending_usage {
                        Some(u) => persisted.plus(&TurnTokens::from_usage(u)),
                        None => persisted,
                    }
                }
            },
            AgentBackendRuntimeHarness::ClaudeCode
            | AgentBackendRuntimeHarness::AntigravityAcp
            | AgentBackendRuntimeHarness::Acp => self
                .usage
                .as_ref()
                .map(TurnTokens::from_usage)
                .unwrap_or_default(),
        };
        let facts = TurnFacts {
            message_id: anchor.clone(),
            created_at,
            tokens,
            reported_cost_usd: self.total_cost_usd,
            duration_ms: self.duration_ms,
            // Summed inside the upsert: the write may run after the turn,
            // concurrently with a tool-activity save.
            subagent_tokens: None,
        };
        let mut row = attribute_turn(&self.ctx, &facts);
        row.subagent_tokens = db.upsert_turn_usage_summing_subagents(&row)?;
        Ok(Some(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ChatMessage, ChatRole};

    fn ctx(kind: Option<AgentBackendKind>, model: Option<&str>) -> TurnAttributionContext {
        TurnAttributionContext {
            workspace_id: "w1".into(),
            chat_session_id: "s1".into(),
            repository_id: Some("r1".into()),
            backend_id: Some("b1".into()),
            backend_kind: kind,
            harness: AgentBackendRuntimeHarness::CodexAppServer,
            model: model.map(String::from),
            effort: Some("high".into()),
        }
    }

    fn tokens(input: i64, output: i64) -> TurnTokens {
        TurnTokens {
            input_tokens: Some(input),
            output_tokens: Some(output),
            cache_read_tokens: Some(3),
            cache_creation_tokens: None,
        }
    }

    fn usage(input: u64, output: u64) -> TokenUsage {
        TokenUsage {
            total_tokens: None,
            input_tokens: input,
            output_tokens: output,
            cache_creation_input_tokens: Some(2),
            cache_read_input_tokens: Some(1),
            model_context_window: None,
            iterations: None,
        }
    }

    fn result(cost: Option<f64>, usage: Option<TokenUsage>) -> AgentEvent {
        AgentEvent::Stream(StreamEvent::Result {
            subtype: "success".into(),
            is_error: None,
            result: None,
            total_cost_usd: cost,
            duration_ms: Some(900),
            usage,
            model_usage: None,
        })
    }

    #[test]
    fn record_event_writes_the_row_on_result_only_and_survives_a_missing_db() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        insert_message(&Database::open(&path).unwrap(), "m1", None);
        let mut c = ctx(Some(AgentBackendKind::Anthropic), None);
        c.harness = AgentBackendRuntimeHarness::ClaudeCode;
        let mut rec = TurnUsageRecorder::new(c);
        let stderr = AgentEvent::Stderr("x".into());
        assert_eq!(rec.record_event(&path, &stderr, Some("m1")), Ok(None));
        let row = rec
            .record_event(&path, &result(Some(0.5), Some(usage(10, 5))), Some("m1"))
            .unwrap()
            .expect("written on Result");
        assert_eq!((row.message_id.as_str(), row.cost_usd), ("m1", Some(0.5)));
        assert!(
            Database::open(&path)
                .unwrap()
                .get_turn_usage("m1")
                .unwrap()
                .is_some()
        );

        // An unreachable database is an error and forgets the turn: the
        // next Result does not write it late.
        insert_message(&Database::open(&path).unwrap(), "m2", None);
        let not_a_dir = dir.path().join("plain-file");
        std::fs::write(&not_a_dir, b"x").unwrap();
        let bad = not_a_dir.join("claudette.db");
        rec.record_event(&bad, &stderr, Some("m2")).unwrap();
        assert!(
            rec.record_event(&bad, &result(None, None), Some("m2"))
                .is_err()
        );
        assert_eq!(
            rec.record_event(&path, &result(None, None), Some("m2")),
            Ok(None)
        );
    }

    fn db_with_message(id: &str) -> Database {
        let db = Database::open_in_memory().unwrap();
        insert_message(&db, id, None);
        db
    }

    /// Insert assistant message `id` with (input, output, cache_read) tokens.
    /// Foreign keys are off: these tests need no workspace or session rows.
    fn insert_message(db: &Database, id: &str, tokens: Option<(i64, i64, i64)>) {
        db.conn()
            .execute_batch("PRAGMA foreign_keys = OFF;")
            .unwrap();
        db.insert_chat_message(&ChatMessage {
            id: id.into(),
            workspace_id: "w1".into(),
            chat_session_id: "s1".into(),
            role: ChatRole::Assistant,
            content: "done".into(),
            cost_usd: None,
            duration_ms: None,
            created_at: String::new(),
            thinking: None,
            input_tokens: tokens.map(|t| t.0),
            output_tokens: tokens.map(|t| t.1),
            cache_read_tokens: tokens.map(|t| t.2),
            cache_creation_tokens: None,
            scheduled_task_id: None,
            author: None,
        })
        .unwrap();
    }

    fn assert_close(got: Option<f64>, want: f64) {
        let got = got.expect("a cost");
        assert!((got - want).abs() < 1e-12, "cost: got {got}, want {want}");
    }

    #[test]
    fn reported_cost_wins_over_an_estimate() {
        // gpt-5.4 is priced, so an estimate was available; the report wins.
        let (cost, source) = turn_cost(
            Some(AgentBackendKind::Anthropic),
            Some("gpt-5.4"),
            Some(0.42),
            &tokens(1_000_000, 1_000_000),
        );
        assert_close(cost, 0.42);
        assert_eq!(source, Some(CostSource::Reported));
    }

    #[test]
    fn estimate_used_when_none_reported_and_model_priced() {
        // gpt-5.4: $2.50 input / $15.00 output / $0.25 cache read per Mtok.
        let t = TurnTokens {
            input_tokens: Some(1_000_000),
            output_tokens: Some(100_000),
            cache_read_tokens: Some(1_000_000),
            cache_creation_tokens: None,
        };
        let (cost, source) = turn_cost(
            Some(AgentBackendKind::CodexNative),
            Some("gpt-5.4"),
            None,
            &t,
        );
        let expected = super::super::pricing::lookup("gpt-5.4")
            .unwrap()
            .cost_with_cache(1_000_000, 100_000, 1_000_000, 0);
        assert!(
            expected > 4.0,
            "cache reads must contribute to the estimate"
        );
        assert_close(cost, expected);
        assert_eq!(source, Some(CostSource::Estimated));
    }

    #[test]
    fn gateway_backends_ignore_claude_cli_reported_cost_and_estimate_instead() {
        let t = TurnTokens {
            input_tokens: Some(1_000_000),
            output_tokens: Some(100_000),
            cache_read_tokens: Some(0),
            cache_creation_tokens: None,
        };
        for kind in [
            AgentBackendKind::OpenAiApi,
            AgentBackendKind::CodexSubscription,
            AgentBackendKind::CustomOpenAi,
        ] {
            let (cost, source) = turn_cost(Some(kind), Some("gpt-5.4"), Some(99.99), &t);
            assert_close(cost, 2.50 + 1.50);
            assert_eq!(source, Some(CostSource::Estimated), "{kind:?}");
        }
    }

    #[test]
    fn unknown_model_gives_no_cost_and_no_source() {
        let t = tokens(1_000, 1_000);
        let unknown = turn_cost(
            Some(AgentBackendKind::Antigravity),
            Some("never-heard-of-it-2030"),
            None,
            &t,
        );
        assert_eq!(unknown, (None, None));
        // Antigravity's built-in Gemini models are not in the price table
        // (OpenAI and Anthropic rows only): no estimate. Claude models it
        // serves are priced; see `non_codex_turn_uses_the_result_usage`.
        let gemini = turn_cost(
            Some(AgentBackendKind::Antigravity),
            Some("gemini-4-neon"),
            None,
            &t,
        );
        assert_eq!(gemini, (None, None));
        let no_model = turn_cost(Some(AgentBackendKind::CodexNative), None, None, &t);
        assert_eq!(no_model, (None, None));
    }

    #[test]
    fn no_tokens_gives_no_estimate() {
        let none = turn_cost(
            Some(AgentBackendKind::CodexNative),
            Some("gpt-5.4"),
            None,
            &TurnTokens::default(),
        );
        assert_eq!(none, (None, None));
    }

    #[test]
    fn local_backend_gives_no_cost_even_when_reported() {
        // The Claude CLI prices an Ollama-routed turn as if it were billed.
        let local = turn_cost(
            Some(AgentBackendKind::Ollama),
            Some("claude-opus-5-5"),
            Some(1.25),
            &tokens(1_000, 1_000),
        );
        assert_eq!(local, (None, None));
    }

    #[test]
    fn attribution_stores_serde_names_for_kind_and_harness() {
        // T8 groups on these strings; they must match the settings JSON and
        // the TS mirrors, not Rust variant names.
        let facts = TurnFacts {
            message_id: "m1".into(),
            created_at: "2026-11-25T10:00:00Z".into(),
            tokens: tokens(10, 20),
            reported_cost_usd: None,
            duration_ms: Some(5),
            subagent_tokens: Some(7),
        };
        let mut c = ctx(Some(AgentBackendKind::OpenAiApi), Some("gpt-5.4"));
        for (harness, name) in [
            (AgentBackendRuntimeHarness::ClaudeCode, "claude_code"),
            (
                AgentBackendRuntimeHarness::CodexAppServer,
                "codex_app_server",
            ),
            (
                AgentBackendRuntimeHarness::AntigravityAcp,
                "antigravity_acp",
            ),
            (AgentBackendRuntimeHarness::Acp, "acp"),
        ] {
            c.harness = harness;
            assert_eq!(attribute_turn(&c, &facts).harness.as_deref(), Some(name));
        }
        let row = attribute_turn(&c, &facts);
        assert_eq!(row.backend_kind.as_deref(), Some("openai_api"));
        c.backend_kind = Some(AgentBackendKind::CodexNative);
        assert_eq!(
            attribute_turn(&c, &facts).backend_kind.as_deref(),
            Some("codex_native")
        );
        c.backend_kind = None;
        assert_eq!(attribute_turn(&c, &facts).backend_kind, None);

        assert_eq!(row.message_id, "m1");
        assert_eq!(row.chat_session_id, "s1");
        assert_eq!(row.workspace_id, "w1");
        assert_eq!(row.repository_id.as_deref(), Some("r1"));
        assert_eq!(row.backend_id.as_deref(), Some("b1"));
        assert_eq!(row.model.as_deref(), Some("gpt-5.4"));
        assert_eq!(row.effort.as_deref(), Some("high"));
        assert_eq!(row.input_tokens, Some(10));
        assert_eq!(row.output_tokens, Some(20));
        assert_eq!(row.cache_read_tokens, Some(3));
        assert_eq!(row.cache_creation_tokens, None);
        assert_eq!(row.subagent_tokens, Some(7));
        assert_eq!(row.duration_ms, Some(5));
        assert_eq!(row.created_at, "2026-11-25T10:00:00Z");
    }

    #[test]
    fn turn_tokens_use_the_turn_aggregate_not_the_last_iteration() {
        let mut u = usage(1_000, 500);
        u.iterations = Some(vec![crate::agent::TokenUsageIteration {
            total_tokens: None,
            input_tokens: 1,
            output_tokens: 1,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
            model_context_window: None,
        }]);
        let t = TurnTokens::from_usage(&u);
        assert_eq!(t.input_tokens, Some(1_000));
        assert_eq!(t.output_tokens, Some(500));
        assert_eq!(t.cache_read_tokens, Some(1));
        assert_eq!(t.cache_creation_tokens, Some(2));
    }

    #[test]
    fn recorder_writes_the_row_and_upsert_is_idempotent_for_a_message() {
        let db = db_with_message("m1");
        let mut c = ctx(Some(AgentBackendKind::Anthropic), Some("opus"));
        c.harness = AgentBackendRuntimeHarness::ClaudeCode;
        let mut rec = TurnUsageRecorder::new(c.clone());
        let ev = result(Some(0.3), Some(usage(100, 40)));
        rec.observe(Some("m1"));
        let row = rec.finish_turn(&db, &ev).unwrap().expect("written");
        assert_eq!(db.get_turn_usage("m1").unwrap(), Some(row.clone()));
        assert_eq!(row.cost_source, Some(CostSource::Reported));
        // The turn's time is its message's stored time, in the same format.
        assert_eq!(
            Some(row.created_at.clone()),
            db.chat_message_created_at("m1").unwrap()
        );
        assert_eq!(row.input_tokens, Some(100));

        // A fresh recorder replaying the same turn (same message id) leaves
        // exactly one row with the same contents.
        let mut again = TurnUsageRecorder::new(c);
        again.observe(Some("m1"));
        again.finish_turn(&db, &ev).unwrap();
        assert_eq!(db.get_turn_usage("m1").unwrap(), Some(row));
        let count: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM turn_usage", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    /// The stream loop takes each turn's write in order and runs it later,
    /// after forwarding the `Result`: writes taken from consecutive turns
    /// land on their own rows in any order, and a repeat changes nothing.
    #[test]
    fn writes_taken_in_order_can_run_later_and_in_any_order() {
        let db = db_with_message("m1");
        insert_message(&db, "m2", None);
        let mut c = ctx(Some(AgentBackendKind::Anthropic), Some("opus"));
        c.harness = AgentBackendRuntimeHarness::ClaudeCode;
        let mut rec = TurnUsageRecorder::new(c);
        let first = rec
            .take_event(&AgentEvent::Stderr("x".into()), Some("m1"))
            .map(|_| ());
        assert!(first.is_none(), "only a Result ends a turn");
        let one = rec
            .take_event(&result(Some(0.1), Some(usage(10, 1))), Some("m1"))
            .expect("turn one");
        let two = rec
            .take_event(&result(Some(0.2), Some(usage(20, 2))), Some("m2"))
            .expect("turn two");
        two.clone().write(&db).unwrap();
        one.write(&db).unwrap();
        two.write(&db).unwrap();
        let (r1, r2) = (
            db.get_turn_usage("m1").unwrap().unwrap(),
            db.get_turn_usage("m2").unwrap().unwrap(),
        );
        assert_eq!((r1.input_tokens, r1.cost_usd), (Some(10), Some(0.1)));
        assert_eq!((r2.input_tokens, r2.cost_usd), (Some(20), Some(0.2)));
    }

    #[test]
    fn a_result_with_no_new_message_this_turn_writes_nothing() {
        // The loop keeps its last assistant id across turns; a later turn
        // that persists no text (tool-only) must not overwrite m1's row.
        let db = db_with_message("m1");
        let mut rec = TurnUsageRecorder::new(ctx(Some(AgentBackendKind::Anthropic), None));
        rec.observe(Some("m1"));
        assert!(
            rec.finish_turn(&db, &result(Some(0.3), Some(usage(1, 1))))
                .unwrap()
                .is_some()
        );
        rec.observe(Some("m1"));
        let later = result(Some(9.0), Some(usage(999, 999)));
        assert!(rec.finish_turn(&db, &later).unwrap().is_none());
        assert_close(db.get_turn_usage("m1").unwrap().unwrap().cost_usd, 0.3);
        // A new message on the next turn records again.
        insert_message(&db, "m2", None);
        rec.observe(Some("m2"));
        assert!(rec.finish_turn(&db, &later).unwrap().is_some());
    }

    #[test]
    fn recorder_writes_nothing_without_an_assistant_message() {
        let db = db_with_message("m1");
        let mut rec = TurnUsageRecorder::new(ctx(Some(AgentBackendKind::CodexNative), None));
        let ev = result(None, None);
        // Tool-only turn / Codex compaction finish: no message this turn.
        assert!(rec.finish_turn(&db, &ev).unwrap().is_none());
        // Anchor that was never persisted.
        rec.observe(Some("ghost"));
        assert!(rec.finish_turn(&db, &ev).unwrap().is_none());
        assert!(db.get_turn_usage("ghost").unwrap().is_none());
        // Non-Result events never write, and do not end the turn.
        rec.observe(Some("m1"));
        let not_result = AgentEvent::Stderr("x".into());
        assert!(rec.finish_turn(&db, &not_result).unwrap().is_none());
        assert!(db.get_turn_usage("m1").unwrap().is_none());
        assert!(rec.finish_turn(&db, &ev).unwrap().is_some());
    }

    #[test]
    fn codex_turn_sums_every_message_the_turn_persisted() {
        // Two assistant messages in one Codex turn, each persisted with its
        // own usage: the row is A+B, matching chat_messages, and the
        // estimate is priced on A+B.
        let db = Database::open_in_memory().unwrap();
        insert_message(&db, "old", Some((7_000, 7_000, 7)));
        insert_message(&db, "a", Some((600_000, 40_000, 10)));
        insert_message(&db, "b", Some((400_000, 60_000, 5)));
        let mut rec =
            TurnUsageRecorder::new(ctx(Some(AgentBackendKind::CodexNative), Some("gpt-5.4")));
        rec.observe(Some("old"));
        rec.finish_turn(&db, &result(None, None)).unwrap();
        rec.observe(None);
        rec.observe(Some("a"));
        rec.observe(Some("a"));
        rec.observe(Some("b"));
        let row = rec.finish_turn(&db, &result(None, None)).unwrap().unwrap();
        assert_eq!(row.message_id, "b");
        assert_eq!(row.input_tokens, Some(1_000_000));
        assert_eq!(row.output_tokens, Some(100_000));
        assert_eq!(row.cache_read_tokens, Some(15));
        assert_eq!(row.cache_creation_tokens, None);
        assert_eq!(row.harness.as_deref(), Some("codex_app_server"));
        assert_eq!(row.cost_source, Some(CostSource::Estimated));
        let expected = super::super::pricing::lookup("gpt-5.4")
            .unwrap()
            .cost_with_cache(1_000_000, 100_000, 15, 0);
        assert_close(row.cost_usd, expected);
    }

    #[test]
    fn codex_turn_with_no_recorded_usage_has_no_tokens_and_no_cost() {
        let db = db_with_message("m1");
        let mut rec =
            TurnUsageRecorder::new(ctx(Some(AgentBackendKind::CodexNative), Some("gpt-5.4")));
        rec.observe(Some("m1"));
        let row = rec.finish_turn(&db, &result(None, None)).unwrap().unwrap();
        assert_eq!(row.input_tokens, None);
        assert_eq!((row.cost_usd, row.cost_source), (None, None));
    }

    #[test]
    fn non_codex_result_without_usage_stores_null_tokens_and_cost() {
        // An Antigravity turn that streamed text then failed: the Result has
        // no usage. The message's own (context-fill) usage must not be used.
        for harness in [
            AgentBackendRuntimeHarness::AntigravityAcp,
            AgentBackendRuntimeHarness::Acp,
            AgentBackendRuntimeHarness::ClaudeCode,
        ] {
            let db = Database::open_in_memory().unwrap();
            insert_message(&db, "m1", Some((200_000, 0, 0)));
            let mut c = ctx(Some(AgentBackendKind::Antigravity), Some("claude-sonnet-5"));
            c.harness = harness;
            let mut rec = TurnUsageRecorder::new(c);
            rec.observe(Some("m1"));
            let row = rec.finish_turn(&db, &result(None, None)).unwrap().unwrap();
            assert_eq!(row.input_tokens, None, "{harness:?}");
            assert_eq!(row.output_tokens, None, "{harness:?}");
            assert_eq!((row.cost_usd, row.cost_source), (None, None), "{harness:?}");
        }
    }

    #[test]
    fn non_codex_turn_uses_the_result_usage() {
        let db = Database::open_in_memory().unwrap();
        insert_message(&db, "m1", Some((5, 5, 0)));
        let mut c = ctx(Some(AgentBackendKind::Antigravity), Some("claude-sonnet-5"));
        c.harness = AgentBackendRuntimeHarness::AntigravityAcp;
        let mut rec = TurnUsageRecorder::new(c);
        rec.observe(Some("m1"));
        let row = rec
            .finish_turn(&db, &result(None, Some(usage(1_000_000, 100_000))))
            .unwrap()
            .unwrap();
        assert_eq!(row.input_tokens, Some(1_000_000));
        assert_eq!(row.output_tokens, Some(100_000));
        // A Claude model served through Antigravity is priced: $2 / $10
        // plus cache read/write tokens.
        assert_eq!(row.cost_source, Some(CostSource::Estimated));
        let expected = super::super::pricing::lookup("claude-sonnet-5")
            .unwrap()
            .cost_with_cache(1_000_000, 100_000, 1, 2);
        assert_close(row.cost_usd, expected);
    }

    /// Mirrors the send loop's handling of `latest_usage` for one Codex
    /// session: a delta replaces it, a persisted message takes it into its
    /// `chat_messages` row, a `Result` drops it. The recorder sees every
    /// event the way `TurnUsageTracker::on_event` feeds it.
    struct CodexLoop {
        db: Database,
        rec: TurnUsageRecorder,
        latest_usage: Option<TokenUsage>,
        last_assistant_msg_id: Option<String>,
    }

    impl CodexLoop {
        fn new() -> Self {
            Self {
                db: Database::open_in_memory().unwrap(),
                rec: TurnUsageRecorder::new(ctx(
                    Some(AgentBackendKind::CodexNative),
                    Some("gpt-5.4"),
                )),
                latest_usage: None,
                last_assistant_msg_id: None,
            }
        }

        fn feed(&mut self, event: &AgentEvent) {
            self.rec.observe_event(event);
            self.rec.observe(self.last_assistant_msg_id.as_deref());
        }

        fn usage(&mut self, input: u64, output: u64) {
            let u = usage(input, output);
            self.latest_usage = Some(u.clone());
            self.feed(&AgentEvent::Stream(StreamEvent::Stream {
                event: InnerStreamEvent::MessageDelta { usage: Some(u) },
            }));
        }

        fn message(&mut self, id: &str) {
            let tokens = self.latest_usage.take().map(|u| {
                (
                    u.input_tokens as i64,
                    u.output_tokens as i64,
                    u.cache_read_input_tokens.unwrap_or(0) as i64,
                )
            });
            insert_message(&self.db, id, tokens);
            self.last_assistant_msg_id = Some(id.to_string());
            self.feed(&AgentEvent::Stderr("assistant".into()));
        }

        fn result(&mut self) -> Option<TurnUsage> {
            let ev = result(None, None);
            self.latest_usage = None;
            self.rec.observe_event(&ev);
            self.rec.observe(self.last_assistant_msg_id.as_deref());
            self.rec.finish_turn(&self.db, &ev).unwrap()
        }
    }

    #[test]
    fn codex_usage_before_message_one_call() {
        let mut l = CodexLoop::new();
        l.usage(1_000_000, 100_000);
        l.message("m1");
        let row = l.result().unwrap();
        assert_eq!(
            (row.input_tokens, row.output_tokens),
            (Some(1_000_000), Some(100_000))
        );
        let expected = super::super::pricing::lookup("gpt-5.4")
            .unwrap()
            .cost_with_cache(1_000_000, 100_000, 1, 0);
        assert_close(row.cost_usd, expected);
    }

    #[test]
    fn codex_message_before_usage_one_call() {
        // Codex sends the call's token count after its message completes:
        // the usage is still pending at Result and must be counted.
        let mut l = CodexLoop::new();
        l.message("m1");
        l.usage(1_000_000, 100_000);
        let row = l.result().unwrap();
        assert_eq!(
            (row.input_tokens, row.output_tokens),
            (Some(1_000_000), Some(100_000))
        );
        assert_eq!(row.cost_source, Some(CostSource::Estimated));
        let expected = super::super::pricing::lookup("gpt-5.4")
            .unwrap()
            .cost_with_cache(1_000_000, 100_000, 1, 2);
        assert_close(row.cost_usd, expected);
    }

    #[test]
    fn codex_message_before_usage_two_calls() {
        // Call 1's usage rides on message 2's chat_messages row; call 2's is
        // pending at Result. The row is call1 + call2, each once.
        let mut l = CodexLoop::new();
        l.message("m1");
        l.usage(600_000, 40_000);
        l.message("m2");
        l.usage(400_000, 60_000);
        let row = l.result().unwrap();
        assert_eq!(row.message_id, "m2");
        assert_eq!(
            (row.input_tokens, row.output_tokens),
            (Some(1_000_000), Some(100_000))
        );
        let expected = super::super::pricing::lookup("gpt-5.4")
            .unwrap()
            .cost_with_cache(1_000_000, 100_000, 2, 2);
        assert_close(row.cost_usd, expected);
    }

    #[test]
    fn codex_consecutive_turns_neither_leak_nor_lose_usage() {
        let mut l = CodexLoop::new();
        l.message("t1");
        l.usage(100, 10);
        let first = l.result().unwrap();
        assert_eq!(
            (first.input_tokens, first.output_tokens),
            (Some(100), Some(10))
        );
        // Turn 2: its own call only. Turn 1's usage was dropped by the loop
        // at Result and is not attached to t2's chat_messages row either.
        l.message("t2");
        l.usage(200, 20);
        let second = l.result().unwrap();
        assert_eq!(
            (second.input_tokens, second.output_tokens),
            (Some(200), Some(20))
        );
        assert_eq!(first.message_id, "t1");
        assert_eq!(second.message_id, "t2");
    }

    /// The write runs off the stream loop, possibly while a tool-activity
    /// save lands. The subagent sum is taken inside the upsert (one
    /// statement), never read first and written after.
    #[test]
    fn the_deferred_write_sums_subagent_tokens_inside_its_upsert() {
        let db = db_with_message("m1");
        let mut rec = TurnUsageRecorder::new(ctx(Some(AgentBackendKind::Anthropic), None));
        let pending = rec
            .take_event(&result(Some(0.1), Some(usage(1, 1))), Some("m1"))
            .unwrap();
        // An activity saved after the turn was taken, before its write.
        checkpoint_with_agents(&db, "cp1", "m1", &[Some(5), Some(7)]);
        let row = pending.write(&db).unwrap().unwrap();
        assert_eq!(row.subagent_tokens, Some(12));
        assert_eq!(
            db.get_turn_usage("m1").unwrap().unwrap().subagent_tokens,
            Some(12)
        );
        let src = include_str!("turn_attribution.rs");
        let body = &src[src.find("pub fn write(self, db: &Database)").unwrap()..];
        let body = &body[..body.find("\n    }\n").unwrap()];
        assert!(
            !body.contains(&["turn_subagent", "_tokens("].concat()),
            "no separate read"
        );
        assert!(body.contains("upsert_turn_usage_summing_subagents("));
    }

    #[test]
    fn discard_turn_starts_the_next_turn_clean() {
        let db = db_with_message("m1");
        let mut rec = TurnUsageRecorder::new(ctx(Some(AgentBackendKind::Anthropic), None));
        rec.observe(Some("m1"));
        rec.discard_turn();
        assert!(
            rec.finish_turn(&db, &result(Some(0.1), None))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn tool_only_turn_with_fallback_anchor_records_cost_and_tokens() {
        let db = db_with_message("u1");
        let mut c = ctx(Some(AgentBackendKind::Anthropic), Some("claude-sonnet-5"));
        c.harness = AgentBackendRuntimeHarness::ClaudeCode;
        let mut rec = TurnUsageRecorder::new(c).with_fallback_anchor("u1");
        // No assistant text persisted, but Result carries cost and usage.
        let row = rec
            .finish_turn(&db, &result(Some(0.35), Some(usage(500, 100))))
            .unwrap()
            .expect("anchored on fallback user message");
        assert_eq!(row.message_id, "u1");
        assert_eq!(row.cost_usd, Some(0.35));
        assert_eq!(row.input_tokens, Some(500));
        // Fallback is one-shot: a later empty Result does not overwrite u1.
        assert!(
            rec.finish_turn(&db, &result(Some(9.0), None))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn codex_result_with_cumulative_usage_prefers_result_over_partial_messages() {
        let db = Database::open_in_memory().unwrap();
        // Only the final call landed on chat_messages; Result carries the
        // full multi-tool turn total from CodexTurnUsageTracker.
        insert_message(&db, "m1", Some((100, 10, 50)));
        let mut rec =
            TurnUsageRecorder::new(ctx(Some(AgentBackendKind::CodexNative), Some("gpt-5.4")));
        rec.observe(Some("m1"));
        let full = TokenUsage {
            total_tokens: Some(1_500_000),
            input_tokens: 400_000,
            output_tokens: 100_000,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: Some(1_000_000),
            model_context_window: Some(400_000),
            iterations: None,
        };
        let row = rec
            .finish_turn(&db, &result(None, Some(full)))
            .unwrap()
            .unwrap();
        assert_eq!(row.input_tokens, Some(400_000));
        assert_eq!(row.output_tokens, Some(100_000));
        assert_eq!(row.cache_read_tokens, Some(1_000_000));
        let expected = super::super::pricing::lookup("gpt-5.4")
            .unwrap()
            .cost_with_cache(400_000, 100_000, 1_000_000, 0);
        assert_close(row.cost_usd, expected);
    }

    /// Insert a checkpoint anchored at `message_id` with `Agent` activities
    /// carrying the given subagent token totals.
    fn checkpoint_with_agents(
        db: &Database,
        cp_id: &str,
        message_id: &str,
        totals: &[Option<i64>],
    ) {
        let conn = db.conn();
        conn.execute(
            "INSERT INTO conversation_checkpoints
                (id, workspace_id, chat_session_id, message_id, turn_index)
             VALUES (?1, 'w1', 's1', ?2, 0)",
            rusqlite::params![cp_id, message_id],
        )
        .unwrap();
        for (i, total) in totals.iter().enumerate() {
            conn.execute(
                "INSERT INTO turn_tool_activities
                    (id, checkpoint_id, tool_use_id, tool_name, agent_total_tokens)
                 VALUES (?1, ?2, ?3, 'Agent', ?4)",
                rusqlite::params![format!("{cp_id}-a{i}"), cp_id, format!("tu-{i}"), total],
            )
            .unwrap();
        }
    }

    #[test]
    fn subagent_tokens_are_summed_for_the_turn_and_null_when_absent() {
        let db = db_with_message("m1");
        assert_eq!(db.turn_subagent_tokens("m1").unwrap(), None);
        checkpoint_with_agents(&db, "cp1", "m1", &[Some(100), None, Some(25)]);
        // Another turn's activities are not counted.
        checkpoint_with_agents(&db, "cp2", "m-other", &[Some(5_000)]);
        assert_eq!(db.turn_subagent_tokens("m1").unwrap(), Some(125));

        checkpoint_with_agents(&db, "cp3", "m3", &[None]);
        assert_eq!(db.turn_subagent_tokens("m3").unwrap(), None);

        let mut rec = TurnUsageRecorder::new(ctx(Some(AgentBackendKind::Anthropic), None));
        rec.observe(Some("m1"));
        let row = rec
            .finish_turn(&db, &result(Some(0.1), None))
            .unwrap()
            .unwrap();
        assert_eq!(row.subagent_tokens, Some(125));
    }

    #[test]
    fn subagent_tokens_refresh_when_activities_land_after_the_row() {
        // The normal order: Result writes the row, then the checkpoint and
        // its tool activities are saved.
        let db = db_with_message("m1");
        let mut rec = TurnUsageRecorder::new(ctx(Some(AgentBackendKind::Anthropic), None));
        rec.observe(Some("m1"));
        rec.finish_turn(&db, &result(Some(0.1), None))
            .unwrap()
            .unwrap();
        assert_eq!(
            db.get_turn_usage("m1").unwrap().unwrap().subagent_tokens,
            None
        );

        checkpoint_with_agents(&db, "cp1", "m1", &[Some(40), Some(2)]);
        // Another turn's subagent tokens must not leak into m1's row.
        checkpoint_with_agents(&db, "cp-other", "m-other", &[Some(5_000)]);
        assert_eq!(
            db.refresh_turn_usage_subagent_tokens_for_checkpoint("cp1")
                .unwrap(),
            1
        );
        assert_eq!(
            db.get_turn_usage("m1").unwrap().unwrap().subagent_tokens,
            Some(42)
        );

        // A background subagent finishes later and reports its total.
        db.conn()
            .execute(
                "UPDATE turn_tool_activities SET agent_total_tokens = 58 WHERE id = 'cp1-a1'",
                [],
            )
            .unwrap();
        assert_eq!(
            db.refresh_turn_usage_subagent_tokens_for_agent_activity("s1", "tu-1")
                .unwrap(),
            1
        );
        assert_eq!(
            db.get_turn_usage("m1").unwrap().unwrap().subagent_tokens,
            Some(98)
        );
        // Wrong session: nothing touched.
        assert_eq!(
            db.refresh_turn_usage_subagent_tokens_for_agent_activity("s-other", "tu-1")
                .unwrap(),
            0
        );
        // No usage row for the checkpoint's turn: nothing touched, no error.
        checkpoint_with_agents(&db, "cp9", "m9", &[Some(1)]);
        assert_eq!(
            db.refresh_turn_usage_subagent_tokens_for_checkpoint("cp9")
                .unwrap(),
            0
        );
    }
}
