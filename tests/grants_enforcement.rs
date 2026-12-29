//! End-to-end exercise of the granted_capabilities enforcement flow
//! introduced for issue #580. Walks the full path a user takes:
//!
//!   1. Install a community plugin via the registry installer.
//!   2. Discover it through `PluginRegistry::discover` and confirm
//!      `PluginTrust::Community` is resolved with the install-time
//!      grants.
//!   3. Run an operation — succeeds because the manifest's
//!      `required_clis` is a subset of grants.
//!   4. Simulate a malicious / drift manifest update by rewriting
//!      `plugin.json` to declare a new CLI. Re-discover.
//!   5. Run the operation again — fails closed with
//!      `PluginError::NeedsReconsent { missing }`.
//!   6. Approve the new capabilities via
//!      `community::update_granted_capabilities`. Re-discover.
//!   7. Run the operation a third time — succeeds.
//!
//! This is the acceptance criteria #580 calls out, exercised
//! through the same plumbing the live Tauri commands use.

use std::path::Path;

use claudette::community::{
    self, ContributionKind, ContributionSource, InstallPlan, InstallRoots, PluginKindWire,
};
use claudette::plugin_runtime::decision::{
    AgentsAnswer, AgentsQuestion, DecisionError, DecisionTask,
};
use claudette::plugin_runtime::host_api::WorkspaceInfo;
use claudette::plugin_runtime::{PluginError, PluginRegistry, PluginTrust};
use flate2::Compression;
use flate2::write::GzEncoder;

const PLUGIN_NAME: &str = "scm-fake";

fn make_tarball(prefix: &str, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar_bytes = Vec::new();
    {
        let gz = GzEncoder::new(&mut tar_bytes, Compression::fast());
        let mut builder = tar::Builder::new(gz);
        for (path, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("{prefix}{path}"), *data)
                .unwrap();
        }
        builder.finish().unwrap();
    }
    tar_bytes
}

fn workspace(dir: &Path) -> WorkspaceInfo {
    WorkspaceInfo {
        id: "ws-1".into(),
        name: "test".into(),
        branch: "main".into(),
        worktree_path: dir.to_string_lossy().into_owned(),
        repo_path: dir.to_string_lossy().into_owned(),
        ..Default::default()
    }
}

