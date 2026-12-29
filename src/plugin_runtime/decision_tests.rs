use super::*;
use crate::plugin_runtime::host_api::{HostContext, create_lua_vm};
use crate::plugin_runtime::{PluginError, seed};
use mlua::MultiValue;
use serde_json::json;

const NAME: &str = "judge";
/// For tests that are not about time, so a loaded machine cannot fail them.
const PATIENT: Duration = Duration::from_secs(30);
const VALID: &str = r#"return { use = { "reviewer" }, reason = "because" }"#;

struct Fixture {
    _dir: tempfile::TempDir,
    registry: PluginRegistry,
}

/// A registry with one decision plugin whose `init.lua` is `script`.
fn fixture(script: impl AsRef<[u8]>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join(NAME);
    std::fs::create_dir(&plugin).unwrap();
    let manifest = json!({
        "name": NAME, "display_name": "Judge", "version": "1.0.0", "description": "d",
        "kind": "decision", "operations": ["agents"],
        "settings": [{ "type": "text", "key": "who", "label": "Who", "default": "reviewer" }]
    });
    std::fs::write(plugin.join("plugin.json"), manifest.to_string()).unwrap();
    std::fs::write(plugin.join("init.lua"), script).unwrap();
    let registry = PluginRegistry::discover(dir.path());
    assert!(registry.plugins.contains_key(NAME));
    Fixture {
        _dir: dir,
        registry,
    }
}

/// `body` becomes the body of `M.agents(args)`.
fn agents(body: &str) -> String {
    format!("local M = {{}}\nfunction M.agents(args)\n{body}\nend\nreturn M")
}

fn file(path: &str, lines: u32) -> ChangedFile {
    ChangedFile {
        path: path.into(),
        status: ChangeStatus::Modified,
        previous_path: None,
        lines_added: Some(lines),
        lines_removed: Some(0),
    }
}

fn question(files: Vec<ChangedFile>) -> AgentsQuestion {
    AgentsQuestion {
        files,
        task: DecisionTask {
            title: "Title".into(),
            description: "Description".into(),
        },
    }
}

fn known() -> BTreeSet<String> {
    ["reviewer", "docs-reviewer", "security-reviewer"]
        .map(String::from)
        .into()
}

async fn ask(script: impl AsRef<[u8]>) -> Result<AgentsAnswer, DecisionError> {
    ask_within(script, PATIENT).await
}

async fn ask_within(
    script: impl AsRef<[u8]>,
    limit: Duration,
) -> Result<AgentsAnswer, DecisionError> {
    fixture(script)
        .registry
        .decide_agents_within(
            NAME,
            question(vec![file("src/a.rs", 3)]),
            &known(),
            None,
            limit,
        )
        .await
}

/// Run `expression` and return it as the reason.
async fn eval(expression: &str) -> String {
    ask(agents(&format!(
        "local value = {expression}\nreturn {{ use = {{ 'reviewer' }}, reason = `={{value}}` }}"
    )))
    .await
    .unwrap_or_else(|e| panic!("{expression}: {e}"))
    .reason[1..]
        .to_string()
}

fn vm() -> Lua {
    let deadline = Deadline::after(PATIENT);
    create_decision_vm(NAME, Arc::default(), true, deadline).unwrap()
}

fn keys(table: &Table) -> BTreeSet<String> {
    table
        .pairs::<String, Value>()
        .map(|pair| pair.unwrap().0)
        .collect()
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|name| name.to_string()).collect()
}

// --- Reach -----------------------------------------------------------------

#[test]
fn vm_has_exactly_the_allowed_globals_and_libraries() {
    let lua = vm();
    let globals = lua.globals();
    let mut expected = names(GLOBALS);
    expected.insert("host".into());
    assert_eq!(keys(&globals), expected);
    for (library, allowed) in LIBRARIES {
        let table: Table = globals.get(*library).unwrap();
        assert_eq!(keys(&table), names(allowed), "{library}");
    }
}

/// An mlua that uses the hook itself would lose it.
#[test]
fn a_step_hook_already_in_use_is_an_error() {
    unsafe extern "C-unwind" fn other(_: *mut ffi::lua_State, _: *mut ffi::lua_Debug) {}
    let lua = Lua::new();
    let hook = || {
        let mut hook = None;
        // SAFETY: reads a field of a live state.
        unsafe { lua.exec_raw::<()>((), |s| hook = (*ffi::lua_callbacks(s)).debugstep) }.unwrap();
        hook.map(|hook| hook as *const () as usize)
    };
    // SAFETY: sets a field of a live state.
    unsafe { lua.exec_raw::<()>((), |s| (*ffi::lua_callbacks(s)).debugstep = Some(other)) }
        .unwrap();
    let refused = interrupt_every_instruction(&lua).unwrap_err();
    assert!(refused.to_string().contains("already in use"), "{refused}");
    assert_eq!(
        hook(),
        Some(other as *const () as usize),
        "the other hook stays"
    );
}

