use std::collections::HashMap;

use crate::plugin_runtime::LoadedPlugin;

/// Extract the hostname from a git remote URL.
///
/// Handles both SSH and HTTPS formats:
/// - `git@github.com:user/repo.git` → `github.com`
/// - `https://github.com/user/repo.git` → `github.com`
/// - `ssh://git@gitlab.example.com:2222/user/repo.git` → `gitlab.example.com`
pub fn parse_hostname(remote_url: &str) -> Option<String> {
    let url = remote_url.trim();

    // SSH format: git@host:path or ssh://git@host/path or ssh://git@host:port/path
    if let Some(rest) = url.strip_prefix("ssh://") {
        // ssh://git@host:port/path or ssh://git@host/path
        let after_at = rest.split('@').next_back()?;
        let host = after_at.split('/').next()?;
        // Strip port if present
        let host = host.split(':').next()?;
        return Some(host.to_lowercase());
    }

    if url.contains('@') && url.contains(':') && !url.contains("://") {
        // git@host:user/repo.git
        let after_at = url.split('@').nth(1)?;
        let host = after_at.split(':').next()?;
        return Some(host.to_lowercase());
    }

    // HTTPS format: https://host/path
    if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        let host = rest.split('/').next()?;
        // Strip port if present
        let host = host.split(':').next()?;
        return Some(host.to_lowercase());
    }

    None
}

/// Web page for a git remote URL, for "open on provider".
///
/// Accepts `https://`, `http://`, `ssh://` and scp-style (`git@host:path`)
/// remotes. Credentials in the URL are dropped, and so is an ssh port (it is
/// not the web port). Returns `None` for local paths and for hosts without a
/// dot, which are usually ssh config aliases rather than real hostnames.
pub fn remote_web_url(remote_url: &str) -> Option<String> {
    let url = remote_url.trim();
    let (scheme, authority, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let authority = authority.rsplit('@').next()?;
        match scheme.to_ascii_lowercase().as_str() {
            "https" => ("https", authority, path),
            "http" => ("http", authority, path),
            "ssh" => ("https", authority.split(':').next()?, path),
            _ => return None,
        }
    } else {
        let (authority, path) = url.split_once(':')?;
        let authority = authority.rsplit('@').next()?;
        if authority.contains(['/', '\\']) {
            return None;
        }
        ("https", authority, path)
    };
    // GitHub's ssh-over-443 host serves no web pages.
    let authority = if authority.eq_ignore_ascii_case("ssh.github.com") {
        "github.com"
    } else {
        authority
    };
    let host = authority.split(':').next()?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if !host.contains('.') || path.is_empty() || path.contains(['?', '#']) {
        return None;
    }
    Some(format!("{scheme}://{authority}/{path}"))
}

