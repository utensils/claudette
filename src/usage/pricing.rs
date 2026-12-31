//! Model pricing used by the cost estimation path, backed by the
//! `llm-prices` crate.
//!
//! Used by [`turn_attribution`](super::turn_attribution) and
//! [`local_aggregate`](super::local_aggregate) when the harness does not
//! report an authoritative dollar figure (Codex, Antigravity/ACP, and
//! gateway-translated OpenAI-compatible backends).
//! Costs are best-effort — the lookup falls back to `None` for unknown
//! model ids so callers drop the dollar figure rather than invent one.

/// $/Mtok rates for a single model.
///
/// `prompt_per_mtok_usd` covers uncached input tokens;
/// `completion_per_mtok_usd` covers output tokens;
/// `cache_read_per_mtok_usd` covers prompt-cache reads (falls back to
/// `prompt_per_mtok_usd` when a model lists no separate cache-read rate);
/// `cache_write_per_mtok_usd` covers prompt-cache writes (falls back to
/// `prompt_per_mtok_usd` when a model lists no separate cache-write rate).
#[derive(Debug, Clone, Copy)]
pub struct ModelPricing {
    pub prompt_per_mtok_usd: f64,
    pub completion_per_mtok_usd: f64,
    pub cache_read_per_mtok_usd: Option<f64>,
    pub cache_write_per_mtok_usd: Option<f64>,
}

impl ModelPricing {
    /// Estimated dollar cost for an uncached `(input, output)` token pair.
    pub fn cost(&self, input_tokens: i64, output_tokens: i64) -> f64 {
        self.cost_with_cache(input_tokens, output_tokens, 0, 0)
    }

    /// Estimated dollar cost including prompt-cache reads and writes.
    ///
    /// Uses standard per-token rates rather than switching on a single-call
    /// long-context threshold, because callers may pass summed multi-call
    /// turn or session aggregates whose combined prompt total exceeds a
    /// single request's context window.
    pub fn cost_with_cache(
        &self,
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
        cache_creation_tokens: i64,
    ) -> f64 {
        const M: f64 = 1_000_000.0;
        let input = (input_tokens.max(0) as f64) * self.prompt_per_mtok_usd;
        let output = (output_tokens.max(0) as f64) * self.completion_per_mtok_usd;
        let cache_read_rate = self
            .cache_read_per_mtok_usd
            .unwrap_or(self.prompt_per_mtok_usd);
        let cache_read = (cache_read_tokens.max(0) as f64) * cache_read_rate;
        let cache_write_rate = self
            .cache_write_per_mtok_usd
            .unwrap_or(self.prompt_per_mtok_usd);
        let cache_write = (cache_creation_tokens.max(0) as f64) * cache_write_rate;
        (input + output + cache_read + cache_write) / M
    }
}