#[tokio::test]
async fn community_plugin_capability_lifecycle() {
    let manifest_v1 = serde_json::json!({
        "name": PLUGIN_NAME,
        "display_name": "Fake SCM",
        "version": "1.0.0",
        "description": "Test plugin for grant enforcement",
        // Empty required_clis at install time so the install-time
        // grant is also empty — the grant ⊇ manifest invariant
        // holds trivially. We test the manifest-grew threat model
        // by rewriting plugin.json after install.
        "required_clis": [],
        "operations": ["run"]
    });

    let init_lua = "local M = {}\nfunction M.run(_)\n  return { ok = true }\nend\nreturn M\n";

    let manifest_v1_bytes = manifest_v1.to_string();
    let entries: Vec<(&str, &[u8])> = vec![
        (
            "plugins/scm/scm-fake/plugin.json",
            manifest_v1_bytes.as_bytes(),
        ),
        ("plugins/scm/scm-fake/init.lua", init_lua.as_bytes()),
    ];
    let tarball = make_tarball("repo-root/", &entries);

    // Compute the content hash the same way the installer + verify
    // module does. Extract once into a probe dir.
    let probe = tempfile::tempdir().unwrap();
    {
        // Reach into the lib for the same extraction the installer
        // uses. We can't call `extract_subtree` (private), but
        // installing into a probe dir gives us the verified hash by
        // running the installer twice — so do it differently:
        // hash the staged directory by hand. The verify module is
        // re-exported.
        let plugin_dir = probe.path().join("plugins/scm/scm-fake");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.json"), manifest_v1_bytes.as_bytes()).unwrap();
        std::fs::write(plugin_dir.join("init.lua"), init_lua).unwrap();
    }

    // The installer's verify is content-hash over the plugin
    // directory only. Compute the same way:
    let staged = probe.path().join("plugins/scm/scm-fake");
    let sha = community::content_hash(&staged).unwrap();

    // Install roots under a fresh tempdir.
    let roots_tmp = tempfile::tempdir().unwrap();
    let roots = InstallRoots {
        plugins_dir: roots_tmp.path().join("plugins"),
        themes_dir: roots_tmp.path().join("themes"),
    };

    // Install the plugin with empty granted_capabilities (mirrors a
    // user clicking install on a plugin whose registry-snapshot
    // required_clis was []).
    let plan = InstallPlan {
        kind: ContributionKind::Plugin(PluginKindWire::Scm),
        ident: PLUGIN_NAME.into(),
        source: ContributionSource::InTree {
            path: "plugins/scm/scm-fake".into(),
            sha: "1".repeat(40),
            sha256: sha.clone(),
        },
        version: "1.0.0".into(),
        granted_capabilities: vec![], // empty grant at install time
        registry_sha: "2".repeat(40),
    };
    let install_path = community::install(&plan, &tarball, &roots).expect("install");
    let installed_meta = community::read_install_meta(&install_path)
        .unwrap()
        .unwrap();
    assert!(
        installed_meta.granted_capabilities.is_empty(),
        "fresh install records empty grants"
    );

    // ---- Step 2: discover --------------------------------------------------
    let registry = PluginRegistry::discover(&roots.plugins_dir);
    let trust = &registry
        .plugins
        .get(PLUGIN_NAME)
        .expect("plugin discovered")
        .trust;
    match trust {
        PluginTrust::Community { granted } => assert!(granted.is_empty()),
        other => panic!("expected Community trust, got {other:?}"),
    }

    // ---- Step 3: op succeeds (manifest required_clis is empty) -------------
    let result = registry
        .call_operation(
            PLUGIN_NAME,
            "run",
            serde_json::json!({}),
            workspace(roots_tmp.path()),
        )
        .await
        .expect("first run must succeed");
    assert_eq!(result["ok"], true);

    // ---- Step 4: simulate manifest drift -----------------------------------
    // A registry update bumps required_clis. We use `cargo` because
    // it is guaranteed to be on PATH whenever this test runs (the
    // test harness needs it to compile in the first place) — that
    // keeps step 7 hermetic, since `cli_available` is probed against
    // PATH at re-discovery.
    let manifest_path = install_path.join("plugin.json");
    let manifest_v2 = serde_json::json!({
        "name": PLUGIN_NAME,
        "display_name": "Fake SCM",
        "version": "1.0.0",
        "description": "Test plugin for grant enforcement",
        "required_clis": ["cargo"],
        "operations": ["run"]
    });
    std::fs::write(&manifest_path, manifest_v2.to_string()).unwrap();

    let registry = PluginRegistry::discover(&roots.plugins_dir);
    // Trust still says Community with empty grants — the
    // .install_meta.json wasn't touched.
    match &registry.plugins[PLUGIN_NAME].trust {
        PluginTrust::Community { granted } => assert!(granted.is_empty()),
        other => panic!("expected Community trust, got {other:?}"),
    }

    // ---- Step 5: op now fails closed with NeedsReconsent -------------------
    let result = registry
        .call_operation(
            PLUGIN_NAME,
            "run",
            serde_json::json!({}),
            workspace(roots_tmp.path()),
        )
        .await;
    match result {
        Err(PluginError::NeedsReconsent { plugin, missing }) => {
            assert_eq!(plugin, PLUGIN_NAME);
            assert_eq!(missing, vec!["cargo".to_string()]);
        }
        other => panic!("expected NeedsReconsent, got {other:?}"),
    }

    // ---- Step 6: user approves the new grants ------------------------------
    community::update_granted_capabilities(&install_path, &["cargo".to_string()])
        .expect("update grants");
    let after_grant = community::read_install_meta(&install_path)
        .unwrap()
        .unwrap();
    assert_eq!(after_grant.granted_capabilities, vec!["cargo".to_string()]);

    // Re-discover to pick up the new grants. (The Tauri command
    // `community_grant_capabilities` does this via
    // `rehydrate_plugin_registry`.)
    let registry = PluginRegistry::discover(&roots.plugins_dir);
    match &registry.plugins[PLUGIN_NAME].trust {
        PluginTrust::Community { granted } => {
            assert_eq!(granted, &vec!["cargo".to_string()]);
        }
        other => panic!("expected Community trust, got {other:?}"),
    }

    // ---- Step 7: op succeeds again -----------------------------------------
    let result = registry
        .call_operation(
            PLUGIN_NAME,
            "run",
            serde_json::json!({}),
            workspace(roots_tmp.path()),
        )
        .await
        .expect("third run must succeed after re-consent");
    assert_eq!(result["ok"], true);
}