/// The deadline is checked in Luau code only. A plugin that holds a C function
/// can use it as a comparator or metamethod and stay in C.
#[test]
fn plugins_never_hold_a_c_function() {
    let lua = vm();
    let globals = lua.globals();
    let mut functions = Vec::new();
    for pair in globals.pairs::<String, Value>() {
        match pair.unwrap() {
            (name, Value::Function(f)) => functions.push((name, f)),
            (library, Value::Table(table)) => {
                for pair in table.pairs::<String, Value>() {
                    if let (name, Value::Function(f)) = pair.unwrap() {
                        functions.push((format!("{library}.{name}"), f));
                    }
                }
            }
            other => panic!("unexpected global {other:?}"),
        }
    }
    assert!(functions.len() > 90, "{}", functions.len());

    // Nor may a library function return one. Every function is tried, so a
    // new one that returns an iterator is checked without being named here.
    let mut returning = BTreeSet::new();
    let mut returned = Vec::new();
    for (name, function) in &functions {
        for arguments in ["{}", "'x'", "'x', 'x'"] {
            let arguments: MultiValue = lua.load(arguments).eval().unwrap();
            for value in function.call::<MultiValue>(arguments).unwrap_or_default() {
                if let Value::Function(f) = value {
                    returning.insert(name.clone());
                    returned.push((format!("{name}()"), f));
                }
            }
        }
    }
    assert_eq!(
        returning,
        names(&["ipairs", "pairs", "string.gmatch", "utf8.codes"])
    );
    let native: BTreeSet<_> = functions
        .into_iter()
        .chain(returned)
        .filter(|(_, function)| function.info().what != "Lua")
        .map(|(name, _)| name)
        .collect();
    assert_eq!(native, BTreeSet::new());
}

#[tokio::test]
async fn the_string_metatable_cannot_be_changed() {
    for body in [
        "getmetatable('').__add = function() return 1 end",
        "rawset(getmetatable(''), '__add', type)",
        "getmetatable('').__index = {}",
        "table.clear(getmetatable(''))",
        "setmetatable(getmetatable(''), {})",
    ] {
        let result = ask(agents(&format!("{body}\n{VALID}"))).await;
        assert!(
            matches!(&result, Err(DecisionError::Script(m)) if m.contains("readonly")),
            "{body}: {result:?}"
        );
    }
    assert_eq!(eval("('a'):upper() .. #('b'):rep(3)").await, "A3");
}

#[tokio::test]
async fn iterators_work_in_loops() {
    let collect = |iterator: &str, stop: &str| {
        format!(
            "(function() local seen = {{}} for a, b in {iterator} do {stop} \
             table.insert(seen, `{{a}}:{{b}}`) end return table.concat(seen, ' ') end)()"
        )
    };
    for (iterator, all, first) in [
        ("pairs({ 7, 8, 9 })", "1:7 2:8 3:9", "1:7"),
        ("ipairs({ 7, 8, nil, 9 })", "1:7 2:8", "1:7"),
        ("utf8.codes('aé!')", "1:97 2:233 4:33", "1:97"),
        ("('k=v, x=y'):gmatch('(%w)=(%w)')", "k:v x:y", "k:v"),
        ("('ab'):gmatch('%w')", "a:nil b:nil", "a:nil"),
    ] {
        assert_eq!(eval(&collect(iterator, "")).await, all, "{iterator}");
        let stop = "if #seen == 1 then break end";
        assert_eq!(eval(&collect(iterator, stop)).await, first, "{iterator}");
    }
    // An iterator is also an ordinary function that can be called by hand.
    assert_eq!(
        eval("(function() local n = ('a b'):gmatch('%a') n() return n() .. tostring((n())) end)()")
            .await,
        "bnil"
    );
    assert_eq!(eval("select('#', ('a'):gmatch('a'))").await, "1");
    assert_eq!(
        eval("tostring(pcall(function() for _ in utf8.codes('\\255') do end end))").await,
        "false"
    );
}

/// The lists themselves, so an addition to `GLOBALS` or `LIBRARIES` that
/// opens a way out fails here.
#[test]
fn allowlists_name_no_way_out() {
    for name in [
        "os",
        "io",
        "require",
        "package",
        "debug",
        "load",
        "loadstring",
        "loadfile",
        "dofile",
        "getfenv",
        "setfenv",
        "newproxy",
        "collectgarbage",
        "gcinfo",
        "print",
        "_G",
        "coroutine",
    ] {
        assert!(!GLOBALS.contains(&name), "{name}");
    }
    for (_, functions) in LIBRARIES {
        for name in [
            "random",
            "randomseed",
            "clock",
            "time",
            "date",
            "dump",
            "move",
        ] {
            assert!(!functions.contains(&name), "{name}");
        }
    }
}

