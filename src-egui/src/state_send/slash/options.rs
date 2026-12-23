//! Slash commands change the same per-chat controls as the composer.
use super::{AppState, Command, Job, info, t, tf};
use crate::views::chat::{self, model_picker};

pub(super) fn plan(s: &mut AppState, cs: &str, args: &str) -> Option<String> {
    let arg = args.to_ascii_lowercase();
    let on = s.composer(cs).options.plan_mode;
    let value = match arg.as_str() {
        "" | "toggle" => !on,
        "on" => true,
        "off" => false,
        "open" => {
            let Some(path) = crate::chat_state::plan_path(s.live.get(cs), s.transcripts.get(cs))
            else {
                return Some(t("chat", "slash_plan_open_no_file").into());
            };
            s.send(Command::Slash(Job::Plan {
                session: cs.into(),
                path,
            }));
            return None;
        }
        _ => return Some(t("chat", "slash_plan_unknown_arg").into()),
    };
    if on != value {
        chat::toggle_plan(s, cs);
    }
    Some(if matches!(arg.as_str(), "" | "toggle") {
        tf(
            "chat",
            "slash_plan_mode_toggled",
            &[("state", &info::on_off(value))],
        )
    } else {
        t(
            "chat",
            if value {
                "slash_plan_enabled"
            } else {
                "slash_plan_disabled"
            },
        )
        .into()
    })
}

fn qualified(m: &model_picker::PickerModel) -> String {
    match &m.backend_id {
        Some(provider) => format!("{provider}/{}", m.id),
        None => m.id.clone(),
    }
}

pub(super) fn model(s: &mut AppState, cs: &str, arg: &str) -> String {
    let models = s.agents.models();
    let available = || models.iter().filter(|m| m.available());
    let opts = &s.composer(cs).options;
    let current = opts.model.as_deref().unwrap_or("opus");
    let provider = opts.backend_id.as_deref().unwrap_or("anthropic");
    let selected = |m: &model_picker::PickerModel| {
        m.id == current && m.backend_id.as_deref().unwrap_or("anthropic") == provider
    };
    if arg.is_empty() {
        let mut lines = vec![tf("chat", "slash_model_current", &[("model", &current)])];
        lines.extend(available().map(|m| {
            let marker = if selected(m) { "•" } else { " " };
            format!(" {marker} {} — {}", qualified(m), m.label)
        }));
        return lines.join("\n");
    }
    let Some(m) = available()
        .find(|m| m.id.eq_ignore_ascii_case(arg) || qualified(m).eq_ignore_ascii_case(arg))
    else {
        let ids = available().map(qualified).collect::<Vec<_>>().join(", ");
        return tf(
            "chat",
            "slash_model_unknown",
            &[("model", &arg), ("options", &ids)],
        );
    };
    if selected(m) {
        return tf("chat", "slash_model_already", &[("model", &m.id)]);
    }
    chat::set_model(s, cs, m);
    tf("chat", "slash_model_set", &[("model", &qualified(m))])
}

pub(super) fn permissions(s: &mut AppState, cs: &str, arg: &str) -> String {
    let mode = arg.to_ascii_lowercase();
    let options = "readonly, standard, full";
    // The backend pins this level whatever is sent, so offer no change.
    if crate::project::session_permission_level(s, cs, "") == "review" {
        let label = crate::project::permission_level_name("review");
        return tf(
            "chat",
            "slash_permissions_review_pinned",
            &[("mode", &label)],
        );
    }
    let c = s.composer(cs);
    if mode.is_empty() {
        return tf(
            "chat",
            "slash_permissions_current",
            &[("mode", &c.options.permission_level), ("options", &options)],
        );
    }
    if !matches!(mode.as_str(), "readonly" | "standard" | "full") {
        return tf(
            "chat",
            "slash_permissions_unknown",
            &[("mode", &arg), ("options", &options)],
        );
    }
    if mode == c.options.permission_level {
        return tf("chat", "slash_permissions_already", &[("mode", &mode)]);
    }
    c.options.permission_level = mode.clone();
    c.dirty_options = true;
    s.set_setting(&format!("permission_level:{cs}"), mode.clone());
    tf("chat", "slash_permissions_set", &[("mode", &mode)])
}
