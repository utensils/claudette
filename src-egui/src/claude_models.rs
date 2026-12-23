//! Curated model rows and capabilities, shared by
//! the composer, settings, tabs and Claude Code launch options.
use std::sync::LazyLock;

pub const LONG: u32 = 1_000_000;
const STANDARD: u32 = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effort {
    Fixed,
    Adjustable,
    WithXHigh,
}
use Effort::*;

pub struct Model {
    pub id: &'static str,
    pub label: &'static str,
    pub context: u32,
    pub legacy: bool,
    pub effort: Effort,
    pub fast: bool,
}

const fn model(
    id: &'static str,
    label: &'static str,
    context: u32,
    effort: Effort,
    fast: bool,
) -> Model {
    Model {
        id,
        label,
        context,
        legacy: false,
        effort,
        fast,
    }
}

const fn legacy(
    id: &'static str,
    label: &'static str,
    context: u32,
    effort: Effort,
    fast: bool,
) -> Model {
    Model {
        legacy: true,
        ..model(id, label, context, effort, fast)
    }
}

/// `opus`, `sonnet` and `haiku` are Claude Code nicknames, which the core pins
/// to concrete ids (`claudette::agent::model_aliases`): keep their labels in
/// step with `PINNED_MODEL_ALIASES`.
pub const ALL: &[Model] = &[
    model("opus", "Opus 5.6", LONG, WithXHigh, false),
    model("sonnet", "Sonnet 5.6", LONG, WithXHigh, false),
    model("haiku", "Haiku 5.5", LONG, Fixed, false),
    model("claude-fable-5-2", "Fable 5.2", LONG, WithXHigh, true),
    legacy("claude-fable-5-1", "Fable 5.1", LONG, WithXHigh, false),
    legacy("claude-fable-5", "Fable 5", STANDARD, WithXHigh, false),
    legacy("claude-fable-5[1m]", "Fable 5 1M", LONG, WithXHigh, false),
    legacy("claude-opus-5-5", "Opus 5.5", LONG, WithXHigh, true),
    legacy("claude-opus-5", "Opus 5", LONG, WithXHigh, true),
    legacy("claude-opus-4-8", "Opus 4.8", STANDARD, WithXHigh, true),
    legacy("claude-opus-4-8[1m]", "Opus 4.8 1M", LONG, WithXHigh, true),
    legacy("claude-opus-4-7", "Opus 4.7", STANDARD, WithXHigh, false),
    legacy("claude-opus-4-7[1m]", "Opus 4.7 1M", LONG, WithXHigh, false),
    legacy("claude-opus-4-6", "Opus 4.6", STANDARD, Adjustable, false),
    legacy(
        "claude-opus-4-6[1m]",
        "Opus 4.6 1M",
        LONG,
        Adjustable,
        false,
    ),
    legacy("claude-opus-4-5", "Opus 4.5", STANDARD, Fixed, false),
    legacy("claude-sonnet-5-5", "Sonnet 5.5", LONG, WithXHigh, false),
    legacy("claude-sonnet-5", "Sonnet 5", LONG, WithXHigh, false),
    legacy(
        "claude-sonnet-4-6",
        "Sonnet 4.6",
        STANDARD,
        Adjustable,
        false,
    ),
    legacy(
        "claude-sonnet-4-6[1m]",
        "Sonnet 4.6 1M",
        LONG,
        Adjustable,
        false,
    ),
    legacy("claude-sonnet-4-5", "Sonnet 4.5", STANDARD, Fixed, false),
    legacy("claude-haiku-3-5", "Haiku 3.5", STANDARD, Fixed, false),
];

pub fn get(id: &str) -> Option<&'static Model> {
    // The picker advertises aliases. A session can still carry a concrete
    // model ID, whose settings and label follow the same row.
    let row = match id {
        "claude-opus-5-6" => "opus",
        "claude-sonnet-5-6" => "sonnet",
        "claude-haiku-5-5" => "haiku",
        _ => id,
    };
    ALL.iter().find(|m| m.id == row)
}

/// get_host_env_flags reads the launching process once. Presence counts,
/// including an empty value or "0". This is independent of the shell probe.
pub static DISABLE_1M: LazyLock<bool> =
    LazyLock::new(|| std::env::var("CLAUDE_CODE_DISABLE_1M_CONTEXT").is_ok());

/// Only the five opt-in variants have a short equivalent. Preserve
/// native long-context aliases and other providers' opaque model ids.
pub fn effective<'a>(id: &'a str, provider: Option<&str>, limited: bool) -> &'a str {
    if limited
        && matches!(provider, None | Some("" | "anthropic"))
        && let Some(short) = id.strip_suffix("[1m]")
        && get(id).is_some()
        && get(short).is_some_and(|m| m.context < LONG)
    {
        return short;
    }
    id
}

/// chatHelpers.shouldDisable1mContext describes the selected model, not
/// the launcher's visibility preference. The core clears inherited flags.
pub fn short_context(id: Option<&str>, provider: Option<&str>) -> bool {
    matches!(provider, None | Some("" | "anthropic"))
        && id.and_then(get).is_some_and(|m| m.context < LONG)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_opt_in_variants_change_under_the_host_limit() {
        let mut count = 0;
        for m in ALL {
            assert_eq!(effective(m.id, None, false), m.id);
            assert_eq!(effective(m.id, Some("other"), true), m.id);
            let active = effective(m.id, Some("anthropic"), true);
            if active != m.id {
                count += 1;
                assert_eq!(format!("{active}[1m]"), m.id);
                assert!(short_context(Some(active), None));
            }
        }
        assert_eq!(count, 5);
        for id in ["sonnet", "opus", "haiku", "claude-fable-5-2", "unknown[1m]"] {
            assert_eq!(effective(id, None, true), id);
            assert!(!short_context(Some(id), None));
        }
        assert!(short_context(Some("claude-haiku-3-5"), Some("anthropic")));
        assert!(!short_context(Some("claude-haiku-3-5"), Some("other")));
        assert!(!short_context(None, None));
    }

    #[test]
    fn nickname_rows_name_the_version_the_core_pins() {
        for (key, pinned) in claudette::agent::model_aliases::PINNED_MODEL_ALIASES {
            let row = get(pinned).unwrap_or_else(|| panic!("{key} pins an unlisted model"));
            let version = pinned.strip_prefix("claude-").unwrap().replace('-', " ");
            let (family, digits) = version.split_once(' ').unwrap();
            let label = row.label.to_lowercase();
            assert_eq!(label, format!("{family} {}", digits.replace(' ', ".")));
            assert!(!row.legacy);
        }
        assert_eq!(get("haiku").unwrap().label, "Haiku 5.5");
    }
}
