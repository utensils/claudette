//! `tooltipWithHotkey`: a control's label plus its live binding.
use crate::state::AppState;
use crate::views::settings::sections::workspace::hotkeys::{Platform, binding_parts};

/// "Label (⌘T)", or the bare label when the action has no binding.
pub(super) fn label(s: &AppState, label: &str, action: &str) -> String {
    let mac = Platform::current() == Platform::Mac;
    join(label, s.os.keymap.effective_of(action), mac)
}

fn join(label: &str, binding: Option<&str>, mac: bool) -> String {
    match binding {
        Some(b) => {
            let keys = binding_parts(Some(b), mac).join(if mac { "" } else { "+" });
            format!("{label} ({keys})")
        }
        None => label.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_binding_follows_the_label_when_there_is_one() {
        assert_eq!(join("New session", Some("mod+t"), true), "New session (⌘T)");
        assert_eq!(
            join("New session", Some("mod+t"), false),
            "New session (Ctrl+T)"
        );
        assert_eq!(join("New session", None, true), "New session");
    }
}
