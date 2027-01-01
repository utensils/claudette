//! Unit tests for the bundled SCM Lua plugins.
//!
//! Mirrors `crate::env_provider::plugin_tests`: each plugin's `init.lua` is
//! loaded into a sandboxed Lua VM and its operations are invoked directly,
//! with `host.exec` stubbed to return canned `gh` / `glab` JSON. No external
//! CLI is required.
//!
//! Loading the source at all is half the value — before this file, a syntax
//! error in a bundled SCM plugin compiled fine and only surfaced at runtime
//! as a plugin-load failure. The rest pins the `merged_at` mapping that
//! `crate::scm::auto_archive` depends on to tell a workspace's own merge from
//! one it inherited through a branch-name collision.

use mlua::{Lua, LuaSerdeExt};

use crate::plugin_runtime::host_api::{HostContext, WorkspaceInfo, create_lua_vm};
use crate::plugin_runtime::manifest::PluginKind;
use crate::scm::types::{
    CiOverallStatus, PrState, PullRequest, ReviewDecision, ReviewState, ReviewerKind,
};

const GITHUB_SRC: &str = include_str!("../../plugins/scm-github/init.lua");
const GITLAB_SRC: &str = include_str!("../../plugins/scm-gitlab/init.lua");

/// Build a VM for an SCM plugin with `host.exec` replaced by a stub that
/// always returns `stdout` and a zero exit code.
fn vm_with_stubbed_exec(plugin: &str, cli: &str, stdout: &str) -> Lua {
    let ctx = HostContext {
        plugin_name: plugin.to_string(),
        kind: PluginKind::Scm,
        allowed_clis: vec![cli.to_string()],
        workspace_info: WorkspaceInfo {
            id: "ws-1".into(),
            name: "test".into(),
            branch: "doomspork/fix-insights-rendering".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let lua = create_lua_vm(ctx).expect("create vm");
    // Long-bracket string so the canned JSON needs no escaping.
    let stub = format!(
        r#"
        host.exec = function(cmd, args)
            return {{ code = 0, stdout = [==[{stdout}]==], stderr = "" }}
        end
        "#
    );
    lua.load(&stub).exec().expect("install host.exec stub");
    lua
}

/// Invoke `M.<op>(args)` on the plugin source and decode the result as a
/// list of [`PullRequest`], exactly as `PluginRegistry::call_operation`
/// would before handing it to the SCM poller.
fn call_list_prs(plugin: &str, src: &str, cli: &str, stdout: &str) -> Vec<PullRequest> {
    let lua = vm_with_stubbed_exec(plugin, cli, stdout);
    let script = format!(
        r#"
        local M = (function() {src} end)()
        return M.list_pull_requests({{ branch = "doomspork/fix-insights-rendering" }})
        "#
    );
    let value: mlua::Value = lua.load(&script).eval().expect("list_pull_requests call");
    let json: serde_json::Value = lua.from_value(value).expect("lua -> json");
    serde_json::from_value(json).expect("json -> Vec<PullRequest>")
}

const GH_PR_LIST: &str = r#"[
    {"number":1016,"title":"Fix insights","state":"MERGED","url":"https://example.test/1016",
     "author":{"login":"doomspork"},"headRefName":"doomspork/fix-insights-rendering",
     "baseRefName":"main","isDraft":false,"statusCheckRollup":[],
     "mergedAt":"2026-08-05T22:54:34Z"},
    {"number":1017,"title":"Still open","state":"OPEN","url":"https://example.test/1017",
     "author":{"login":"doomspork"},"headRefName":"doomspork/other",
     "baseRefName":"main","isDraft":false,"statusCheckRollup":[],
     "mergedAt":null}
]"#;

const GLAB_MR_LIST: &str = r#"[
    {"iid":1016,"title":"Fix insights","state":"merged","web_url":"https://example.test/1016",
     "author":{"username":"doomspork"},"source_branch":"doomspork/fix-insights-rendering",
     "target_branch":"main","draft":false,"merged_at":"2026-08-05T22:54:34Z"},
    {"iid":1017,"title":"Still open","state":"opened","web_url":"https://example.test/1017",
     "author":{"username":"doomspork"},"source_branch":"doomspork/other",
     "target_branch":"main","draft":false,"merged_at":null}
]"#;

#[test]
fn github_list_pull_requests_maps_merged_at() {
    let prs = call_list_prs("scm-github", GITHUB_SRC, "gh", GH_PR_LIST);
    assert_eq!(prs.len(), 2);

    assert_eq!(prs[0].state, PrState::Merged);
    assert_eq!(prs[0].merged_at.as_deref(), Some("2026-08-05T22:54:34Z"));

    // An unmerged PR's `mergedAt` is JSON null; the plugin must leave the
    // key absent so it round-trips to `None` rather than failing to decode.
    assert_eq!(prs[1].state, PrState::Open);
    assert_eq!(prs[1].merged_at, None);
}

