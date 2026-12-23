//! Debug driver: dialogs that otherwise need a blocked file, a script or
//! another machine to appear. The samples are for looking at; nothing here
//! runs a script or contacts a machine.

use serde_json::Value;

use crate::backend::guards::{ArchiveScript, ScriptSource};
use crate::backend::settings::workspace::EnvSourceInfo;
use crate::state::{Action, AppState};

/// Open `name`; false when it is not one of these.
pub fn open(name: &str, p: &Value, s: &mut AppState) -> bool {
    let text = |k: &str| {
        let v = p.get(k).and_then(Value::as_str);
        v.unwrap_or_default().to_string()
    };
    let repo = text("repo_id");
    match name {
        "relink_repo" => {
            if let Some(r) = s.repos.iter_mut().find(|r| r.id == repo) {
                r.path_valid = false;
            }
            s.act(Action::Repo(crate::repo_ops::RepoAction::Relink(repo)));
        }
        "archive_script" => {
            s.guards.archive_consent = Some(crate::guards::ArchiveConsent {
                workspace_id: text("workspace_id"),
                script: ArchiveScript {
                    repo_id: repo,
                    script: text("script"),
                    source: ScriptSource::RepoConfig,
                    auto_run: false,
                },
                always_run: false,
            });
        }
        "setup_script" => {
            use claudette::ops::workspace::PreparedSetup;
            let none = std::path::Path::new("/nonexistent");
            if let Ok(Some(setup)) = PreparedSetup::resolve(none, Some(&text("script"))) {
                let id = text("workspace_id");
                let review = crate::backend::setup::Review::sample(id, repo, setup);
                s.setup.reviews.push_back(review);
            }
        }
        "scheduled_task" => {
            use crate::scheduler_state::SchedAction;
            s.act(Action::Scheduler(SchedAction::Open));
            s.act(Action::Scheduler(SchedAction::NewTask));
        }
        "trust_remote" => {
            s.remote.trust = Some(crate::views::remote::TrustPrompt {
                host: "studio.local".into(),
                port: 7683,
                token: String::new(),
                fingerprint: "0123456789abcdef".repeat(4),
                matches_advertised: true,
            });
        }
        "env_trust" => {
            let source = |name: &str, error: &str| EnvSourceInfo {
                plugin_name: format!("env-{name}"),
                display_name: name.into(),
                detected: true,
                enabled: true,
                unavailable: false,
                vars_contributed: 0,
                cached: false,
                evaluated_at_ms: 0,
                error: Some(error.into()),
            };
            crate::env_state::open_sample(
                s,
                &repo,
                &[
                    source("direnv", &text("direnv")),
                    source("mise", &text("mise")),
                ],
            );
        }
        "pair_remote" => {
            let host = crate::backend::remote::Discovered {
                name: "studio".into(),
                host: "studio.local".into(),
                port: 7683,
                cert_fingerprint_prefix: String::new(),
                is_paired: false,
            };
            let open = crate::views::remote::RemoteAction::OpenPair(host);
            s.act(Action::Remote(open));
        }
        "required_inputs" => {
            let fields = p.get("fields").cloned().unwrap_or_default();
            if let Some(r) = s.repos.iter_mut().find(|r| r.id == repo) {
                r.required_inputs = serde_json::from_value(fields).ok();
            }
            crate::views::new_workspace::begin(s, Some(repo));
        }
        "nightly" => crate::views::settings::sections::system::ask_nightly(s),
        _ => return false,
    }
    true
}