#[test]
fn host_has_only_json_config_and_log() {
    let lua = vm();
    let host: Table = lua.globals().get("host").unwrap();
    let allowed = names(&["json_decode", "json_encode", "config", "log"]);
    assert_eq!(keys(&host), allowed);

    // Every other function of the full host is absent, new ones included.
    let full = create_lua_vm(HostContext::default()).unwrap();
    let full_host: Table = full.globals().get("host").unwrap();
    assert!(keys(&full_host).len() > allowed.len());
    for name in keys(&full_host).difference(&allowed) {
        assert!(host.get::<Value>(name.as_str()).unwrap().is_nil(), "{name}");
    }
}

#[tokio::test]
async fn string_methods_do_not_bring_back_removed_functions() {
    assert_eq!(eval("getmetatable('').__index == string").await, "true");
    assert_eq!(eval("('x').dump == nil").await, "true");
}

#[tokio::test]
async fn bytecode_is_refused() {
    // Small enough to be valid UTF-8, or it would never reach the VM. Were it
    // to run, the error would be `QuestionNotSupported`.
    let bytecode = mlua::Compiler::new()
        .set_debug_level(0)
        .compile("return {}")
        .unwrap();
    assert!(String::from_utf8(bytecode.clone()).is_ok(), "{bytecode:?}");
    let error = ask(bytecode).await.unwrap_err();
    assert!(matches!(error, DecisionError::Load(_)), "{error:?}");
}

