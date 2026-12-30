//! Reading stored bots one at a time.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::model::{self, Bot, BotIssue, handle_key};

/// One stored bot, usable or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BotEntry {
    /// The handle as stored, or empty when it cannot be read.
    pub handle: String,
    /// `None` when the stored value could not be read as a bot.
    pub bot: Option<Bot>,
    /// What makes the bot unusable. Empty for a usable one.
    pub issues: Vec<BotIssue>,
}

impl BotEntry {
    pub fn usable(&self) -> Option<&Bot> {
        self.bot.as_ref().filter(|_| self.issues.is_empty())
    }
}

/// The fields read before anything else, so a bot in a newer format is
/// reported as that and still holds its handle.
#[derive(Deserialize)]
struct Header {
    #[serde(default)]
    handle: String,
    #[serde(default)]
    format_version: Option<u32>,
}

/// The handle of a stored bot, if it can be read.
pub(super) fn raw_handle(raw: &RawValue) -> Option<String> {
    #[derive(Deserialize)]
    struct Probe {
        handle: String,
    }
    serde_json::from_str::<Probe>(raw.get())
        .ok()
        .map(|p| p.handle)
}

/// Read one stored bot, or one from a bundle.
pub(crate) fn parse(raw: &RawValue) -> BotEntry {
    let newer = serde_json::from_str::<Header>(raw.get())
        .ok()
        .and_then(|h| Some((h.handle, h.format_version?)))
        .filter(|(_, version)| *version != model::BOT_FORMAT_VERSION);
    if let Some((handle, version)) = newer {
        return BotEntry {
            handle,
            bot: None,
            issues: vec![BotIssue::UnsupportedFormatVersion { version }],
        };
    }
    match serde_json::from_str::<Bot>(raw.get()) {
        Ok(bot) => BotEntry {
            handle: bot.handle.clone(),
            issues: model::validate(&bot),
            bot: Some(bot),
        },
        Err(e) => BotEntry {
            handle: raw_handle(raw).unwrap_or_default(),
            bot: None,
            issues: vec![BotIssue::Malformed {
                message: e.to_string(),
            }],
        },
    }
}

/// Read each value on its own. The first bot with a handle keeps it, even an
/// unusable one; later ones are marked [`BotIssue::DuplicateHandle`].
pub fn parse_all(raws: &[Box<RawValue>]) -> Vec<BotEntry> {
    let mut seen = HashSet::new();
    raws.iter()
        .map(|raw| {
            let mut entry = parse(raw);
            if !entry.handle.is_empty() && !seen.insert(handle_key(&entry.handle)) {
                entry.issues.push(BotIssue::DuplicateHandle {
                    handle: entry.handle.clone(),
                });
            }
            entry
        })
        .collect()
}

/// The `bots` key of `.claudette.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoBots {
    pub entries: Vec<BotEntry>,
    /// Why the key as a whole could not be read.
    pub problem: Option<String>,
}

/// Read `bots` from the text of a `.claudette.json` whose other keys have
/// already loaded. Nothing in it can fail the file: each problem is pushed to
/// `warnings` and only the bot it belongs to is unusable.
pub fn read_repo_bots(contents: &str, file_name: &str, warnings: &mut Vec<String>) -> RepoBots {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        bots: Option<Vec<Box<RawValue>>>,
    }
    let raws = match serde_json::from_str::<Probe>(contents) {
        Ok(probe) => probe.bots.unwrap_or_default(),
        Err(e) => {
            let problem = format!("Ignoring \"bots\" in {file_name}: it is not valid: {e}");
            warnings.push(problem.clone());
            return RepoBots {
                entries: Vec::new(),
                problem: Some(problem),
            };
        }
    };
    let entries = parse_all(&raws);
    for (i, entry) in entries.iter().enumerate() {
        if !entry.issues.is_empty() {
            warnings.push(format!(
                "Ignoring bot {} ({:?}) in {file_name}: {}",
                i + 1,
                entry.handle,
                model::list_issues(&entry.issues)
            ));
        }
    }
    RepoBots {
        entries,
        problem: None,
    }
}
