//! Codex access programs ("Daybreak").
//!
//! For each model Codex reports which cyber access programs the signed-in
//! account may use: `standard`, and `daybreakBlue` or `daybreakRed` when it
//! is enrolled. `turn/start` takes the program to run one turn with. Leaving
//! it out lets the server decide, which can mean Daybreak is on.
//!
//! The rules follow Codex's own (`access_programs.rs` and
//! `helper_daybreak/turn.rs` in openai/codex), so a chat behaves the same
//! here as it does in the Codex CLI.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent_backend::{AgentBackendRuntime, AgentBackendRuntimeHarness};
use crate::db::Database;

const STANDARD: &str = "standard";
/// Blue before Red: Codex uses Red only when Blue isn't offered.
const DAYBREAK_PROGRAMS: [&str; 2] = ["daybreakBlue", "daybreakRed"];

/// `app_settings` prefix for a chat's own choice: `daybreak:<session id>`,
/// `"true"` or `"false"`. No row means the user hasn't chosen.
pub const SESSION_SETTING_PREFIX: &str = "daybreak:";

/// Access programs Codex reported for one model.
///
/// Both fields hold Codex's own strings rather than enums, so a value added
/// by a newer Codex survives being stored and read back.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ModelCyberAccess {
    /// Program names as `turn/start` spells them, e.g. `daybreakBlue`.
    #[serde(default)]
    pub programs: Vec<String>,
    /// Why Daybreak is or isn't offered: `available`, `enrollmentRequired`,
    /// `unavailableForModel` or `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub availability: Option<String>,
}

impl ModelCyberAccess {
    /// Read one model from `model/list` (camelCase) or `codex debug models`
    /// (snake_case). `None` when Codex didn't say.
    pub fn from_codex_model(model: &Value) -> Option<Self> {
        let access = model
            .get("availableAccessPrograms")
            .or_else(|| model.get("available_access_programs"))?;
        let programs: Vec<String> = access
            .get("cyber")?
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .map(camel_case)
            .collect();
        if programs.is_empty() {
            return None;
        }
        Some(Self {
            programs,
            availability: access
                .get("daybreakAvailability")
                .or_else(|| access.get("daybreak_availability"))
                .and_then(Value::as_str)
                .map(camel_case),
        })
    }

    fn offered(&self, name: &str) -> Option<&str> {
        self.programs
            .iter()
            .map(String::as_str)
            .find(|program| *program == name)
    }

    fn standard(&self) -> Option<&str> {
        self.offered(STANDARD)
    }

    fn daybreak(&self) -> Option<&str> {
        DAYBREAK_PROGRAMS.iter().find_map(|name| self.offered(name))
    }
}