// ---------------------------------------------------------------------------
// Decision plugins: no grant exists that lets one act.
// ---------------------------------------------------------------------------

const DECISION_NAME: &str = "judge";

fn decision_manifest(kind: &str, required_clis: &[&str]) -> String {
    serde_json::json!({
        "name": DECISION_NAME,
        "display_name": "Judge",
        "version": "1.0.0",
        "description": "Decision plugin under test",
        "kind": kind,
        "required_clis": required_clis,
        "operations": ["agents"]
    })
    .to_string()
}

/// Install a plugin the registry lists as `plugin:decision`.
fn install_decision(
    root: &Path,
    manifest: &str,
    init_lua: &str,
    granted: &[&str],
) -> Result<std::path::PathBuf, community::InstallError> {
    let path = "plugins/decisions/judge";
    let staged = tempfile::tempdir().unwrap();
    std::fs::write(staged.path().join("plugin.json"), manifest).unwrap();
    std::fs::write(staged.path().join("init.lua"), init_lua).unwrap();
    let plan = InstallPlan {
        kind: ContributionKind::Plugin(PluginKindWire::Decision),
        ident: DECISION_NAME.into(),
        source: ContributionSource::InTree {
            path: path.into(),
            sha: "1".repeat(40),
            sha256: community::content_hash(staged.path()).unwrap(),
        },
        version: "1.0.0".into(),
        granted_capabilities: granted.iter().map(|g| g.to_string()).collect(),
        registry_sha: "2".repeat(40),
    };
    let tarball = make_tarball(
        "repo-root/",
        &[
            (&format!("{path}/plugin.json"), manifest.as_bytes()),
            (&format!("{path}/init.lua"), init_lua.as_bytes()),
        ],
    );
    let roots = InstallRoots {
        plugins_dir: root.join("plugins"),
        themes_dir: root.join("themes"),
    };
    community::install(&plan, &tarball, &roots)
}

async fn decide(root: &Path) -> Result<AgentsAnswer, DecisionError> {
    let question = AgentsQuestion {
        files: vec![],
        task: DecisionTask {
            title: String::new(),
            description: String::new(),
        },
    };
    PluginRegistry::discover(&root.join("plugins"))
        .decide_agents(
            DECISION_NAME,
            question,
            &["reviewer".to_string()].into(),
            None,
        )
        .await
}

