//! The review loop a recipe's review role may carry, and the round records
//! and findings ledger the engine keeps while it runs. IO-free; the rules
//! over these types (validation, growth stops, the next step, carrying
//! findings forward) live in `crate::factory::review_loop`.
//!
//! The loop's enums are lenient: a value this version does not know is
//! kept as written (`Unknown`) so a recipe written by a newer app still
//! loads and saves back unchanged, and validation reports it instead of
//! treating it as a default.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::factory::{FindingPriority, ReviewVerdict};

/// Highest `auto_rounds` a loop may ask for.
pub const MAX_AUTO_ROUNDS: u32 = 10;

macro_rules! lenient_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal $(| $alias:literal)*),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant,)+
            /// A value this version does not know, kept as written.
            Unknown(String),
        }

        impl $name {
            /// The canonical spelling of every known value.
            pub const KNOWN: &'static [&'static str] = &[$($text),+];

            /// Read a value: a canonical spelling or an alias, ignoring
            /// case and surrounding spaces. Anything else is `Unknown`.
            pub fn parse(text: &str) -> Self {
                let lower = text.trim().to_ascii_lowercase();
                match lower.as_str() {
                    $($text $(| $alias)* => Self::$variant,)+
                    _ => Self::Unknown(text.trim().to_string()),
                }
            }

            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $text,)+
                    Self::Unknown(text) => text,
                }
            }

            pub fn is_known(&self) -> bool {
                !matches!(self, Self::Unknown(_))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                String::deserialize(d).map(|s| Self::parse(&s))
            }
        }
    };
}

lenient_enum! {
    /// What happens once `auto_rounds` have run and blocking findings are
    /// still open.
    LoopThen {
        /// Each further round needs its own owner yes.
        Ask => "ask" | "ask_each_round",
        /// Stop and ask the owner once what to do.
        Stop => "stop" | "stop_and_ask",
        /// Accept the change with the findings open and move on.
        Continue => "continue" | "accept",
    }
}

lenient_enum! {
    /// What a round after the first reviews.
    Rereview {
        /// Only what the fix rounds changed.
        Delta => "delta",
        /// The whole branch again.
        Full => "full",
    }
}

lenient_enum! {
    /// A reason to stop the loop early and ask the owner.
    StopRule {
        /// The fixes changed more lines than the original change.
        FixOutgrowsChange => "fix_outgrows_change",
        /// More than half the round's blocking findings are on code a fix
        /// round wrote.
        FindingsOnFixCode => "findings_on_fix_code",
        /// A P0 finding predates the change.
        PreexistingP0 => "preexisting_p0",
    }
}

lenient_enum! {
    /// Who addresses a round's findings.
    FixMode {
        /// The implementing session continues.
        SameSession => "same_session",
        /// A fresh run of the recipe's fix role.
        Fresh => "fresh",
    }
}

lenient_enum! {
    /// Which tasks the loop applies to.
    LoopScope {
        EveryTask => "every_task",
        /// Routine tasks keep one review round.
        RiskyOnly => "risky_only",
    }
}

/// Every growth stop, in the order they are listed and evaluated.
pub fn all_stop_rules() -> Vec<StopRule> {
    vec![
        StopRule::FixOutgrowsChange,
        StopRule::FindingsOnFixCode,
        StopRule::PreexistingP0,
    ]
}

/// A review role's loop policy (`RecipeRole::review_loop`). A role without
/// one behaves as before loops existed: one review round and one fix round,
/// by the lead brief. Fields left out take the defaults below.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewLoop {
    /// Rounds that run without asking. Default 1; at most [`MAX_AUTO_ROUNDS`].
    pub auto_rounds: u32,
    /// Default `ask`.
    pub then: LoopThen,
    /// Finding priorities that make another round needed. Default P0, P1.
    pub blocking: Vec<FindingPriority>,
    /// Default `delta`.
    pub rereview: Rereview,
    /// Growth stops in force. Default: all of them.
    pub stop_early: Vec<StopRule>,
    /// Default `same_session`.
    pub fix: FixMode,
    /// Default `every_task`.
    pub applies_to: LoopScope,
    /// The owner's own words, when the loop came from "Describe it".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub described_as: Option<String>,
}

impl Default for ReviewLoop {
    fn default() -> Self {
        Self {
            auto_rounds: 1,
            then: LoopThen::Ask,
            blocking: vec![FindingPriority::P0, FindingPriority::P1],
            rereview: Rereview::Delta,
            stop_early: all_stop_rules(),
            fix: FixMode::SameSession,
            applies_to: LoopScope::EveryTask,
            described_as: None,
        }
    }
}