#[test]
fn gitlab_list_pull_requests_maps_merged_at() {
    let prs = call_list_prs("scm-gitlab", GITLAB_SRC, "glab", GLAB_MR_LIST);
    assert_eq!(prs.len(), 2);

    assert_eq!(prs[0].state, PrState::Merged);
    assert_eq!(prs[0].merged_at.as_deref(), Some("2026-08-05T22:54:34Z"));

    assert_eq!(prs[1].state, PrState::Open);
    assert_eq!(prs[1].merged_at, None);
}

#[test]
fn github_get_pull_request_maps_merged_at() {
    let stdout = r#"{"number":1016,"title":"Fix insights","state":"MERGED",
        "url":"https://example.test/1016","author":{"login":"doomspork"},
        "headRefName":"doomspork/fix-insights-rendering","baseRefName":"main",
        "isDraft":false,"statusCheckRollup":[],"mergedAt":"2026-08-05T22:54:34Z"}"#;
    let lua = vm_with_stubbed_exec("scm-github", "gh", stdout);
    let script = format!(
        r#"
        local M = (function() {GITHUB_SRC} end)()
        return M.get_pull_request({{ number = 1016 }})
        "#
    );
    let value: mlua::Value = lua.load(&script).eval().expect("get_pull_request call");
    let json: serde_json::Value = lua.from_value(value).expect("lua -> json");
    let pr: PullRequest = serde_json::from_value(json).expect("json -> PullRequest");

    assert_eq!(pr.merged_at.as_deref(), Some("2026-08-05T22:54:34Z"));
}

/// What `get_pull_request` returns for the CLI output `stdout`.
fn call_get_pr(plugin: &str, src: &str, cli: &str, stdout: &str) -> serde_json::Value {
    let lua = vm_with_stubbed_exec(plugin, cli, stdout);
    let script =
        format!("local M = (function() {src} end)() return M.get_pull_request({{ number = 7 }})");
    let value: mlua::Value = lua.load(&script).eval().expect("get_pull_request call");
    lua.from_value(value).expect("lua -> json")
}