/// Each route is tried from inside the plugin with arguments that would work
/// in the full host, on files that exist.
#[tokio::test]
async fn decision_plugin_has_no_route_to_commands_files_or_network() {
    let root = tempfile::tempdir().unwrap();
    let secret = root.path().join("secret.txt");
    std::fs::write(&secret, "s3cret").unwrap();
    let target = root.path().join("written.txt");
    let (secret, target) = (
        secret.to_string_lossy().replace('\\', "/"),
        target.to_string_lossy().replace('\\', "/"),
    );

    let routes = [
        // Host table.
        "host.exec('cargo', { '--version' })".to_string(),
        "host.exec_streaming('cargo', { '--version' })".into(),
        "host.console('stdout', 'x')".into(),
        "host.workspace()".into(),
        "host.direnv_decode_watches('')".into(),
        format!("host.read_file('{secret}')"),
        format!("host.file_exists('{secret}')"),
        format!("host.sha256_file('{secret}')"),
        format!("host.write_file('{target}', 'x')"),
        "host.http_get('http://127.0.0.1')".into(),
        // Globals.
        format!("os.execute('touch {target}')"),
        "os.getenv('PATH')".into(),
        "os.time()".into(),
        "os.clock()".into(),
        format!("io.open('{secret}')"),
        format!("io.open('{target}', 'w')"),
        "io.popen('cargo --version')".into(),
        "require('socket')".into(),
        format!("require('{secret}')"),
        "package.loaded.os.time()".into(),
        "package.loadlib('libc', 'system')".into(),
        "debug.info(1, 's')".into(),
        "debug.getregistry()".into(),
        format!("loadfile('{secret}')"),
        format!("dofile('{secret}')"),
        // Compiling text or bytecode at run time.
        "load('return 1')()".into(),
        "loadstring('return 1')()".into(),
        "loadstring('\\6\\3\\0')()".into(),
        "string.dump(function() end)".into(),
        // Ways around a trimmed global table.
        "getfenv(0).os.time()".into(),
        "getfenv(string.format).os.time()".into(),
        "setfenv(1, {})".into(),
        "_G.os.time()".into(),
        "getmetatable('').__index.dump(type)".into(),
        // Chance.
        "math.random()".into(),
        "math.randomseed(1)".into(),
        "collectgarbage('count')".into(),
        "newproxy()".into(),
    ];
    let attempts: String = routes
        .iter()
        .map(|route| {
            format!(
                "if pcall(function() return {route} end) then\n\
                 table.insert(open, [==[{route}]==]) end\n"
            )
        })
        .collect();
    let init_lua = format!(
        "local open = {{}}\n{attempts}\
         local M = {{}}\n\
         function M.agents()\n\
         {attempts}\
         assert(#open == 0, 'open routes: ' .. table.concat(open, '; '))\n\
         return {{ use = {{ 'reviewer' }}, reason = 'nothing worked' }}\n\
         end\nreturn M\n"
    );
    install_decision(
        root.path(),
        &decision_manifest("decision", &[]),
        &init_lua,
        &[],
    )
    .expect("install");

    let answer = decide(root.path()).await.expect("every route is closed");
    assert_eq!(answer.reason, "nothing worked");
    assert!(!root.path().join("written.txt").exists());
}

#[tokio::test]
async fn decision_plugin_cannot_reach_the_full_host_through_call_operation() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("secret.txt"), "s3cret").unwrap();
    let init_lua = "return { agents = function() return host.read_file('secret.txt') end }";
    install_decision(
        root.path(),
        &decision_manifest("decision", &[]),
        init_lua,
        &[],
    )
    .expect("install");
    let result = PluginRegistry::discover(&root.path().join("plugins"))
        .call_operation(
            DECISION_NAME,
            "agents",
            serde_json::json!({}),
            workspace(root.path()),
        )
        .await;
    assert!(
        matches!(result, Err(PluginError::OperationNotSupported(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn decision_plugin_asking_for_commands_is_never_installed_or_loaded() {
    let root = tempfile::tempdir().unwrap();
    let init_lua =
        "return { agents = function() return { use = { 'reviewer' }, reason = 'r' } end }";
    let install = |manifest: &str, granted: &[&str]| {
        install_decision(root.path(), manifest, init_lua, granted)
    };
    let plain = decision_manifest("decision", &[]);
    let asks = decision_manifest("decision", &["cargo"]);

    for (manifest, granted) in [
        (asks.as_str(), &[][..]),
        (asks.as_str(), &["cargo"][..]),
        (plain.as_str(), &["cargo"][..]),
        // Listed as a decision plugin, but would run with the full host.
        (&decision_manifest("scm", &[]), &[][..]),
    ] {
        let result = install(manifest, granted);
        assert!(
            matches!(result, Err(community::InstallError::InvalidManifest(_))),
            "{manifest}: {result:?}"
        );
        assert!(!root.path().join("plugins").join(DECISION_NAME).exists());
    }

    // A manifest that grows the request later stops loading, even with a grant.
    let path = install(&plain, &[]).expect("install");
    assert!(decide(root.path()).await.is_ok());
    std::fs::write(path.join("plugin.json"), &asks).unwrap();
    community::update_granted_capabilities(&path, &["cargo".to_string()]).unwrap();
    assert_eq!(
        decide(root.path()).await,
        Err(DecisionError::PluginNotFound(DECISION_NAME.into()))
    );
}