/// The numbers the growth stops read after a round. Line counts exclude
/// tests and docs; the engine measures them (T24).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GrowthNumbers {
    /// Lines the change touched as of the first round's head.
    pub original_lines: u64,
    /// Lines fix rounds touched since then.
    pub fix_lines: u64,
    /// The round's blocking findings.
    pub blocking: u32,
    /// Of those, the ones on lines a fix round wrote.
    pub blocking_on_fix_code: u32,
    /// P0 findings that predate the change.
    pub preexisting_p0: u32,
}

/// Why the loop asks the owner or stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoopReason {
    /// These growth stops tripped.
    Growth { rules: Vec<StopRule> },
    /// The rounds allowed (`auto_rounds` plus owner-granted ones) have run.
    RoundCap { rounds: u32 },
    /// This many rounds in a row ended with no reviewer report (they do
    /// not count toward the cap, so the engine asks instead of retrying
    /// for ever).
    NoReports { rounds: u32 },
}

/// What the engine does after a round's merged findings are in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum LoopStep {
    /// No blocking findings: the review is done.
    Converged,
    /// Send the findings to the fixer, then review again.
    FixThenReview,
    /// Ask the owner; one yes buys exactly one more round.
    AskOwner { reason: LoopReason },
    /// Stop and ask the owner once what to do.
    Stop { reason: LoopReason },
    /// Accept the change with its findings open.
    AcceptOpen,
}

/// What became of a finding in the ledger.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingOutcome {
    #[default]
    Open,
    Fixed,
    Declined,
    Deferred,
    /// Raised again in a later round.
    Carried,
}

/// A reviewer who filed a finding at a different priority, or dropped it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FindingDissent {
    pub reviewer: String,
    /// The priority this reviewer filed it at; `None` when it was dropped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<FindingPriority>,
    pub dropped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One finding carried across a task's review rounds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LedgerFinding {
    pub id: String,
    /// The round that first raised it.
    pub round_raised: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<FindingPriority>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    /// What goes wrong, as filed.
    pub scenario: String,
    /// The reviewers who raised it, first raiser first.
    pub raised_by: Vec<String>,
    pub dissent: Vec<FindingDissent>,
    /// On a line a fix round wrote.
    pub on_fix_code: bool,
    pub outcome: FindingOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One reviewer's part in a round.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoundReviewer {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// `None` while the reviewer has not reported, or when it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<ReviewVerdict>,
    pub blocking: u32,
    /// The categories of the reviewer's blocking findings, each once, in
    /// the order first raised (T24; absent from older records).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
}

/// The merged list of a round, in counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MergedRound {
    pub blocking: u32,
    pub nits: u32,
    pub dropped: u32,
}

/// One review round of a task: what the drawer's round table and the
/// owner's ask card read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewRoundRecord {
    pub round: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    /// Whether the round counts toward the cap (a round with too few
    /// reviewers, or a fallback, does not).
    pub counts: bool,
    pub reviewers: Vec<RoundReviewer>,
    pub merged: MergedRound,
    /// From round 2 on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub growth: Option<GrowthNumbers>,
    /// Ids of the ledger findings this round raised or carried.
    pub findings: Vec<String>,
    /// What the loop decided after the round; `None` until it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<LoopStep>,
}