/// Detect the SCM provider plugin for a given git remote URL.
///
/// Matches the hostname from the remote URL against each plugin's declared
/// `remote_patterns`. Only considers plugins whose CLI is available.
/// If multiple plugins match, prefers the one with the longest matching pattern.
pub fn detect_provider(
    remote_url: &str,
    plugins: &HashMap<String, LoadedPlugin>,
) -> Option<String> {
    let hostname = parse_hostname(remote_url)?;

    let mut best_match: Option<(String, usize)> = None;

    for (name, plugin) in plugins {
        // `cli_available_now()` rather than the raw `cli_available`
        // snapshot: discovery can latch `false` for `gh`/`glab` when the
        // login-shell PATH probe hasn't warmed yet at startup, which would
        // otherwise hide the provider — and the sidebar PR/CI indicator —
        // for the whole session. The recheck recovers once the PATH warms.
        if !plugin.cli_available_now() {
            continue;
        }
        for pattern in &plugin.manifest.remote_patterns {
            if hostname.contains(&pattern.to_lowercase())
                && best_match
                    .as_ref()
                    .is_none_or(|(_, len)| pattern.len() > *len)
            {
                best_match = Some((name.clone(), pattern.len()));
            }
        }
    }

    best_match.map(|(name, _)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hostname_https() {
        assert_eq!(
            parse_hostname("https://github.com/user/repo.git"),
            Some("github.com".to_string())
        );
    }

    #[test]
    fn test_parse_hostname_ssh() {
        assert_eq!(
            parse_hostname("git@github.com:user/repo.git"),
            Some("github.com".to_string())
        );
    }

    #[test]
    fn test_parse_hostname_ssh_protocol() {
        assert_eq!(
            parse_hostname("ssh://git@gitlab.example.com:2222/user/repo.git"),
            Some("gitlab.example.com".to_string())
        );
    }

    #[test]
    fn test_parse_hostname_http() {
        assert_eq!(
            parse_hostname("http://gitea.local/user/repo.git"),
            Some("gitea.local".to_string())
        );
    }

    #[test]
    fn test_parse_hostname_case_insensitive() {
        assert_eq!(
            parse_hostname("https://GitHub.COM/user/repo"),
            Some("github.com".to_string())
        );
    }

    #[test]
    fn test_parse_hostname_invalid() {
        assert_eq!(parse_hostname("not-a-url"), None);
    }

    #[test]
    fn test_remote_web_url_forms() {
        for remote in [
            "git@github.com:user/repo.git",
            "ssh://git@github.com:22/user/repo.git",
            "https://github.com/user/repo.git/",
            "https://user:token@github.com/user/repo",
            "ssh://git@ssh.github.com:443/user/repo.git",
            "git@ssh.github.com:user/repo.git",
        ] {
            assert_eq!(
                remote_web_url(remote).as_deref(),
                Some("https://github.com/user/repo"),
                "{remote}"
            );
        }
        assert_eq!(
            remote_web_url("http://git.example.com:8080/group/sub/repo.git").as_deref(),
            Some("http://git.example.com:8080/group/sub/repo")
        );
    }

    #[test]
    fn test_remote_web_url_rejects_non_web_remotes() {
        for remote in [
            "/srv/git/repo.git",
            "../repo",
            "C:\\code\\repo",
            "file:///srv/git/repo.git",
            "git@work-alias:user/repo.git",
            "https://github.com/",
        ] {
            assert_eq!(remote_web_url(remote), None, "{remote}");
        }
    }

    #[test]
    fn test_detect_provider_github() {
        let mut plugins = HashMap::new();
        plugins.insert(
            "github".to_string(),
            make_plugin("github", &["github.com"], true),
        );
        plugins.insert(
            "gitlab".to_string(),
            make_plugin("gitlab", &["gitlab.com"], true),
        );

        assert_eq!(
            detect_provider("git@github.com:user/repo.git", &plugins),
            Some("github".to_string())
        );
    }

    #[test]
    fn test_detect_provider_gitlab() {
        let mut plugins = HashMap::new();
        plugins.insert(
            "github".to_string(),
            make_plugin("github", &["github.com"], true),
        );
        plugins.insert(
            "gitlab".to_string(),
            make_plugin("gitlab", &["gitlab.com"], true),
        );

        assert_eq!(
            detect_provider("https://gitlab.com/user/repo.git", &plugins),
            Some("gitlab".to_string())
        );
    }

    #[test]
    fn test_detect_provider_self_hosted_gitlab() {
        let mut plugins = HashMap::new();
        plugins.insert(
            "gitlab".to_string(),
            make_plugin("gitlab", &["gitlab."], true),
        );

        assert_eq!(
            detect_provider("https://gitlab.mycorp.com/group/repo.git", &plugins),
            Some("gitlab".to_string())
        );
    }

    #[test]
    fn test_detect_provider_cli_unavailable() {
        let mut plugins = HashMap::new();
        plugins.insert(
            "github".to_string(),
            make_plugin("github", &["github.com"], false),
        );

        assert_eq!(
            detect_provider("https://github.com/user/repo.git", &plugins),
            None
        );
    }

    #[test]
    fn test_detect_provider_no_match() {
        let mut plugins = HashMap::new();
        plugins.insert(
            "github".to_string(),
            make_plugin("github", &["github.com"], true),
        );

        assert_eq!(
            detect_provider("https://bitbucket.org/user/repo.git", &plugins),
            None
        );
    }

    #[test]
    fn test_detect_provider_prefers_longest_pattern() {
        let mut plugins = HashMap::new();
        // A generic "github." matcher and a specific "github.com" matcher
        plugins.insert(
            "github-generic".to_string(),
            make_plugin("github-generic", &["github."], true),
        );
        plugins.insert(
            "github-specific".to_string(),
            make_plugin("github-specific", &["github.com"], true),
        );

        assert_eq!(
            detect_provider("https://github.com/user/repo.git", &plugins),
            Some("github-specific".to_string())
        );
    }

    #[test]
    fn test_detect_provider_recovers_when_cli_now_resolvable() {
        // Regression guard for the #990 fallout: plugin discovery can latch
        // cli_available=false when the login-shell PATH probe hasn't warmed
        // yet (Finder-launched app, cold shell-env cache). detect_provider
        // must re-check availability at use, so a now-resolvable CLI
        // restores the provider — and the sidebar PR/CI indicator — instead
        // of staying hidden for the whole session. Empty required_clis here
        // stands in for "the required CLIs now resolve on PATH".
        let mut plugins = HashMap::new();
        plugins.insert(
            "github".to_string(),
            make_plugin_with_clis("github", &["github.com"], false, vec![]),
        );

        assert_eq!(
            detect_provider("https://github.com/user/repo.git", &plugins),
            Some("github".to_string())
        );
    }

    fn make_plugin(name: &str, patterns: &[&str], cli_available: bool) -> LoadedPlugin {
        // A genuinely-unavailable plugin must also declare a CLI that won't
        // resolve on PATH; otherwise the self-healing `cli_available_now()`
        // recheck would trivially pass on an empty required_clis list and
        // the "unavailable" tests would no longer exercise unavailability.
        let required_clis = if cli_available {
            vec![]
        } else {
            vec!["claudette-scm-detect-test-absent-cli".to_string()]
        };
        make_plugin_with_clis(name, patterns, cli_available, required_clis)
    }

    fn make_plugin_with_clis(
        name: &str,
        patterns: &[&str],
        cli_available: bool,
        required_clis: Vec<String>,
    ) -> LoadedPlugin {
        use crate::plugin_runtime::manifest::PluginManifest;
        LoadedPlugin {
            manifest: PluginManifest {
                name: name.to_string(),
                display_name: name.to_string(),
                version: "1.0.0".to_string(),
                description: "test".to_string(),
                required_clis,
                remote_patterns: patterns.iter().map(|s| s.to_string()).collect(),
                operations: vec![],
                config_schema: std::collections::HashMap::new(),
                kind: crate::plugin_runtime::manifest::PluginKind::Scm,
                settings: vec![],
                languages: vec![],
                grammars: vec![],
            },
            dir: std::path::PathBuf::new(),
            config: std::collections::HashMap::new(),
            cli_available,
            trust: crate::plugin_runtime::PluginTrust::Unknown,
        }
    }
}