/// Lookup pricing for a model id. Returns `None` for unknown models, so
/// callers drop the dollar figure rather than guess. Matching is
/// case-insensitive and tolerant of common id variants (`gpt-5.4`,
/// `gpt-5.4-2026-04-01`, `openai/gpt-5.4`, `codex-subscription/gpt-5.4`,
/// `gpt-5.3-codex-spark`, `claude-opus-5-5[1m]`, ...).
///
/// Rates come from the [`llm_prices`] table, which records each model's
/// list price with the provider's pricing page and the date it was checked.
/// Only OpenAI and Anthropic rows are used: those are the providers the
/// backends bill through. An open-weight model such as `gpt-oss-20b` served
/// from a local endpoint therefore gets no price instead of a reseller's.
///
/// A trailing context-window tag such as `[1m]` is stripped first: the
/// gateway uses it to select the 1M-context variant, which bills at the
/// same per-token rates as the bare model id. If the id still misses, it is
/// retried on the part after the last `/` (any namespace prefix), then with
/// trailing `-` segments trimmed one at a time, so a variant such as
/// `gpt-5.3-codex-spark` takes the `gpt-5.3-codex` price.
pub fn lookup(model_id: &str) -> Option<ModelPricing> {
    let id = model_id.trim();
    let id = match id.rfind('[') {
        Some(i) if id.ends_with(']') => &id[..i],
        _ => id,
    };
    let mut candidate = id;
    let price = loop {
        if let Some(price) = billed_row(candidate) {
            break price;
        }
        // Use Anthropic's list prices until llm-prices adds these models.
        // https://platform.claude.com/docs/en/models/overview
        if candidate.eq_ignore_ascii_case("claude-opus-5-6") {
            return Some(ModelPricing {
                prompt_per_mtok_usd: 4.00,
                completion_per_mtok_usd: 20.00,
                cache_read_per_mtok_usd: Some(0.20),
                cache_write_per_mtok_usd: Some(5.00),
            });
        }
        if candidate.eq_ignore_ascii_case("claude-sonnet-5-6") {
            return Some(ModelPricing {
                prompt_per_mtok_usd: 2.00,
                completion_per_mtok_usd: 10.00,
                cache_read_per_mtok_usd: Some(0.10),
                cache_write_per_mtok_usd: Some(2.50),
            });
        }
        // llm-prices lists Mythos only under resellers, which `billed_row` skips.
        if candidate.eq_ignore_ascii_case("claude-mythos-5-2") {
            return Some(ModelPricing {
                prompt_per_mtok_usd: 8.00,
                completion_per_mtok_usd: 40.00,
                cache_read_per_mtok_usd: Some(0.20),
                cache_write_per_mtok_usd: Some(10.00),
            });
        }
        if candidate.eq_ignore_ascii_case("claude-mythos-5-1") {
            return Some(ModelPricing {
                prompt_per_mtok_usd: 10.00,
                completion_per_mtok_usd: 50.00,
                cache_read_per_mtok_usd: Some(0.25),
                cache_write_per_mtok_usd: Some(12.50),
            });
        }
        // Use OpenAI's standard short-context rates until llm-prices adds this model.
        // https://developers.openai.com/api/docs/models/gpt-6.3-astra
        if candidate.eq_ignore_ascii_case("gpt-6.3-astra") {
            return Some(ModelPricing {
                prompt_per_mtok_usd: 8.00,
                completion_per_mtok_usd: 40.00,
                cache_read_per_mtok_usd: Some(0.40),
                cache_write_per_mtok_usd: None,
            });
        }
        candidate = if let Some((_, bare)) = candidate.rsplit_once('/') {
            bare
        } else {
            candidate.rsplit_once('-')?.0
        };
    };
    let cache_write = price
        .cache_write("5m")
        .or_else(|| price.cache_write.first().map(|(_, rate)| *rate));
    Some(ModelPricing {
        prompt_per_mtok_usd: price.input?,
        completion_per_mtok_usd: price.output?,
        cache_read_per_mtok_usd: price.cache_read,
        cache_write_per_mtok_usd: cache_write,
    })
}