/// The head commit and the fork status a review workspace is made from. An
/// origin the CLI does not state must stay absent, which the host treats as a
/// fork.
#[test]
fn get_pull_request_reports_head_and_fork_status() {
    let sha = "a".repeat(40);
    let gh = |extra: &str| {
        let stdout = format!(
            r#"{{"number":7,"title":"T","state":"OPEN","url":"u","author":{{"login":"a"}},
                "headRefName":"b","baseRefName":"main","isDraft":false,
                "statusCheckRollup":[],"mergedAt":null{extra}}}"#
        );
        call_get_pr("scm-github", GITHUB_SRC, "gh", &stdout)
    };
    for fork in [true, false] {
        let pr = gh(&format!(
            r#","headRefOid":"{sha}","isCrossRepository":{fork},"headRepositoryOwner":{{"login":"o"}}"#
        ));
        assert_eq!(pr["is_fork"], fork);
        assert_eq!(pr["head_sha"], sha.as_str());
        assert_eq!(pr["head_owner"], "o");
    }
    // An older gh, or a deleted head repository.
    for extra in [
        "",
        r#","isCrossRepository":null,"headRepositoryOwner":null"#,
    ] {
        let pr = gh(extra);
        assert!(
            pr.get("is_fork").is_none() && pr.get("head_owner").is_none(),
            "{pr}"
        );
    }

    let glab = |extra: &str| {
        let stdout = format!(
            r#"{{"iid":7,"title":"T","state":"opened","web_url":"u",
                "author":{{"username":"a"}},"source_branch":"b","target_branch":"main",
                "draft":false,"sha":"{sha}"{extra}}}"#
        );
        call_get_pr("scm-gitlab", GITLAB_SRC, "glab", &stdout)
    };
    let own = glab(r#","source_project_id":1,"target_project_id":1"#);
    assert_eq!(own["is_fork"], false);
    assert_eq!(own["head_sha"], sha.as_str());
    let fork = glab(r#","source_project_id":2,"target_project_id":1"#);
    assert_eq!(fork["is_fork"], true);
    for extra in ["", r#","source_project_id":null,"target_project_id":1"#] {
        assert!(glab(extra).get("is_fork").is_none());
    }
}

/// `glab mr view` has `--output`, not `--output-format`.
#[test]
fn gitlab_get_pull_request_asks_for_json_with_a_flag_glab_has() {
    let lua = vm_with_stubbed_exec("scm-gitlab", "glab", "{}");
    let script = format!(
        r#"
        local seen
        host.exec = function(cli, args) seen = args; error("stop") end
        local M = (function() {GITLAB_SRC} end)()
        pcall(M.get_pull_request, {{ number = 7 }})
        return table.concat(seen, " ")
        "#
    );
    let args: String = lua.load(&script).eval().unwrap();
    assert_eq!(args, "mr view 7 --output json");
}

/// A review workspace asks for checks by number: its own branch is not the
/// pull request's.
#[test]
fn github_ci_status_prefers_the_number_over_the_branch() {
    let lua = vm_with_stubbed_exec("scm-github", "gh", "[]");
    let selector = |args: &str| -> String {
        let script = format!(
            r#"
            local seen
            local exec = host.exec
            host.exec = function(cmd, argv) seen = argv[3]; return exec(cmd, argv) end
            local M = (function() {GITHUB_SRC} end)()
            M.ci_status({args})
            host.exec = exec
            return seen
            "#
        );
        lua.load(&script).eval().expect("ci_status call")
    };
    assert_eq!(selector(r#"{ number = 7, branch = "feature" }"#), "7");
    assert_eq!(selector(r#"{ branch = "feature" }"#), "feature");
}

/// End-to-end over the seam this change exists to close: a merged PR
/// resolved for a branch the workspace only just adopted must not archive
/// it, while the same PR merged after creation must.
#[test]
fn merged_at_from_the_github_plugin_drives_the_auto_archive_gate() {
    use crate::scm::auto_archive::{AutoArchiveVerdict, evaluate};

    let prs = call_list_prs("scm-github", GITHUB_SRC, "gh", GH_PR_LIST);
    let merged = &prs[0];

    assert_eq!(
        evaluate(merged, "2026-08-07 17:06:00", None),
        AutoArchiveVerdict::PrPredatesWorkspace
    );
    assert_eq!(
        evaluate(merged, "2026-08-04 09:00:00", None),
        AutoArchiveVerdict::Archive
    );
}

/// `gh pr create` has no `--json` flag: it prints the new PR's URL, which
/// the plugin finds among any other lines. The head branch is
/// always passed explicitly, so gh never uses whatever the checkout it runs
/// in has checked out.
#[test]
fn github_create_pull_request_names_the_head_and_reads_the_url() {
    let ctx = HostContext {
        plugin_name: "scm-github".to_string(),
        kind: PluginKind::Scm,
        allowed_clis: vec!["gh".to_string()],
        ..Default::default()
    };
    let lua = create_lua_vm(ctx).expect("create vm");
    lua.load(
        r#"
        calls = {}
        host.exec = function(cmd, args)
            table.insert(calls, { cmd = cmd, args = args })
            return { code = 0, stdout = "Warning: 1 uncommitted change\nhttps://github.com/o/r/pull/12\n", stderr = "" }
        end
        "#,
    )
    .exec()
    .expect("install host.exec stub");
    let script = format!(
        r#"
        local M = (function() {GITHUB_SRC} end)()
        local pr = M.create_pull_request({{
            title = "Add x", body = "Why", base = "main", branch = "feat/x", draft = true,
        }})
        return {{ pr = pr, calls = calls }}
        "#
    );
    let value: mlua::Value = lua.load(&script).eval().expect("create_pull_request call");
    let out: serde_json::Value = lua.from_value(value).expect("lua -> json");

    let pr: PullRequest = serde_json::from_value(out["pr"].clone()).expect("json -> PullRequest");
    assert_eq!(pr.number, 12);
    assert_eq!(pr.state, PrState::Draft);
    assert_eq!(pr.branch, "feat/x");
    assert_eq!(pr.url, "https://github.com/o/r/pull/12");

    let calls = out["calls"].as_array().expect("calls");
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(
        calls[0]["args"],
        serde_json::json!([
            "pr", "create", "--title", "Add x", "--body", "Why", "--base", "main", "--head",
            "feat/x", "--draft"
        ])
    );
}

#[test]
fn github_create_pull_request_refuses_without_a_branch() {
    let lua = vm_with_stubbed_exec("scm-github", "gh", "https://github.com/o/r/pull/1");
    let script = format!(
        r#"
        local M = (function() {GITHUB_SRC} end)()
        return M.create_pull_request({{ title = "t", body = "", base = "main", draft = false }})
        "#
    );
    let err = lua
        .load(&script)
        .eval::<mlua::Value>()
        .expect_err("no branch");
    assert!(err.to_string().contains("workspace branch"), "{err}");
}

/// Run `M.<op>(<args>)` with a stub that records each CLI call. Returns the
/// operation's result and the recorded argument lists.
fn call_recording(
    src: &str,
    cli: &str,
    stdout: &str,
    call: &str,
) -> (serde_json::Value, Vec<Vec<String>>) {
    let lua = vm_with_stubbed_exec("scm-test", cli, stdout);
    let script = format!(
        r#"
        local calls = {{}}
        local stub = host.exec
        host.exec = function(cmd, args)
            table.insert(calls, args)
            return stub(cmd, args)
        end
        local M = (function() {src} end)()
        return M.{call}, calls
        "#
    );
    let (result, calls): (mlua::Value, mlua::Value) = lua.load(&script).eval().expect(call);
    (
        lua.from_value(result).expect("lua -> json"),
        lua.from_value(calls).expect("recorded calls"),
    )
}

const GH_PROJECT_VIEW: &str = r#"[
    {"number":1,"title":"Full","state":"OPEN","url":"https://example.test/1",
     "author":{"login":"maya"},"headRefName":"main","baseRefName":"main","isDraft":false,
     "mergedAt":null,
     "statusCheckRollup":[
        {"__typename":"CheckRun","name":"build","conclusion":"FAILURE","status":"COMPLETED"},
        {"__typename":"CheckRun","name":"e2e","conclusion":"TIMED_OUT","status":"COMPLETED"},
        {"__typename":"CheckRun","name":"lint","conclusion":"SUCCESS","status":"COMPLETED"},
        {"__typename":"CheckRun","name":"slow","conclusion":"","status":"IN_PROGRESS"},
        {"__typename":"StatusContext","context":"ci/ext","state":"ERROR"},
        {"__typename":"StatusContext","context":"ci/ok","state":"SUCCESS"}],
     "labels":[{"id":"L1","name":"bug","description":"","color":"d73a4a"}],
     "assignees":[{"id":"U1","login":"tess","name":"Tess"}],
     "reviewRequests":[{"__typename":"User","login":"jonas"},
        {"__typename":"Team","name":"Core","slug":"acme/core"}],
     "reviews":[
        {"author":{"login":"ines"},"body":"LONG BODY","state":"CHANGES_REQUESTED",
         "submittedAt":"2026-12-20T10:00:00Z"},
        {"author":{"login":"ines"},"body":"","state":"APPROVED",
         "submittedAt":"2026-12-21T10:00:00Z"},
        {"author":{"login":"ines"},"body":"","state":"COMMENTED",
         "submittedAt":"2026-12-22T10:00:00Z"},
        {"author":{"login":"omar"},"body":"","state":"COMMENTED",
         "submittedAt":"2026-12-19T10:00:00Z"},
        {"author":{"login":"omar"},"body":"","state":"COMMENTED",
         "submittedAt":"2026-12-20T10:00:00Z"},
        {"author":{"login":"lea"},"body":"","state":"APPROVED",
         "submittedAt":"2026-12-19T10:00:00Z"},
        {"author":{"login":"lea"},"body":"","state":"DISMISSED",
         "submittedAt":"2026-12-20T10:00:00Z"},
        {"author":{"login":"tess"},"body":"","state":"PENDING","submittedAt":null},
        {"author":{"login":"maya"},"body":"","state":"COMMENTED",
         "submittedAt":"2026-12-21T10:00:00Z"},
        {"author":null,"body":"","state":"COMMENTED","submittedAt":null}],
     "reviewDecision":"CHANGES_REQUESTED","additions":120,"deletions":7,
     "updatedAt":"2026-12-22T09:00:00Z","headRefOid":"6adb5a778a82",
     "isCrossRepository":true,"headRepositoryOwner":{"id":"U2","login":"maya"}},
    {"number":2,"title":"Bare","state":"OPEN","url":"https://example.test/2",
     "author":{"login":"tess"},"headRefName":"x","baseRefName":"main","isDraft":true,
     "mergedAt":null,"statusCheckRollup":null,"labels":[],"assignees":null,
     "reviewRequests":[],"reviews":[],"reviewDecision":"","additions":0,"deletions":0,
     "updatedAt":null,"headRefOid":"","isCrossRepository":null,"headRepositoryOwner":null}
]"#;

#[test]
fn github_project_view_maps_review_fields_from_one_request() {
    let (json, calls) = call_recording(
        GITHUB_SRC,
        "gh",
        GH_PROJECT_VIEW,
        r#"list_pull_requests({ scope = "open", limit = 50 })"#,
    );
    assert_eq!(calls.len(), 1, "one request for the whole list: {calls:?}");
    assert_eq!(calls[0][..2], ["pr", "list"]);
    assert!(calls[0].iter().any(|arg| arg.contains("isCrossRepository")));
    assert!(calls[0].windows(2).any(|w| w == ["--limit", "50"]));
    assert!(!json.to_string().contains("LONG BODY"));

    let prs: Vec<PullRequest> = serde_json::from_value(json).unwrap();
    let full = &prs[0];
    assert_eq!(full.labels[0].name, "bug");
    assert_eq!(full.labels[0].color, "d73a4a");
    assert_eq!(full.assignees, ["tess"]);
    assert_eq!(full.requested_reviewers.len(), 2);
    assert_eq!(full.requested_reviewers[0].login, "jonas");
    assert_eq!(full.requested_reviewers[0].kind, ReviewerKind::User);
    assert_eq!(full.requested_reviewers[1].login, "acme/core");
    assert_eq!(full.requested_reviewers[1].name.as_deref(), Some("Core"));
    assert_eq!(full.requested_reviewers[1].kind, ReviewerKind::Team);
    // A later comment doesn't hide a verdict; drafts, the PR's author and
    // deleted accounts are left out.
    let reviews: Vec<_> = full
        .latest_reviews
        .iter()
        .flatten()
        .map(|r| (r.login.as_str(), r.state, r.submitted_at.as_deref()))
        .collect();
    assert_eq!(
        reviews,
        [
            ("ines", ReviewState::Approved, Some("2026-12-21T10:00:00Z")),
            ("omar", ReviewState::Commented, Some("2026-12-20T10:00:00Z")),
            ("lea", ReviewState::Dismissed, Some("2026-12-20T10:00:00Z")),
        ]
    );
    assert_eq!(full.review_decision, Some(ReviewDecision::ChangesRequested));
    assert_eq!((full.additions, full.deletions), (Some(120), Some(7)));
    assert_eq!(full.updated_at.as_deref(), Some("2026-12-22T09:00:00Z"));
    assert_eq!(full.head_sha.as_deref(), Some("6adb5a778a82"));
    assert_eq!(full.is_fork, Some(true));
    assert_eq!(full.head_owner.as_deref(), Some("maya"));
    assert_eq!(full.failing_checks, Some(3));
    assert_eq!(full.ci_status, Some(CiOverallStatus::Failure));

    let bare = &prs[1];
    assert!(bare.labels.is_empty() && bare.assignees.is_empty());
    assert!(bare.requested_reviewers.is_empty());
    assert_eq!(
        bare.latest_reviews,
        Some(vec![]),
        "nobody, not \"not reported\""
    );
    assert_eq!(bare.review_decision, None);
    assert_eq!(bare.additions, Some(0));
    assert_eq!(bare.head_sha, None);
    assert_eq!(bare.is_fork, None, "unknown, not \"not a fork\"");
    assert_eq!(bare.head_owner, None);
    assert_eq!(bare.failing_checks, None);
}

/// The branch lookup polls every workspace, so it must not pay for the
/// project view's fields.
#[test]
fn github_branch_lookup_request_is_unchanged() {
    let (_, calls) = call_recording(
        GITHUB_SRC,
        "gh",
        GH_PR_LIST,
        r#"list_pull_requests({ branch = "b" })"#,
    );
    assert_eq!(
        calls,
        [[
            "pr",
            "list",
            "--json",
            "number,title,state,url,author,headRefName,baseRefName,isDraft,statusCheckRollup,mergedAt",
            "--limit",
            "30",
            "--state",
            "all",
            "--head",
            "b",
        ]]
    );
}

#[test]
fn gitlab_project_view_maps_what_the_list_returns() {
    let stdout = r##"[
        {"iid":1,"title":"Fork","state":"opened","web_url":"https://example.test/1",
         "author":{"username":"maya"},"source_branch":"main","target_branch":"main",
         "draft":false,"merged_at":null,"labels":["bug",{"name":"ui","color":"#00ff00"}],
         "assignees":[{"username":"tess"}],"reviewers":[{"username":"jonas"}],
         "updated_at":"2026-12-22T09:00:00Z","sha":"abc123",
         "source_project_id":7,"target_project_id":3},
        {"iid":2,"title":"Same repo","state":"opened","web_url":"https://example.test/2",
         "author":{"username":"tess"},"source_branch":"x","target_branch":"main",
         "draft":false,"merged_at":null,"labels":[],"assignees":[],"reviewers":null,
         "updated_at":null,"sha":null,"source_project_id":3,"target_project_id":3},
        {"iid":3,"title":"Deleted fork","state":"opened","web_url":"https://example.test/3",
         "author":{"username":"tess"},"source_branch":"y","target_branch":"main",
         "draft":false,"merged_at":null,"source_project_id":null,"target_project_id":3}
    ]"##;
    let (json, calls) = call_recording(
        GITLAB_SRC,
        "glab",
        stdout,
        r#"list_pull_requests({ scope = "open", limit = 50 })"#,
    );
    assert_eq!(calls.len(), 1, "one request for the whole list: {calls:?}");

    let prs: Vec<PullRequest> = serde_json::from_value(json).unwrap();
    assert_eq!(prs[0].labels[0].name, "bug");
    assert_eq!(prs[0].labels[1].color, "00ff00");
    assert_eq!(prs[0].assignees, ["tess"]);
    assert_eq!(prs[0].requested_reviewers[0].login, "jonas");
    // GitLab's list doesn't say who has reviewed, and that stays visible
    // after the row is re-serialized for the webview.
    assert_eq!(prs[0].latest_reviews, None);
    assert!(
        !serde_json::to_string(&prs[0])
            .unwrap()
            .contains("latest_reviews")
    );
    assert_eq!(prs[0].updated_at.as_deref(), Some("2026-12-22T09:00:00Z"));
    assert_eq!(prs[0].head_sha.as_deref(), Some("abc123"));
    assert_eq!(prs[0].is_fork, Some(true));
    assert_eq!(prs[0].failing_checks, None);
    assert_eq!(prs[1].is_fork, Some(false));
    assert!(prs[1].labels.is_empty() && prs[1].requested_reviewers.is_empty());
    assert_eq!(prs[2].is_fork, None);
}

/// `gh api` doesn't look at the repository, so without `--hostname` an
/// Enterprise project would get the user's github.com login.
#[test]
fn github_current_user_asks_the_repos_own_host() {
    // One canned response serves both calls.
    let (json, calls) = call_recording(
        GITHUB_SRC,
        "gh",
        r#"{"url":"https://ghe.example.test/acme/app","login":"tess-corp"}"#,
        "current_user({})",
    );
    assert_eq!(json, serde_json::json!({ "login": "tess-corp" }));
    assert_eq!(
        calls,
        [
            vec!["repo", "view", "--json", "url"],
            vec!["api", "--hostname", "ghe.example.test", "user"],
        ]
    );
}

/// A workflow does not start when the tool says so, and does when it only
/// failed to answer. The plugins print hosts and certificates too.
#[test]
fn current_user_fails_when_nobody_is_signed_in() {
    let says = |src, tool: &str, code, stderr: &str| {
        let host = (0, r#"{"url":"https://github.com/o/r"}"#, "");
        let user = (code, "", stderr);
        let replies = match tool {
            "gh" => vec![host, user],
            _ => vec![user],
        };
        let (result, _) = call_scripted(src, &replies, "current_user({})");
        let said = result.unwrap_err();
        let narrow = crate::plugin_runtime::says_nobody_is_signed_in(&said);
        // Otherwise the runtime would not call it a matter of signing in.
        assert!(!narrow || crate::plugin_runtime::says_not_signed_in(&said));
        narrow
    };
    // As gh 2 prints it. What glab prints holds the status of the answer.
    let gh = "To get started with GitHub CLI, please run:  gh auth login";
    assert!(says(GITHUB_SRC, "gh", 4, gh));
    assert!(says(GITHUB_SRC, "gh", 1, "gh: Bad credentials (HTTP 401)"));
    assert!(says(GITLAB_SRC, "glab", 1, "glab: 401 Unauthorized"));
    let offline = "error connecting to api.github.com\ncheck your internet connection";
    assert!(!says(GITHUB_SRC, "gh", 1, offline));
    let offline = "Get \"https://gitlab.com/api/v4/user\": dial tcp: no such host";
    assert!(!says(GITLAB_SRC, "glab", 1, offline));
    for other in [
        "tls: failed to verify certificate: x509: certificate signed by unknown authority",
        "Get \"https://gitlab.auth.corp/api/v4/user\": dial tcp: no such host",
        "dial tcp login.corp:443: i/o timeout",
        "error connecting to ghe.corp:40123",
    ] {
        assert!(!says(GITHUB_SRC, "gh", 1, other), "{other}");
        assert!(!says(GITLAB_SRC, "glab", 1, other), "{other}");
    }
}

#[test]
fn github_current_user_is_absent_when_the_host_is_unclear() {
    for url in [
        "null",
        r#""""#,
        r#""not a url""#,
        r#""https://--help/acme/app""#,
        r#""https://user@ghe.example.test/acme/app""#,
        r#""https://ghe.example.test evil/acme/app""#,
    ] {
        let stdout = format!(r#"{{"url":{url},"login":"tess"}}"#);
        let (json, calls) = call_recording(GITHUB_SRC, "gh", &stdout, "current_user({})");
        assert_eq!(json.get("login"), None, "{url}");
        assert_eq!(calls.len(), 1, "must not ask a guessed host: {url}");
    }
}

#[test]
fn gitlab_current_user_maps_the_login() {
    let (json, calls) = call_recording(
        GITLAB_SRC,
        "glab",
        r#"{"username":"tess","id":1}"#,
        "current_user({})",
    );
    assert_eq!(json, serde_json::json!({ "login": "tess" }));
    assert_eq!(calls, [["api", "user"]]);
}

/// Flags checked against glab's source: `--output json` selects JSON, and
/// `--mine` would mean assigned to me.
#[test]
fn gitlab_list_and_ci_arguments() {
    let mr = ["mr", "list", "--output", "json", "--per-page", "50"];
    let issue = ["issue", "list", "--per-page", "50", "--output", "json"];
    let ci = ["ci", "status", "--branch", "b", "--output", "json"];
    for (call, base, extra) in [
        (
            r#"list_pull_requests({ scope = "open", limit = 50 })"#,
            mr,
            vec![],
        ),
        (
            r#"list_pull_requests({ scope = "mine", limit = 50 })"#,
            mr,
            vec!["--author", "@me"],
        ),
        (
            r#"list_pull_requests({ scope = "review_requested", limit = 50 })"#,
            mr,
            vec!["--reviewer", "@me"],
        ),
        (
            r#"list_pull_requests({ branch = "b", limit = 50 })"#,
            mr,
            vec!["--all", "--source-branch", "b"],
        ),
        (
            r#"list_issues({ scope = "open", limit = 50 })"#,
            issue,
            vec![],
        ),
        (
            r#"list_issues({ scope = "mine", limit = 50 })"#,
            issue,
            vec!["--author", "@me"],
        ),
        (
            r#"list_issues({ state = "closed", limit = 50 })"#,
            issue,
            vec!["--closed"],
        ),
        (r#"ci_status({ branch = "b" })"#, ci, vec![]),
        (r#"ci_failure_logs({ branch = "b" })"#, ci, vec![]),
    ] {
        let (_, calls) = call_recording(GITLAB_SRC, "glab", "[]", call);
        let expected: Vec<&str> = base.into_iter().chain(extra).collect();
        assert_eq!(calls, [expected], "{call}");
    }
}

fn call_github_scripted(
    replies: &[(i32, &str, &str)],
    call: &str,
) -> (Result<serde_json::Value, String>, Vec<Vec<String>>) {
    call_scripted(GITHUB_SRC, replies, call)
}

/// Run `M.<call>` on the plugin source, answering each CLI call with the next
/// `(exit code, stdout, stderr)` reply. Returns the result (or the error text)
/// and the recorded argument lists.
fn call_scripted(
    src: &str,
    replies: &[(i32, &str, &str)],
    call: &str,
) -> (Result<serde_json::Value, String>, Vec<Vec<String>>) {
    let lua = vm_with_stubbed_exec("scm", "cli", "");
    let replies = lua.to_value(replies).expect("replies -> lua");
    lua.globals().set("replies", replies).expect("set replies");
    let script = format!(
        r#"
        local calls = {{}}
        host.exec = function(_cmd, args)
            table.insert(calls, args)
            local reply = replies[#calls]
            return {{ code = reply[1], stdout = reply[2], stderr = reply[3] }}
        end
        local M = (function() {src} end)()
        local ok, result = pcall(function() return M.{call} end)
        if not ok then result = tostring(result) end
        return ok, result, calls
        "#
    );
    let (ok, result, calls): (bool, mlua::Value, mlua::Value) =
        lua.load(&script).eval().expect(call);
    let result: serde_json::Value = lua.from_value(result).expect("lua -> json");
    let result = if ok {
        Ok(result)
    } else {
        Err(result.as_str().expect("error text").to_string())
    };
    (result, lua.from_value(calls).expect("recorded calls"))
}

const GH_CREATE_CALL: &str = r#"create_pull_request({
    title = "Fix login", body = "Body", base = "main", branch = "fix-login", draft = false })"#;
const GH_CREATED: &str = "https://github.com/acme/app/pull/1401\n";

/// `gh pr create` has no `--json`. The PR is described from its URL and the
/// arguments, with no second call that could hang and lose it.
#[test]
fn github_create_pull_request_makes_one_call() {
    for draft in [false, true] {
        let call = GH_CREATE_CALL.replace("draft = false", &format!("draft = {draft}"));
        let mut create = vec![
            "pr",
            "create",
            "--title",
            "Fix login",
            "--body",
            "Body",
            "--base",
            "main",
            "--head",
            "fix-login",
        ];
        if draft {
            create.push("--draft");
        }
        for reply in [
            (0, GH_CREATED, ""),
            // gh prints the URL and then fails on a later step.
            (1, GH_CREATED, "pull request update failed"),
        ] {
            let (result, calls) = call_github_scripted(&[reply], &call);
            assert_eq!(calls, [create.clone()]);
            let result = result.unwrap();
            assert_eq!(
                result,
                serde_json::json!({
                    "number": 1401,
                    "title": "Fix login",
                    "state": if draft { "draft" } else { "open" },
                    "url": "https://github.com/acme/app/pull/1401",
                    "author": "",
                    "branch": "fix-login",
                    "base": "main",
                    "draft": draft,
                })
            );
            serde_json::from_value::<PullRequest>(result).expect("PullRequest");
        }
    }
}

/// Nothing was created: an error. gh names an existing PR on
/// stderr, which must not be taken for a new one.
#[test]
fn github_create_pull_request_fails_when_nothing_was_created() {
    let stderr = format!("a pull request for branch \"b\" already exists:\n{GH_CREATED}");
    let (result, calls) = call_github_scripted(&[(1, "", &stderr)], GH_CREATE_CALL);
    assert!(result.unwrap_err().contains("already exists"));
    assert_eq!(calls.len(), 1);

    // Success without a URL still has to say that a PR exists.
    let (result, _) = call_github_scripted(&[(0, "", "")], GH_CREATE_CALL);
    assert!(result.unwrap_err().contains("pull request was created"));
}

/// `gh pr merge` has no `--json` either. It also succeeds when it only adds
/// the PR to a merge queue, so the state comes from the read-back.
#[test]
fn github_merge_pull_request_reads_the_state_back() {
    for (gh_state, state) in [("MERGED", "merged"), ("OPEN", "open")] {
        let view = format!(r#"{{"number":7,"title":"T","state":"{gh_state}","url":"u"}}"#);
        let (result, calls) = call_github_scripted(
            &[(0, "", ""), (0, &view, "")],
            "merge_pull_request({ number = 7 })",
        );
        assert_eq!(
            calls,
            [
                vec!["pr", "merge", "7", "--merge"],
                vec!["pr", "view", "7", "--json", "number,title,state,url"],
            ]
        );
        assert_eq!(
            result.unwrap(),
            serde_json::json!({
                "number": 7, "title": "T", "state": state, "url": "u",
                "author": "", "branch": "", "base": "", "draft": false,
            })
        );
    }
}

/// gh would read `--admin` as a flag and merge past the branch's rules.
#[test]
fn a_pull_request_number_is_only_a_positive_whole_number() {
    for (src, operation) in [
        (GITHUB_SRC, "merge_pull_request"),
        (GITHUB_SRC, "get_pull_request"),
        (GITHUB_SRC, "ci_status"),
        (GITLAB_SRC, "merge_pull_request"),
        (GITLAB_SRC, "get_pull_request"),
    ] {
        for number in [r#""--admin""#, "-7", "0", "1.5", r#""7 --admin""#, "nil"] {
            if (operation, number) == ("ci_status", "nil") {
                // It then goes by the branch.
                continue;
            }
            let call = format!("{operation}({{ number = {number}, branch = 'b' }})");
            let (result, calls) = call_scripted(src, &[], &call);
            assert!(result.unwrap_err().contains("positive whole number"));
            assert!(calls.is_empty(), "{call}");
        }
    }
}

/// A closed draft is still a draft to gh.
#[test]
fn github_get_pull_request_says_whether_it_is_open() {
    for (state, open) in [("OPEN", true), ("CLOSED", false), ("MERGED", false)] {
        let view = format!(
            r#"{{"number":7,"title":"T","state":"{state}","url":"u","author":{{"login":"a"}},
                "headRefName":"b","baseRefName":"main","isDraft":true,
                "statusCheckRollup":[],"mergedAt":null}}"#
        );
        let pr = call_get_pr("scm-github", GITHUB_SRC, "gh", &view);
        assert_eq!(
            (&pr["state"], &pr["is_open"]),
            (&"draft".into(), &open.into())
        );
    }
}

/// `glab mr create` prints the new MR's URL and has no option for JSON.
#[test]
fn gitlab_create_pull_request_reads_the_url() {
    let url = "https://gitlab.example.com/acme/web/app/-/merge_requests/12";
    let call = GH_CREATE_CALL;
    for said in [
        format!("{url}\n"),
        format!("!12 Fix login (fix-login)\n {url}\n\n"),
    ] {
        let (result, calls) = call_scripted(GITLAB_SRC, &[(0, &said, "")], call);
        let expected = [
            "mr",
            "create",
            "--title",
            "Fix login",
            "--description",
            "Body",
            "--source-branch",
            "fix-login",
            "--target-branch",
            "main",
            "--yes",
        ];
        assert_eq!(calls, [expected]);
        let made: PullRequest = serde_json::from_value(result.unwrap()).unwrap();
        assert_eq!((made.number, made.url.as_str()), (12, url));
    }
    let exists = format!("Another open merge request already exists: {url}");
    let (result, _) = call_scripted(GITLAB_SRC, &[(1, "", &exists)], call);
    assert!(result.unwrap_err().contains("already exists"));
    let (result, _) = call_scripted(GITLAB_SRC, &[(0, "", "")], call);
    assert!(result.unwrap_err().contains("merge request was created"));
}

/// What a branch without a pull request gives, as the host reads it.
#[test]
fn an_empty_list_of_pull_requests_is_none() {
    for src in [GITHUB_SRC, GITLAB_SRC] {
        let (listed, _) = call_scripted(
            src,
            &[(0, "[]", "")],
            "list_pull_requests({ branch = 'b' })",
        );
        let listed = listed.unwrap();
        let none = crate::scm::workspace_pr::pull_request_for_branch(&listed, "b");
        assert!(matches!(none, Ok(None)), "{listed}: {none:?}");
    }
}

#[test]
fn github_merge_pull_request_tells_a_refusal_from_a_failed_read_back() {
    let call = "merge_pull_request({ number = 7 })";
    let (result, calls) = call_github_scripted(&[(1, "", "not mergeable")], call);
    assert!(result.unwrap_err().contains("not mergeable"));
    assert_eq!(calls.len(), 1);

    let (result, _) = call_github_scripted(&[(0, "", ""), (1, "", "HTTP 502")], call);
    assert!(result.unwrap_err().contains("accepted the merge"));
}

/// `call_operation` refuses an operation the manifest doesn't list.
#[test]
fn bundled_manifests_declare_current_user() {
    for manifest in [
        include_str!("../../plugins/scm-github/plugin.json"),
        include_str!("../../plugins/scm-gitlab/plugin.json"),
    ] {
        let manifest: serde_json::Value = serde_json::from_str(manifest).unwrap();
        let operations = manifest["operations"].as_array().unwrap();
        assert!(operations.iter().any(|op| op == "current_user"));
    }
}