#[tokio::test]
async fn full_host_refuses_a_decision_plugin() {
    let f = fixture(agents(VALID));
    let result = f
        .registry
        .call_operation(NAME, "agents", json!({}), WorkspaceInfo::default())
        .await;
    assert!(
        matches!(result, Err(PluginError::OperationNotSupported(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn manifest_rules_are_checked_again_before_running() {
    let mut f = fixture(agents(VALID));
    let plugin = f.registry.plugins.get_mut(NAME).unwrap();
    plugin.manifest.required_clis = vec!["git".into()];
    let result = f
        .registry
        .decide_agents(NAME, question(vec![]), &known(), None)
        .await;
    assert!(
        matches!(result, Err(DecisionError::InvalidManifest(_))),
        "{result:?}"
    );
}

// --- Limits ----------------------------------------------------------------

const SHORT: Duration = Duration::from_millis(200);

#[tokio::test]
async fn the_default_limit_is_short() {
    assert!(DECISION_TIMEOUT <= Duration::from_secs(5));
    let result = fixture(agents("while true do end"))
        .registry
        .decide_agents(NAME, question(vec![]), &known(), None)
        .await;
    assert_eq!(result, Err(DecisionError::Timeout));
}

#[tokio::test]
async fn loop_that_never_yields_times_out() {
    let start = Instant::now();
    let result = ask_within(agents("while true do end"), SHORT).await;
    assert_eq!(result, Err(DecisionError::Timeout));
    assert!(start.elapsed() < SHORT + THREAD_GRACE);
}

#[tokio::test]
async fn catching_the_timeout_does_not_buy_an_answer() {
    let body = format!("pcall(function() while true do end end)\n{VALID}");
    assert_eq!(
        ask_within(agents(&body), SHORT).await,
        Err(DecisionError::Timeout)
    );
    let body = "while true do pcall(function() while true do end end) end";
    assert_eq!(
        ask_within(agents(body), SHORT).await,
        Err(DecisionError::Timeout)
    );
}

#[tokio::test]
async fn loop_while_loading_times_out() {
    let result = ask_within("while true do end", SHORT).await;
    assert_eq!(result, Err(DecisionError::Timeout));
}

/// Run `body` on a detached thread, so that work which never ends fails the
/// test instead of hanging it. Returns how long the worker ran past `SHORT`.
fn run_past_deadline(
    body: &str,
    most: Duration,
) -> (Result<AgentsAnswer, DecisionError>, Duration) {
    let run = DecisionRun {
        plugin_name: NAME.into(),
        script: agents(&format!("{body}\n{VALID}")),
        config: Arc::default(),
        question: question(vec![]),
    };
    assert!(run.script.len() as u64 <= MAX_SCRIPT_BYTES);
    let (done, finished) = std::sync::mpsc::channel();
    let start = Instant::now();
    std::thread::spawn(move || {
        let result = run.ask_twice(SHORT);
        done.send((result, start.elapsed().saturating_sub(SHORT)))
    });
    finished
        .recv_timeout(SHORT + most)
        .unwrap_or_else(|_| panic!("still running past the deadline: {body:.200}"))
}

/// Work inside one C call is not interrupted, so each of these must fail or
/// stop by itself. Asserted on the worker, not on the caller's own timeout.
#[test]
fn long_library_calls_cannot_outlive_the_deadline() {
    for body in [
        "string.find(('a'):rep(2e6), ('a'):rep(1e6) .. 'b', 1, true)",
        "('a'):rep(2e6):split(('a'):rep(1e6) .. 'b')",
        "('a'):rep(2e6):match('[' .. ('b'):rep(1e6) .. 'a]*')",
        "for _ in ('a'):rep(2e6):gmatch('[' .. ('b'):rep(1e6) .. 'a]*') do end",
        "('a'):rep(2e6):gsub('[' .. ('b'):rep(1e6) .. 'a]*', '')",
        "string.match(('a'):rep(1e5), ('a*'):rep(30) .. 'b')",
        "local a, b, t = ('a'):rep(2e6) .. 'x', ('a'):rep(2e6) .. 'y', {}\n\
         for i = 1, 1e5 do t[i] = if i % 2 == 0 then a else b end\n\
         table.sort(t)",
        "table.move({}, 1, 2^31 - 2, 2)",
        // C code calling a C function never reaches the interrupt either.
        "local big = table.create(2e5, 1)\n\
         table.sort(table.create(2e5, big), table.find)",
        "local meta = { __eq = table.find }\n\
         local a = setmetatable(table.create(2e5, 1), meta)\n\
         local b = setmetatable({}, meta)\n\
         table.find(table.create(2e5, b), a)",
        &format!(
            "local a, _ = setmetatable(table.create(3e5, 1), {{ __add = table.maxn }})\n{}",
            "_=a+a\n".repeat(10_000)
        ),
        "local slow = setmetatable(table.create(2e5, 1), { __index = table.find })\n\
         string.gsub(('a'):rep(1e6), '.', slow)",
        // An iterator that scans the whole string on each call.
        &format!(
            "local scan = utf8.codes('x')\n\
             getmetatable('').__add = scan\n\
             local s, _ = ('\\x80'):rep(7e6)\n{}",
            "_=s+1\n".repeat(10_000)
        ),
    ] {
        let (result, _) = run_past_deadline(body, THREAD_GRACE);
        assert!(
            // Out of memory would mean the long call was never reached.
            matches!(
                result,
                Err(DecisionError::Script(_) | DecisionError::Timeout)
            ),
            "{body}: {result:?}"
        );
    }
}

/// How far the worker may run past the deadline: the longest steps found, over
/// and over. The worst took 0.3 s in a debug build; the limit leaves room for a
/// loaded machine. Without the check on every instruction, the first row of
/// operators, which has no call, return or loop in it, runs for over ten minutes.
#[test]
fn the_worker_stops_soon_after_the_deadline() {
    const MOST: Duration = Duration::from_secs(5);
    let row = |setup: &str, statement: &str| {
        let room = MAX_SCRIPT_BYTES as usize - 300;
        format!("{setup}\n{}", statement.repeat(room / statement.len()))
    };
    for body in [
        row("local a, _ = ('1'):rep(14e6)", "_=-a\n"),
        row("local a, _ = '1' .. (' '):rep(7e6)", "_=-a\n"),
        row(
            "local a, b, _ = ('a'):rep(7e6), ('a'):rep(7e6 - 1)",
            "_=a<b\n",
        ),
        row("local a, _ = ('a'):rep(3e5)", "_=a..1\n"),
        "local a = '[' .. ('[[0]],'):rep(21000) .. '0]'\n\
         while true do host.json_decode(a) end"
            .into(),
        "local text, class = ('a'):rep(4096), ('%d'):rep(2040)\n\
         while true do text:match('^[' .. class .. 'a]*$') end"
            .into(),
        "local a = ('a'):rep(14e6)\nwhile true do a:split('b') end".into(),
        // One table of empty slots, written thousands of times in one call.
        "local big, list = table.create(9e5), {}\n\
         for i = 1, 24000 do list[i] = big end\n\
         while true do host.json_encode(list) end"
            .into(),
        "local list = {}\n\
         for i = 1, 24000 do list[i] = host.json_decode('[]') end\n\
         while true do host.json_encode(list) end"
            .into(),
    ] {
        let (result, overrun) = run_past_deadline(&body, MOST);
        println!("{overrun:?} late: {body:.70}");
        assert_eq!(result, Err(DecisionError::Timeout), "{body:.200}");
    }
}

/// The largest JSON text, in the shape that takes the most memory, next to a
/// huge diff, while the plugin works on both and leaves garbage behind.
#[tokio::test]
async fn the_largest_input_fits_in_memory() {
    let script = agents(&format!(
        "local unit = '[[0]],'\n\
         local text = '[' .. unit:rep({MAX_JSON_BYTES} // #unit - 1) .. '0]'\n\
         local list, parts = host.json_decode(text), 0\n\
         assert(#text > {MAX_JSON_BYTES} - 12 and #list == {MAX_JSON_BYTES} // #unit)\n\
         for _ = 1, 2 do for _, file in args.files do\n\
         parts += #file.path:upper():split('/') end end\n\
         return {{ use = {{ 'reviewer' }}, reason = `{{parts}}` }}"
    ));
    let files: Vec<_> = (0..10_000)
        .map(|i| {
            file(
                &format!("src/some/deep/directory/of/the/repository/component_{i}/file_{i}.rs"),
                1,
            )
        })
        .collect();
    let answer = fixture(script)
        .registry
        .decide_agents_within(NAME, question(files), &known(), None, PATIENT)
        .await
        .unwrap();
    assert_eq!(answer.reason, "180000");
    let too_long = format!("host.json_decode((' '):rep({MAX_JSON_BYTES} + 1))");
    let result = ask(agents(&too_long)).await;
    assert!(
        matches!(&result, Err(DecisionError::Script(m)) if m.contains("too large")),
        "{result:?}"
    );
}

#[tokio::test]
async fn memory_is_limited() {
    // Bounded, so that losing the limit fails this test and nothing else.
    let body = format!("local t = {{}}\nfor i = 1, 200 do t[i] = ('x'):rep(1e6) .. i end\n{VALID}");
    assert_eq!(ask(agents(&body)).await, Err(DecisionError::OutOfMemory));
}

#[tokio::test]
async fn deep_recursion_is_an_error_not_a_crash() {
    for body in [
        "local function f() return 1 + f() end\nf()",
        "local function f() return (pcall(f)) end\nf()\nerror('done')",
        "local function f() return ('x'):gsub('x', f) end\nf()",
        "local t\nt = setmetatable({}, { __tostring = function() return tostring(t) end })\ntostring(t)",
        "local t = {}\nfor _ = 1, 1e5 do t = { t } end\nhost.json_encode(t)",
        "host.json_decode(('['):rep(1e5))",
        "local t = {}\nt[1] = t\nhost.json_encode(t)",
        // 2^40 values once shared tables are written out.
        "local t = {}\nfor _ = 1, 40 do t = { t, t } end\nhost.json_encode(t)",
    ] {
        let result = ask(agents(body)).await;
        assert!(
            matches!(result, Err(DecisionError::Script(_))),
            "{body}: {result:?}"
        );
    }
    let nested = format!("return {}1{}", "(".repeat(30_000), ")".repeat(30_000));
    let result = ask(nested).await;
    assert!(matches!(result, Err(DecisionError::Load(_))), "{result:?}");
}

#[tokio::test]
async fn oversized_script_is_refused() {
    let mut script = format!("{}\n--", agents(VALID));
    script += &"x".repeat(MAX_SCRIPT_BYTES as usize - script.len());
    assert!(ask(&script).await.is_ok());
    script.push('x');
    let result = ask(script).await;
    assert!(
        matches!(&result, Err(DecisionError::Load(m)) if m.contains("larger than")),
        "{result:?}"
    );
}

#[tokio::test]
async fn answer_size_is_limited() {
    for body in [
        "return { use = { 'reviewer' }, reason = ('x'):rep(2001) }",
        "return { use = { ('x'):rep(129) }, reason = 'r' }",
        "local use = {}\nfor i = 1, 33 do use[i] = 'bot' .. i end\nreturn { use = use, reason = 'r' }",
    ] {
        let result = ask(agents(body)).await;
        assert!(
            matches!(result, Err(DecisionError::AnswerTooLarge(_))),
            "{body}: {result:?}"
        );
    }
    let longest = ask(agents(
        "return { use = { 'reviewer' }, reason = ('x'):rep(2000) }",
    ));
    assert_eq!(longest.await.unwrap().reason.len(), MAX_REASON_BYTES);
}

// --- Typed errors ----------------------------------------------------------

#[tokio::test]
async fn script_errors_are_errors() {
    let result = ask(agents("error('no idea')")).await;
    assert!(
        matches!(&result, Err(DecisionError::Script(m)) if m.contains("init.lua:3: no idea")),
        "{result:?}"
    );
    let result = ask("this is not lua").await;
    assert!(matches!(result, Err(DecisionError::Load(_))), "{result:?}");
    let result = ask("return 1").await;
    assert!(matches!(result, Err(DecisionError::Load(_))), "{result:?}");
    let result = ask("return {}").await;
    assert_eq!(
        result,
        Err(DecisionError::QuestionNotSupported("agents".into()))
    );
}

#[tokio::test]
async fn long_error_messages_are_cut() {
    let Err(DecisionError::Script(message)) = ask(agents("error(('é'):rep(1e6))")).await else {
        panic!("expected a script error");
    };
    assert!(message.len() <= MAX_MESSAGE_BYTES);
}

#[tokio::test]
async fn malformed_answers_are_refused() {
    for body in [
        "return",
        "return 'reviewer'",
        "return {}",
        "return { reason = 'r' }",
        "return { use = 'reviewer', reason = 'r' }",
        "return { use = { 1 }, reason = 'r' }",
        "return { use = { '' }, reason = 'r' }",
        "return { use = { '\\255' }, reason = 'r' }",
        "return { use = { bot = 'reviewer' }, reason = 'r' }",
        "return { use = { 'reviewer', [3] = 'docs-reviewer' }, reason = 'r' }",
        "return { use = { 'reviewer', 'reviewer' }, reason = 'r' }",
        "return { use = { 'reviewer' } }",
        "return { use = { 'reviewer' }, reason = 7 }",
        "return { use = { 'reviewer' }, reason = '  ' }",
        "return { use = { 'reviewer' }, reason = 'r', skip = true }",
        // Metamethods are not consulted.
        "return setmetatable({}, { __index = { use = { 'reviewer' }, reason = 'r' } })",
    ] {
        let result = ask(agents(body)).await;
        assert!(
            matches!(result, Err(DecisionError::MalformedAnswer(_))),
            "{body}: {result:?}"
        );
    }
}

#[tokio::test]
async fn empty_list_is_an_error() {
    let result = ask(agents("return { use = {}, reason = 'nobody' }")).await;
    assert_eq!(result, Err(DecisionError::EmptyAnswer));
}

#[tokio::test]
async fn unknown_bot_is_an_error_even_next_to_a_known_one() {
    for handle in ["stranger", "Reviewer", " reviewer"] {
        let body = format!("return {{ use = {{ 'reviewer', '{handle}' }}, reason = 'r' }}");
        assert_eq!(
            ask(agents(&body)).await,
            Err(DecisionError::UnknownBot(handle.into()))
        );
    }
}

#[tokio::test]
async fn missing_disabled_and_other_plugins_are_errors() {
    let mut f = fixture(agents(VALID));
    let no_files = || question(vec![]);
    let known = known();

    let result = f.registry.decide_agents("nope", no_files(), &known, None);
    assert_eq!(
        result.await,
        Err(DecisionError::PluginNotFound("nope".into()))
    );

    f.registry.set_disabled(NAME, true);
    let result = f.registry.decide_agents(NAME, no_files(), &known, None);
    assert_eq!(
        result.await,
        Err(DecisionError::PluginDisabled(NAME.into()))
    );
    f.registry.set_disabled(NAME, false);

    f.registry
        .plugins
        .get_mut(NAME)
        .unwrap()
        .manifest
        .operations
        .clear();
    let result = f.registry.decide_agents(NAME, no_files(), &known, None);
    assert_eq!(
        result.await,
        Err(DecisionError::QuestionNotSupported("agents".into()))
    );

    f.registry.plugins.get_mut(NAME).unwrap().manifest.kind = PluginKind::Scm;
    let result = f.registry.decide_agents(NAME, no_files(), &known, None);
    assert_eq!(
        result.await,
        Err(DecisionError::NotADecisionPlugin(NAME.into()))
    );
}

// --- Repeatability ---------------------------------------------------------

#[tokio::test]
async fn text_never_shows_a_memory_address() {
    for (expression, expected) in [
        ("tostring({})", "table"),
        ("tostring(print or type)", "function"),
        ("string.format('%s %*', {}, type)", "table function"),
        ("('%s'):format({})", "table"),
        ("`{ {} }`", "table"),
        // The visible metatable is not the real one.
        (
            "tostring(setmetatable({}, { __metatable = { __tostring = type } }))",
            "table",
        ),
        (
            "tostring(setmetatable({}, { __tostring = function() return 'mine' end }))",
            "mine",
        ),
        ("tostring(host.json_decode('null'))", "userdata"),
        (
            "tostring(1.5) .. tostring(nil) .. tostring(true)",
            "1.5niltrue",
        ),
        (
            "string.format('%d-%5.1f-%q', 3, 2.25, 'a')",
            "3-  2.2-\"a\"",
        ),
    ] {
        assert_eq!(eval(expression).await, expected, "{expression}");
    }
}

#[tokio::test]
async fn answers_that_differ_between_runs_are_refused() {
    // Table keys are ordered by address, the one source of chance left.
    let body = "local set, order = {}, {}\n\
                for i = 1, 64 do set[{}] = i end\n\
                for _, i in set do table.insert(order, i) end\n\
                return { use = { 'reviewer' }, reason = table.concat(order, ' ') }";
    assert_eq!(ask(agents(body)).await, Err(DecisionError::UnstableAnswer));
}

#[tokio::test]
async fn the_same_question_gets_the_same_answer() {
    let body = "local set, order = {}, {}\n\
                for i = 1, 64 do set['key' .. i] = i end\n\
                for _, i in set do table.insert(order, i) end\n\
                return { use = { 'reviewer' }, reason = table.concat(order, ' ') }";
    let first = ask(agents(body)).await.unwrap();
    for _ in 0..5 {
        assert_eq!(ask(agents(body)).await.unwrap(), first);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_decisions_do_not_share_state() {
    let f = Arc::new(fixture(
        "count = (count or 0) + 1\nlocal M = {}\nfunction M.agents(args)\n\
         count += 1\n\
         return { use = { 'reviewer' }, reason = args.files[1].path .. count }\nend\nreturn M",
    ));
    let tasks: Vec<_> = (0..24)
        .map(|i| {
            let f = f.clone();
            tokio::spawn(async move {
                let files = vec![file(&format!("f{i}-"), 1)];
                f.registry
                    .decide_agents_within(NAME, question(files), &known(), None, PATIENT)
                    .await
            })
        })
        .collect();
    for (i, task) in tasks.into_iter().enumerate() {
        assert_eq!(task.await.unwrap().unwrap().reason, format!("f{i}-2"));
    }
}

// --- What the plugin sees --------------------------------------------------

#[tokio::test]
async fn question_reaches_the_plugin() {
    let script = agents(
        "local a, b = args.files[1], args.files[2]\n\
         assert(#args.files == 2)\n\
         assert(a.path == 'new.rs' and a.status == 'renamed' and a.previous_path == 'old.rs')\n\
         assert(a.lines_added == 4 and a.lines_removed == 2)\n\
         assert(b.status == 'added' and b.previous_path == nil)\n\
         assert(b.lines_added == nil and b.lines_removed == nil)\n\
         return { use = { 'reviewer' }, reason = args.task.title .. '/' .. args.task.description }",
    );
    let renamed = DiffFile {
        path: "new.rs".into(),
        status: FileStatus::Renamed {
            from: "old.rs".into(),
        },
        additions: Some(4),
        deletions: Some(2),
    };
    let binary = DiffFile {
        path: "logo.png".into(),
        status: FileStatus::Added,
        additions: None,
        deletions: None,
    };
    let files = vec![(&renamed).into(), (&binary).into()];
    let answer = fixture(script)
        .registry
        .decide_agents(NAME, question(files), &known(), None)
        .await
        .unwrap();
    assert_eq!(answer.reason, "Title/Description");
    assert_eq!(answer.bots, ["reviewer"]);
}

#[tokio::test]
async fn config_layers_defaults_user_and_repo_settings() {
    let f = fixture(agents(
        "assert(host.config('missing') == nil)\n\
         return { use = { host.config('who') }, reason = 'r' }",
    ));
    let known = known();
    let who = async |repo: Option<&str>| {
        let answer = f
            .registry
            .decide_agents(NAME, question(vec![]), &known, repo);
        answer.await.unwrap().bots.remove(0)
    };
    assert_eq!(who(None).await, "reviewer");
    f.registry
        .set_setting(NAME, "who", Some(json!("docs-reviewer")));
    assert_eq!(who(None).await, "docs-reviewer");
    f.registry
        .set_repo_setting("r1", NAME, "who", Some(json!("security-reviewer")));
    assert_eq!(who(Some("r1")).await, "security-reviewer");
    assert_eq!(who(Some("r2")).await, "docs-reviewer");
}

#[tokio::test]
async fn json_and_library_replacements_work() {
    for (expression, expected) in [
        (
            r#"host.json_encode(host.json_decode('{"a":[1,"b",null]}'))"#,
            r#"{"a":[1,"b",null]}"#,
        ),
        ("table.concat(('a,b'):split(','), '|')", "a|b"),
        ("table.concat(('a b'):split(' '), '|')", "a|b"),
        ("(('a-b'):gsub('%-', '+', 1))", "a+b"),
        ("('a.b'):find('.', 1, true)", "2"),
        ("('key=v'):match('(%w+)=')", "key"),
        (
            "(function() local t = {3,1,2} table.sort(t) return table.concat(t) end)()",
            "123",
        ),
        (
            "(function() local t = {3,1,2} table.sort(t, function(a, b) return a > b end) return table.concat(t) end)()",
            "321",
        ),
        (
            "select(2, pcall(table.sort, {2, 1}, 7)):match('function expected') or 'none'",
            "function expected",
        ),
        (
            "(function() local a, b = {}, {} return table.find({a, b, a}, b) .. table.find({a, b, a}, a, 2) end)()",
            "23",
        ),
        (
            "tostring(table.find({ {} }, {})) .. table.find({'x', 'y'}, 'y')",
            "nil2",
        ),
        (
            "(function() local m = { __eq = function() return true end } return table.find({ setmetatable({}, m) }, setmetatable({}, m)) end)()",
            "1",
        ),
        ("tostring(pcall(table.find, { {} }, {}, 0))", "false"),
        (
            "(function() host.log('info', 'hello') return 'ok' end)()",
            "ok",
        ),
    ] {
        assert_eq!(eval(expression).await, expected, "{expression}");
    }
}

#[tokio::test]
async fn json_encode_writes_lists_objects_and_plain_values() {
    for (value, expected) in [
        ("{}", "{}"),
        ("host.json_decode('[]')", "[]"),
        (
            "{ list = { 1, 2.5, 'x', true, {} } }",
            r#"{"list":[1,2.5,"x",true,{}]}"#,
        ),
        // As before: the first item makes a list, and other keys are left out.
        ("{ 1, 2, extra = 3 }", "[1,2]"),
        ("{ 1, nil, 3 }", "[1]"),
    ] {
        assert_eq!(eval(&format!("host.json_encode({value})")).await, expected);
    }
    for value in [
        "{ [5] = 1 }",
        "{ [true] = 1 }",
        "'\\255'",
        "{ ['\\255'] = 1 }",
    ] {
        let expression = format!("tostring(pcall(host.json_encode, {value}))");
        assert_eq!(eval(&expression).await, "false", "{value}");
    }
}

// --- The bundled example ---------------------------------------------------

fn bundled() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    assert!(seed::seed_bundled_plugins(dir.path()).is_empty());
    Fixture {
        registry: PluginRegistry::discover(dir.path()),
        _dir: dir,
    }
}

async fn route(f: &Fixture, files: Vec<ChangedFile>) -> Result<AgentsAnswer, DecisionError> {
    f.registry
        .decide_agents_within("review-router", question(files), &known(), None, PATIENT)
        .await
}

#[tokio::test]
async fn review_router_sends_each_kind_of_diff_to_different_bots() {
    let f = bundled();
    let docs = ["docs-reviewer"].as_slice();
    let ordinary = ["reviewer"].as_slice();
    let risky = ["reviewer", "security-reviewer"].as_slice();
    let renamed_from = |from: &str, to: &str| ChangedFile {
        status: ChangeStatus::Renamed,
        previous_path: Some(from.into()),
        ..file(to, 0)
    };
    let uncounted = |path: &str| ChangedFile {
        lines_added: None,
        lines_removed: None,
        ..file(path, 0)
    };
    for (files, expected) in [
        (vec![uncounted("src/list.rs")], risky),
        (vec![file("README.md", 1), uncounted("docs/a.md")], risky),
        (vec![file("README.md", 900), file("docs/auth.mdx", 4)], docs),
        (
            vec![file("src/list.rs", 20), file("README.md", 5)],
            ordinary,
        ),
        (vec![file("src/author.rs", 20)], ordinary),
        (vec![file("src/list.rs", 499)], ordinary),
        (vec![file("src/list.rs", 500)], risky),
        (
            vec![file("README.md", 1), file("src/auth/login.rs", 2)],
            risky,
        ),
        (vec![file("src/authToken.ts", 2)], risky),
        (vec![file("src/migrations/001.sql", 2)], risky),
        (vec![renamed_from("src/list.rs", "list.md")], ordinary),
        (vec![renamed_from("src/secrets.rs", "src/list.rs")], risky),
    ] {
        let answer = route(&f, files.clone()).await.unwrap();
        assert_eq!(answer.bots, expected, "{files:?}: {}", answer.reason);
    }
}

/// Git lists paths of up to 4,096 bytes on Linux.
#[tokio::test]
async fn review_router_shortens_a_long_path_in_its_reason() {
    let f = bundled();
    let long = |lead: usize, c: &str, end: &str| {
        let lead = "x".repeat(lead);
        format!("{lead}{}/{end}", c.repeat((4_000 - lead.len()) / c.len()))
    };
    for c in ["y", "é", "あ", "🔒"] {
        // Each offset puts the cut at another byte of a character.
        for lead in 0..4 {
            let risky = file(&long(lead, c, "authentication.rs"), 1);
            let uncounted = ChangedFile {
                lines_added: None,
                lines_removed: None,
                ..file(&long(lead, c, "list.rs"), 0)
            };
            for (file, end) in [(risky, "authentication.rs"), (uncounted, "list.rs")] {
                let reason = route(&f, vec![file]).await.unwrap().reason;
                assert!(reason.len() < 600, "{}", reason.len());
                assert!(reason.contains(&format!("{c}/{end}")), "{reason}");
                assert!(reason.contains('…'), "{reason}");
            }
        }
    }
    // One that fits is shown whole.
    let path = format!("{}/auth.rs", "é".repeat(196));
    let reason = route(&f, vec![file(&path, 1)]).await.unwrap().reason;
    assert!(reason.contains(&format!(" {path} ")), "{reason}");
}

/// A name in the plugin's default settings that no bot has would stop every run
/// that uses it.
#[test]
fn every_bot_review_router_names_by_default_is_built_in() {
    let f = bundled();
    let manifest = &f.registry.plugins["review-router"].manifest;
    let manifest = serde_json::to_value(manifest).unwrap();
    let builtin: BTreeSet<String> = crate::bots::builtin::builtin_bots()
        .into_iter()
        .map(|bot| bot.handle)
        .collect();
    let mut named = 0;
    for setting in manifest["settings"].as_array().unwrap() {
        if !setting["key"].as_str().unwrap().ends_with("_bots") {
            continue;
        }
        for handle in setting["default"].as_str().unwrap().split(',') {
            named += 1;
            let handle = handle.trim();
            assert!(builtin.contains(handle), "{handle:?} is no built-in bot");
        }
    }
    assert!(named >= 3, "the settings were renamed");
}

#[tokio::test]
async fn review_router_uses_its_settings_and_has_no_fallback() {
    let f = bundled();
    let set = |value: &str| {
        f.registry
            .set_setting("review-router", "docs_bots", Some(json!(value)))
    };
    let docs = || vec![file("README.md", 1)];

    set(" @reviewer , security-reviewer,");
    let answer = route(&f, docs()).await.unwrap();
    assert_eq!(answer.bots, ["reviewer", "security-reviewer"]);
    set("");
    assert_eq!(route(&f, docs()).await, Err(DecisionError::EmptyAnswer));
    set("ghost");
    assert_eq!(
        route(&f, docs()).await,
        Err(DecisionError::UnknownBot("ghost".into()))
    );
    let result = route(&f, vec![]).await;
    assert!(
        matches!(result, Err(DecisionError::Script(_))),
        "{result:?}"
    );
}