/// The OpenAI, Anthropic, or Google row for `id`, if one of those first-party
/// providers lists it.
fn billed_row(id: &str) -> Option<&'static llm_prices::Price> {
    if id.is_empty() {
        return None;
    }
    [
        llm_prices::Provider::OpenAi,
        llm_prices::Provider::Anthropic,
        llm_prices::Provider::Google,
    ]
    .into_iter()
    .find_map(|p| p.lookup(id).filter(|row| row.provider == p.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_rates(id: &str, prompt: f64, completion: f64) {
        let p = lookup(id).unwrap_or_else(|| panic!("{id} has pricing"));
        assert!(
            (p.prompt_per_mtok_usd - prompt).abs() < 1e-9,
            "{id} prompt: got {}, want {prompt}",
            p.prompt_per_mtok_usd,
        );
        assert!(
            (p.completion_per_mtok_usd - completion).abs() < 1e-9,
            "{id} completion: got {}, want {completion}",
            p.completion_per_mtok_usd,
        );
    }

    /// OpenAI list prices. The previous hand-written table carried GPT-5
    /// launch rates ($1.25 / $10) for every 5.x model, which undercounted
    /// GPT-5.4 by 2x on input and 1.5x on output.
    #[test]
    fn openai_list_prices() {
        assert_rates("gpt-5.4", 2.50, 15.00);
        assert_rates("gpt-5.4-mini", 0.75, 4.50);
        assert_rates("gpt-5.3-codex", 1.75, 14.00);
        assert_rates("gpt-6-sol", 2.00, 10.00);
        assert_rates("gpt-6-luna", 0.10, 0.50);
        assert_rates("gpt-6.2-sol", 2.00, 10.00);
        assert_rates("gpt-6.2-astra", 8.00, 40.00);
        assert_rates("gpt-6.3-astra", 8.00, 40.00);
        assert_rates("gpt-6.1-sol", 2.00, 10.00);
        assert_rates("gpt-6.1-terra", 1.00, 5.00);
        assert_rates("gpt-6-astra", 10.00, 50.00);
        assert_rates("gpt-4o", 2.50, 10.00);
        assert_rates("gpt-4o-mini", 0.15, 0.60);
    }

    /// Models the app offers that the old table had no row for, so the
    /// usage meter showed no dollar figure at all.
    #[test]
    fn models_missing_from_the_old_table() {
        assert_rates("gpt-5.5", 5.00, 30.00);
        assert_rates("gpt-5.2", 1.75, 14.00);
        assert_rates("claude-opus-4-20250514", 15.00, 75.00);
    }

    #[test]
    fn anthropic_list_prices() {
        assert_rates("claude-fable-5-2", 8.00, 40.00);
        assert_rates("claude-fable-5-1", 10.00, 50.00);
        assert_rates("claude-fable-5", 10.00, 50.00);
        assert_rates("claude-mythos-5-2", 8.00, 40.00);
        assert_rates("claude-mythos-5-1", 10.00, 50.00);
        assert_rates("claude-opus-5-6", 4.00, 20.00);
        assert_rates("claude-opus-5-5", 4.00, 20.00);
        assert_rates("claude-opus-5", 5.00, 25.00);
        assert_rates("claude-opus-4-8", 5.00, 25.00);
        assert_rates("claude-opus-4-5", 5.00, 25.00);
        assert_rates("claude-sonnet-5-6", 2.00, 10.00);
        assert_rates("claude-sonnet-4-6", 3.00, 15.00);
        assert_rates("claude-haiku-4-5", 1.00, 5.00);
    }

    /// Sonnet 5's $2 / $10 launch price became its standard price; the
    /// scheduled move to $3 / $15 on 2026-09-01 was cancelled (footnote on
    /// Anthropic's pricing page).
    #[test]
    fn sonnet_5_standard_price() {
        assert_rates("claude-sonnet-5", 2.00, 10.00);
    }

    #[test]
    fn id_variants_resolve() {
        // Dated snapshots and provider-qualified ids (Pi qualifies ids as
        // `<provider>/<id>`) share the bare model's price.
        assert_rates("openai/gpt-6-sol-2026-09-22", 2.00, 10.00);
        assert_rates("codex-subscription/GPT-6.3-ASTRA", 8.00, 40.00);
        assert_rates("gpt-5.4-2026-04-01", 2.50, 15.00);
        assert_rates("openai/gpt-5.4-mini", 0.75, 4.50);
        assert_rates("anthropic/claude-sonnet-5", 2.00, 10.00);
        assert_rates("anthropic/claude-opus-5-6[1m]", 4.00, 20.00);
        assert_rates("GPT-5.4", 2.50, 15.00);
        // The `[1m]` gateway form bills at the bare model's rates.
        assert_rates("claude-fable-5-2[1m]", 8.00, 40.00);
        assert_rates("claude-opus-5-5[1m]", 4.00, 20.00);
        assert_rates("claude-sonnet-5[1m]", 2.00, 10.00);
    }

    #[test]
    fn variant_and_namespaced_ids_resolve() {
        // Codex discovery returns variant ids such as `gpt-5.3-codex-spark`;
        // they take the base model's price.
        assert_rates("gpt-5.3-codex-spark", 1.75, 14.00);
        // Provider-qualified ids with namespaces the crate doesn't know.
        assert_rates("codex-subscription/gpt-5.4", 2.50, 15.00);
        assert_rates("mygw/gpt-5.4", 2.50, 15.00);
        assert_rates("mygw/gpt-5.4-mini", 0.75, 4.50);
    }

    #[test]
    fn self_hosted_open_weight_models_get_no_price() {
        // Only resellers price gpt-oss; served locally it costs the user nothing.
        assert!(lookup("gpt-oss-20b").is_none());
        assert!(lookup("openai/gpt-oss-20b").is_none());
        assert!(lookup("lmstudio/gpt-oss-20b").is_none());
        assert!(lookup("totally-unknown-model").is_none());
    }

    #[test]
    fn longer_id_wins() {
        // `gpt-5.4-mini` must not collapse onto `gpt-5.4`, nor
        // `claude-fable-5-2` onto `claude-fable-5`.
        let mini = lookup("gpt-5.4-mini").unwrap();
        let full = lookup("gpt-5.4").unwrap();
        assert!(mini.prompt_per_mtok_usd < full.prompt_per_mtok_usd);
        let f52 = lookup("claude-fable-5-2").unwrap();
        let f5 = lookup("claude-fable-5").unwrap();
        assert!(f52.prompt_per_mtok_usd < f5.prompt_per_mtok_usd);
    }

    #[test]
    fn lookup_unknown_returns_none() {
        assert!(lookup("never-heard-of-it-2030").is_none());
        assert!(lookup("").is_none());
    }

    #[test]
    fn cost_math() {
        let p = ModelPricing {
            prompt_per_mtok_usd: 1.00,
            completion_per_mtok_usd: 2.00,
            cache_read_per_mtok_usd: Some(0.10),
            cache_write_per_mtok_usd: Some(1.25),
        };
        // 500k prompt + 250k completion = 0.50 + 0.50 = 1.00
        assert!((p.cost(500_000, 250_000) - 1.00).abs() < 1e-9);
        // With 1M cache reads ($0.10) + 200k cache writes ($0.25) = 1.35
        assert!((p.cost_with_cache(500_000, 250_000, 1_000_000, 200_000) - 1.35).abs() < 1e-9);
        // Negative inputs (corrupt rows) clamp to zero.
        assert_eq!(p.cost(-100, -100), 0.0);
        assert_eq!(p.cost_with_cache(-100, -100, -100, -100), 0.0);
    }

    #[test]
    fn google_gemini_models_resolve_with_cache_rates() {
        assert_rates("gemini-4-argon", 2.00, 10.00);
        assert_rates("gemini-3.8-flash", 0.75, 3.75);
        assert_rates("gemini-2.5-pro", 1.25, 10.00);
        let argon = lookup("gemini-4-argon").unwrap();
        assert_eq!(argon.cache_read_per_mtok_usd, Some(0.10));
        // 1M cache reads alone bills $0.10, not $0.
        assert!((argon.cost_with_cache(0, 0, 1_000_000, 0) - 0.10).abs() < 1e-9);
    }

    #[test]
    fn cache_rates_are_populated_for_codex_and_anthropic_models() {
        let gpt54 = lookup("gpt-5.4").unwrap();
        assert!(gpt54.cache_read_per_mtok_usd.is_some());
        let cached_only = gpt54.cost_with_cache(0, 0, 1_000_000, 0);
        assert!(
            cached_only > 0.0 && cached_only < gpt54.prompt_per_mtok_usd,
            "expected discounted cache read rate, got {cached_only}"
        );

        let mythos = lookup("claude-mythos-5-2").unwrap();
        assert_eq!(mythos.cache_read_per_mtok_usd, Some(0.20));
        assert_eq!(mythos.cache_write_per_mtok_usd, Some(10.00));

        let sonnet = lookup("claude-sonnet-5-6").unwrap();
        assert_eq!(sonnet.cache_read_per_mtok_usd, Some(0.10));
        assert_eq!(sonnet.cache_write_per_mtok_usd, Some(2.50));
        assert!((sonnet.cost_with_cache(0, 0, 1_000_000, 1_000_000) - 2.60).abs() < 1e-9);
    }
}