impl Default for ReviewRoundRecord {
    fn default() -> Self {
        Self {
            round: 0,
            head_sha: None,
            base_sha: None,
            counts: true,
            reviewers: Vec::new(),
            merged: MergedRound::default(),
            growth: None,
            findings: Vec::new(),
            step: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_accept_aliases_and_keep_unknown_values_as_written() {
        assert_eq!(LoopThen::parse("ask_each_round"), LoopThen::Ask);
        assert_eq!(LoopThen::parse("stop_and_ask"), LoopThen::Stop);
        assert_eq!(LoopThen::parse(" Accept "), LoopThen::Continue);
        assert_eq!(LoopThen::parse("continue"), LoopThen::Continue);
        let odd: LoopThen = serde_json::from_str("\"sometimes\"").unwrap();
        assert_eq!(odd, LoopThen::Unknown("sometimes".into()));
        assert!(!odd.is_known());
        // A value this version does not know saves back unchanged.
        assert_eq!(serde_json::to_string(&odd).unwrap(), "\"sometimes\"");
        // Aliases save as the canonical spelling.
        let ask: LoopThen = serde_json::from_str("\"ask_each_round\"").unwrap();
        assert_eq!(serde_json::to_string(&ask).unwrap(), "\"ask\"");
        for text in LoopThen::KNOWN {
            assert_eq!(LoopThen::parse(text).as_str(), *text);
        }
        for text in Rereview::KNOWN {
            assert_eq!(Rereview::parse(text).as_str(), *text);
        }
        for text in StopRule::KNOWN {
            assert_eq!(StopRule::parse(text).as_str(), *text);
        }
        for text in FixMode::KNOWN {
            assert_eq!(FixMode::parse(text).as_str(), *text);
        }
        for text in LoopScope::KNOWN {
            assert_eq!(LoopScope::parse(text).as_str(), *text);
        }
    }

    #[test]
    fn a_loop_with_every_field_left_out_takes_the_defaults() {
        let parsed: ReviewLoop = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, ReviewLoop::default());
        assert_eq!(parsed.auto_rounds, 1);
        assert_eq!(parsed.then, LoopThen::Ask);
        assert_eq!(parsed.blocking, [FindingPriority::P0, FindingPriority::P1]);
        assert_eq!(parsed.rereview, Rereview::Delta);
        assert_eq!(parsed.stop_early, all_stop_rules());
        assert_eq!(parsed.fix, FixMode::SameSession);
        assert_eq!(parsed.applies_to, LoopScope::EveryTask);
        assert_eq!(parsed.described_as, None);
    }

    #[test]
    fn a_loop_reads_every_field_and_round_trips() {
        let text = r#"{"auto_rounds":3,"then":"stop","blocking":["P0"],"rereview":"full","stop_early":["preexisting_p0"],"fix":"fresh","applies_to":"risky_only","described_as":"Loop 3 times."}"#;
        let parsed: ReviewLoop = serde_json::from_str(text).unwrap();
        assert_eq!(
            parsed,
            ReviewLoop {
                auto_rounds: 3,
                then: LoopThen::Stop,
                blocking: vec![FindingPriority::P0],
                rereview: Rereview::Full,
                stop_early: vec![StopRule::PreexistingP0],
                fix: FixMode::Fresh,
                applies_to: LoopScope::RiskyOnly,
                described_as: Some("Loop 3 times.".into()),
            }
        );
        assert_eq!(serde_json::to_string(&parsed).unwrap(), text);
    }

    #[test]
    fn steps_records_and_ledger_round_trip() {
        let steps = [
            LoopStep::Converged,
            LoopStep::FixThenReview,
            LoopStep::AskOwner {
                reason: LoopReason::Growth {
                    rules: vec![StopRule::FixOutgrowsChange],
                },
            },
            LoopStep::Stop {
                reason: LoopReason::RoundCap { rounds: 3 },
            },
            LoopStep::AcceptOpen,
        ];
        for step in steps {
            let text = serde_json::to_string(&step).unwrap();
            assert_eq!(serde_json::from_str::<LoopStep>(&text).unwrap(), step);
        }
        assert_eq!(
            serde_json::to_string(&LoopStep::AskOwner {
                reason: LoopReason::RoundCap { rounds: 3 }
            })
            .unwrap(),
            r#"{"step":"ask_owner","reason":{"kind":"round_cap","rounds":3}}"#
        );

        let record = ReviewRoundRecord {
            round: 2,
            head_sha: Some("abc".into()),
            base_sha: Some("def".into()),
            counts: true,
            reviewers: vec![RoundReviewer {
                label: "codex".into(),
                run_id: Some("run-1".into()),
                verdict: Some(ReviewVerdict::ChangesRequested),
                blocking: 1,
                categories: Vec::new(),
            }],
            merged: MergedRound {
                blocking: 1,
                nits: 2,
                dropped: 0,
            },
            growth: Some(GrowthNumbers {
                original_lines: 412,
                fix_lines: 188,
                blocking: 1,
                blocking_on_fix_code: 1,
                preexisting_p0: 0,
            }),
            findings: vec!["f1".into()],
            step: Some(LoopStep::FixThenReview),
        };
        let text = serde_json::to_string(&record).unwrap();
        assert_eq!(
            serde_json::from_str::<ReviewRoundRecord>(&text).unwrap(),
            record
        );

        let finding = LedgerFinding {
            id: "f1".into(),
            round_raised: 1,
            priority: Some(FindingPriority::P1),
            category: Some("security".into()),
            path: "src/webhook.ts".into(),
            line: Some(144),
            scenario: "A replayed request is accepted.".into(),
            raised_by: vec!["codex".into(), "claude".into()],
            dissent: vec![FindingDissent {
                reviewer: "antigravity".into(),
                priority: Some(FindingPriority::P2),
                dropped: false,
                reason: None,
            }],
            on_fix_code: true,
            outcome: FindingOutcome::Carried,
            reason: Some("raised again".into()),
        };
        let text = serde_json::to_string(&finding).unwrap();
        assert!(text.contains(r#""outcome":"carried""#), "{text}");
        assert_eq!(
            serde_json::from_str::<LedgerFinding>(&text).unwrap(),
            finding
        );
    }
}