/// `daybreak_blue` to `daybreakBlue`; camelCase input is unchanged.
fn camel_case(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut upper = false;
    for c in value.trim().chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The program to send with a turn, or `None` to let the server decide.
///
/// `choice` is the user's: Daybreak on, off, or not chosen.
pub fn program_for_turn(access: Option<&ModelCyberAccess>, choice: Option<bool>) -> Option<String> {
    let program = match (access, choice?) {
        // Off is sent even when Codex said nothing about the model, because
        // leaving it out can turn Daybreak on.
        (None, enabled) => (!enabled).then_some(STANDARD),
        (Some(access), true) => access.daybreak().or_else(|| access.standard()),
        // A model without `standard` can't run with Daybreak off.
        (Some(access), false) => access.standard(),
    };
    program.map(str::to_string)
}

/// Set the access program for a chat's turn on `runtime`. Does nothing for
/// other harnesses.
pub fn apply_to_runtime(
    db: &Database,
    chat_session_id: &str,
    runtime: &mut AgentBackendRuntime,
) -> Result<(), String> {
    if runtime.harness != AgentBackendRuntimeHarness::CodexAppServer {
        return Ok(());
    }
    let choice = session_choice(db, chat_session_id)?.or_else(codex_default);
    runtime.cyber_access_program = program_for_turn(runtime.cyber_access.as_ref(), choice);
    Ok(())
}

fn session_choice(db: &Database, chat_session_id: &str) -> Result<Option<bool>, String> {
    let value = db
        .get_app_setting(&format!("{SESSION_SETTING_PREFIX}{chat_session_id}"))
        .map_err(|e| e.to_string())?;
    Ok(value.and_then(|value| value.parse().ok()))
}

/// The preference `/daybreak` saves in the Codex CLI, which a chat follows
/// until the user chooses for it. `None` when never saved.
pub fn codex_default() -> Option<bool> {
    read_codex_default(&codex_home()?)
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
}

fn read_codex_default(codex_home: &Path) -> Option<bool> {
    top_level_daybreak(&std::fs::read_to_string(codex_home.join("config.toml")).ok()?)
}

/// `daybreak = true|false` above the first table header. Codex writes it
/// there, and the file also has unrelated `daybreak` keys inside tables, so
/// this reads that one line instead of pulling in a TOML parser.
fn top_level_daybreak(config: &str) -> Option<bool> {
    config
        .lines()
        .map(str::trim)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            if key.trim().trim_matches(['"', '\'']) != "daybreak" {
                return None;
            }
            value.split('#').next()?.trim().parse().ok()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn access(programs: &[&str]) -> ModelCyberAccess {
        ModelCyberAccess {
            programs: programs.iter().map(|p| p.to_string()).collect(),
            availability: None,
        }
    }

    #[test]
    fn reads_both_codex_spellings_the_same_way() {
        let from_list = ModelCyberAccess::from_codex_model(&json!({
            "availableAccessPrograms": {
                "cyber": ["standard", "daybreakBlue"],
                "daybreakAvailability": "unavailableForModel",
            }
        }));
        let from_catalog = ModelCyberAccess::from_codex_model(&json!({
            "available_access_programs": {
                "cyber": ["standard", "daybreak_blue"],
                "daybreak_availability": "unavailable_for_model",
            }
        }));
        assert_eq!(from_list, from_catalog);
        let access = from_list.unwrap();
        assert_eq!(access.programs, ["standard", "daybreakBlue"]);
        assert_eq!(access.availability.as_deref(), Some("unavailableForModel"));
    }

    #[test]
    fn missing_metadata_is_unknown_and_new_values_are_kept() {
        for model in [
            json!({}),
            json!({ "availableAccessPrograms": null }),
            json!({ "availableAccessPrograms": { "cyber": [] } }),
            json!({ "availableAccessPrograms": { "cyber": "standard" } }),
        ] {
            assert_eq!(ModelCyberAccess::from_codex_model(&model), None, "{model}");
        }
        let newer = ModelCyberAccess::from_codex_model(&json!({
            "availableAccessPrograms": {
                "cyber": ["standard", "daybreakGreen"],
                "daybreakAvailability": "somethingNew",
            }
        }))
        .unwrap();
        assert_eq!(newer.programs, ["standard", "daybreakGreen"]);
        assert_eq!(newer.availability.as_deref(), Some("somethingNew"));
        assert_eq!(
            program_for_turn(Some(&newer), Some(true)).as_deref(),
            Some("standard"),
            "a program this build doesn't know is never sent"
        );
    }

    #[test]
    fn picks_the_program_codex_would() {
        let blue = access(&["standard", "daybreakBlue"]);
        let both = access(&["standard", "daybreakRed", "daybreakBlue"]);
        let red = access(&["standard", "daybreakRed"]);
        let unsupported = access(&["standard"]);
        let required = access(&["daybreakBlue"]);
        for (access, choice, expected) in [
            (Some(&blue), Some(true), Some("daybreakBlue")),
            (Some(&blue), Some(false), Some("standard")),
            (Some(&blue), None, None),
            (Some(&both), Some(true), Some("daybreakBlue")),
            (Some(&red), Some(true), Some("daybreakRed")),
            (Some(&unsupported), Some(true), Some("standard")),
            (Some(&unsupported), Some(false), Some("standard")),
            (Some(&required), Some(true), Some("daybreakBlue")),
            (Some(&required), Some(false), None),
            (None, Some(true), None),
            (None, Some(false), Some("standard")),
            (None, None, None),
        ] {
            assert_eq!(
                program_for_turn(access, choice).as_deref(),
                expected,
                "{access:?} with {choice:?}"
            );
        }
    }

    #[test]
    fn reads_only_the_top_level_preference() {
        assert_eq!(
            top_level_daybreak("model = \"gpt-6-sol\"\ndaybreak = true # saved\n[a]\n"),
            Some(true)
        );
        assert_eq!(top_level_daybreak("daybreak=false"), Some(false));
        assert_eq!(top_level_daybreak("model = \"x\"\n"), None);
        assert_eq!(top_level_daybreak("daybreak_notice = true\n"), None);
        assert_eq!(
            top_level_daybreak("[desktop.daybreak-enabled]\ndaybreak = true\n"),
            None
        );
    }

    #[test]
    fn a_missing_codex_config_means_no_preference() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_codex_default(dir.path()), None);
        std::fs::write(dir.path().join("config.toml"), "daybreak = true\n").unwrap();
        assert_eq!(read_codex_default(dir.path()), Some(true));
    }

    #[test]
    fn a_chat_choice_sets_the_program_for_codex_only() {
        let db = Database::open_in_memory().unwrap();
        db.set_app_setting("daybreak:chat", "true").unwrap();
        let mut runtime = AgentBackendRuntime {
            harness: AgentBackendRuntimeHarness::CodexAppServer,
            cyber_access: Some(access(&["standard", "daybreakBlue"])),
            ..Default::default()
        };

        apply_to_runtime(&db, "chat", &mut runtime).unwrap();
        assert_eq!(
            runtime.cyber_access_program.as_deref(),
            Some("daybreakBlue")
        );

        db.set_app_setting("daybreak:chat", "false").unwrap();
        apply_to_runtime(&db, "chat", &mut runtime).unwrap();
        assert_eq!(runtime.cyber_access_program.as_deref(), Some("standard"));

        let mut claude = AgentBackendRuntime::default();
        apply_to_runtime(&db, "chat", &mut claude).unwrap();
        assert_eq!(claude, AgentBackendRuntime::default());
    }
}
