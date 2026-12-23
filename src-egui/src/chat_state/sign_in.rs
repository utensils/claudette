//! Sign-in failures in a chat and the card that recovers from them.

use claudette::model::{ChatMessage, ChatRole};

use crate::backend::settings::agents::auth::{CliLogin, clean_error};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
    Antigravity,
}

impl Provider {
    /// `loginTargetForProvider`.
    pub fn of_backend(id: &str) -> Self {
        match id {
            "codex" | "experimental-codex" | "codex-subscription" => Self::Codex,
            "antigravity" => Self::Antigravity,
            _ => Self::Claude,
        }
    }

    pub fn cli(self) -> Option<CliLogin> {
        match self {
            Self::Claude => None,
            Self::Codex => Some(CliLogin::Codex),
            Self::Antigravity => Some(CliLogin::Antigravity),
        }
    }
}

const ANTIGRAVITY: [&str; 3] = [
    "antigravity is not authenticated",
    "agy acp --login",
    "unauthenticated (code 401)",
];
const CLAUDE: [&str; 11] = [
    "api error: 401",
    "401 invalid authentication credentials",
    "invalid authentication credentials",
    "token refresh failed",
    "credentials not found",
    "not logged in",
    "please run /login",
    "run /login",
    "expired or been revoked",
    "run claude auth login",
    "failed to authenticate",
];

/// `classifyAuthError`: whose sign-in recovers from `error`.
pub fn classify(error: &str) -> Option<Provider> {
    if error.contains("ENV_AUTH:") {
        return None;
    }
    let lower = error.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    if has(&["codex authentication expired"]) {
        Some(Provider::Codex)
    } else if has(&ANTIGRAVITY) {
        Some(Provider::Antigravity)
    } else if has(&CLAUDE) {
        Some(Provider::Claude)
    } else {
        None
    }
}

/// The CLIs report a failed sign-in in a line or two. A longer message only
/// talks about one, and the card would hide it.
const MAX_FAILURE: usize = 500;

pub fn failure(m: &ChatMessage) -> Option<Provider> {
    if m.role == ChatRole::User || m.content.len() > MAX_FAILURE {
        return None;
    }
    classify(&m.content)
}

/// The message without its "how to sign in" hint.
pub fn clean(provider: Provider, error: &str) -> String {
    let hint = match provider {
        Provider::Claude => return claude(&clean_error(error)),
        Provider::Codex => "(or `codex login` in a terminal)",
        Provider::Antigravity => "(or `agy acp --login` in a terminal)",
    };
    let s = match error.split_once(hint) {
        Some((head, tail)) => format!("{}{tail}", head.trim_end()),
        None => error.to_owned(),
    };
    let s = s.trim().trim_end_matches('.');
    s.strip_suffix(", then send the message again")
        .unwrap_or(s)
        .trim()
        .to_owned()
}

/// `API Error: 401 Message.` → `Message (401)`.
fn claude(s: &str) -> String {
    let rest = s
        .strip_prefix("Failed to authenticate.")
        .unwrap_or(s)
        .trim_start();
    let parsed = rest.strip_prefix("API Error:").and_then(|r| {
        let r = r.trim_start();
        let digits = r.bytes().take_while(u8::is_ascii_digit).count();
        let message = r[digits..].trim().trim_end_matches(['.', ' ']);
        (digits > 0 && !message.is_empty() && !message.contains('\n'))
            .then(|| format!("{message} ({})", &r[..digits]))
    });
    parsed.unwrap_or_else(|| s.to_owned())
}

/// Which card in the chats started a sign-in, and which one it settled.
#[derive(Debug, Default)]
pub struct SignIn {
    /// The failure whose card started the last sign-in, and the Claude
    /// account it was for.
    pub started: Option<(String, Provider, Option<String>)>,
    pub resolved: Option<String>,
    /// The chat showing the `/login` card.
    pub panel: Option<(String, Provider)>,
}

impl SignIn {
    /// A sign-in went through (from the chat or from Settings).
    pub fn succeeded(&mut self, cli: Option<CliLogin>, account: Option<&str>) {
        if self.panel.as_ref().is_some_and(|(_, p)| p.cli() == cli) {
            self.panel = None;
        }
        if let Some((id, ..)) = self
            .started
            .take_if(|(_, p, a)| p.cli() == cli && a.as_deref() == account)
        {
            self.resolved = Some(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_matched_to_the_sign_in_that_fixes_them() {
        for (error, provider) in [
            (
                "API Error: 401 token refresh failed",
                Some(Provider::Claude),
            ),
            (
                "Invalid API key · Please run /login",
                Some(Provider::Claude),
            ),
            (
                "Codex authentication expired. Sign in again",
                Some(Provider::Codex),
            ),
            (
                "Antigravity is not authenticated",
                Some(Provider::Antigravity),
            ),
            ("ENV_AUTH: not logged in to direnv", None),
            ("exit code 1", None),
        ] {
            assert_eq!(classify(error), provider, "{error}");
        }
    }

    #[test]
    fn a_long_answer_about_signing_in_is_not_a_failure() {
        let short: ChatMessage = serde_json::from_value(serde_json::json!({
            "id": "a", "workspace_id": "w", "chat_session_id": "cs", "role": "Assistant",
            "content": "Not logged in", "cost_usd": null, "duration_ms": null, "created_at": "",
            "thinking": null, "input_tokens": null, "output_tokens": null,
            "cache_read_tokens": null, "cache_creation_tokens": null,
        }))
        .unwrap();
        assert_eq!(failure(&short), Some(Provider::Claude));
        let mut long = short.clone();
        long.content = format!("{} not logged in", "word ".repeat(200));
        assert_eq!(failure(&long), None);
        let mut mine = short;
        mine.role = ChatRole::User;
        assert_eq!(failure(&mine), None);
    }

    #[test]
    fn errors_lose_their_terminal_hints() {
        let c = |p, e| clean(p, e);
        assert_eq!(
            c(Provider::Claude, "API Error: 401 Token refresh failed."),
            "Token refresh failed (401)"
        );
        assert_eq!(
            c(
                Provider::Claude,
                "Failed to authenticate. API Error: 401 Invalid credentials"
            ),
            "Invalid credentials (401)"
        );
        assert_eq!(
            c(Provider::Claude, "Invalid API key · Please run /login"),
            "Invalid API key"
        );
        assert_eq!(
            c(
                Provider::Codex,
                "Codex authentication expired. Sign in (or `codex login` in a terminal), then send the message again."
            ),
            "Codex authentication expired. Sign in"
        );
    }

    #[test]
    fn only_the_sign_in_a_card_started_resolves_it() {
        let mut s = SignIn {
            started: Some(("m".into(), Provider::Claude, Some("orion".into()))),
            resolved: None,
            panel: Some(("cs".into(), Provider::Codex)),
        };
        s.succeeded(None, None);
        assert!(s.resolved.is_none() && s.panel.is_some());
        s.succeeded(None, Some("orion"));
        assert_eq!(s.resolved.as_deref(), Some("m"));
        s.succeeded(Some(CliLogin::Codex), None);
        assert!(s.panel.is_none());
    }
}
