//! Decision plugins: Lua that answers a question and can do nothing else.
//!
//! The first question is [`PluginRegistry::decide_agents`]: given a diff and a
//! task, which bots should a step run, and why? The plugin implements it as
//! `M.agents(args)` and returns `{ use = { "reviewer" }, reason = "..." }`.
//!
//! These plugins do not share the VM in [`super::host_api`]. Theirs is built
//! from allowlists, so a function added to Luau, mlua or the full host stays
//! out until someone adds it here:
//!
//! - **Reach:** `host` has `json_decode`, `json_encode`, `config` and `log`.
//!   No `os`, `io`, `require`, `package`, `debug`, `loadstring`, and
//!   `init.lua` must be source, not bytecode.
//! - **Time:** the whole decision has [`DECISION_TIMEOUT`]. It runs on a
//!   blocking thread, so a busy script never holds up the async runtime. The
//!   VM checks the deadline before every instruction, but cannot stop inside
//!   one instruction or library call. The size limits below bound those. The
//!   caller always gets [`DecisionError::Timeout`] on time, at most
//!   [`THREAD_GRACE`] late, while the worker may overrun by the length of one
//!   such step: the worst found took 0.3 s, in a debug build.
//! - **Memory:** [`MEMORY_LIMIT`] per VM.
//! - **Repeatability:** no random numbers, clock or memory addresses. One
//!   source of chance cannot be removed: the order of a table keyed by other
//!   tables or functions. The question is therefore asked twice, in two VMs,
//!   and answers that differ are refused. That usually catches an answer that
//!   depends on such an order, not always: both runs can agree by luck.
//!
//! Every failure is a [`DecisionError`]. There is no fallback answer: what to
//! do without one is up to the caller.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use mlua::{ChunkMode, Function, Lua, LuaOptions, LuaSerdeExt, StdLib, Table, Value, VmState, ffi};
use serde::Serialize;
use tokio::io::AsyncReadExt;

use super::host_api::WorkspaceInfo;
use super::manifest::PluginKind;
use super::{LoadedPlugin, PluginRegistry};
use crate::model::diff::{DiffFile, FileStatus};

/// Time for one decision, both runs included. Not a plugin setting: a step
/// waits for this.
pub const DECISION_TIMEOUT: Duration = Duration::from_secs(2);
/// Extra wait for the worker thread before the caller gives up on it.
const THREAD_GRACE: Duration = Duration::from_secs(1);
/// Lua heap limit for one VM.
/// The largest JSON text that `json_decode` accepts takes up to 4 MB as tables,
/// and 10,000 changed files take 6 MB. The rest is room to work.
const MEMORY_LIMIT: usize = 16 * 1024 * 1024;
/// Largest `init.lua` that is read.
const MAX_SCRIPT_BYTES: u64 = 64 * 1024;

/// Most bots one answer may name.
pub const MAX_BOTS: usize = 32;
/// Longest bot handle in an answer, in bytes.
pub const MAX_HANDLE_BYTES: usize = 128;
/// Longest reason in an answer, in bytes.
pub const MAX_REASON_BYTES: usize = 2_000;

/// `#text * #pattern` allowed in one string search.
const MAX_SEARCH: usize = 16 * 1024 * 1024;
const MAX_JSON_BYTES: usize = 128 * 1024;
const MAX_JSON_VALUES: usize = 50_000;
const MAX_JSON_DEPTH: usize = 64;
const MAX_LOG_LINES: u32 = 100;
const MAX_MESSAGE_BYTES: usize = 2_000;

const AGENTS_QUESTION: &str = "agents";
const PRELUDE: &str = include_str!("decision_prelude.luau");

const GLOBALS: &[&str] = &[
    "assert",
    "bit32",
    "error",
    "getmetatable",
    "ipairs",
    "math",
    "next",
    "pairs",
    "pcall",
    "rawequal",
    "rawget",
    "rawlen",
    "rawset",
    "select",
    "setmetatable",
    "string",
    "table",
    "tonumber",
    "tostring",
    "type",
    "typeof",
    "unpack",
    "utf8",
    "xpcall",
];

/// Allowed functions per library. Missing on purpose: `math.random` and
/// `math.randomseed`, and `table.move`, `table.foreach` and `table.foreachi`,
/// which can loop over billions of empty slots without leaving C.
const LIBRARIES: &[(&str, &[&str])] = &[
    (
        "bit32",
        &[
            "arshift", "band", "bnot", "bor", "btest", "bxor", "byteswap", "countlz", "countrz",
            "extract", "lrotate", "lshift", "replace", "rrotate", "rshift",
        ],
    ),
    (
        "math",
        &[
            "abs", "acos", "asin", "atan", "atan2", "ceil", "clamp", "cos", "cosh", "deg", "exp",
            "floor", "fmod", "frexp", "huge", "ldexp", "lerp", "log", "log10", "map", "max", "min",
            "modf", "noise", "pi", "pow", "rad", "round", "sign", "sin", "sinh", "sqrt", "tan",
            "tanh",
        ],
    ),
    (
        "string",
        &[
            "byte", "char", "find", "format", "gmatch", "gsub", "len", "lower", "match", "pack",
            "packsize", "rep", "reverse", "split", "sub", "unpack", "upper",
        ],
    ),
    (
        "table",
        &[
            "clear", "clone", "concat", "create", "find", "freeze", "insert", "isfrozen", "maxn",
            "pack", "remove", "sort", "unpack",
        ],
    ),
    (
        "utf8",
        &["char", "charpattern", "codepoint", "codes", "len", "offset"],
    ),
];

/// How a file changed, as the plugin sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl ChangeStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
            Self::Renamed => "renamed",
        }
    }
}

/// One entry of `args.files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangedFile {
    pub path: String,
    pub status: ChangeStatus,
    /// Set for renames; `nil` in Lua otherwise.
    pub previous_path: Option<String>,
    /// `nil` in Lua when there are no lines to count: binary content, a very
    /// long line (minified and many generated files), lone carriage returns, a
    /// submodule, a file git stores in another form (LFS, another encoding). It
    /// can hold any amount of code, so a plugin must not read it as zero.
    pub lines_added: Option<u32>,
    /// See [`Self::lines_added`].
    pub lines_removed: Option<u32>,
}

impl From<&DiffFile> for ChangedFile {
    fn from(file: &DiffFile) -> Self {
        let (status, previous_path) = match &file.status {
            FileStatus::Added => (ChangeStatus::Added, None),
            FileStatus::Modified => (ChangeStatus::Modified, None),
            FileStatus::Deleted => (ChangeStatus::Deleted, None),
            FileStatus::Renamed { from } => (ChangeStatus::Renamed, Some(from.clone())),
        };
        Self {
            path: file.path.clone(),
            status,
            previous_path,
            lines_added: file.additions,
            lines_removed: file.deletions,
        }
    }
}

/// `args.task`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DecisionTask {
    pub title: String,
    pub description: String,
}

/// What `M.agents(args)` receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentsQuestion {
    pub files: Vec<ChangedFile>,
    pub task: DecisionTask,
}

/// A checked answer: at least one bot, each known to the caller and named
/// once, in the plugin's order, with a reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentsAnswer {
    pub bots: Vec<String>,
    pub reason: String,
}

/// Why there is no answer. The caller has to decide what happens next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionError {
    PluginNotFound(String),
    PluginDisabled(String),
    /// The plugin exists but is of another kind.
    NotADecisionPlugin(String),
    /// The manifest breaks the rules for decision plugins.
    InvalidManifest(String),
    /// The plugin does not answer this question.
    QuestionNotSupported(String),
    /// `init.lua` could not be read, compiled or run.
    Load(String),
    /// The plugin raised an error while answering.
    Script(String),
    Timeout,
    OutOfMemory,
    /// The answer does not have the agreed shape.
    MalformedAnswer(String),
    AnswerTooLarge(String),
    /// The answer names no bots.
    EmptyAnswer,
    /// The answer names a bot the caller does not know.
    UnknownBot(String),
    /// The same question got two different answers.
    UnstableAnswer,
}

impl fmt::Display for DecisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PluginNotFound(name) => write!(f, "Plugin '{name}' not found"),
            Self::PluginDisabled(name) => write!(f, "Plugin '{name}' is disabled"),
            Self::NotADecisionPlugin(name) => write!(f, "Plugin '{name}' is not a decision plugin"),
            Self::InvalidManifest(msg) => write!(f, "Plugin manifest refused: {msg}"),
            Self::QuestionNotSupported(question) => {
                write!(f, "The plugin does not answer '{question}'")
            }
            Self::Load(msg) => write!(f, "Failed to load the decision plugin: {msg}"),
            Self::Script(msg) => write!(f, "The decision plugin failed: {msg}"),
            Self::Timeout => write!(f, "The decision plugin took too long"),
            Self::OutOfMemory => write!(f, "The decision plugin used too much memory"),
            Self::MalformedAnswer(msg) => write!(f, "Malformed answer: {msg}"),
            Self::AnswerTooLarge(msg) => write!(f, "The answer is too large: {msg}"),
            Self::EmptyAnswer => write!(f, "The answer names no bots"),
            Self::UnknownBot(handle) => write!(f, "The answer names an unknown bot '{handle}'"),
            Self::UnstableAnswer => {
                write!(f, "The plugin gave two different answers to one question")
            }
        }
    }
}

impl std::error::Error for DecisionError {}

impl PluginRegistry {
    /// Ask a decision plugin which bots a step should run.
    ///
    /// `known_bots` holds the exact handles an answer may name. `repo_id`
    /// selects the repository's setting overrides for `host.config`.
    pub async fn decide_agents(
        &self,
        plugin_name: &str,
        question: AgentsQuestion,
        known_bots: &BTreeSet<String>,
        repo_id: Option<&str>,
    ) -> Result<AgentsAnswer, DecisionError> {
        self.decide_agents_within(plugin_name, question, known_bots, repo_id, DECISION_TIMEOUT)
            .await
    }

    /// Whether the plugin exists, is on and answers this question, as far as
    /// that is known without asking.
    pub fn can_decide_agents(&self, plugin_name: &str) -> Result<(), DecisionError> {
        self.agents_plugin(plugin_name).map(drop)
    }

    fn agents_plugin(&self, plugin_name: &str) -> Result<&LoadedPlugin, DecisionError> {
        let plugin = self
            .plugins
            .get(plugin_name)
            .ok_or_else(|| DecisionError::PluginNotFound(plugin_name.to_string()))?;
        if self.is_disabled(plugin_name) {
            return Err(DecisionError::PluginDisabled(plugin_name.to_string()));
        }
        if plugin.manifest.kind != PluginKind::Decision {
            return Err(DecisionError::NotADecisionPlugin(plugin_name.to_string()));
        }
        plugin
            .manifest
            .validate()
            .map_err(DecisionError::InvalidManifest)?;
        if !plugin
            .manifest
            .operations
            .iter()
            .any(|o| o == AGENTS_QUESTION)
        {
            return Err(DecisionError::QuestionNotSupported(AGENTS_QUESTION.into()));
        }
        Ok(plugin)
    }

    async fn decide_agents_within(
        &self,
        plugin_name: &str,
        question: AgentsQuestion,
        known_bots: &BTreeSet<String>,
        repo_id: Option<&str>,
        limit: Duration,
    ) -> Result<AgentsAnswer, DecisionError> {
        let plugin = self.agents_plugin(plugin_name)?;
        let script = read_script(&plugin.dir.join("init.lua")).await?;
        let config = self.effective_config_for_invocation(
            plugin_name,
            &WorkspaceInfo {
                repo_id: repo_id.map(str::to_owned),
                ..Default::default()
            },
        );
        let run = DecisionRun {
            plugin_name: plugin_name.to_string(),
            script,
            config: Arc::new(config),
            question,
        };

        // If the caller goes away or gives up, the thread still ends by
        // itself: the deadline is enforced inside the VM.
        let worker = tokio::task::spawn_blocking(move || run.ask_twice(limit));
        let answer = match tokio::time::timeout(limit + THREAD_GRACE, worker).await {
            Ok(Ok(result)) => result?,
            Ok(Err(e)) => return Err(DecisionError::Script(format!("worker failed: {e}"))),
            Err(_) => return Err(DecisionError::Timeout),
        };

        match answer.bots.iter().find(|bot| !known_bots.contains(*bot)) {
            Some(unknown) => Err(DecisionError::UnknownBot(unknown.clone())),
            None => Ok(answer),
        }
    }
}

async fn read_script(path: &Path) -> Result<String, DecisionError> {
    let read = async {
        let mut bytes = Vec::new();
        tokio::fs::File::open(path)
            .await?
            .take(MAX_SCRIPT_BYTES + 1)
            .read_to_end(&mut bytes)
            .await?;
        Ok::<_, std::io::Error>(bytes)
    };
    let bytes = read
        .await
        .map_err(|e| DecisionError::Load(format!("cannot read init.lua: {e}")))?;
    if bytes.len() as u64 > MAX_SCRIPT_BYTES {
        return Err(DecisionError::Load(format!(
            "init.lua is larger than {MAX_SCRIPT_BYTES} bytes"
        )));
    }
    String::from_utf8(bytes).map_err(|_| DecisionError::Load("init.lua is not UTF-8 text".into()))
}

struct DecisionRun {
    plugin_name: String,
    script: String,
    config: Arc<HashMap<String, serde_json::Value>>,
    question: AgentsQuestion,
}

impl DecisionRun {
    /// Ask in two VMs that are alive together, so their addresses differ, and
    /// refuse answers that disagree.
    fn ask_twice(&self, limit: Duration) -> Result<AgentsAnswer, DecisionError> {
        let deadline = Deadline::after(limit);
        let first_vm = self.vm(true, deadline)?;
        let first = self.ask(&first_vm, deadline)?;
        let second_vm = self.vm(false, deadline)?;
        if self.ask(&second_vm, deadline)? != first {
            return Err(DecisionError::UnstableAnswer);
        }
        Ok(first)
    }

    fn vm(&self, log: bool, deadline: Deadline) -> Result<Lua, DecisionError> {
        create_decision_vm(&self.plugin_name, self.config.clone(), log, deadline)
            .map_err(|e| failure(&e, deadline, DecisionError::Load))
    }

    fn ask(&self, lua: &Lua, deadline: Deadline) -> Result<AgentsAnswer, DecisionError> {
        let module: Value = lua
            .load(&self.script)
            .set_name(format!("=plugins/{}/init.lua", self.plugin_name))
            // Bytecode is not verified by the VM and could break out of it.
            .set_mode(ChunkMode::Text)
            .eval()
            .map_err(|e| failure(&e, deadline, DecisionError::Load))?;
        let Value::Table(module) = module else {
            return Err(DecisionError::Load("init.lua must return a table".into()));
        };
        let Ok(Value::Function(agents)) = module.raw_get::<Value>(AGENTS_QUESTION) else {
            return Err(DecisionError::QuestionNotSupported(AGENTS_QUESTION.into()));
        };

        let args = question_to_lua(lua, &self.question)
            .map_err(|e| failure(&e, deadline, DecisionError::Script))?;
        let answer: Value = agents
            .call(args)
            .map_err(|e| failure(&e, deadline, DecisionError::Script))?;
        // A script can catch the deadline error with `pcall`, but not return
        // past it: the VM runs the interrupt on every return too.
        parse_answer(&answer)
    }
}

/// Shared by both runs.
#[derive(Clone, Copy)]
struct Deadline(Instant);

impl Deadline {
    fn after(limit: Duration) -> Self {
        Self(Instant::now() + limit)
    }

    fn passed(self) -> bool {
        Instant::now() >= self.0
    }
}

fn failure(
    error: &mlua::Error,
    deadline: Deadline,
    otherwise: fn(String) -> DecisionError,
) -> DecisionError {
    if deadline.passed() {
        DecisionError::Timeout
    } else if is_memory_error(error) {
        DecisionError::OutOfMemory
    } else {
        otherwise(shorten(&error.to_string()).to_string())
    }
}

fn is_memory_error(error: &mlua::Error) -> bool {
    match error {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. } | mlua::Error::WithContext { cause, .. } => {
            is_memory_error(cause)
        }
        _ => false,
    }
}

fn shorten(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_MESSAGE_BYTES)]
}

fn create_decision_vm(
    plugin_name: &str,
    config: Arc<HashMap<String, serde_json::Value>>,
    log: bool,
    deadline: Deadline,
) -> mlua::Result<Lua> {
    let libraries = StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::BIT | StdLib::MATH;
    let lua = Lua::new_with(libraries, LuaOptions::default())?;
    lua.set_memory_limit(MEMORY_LIMIT)?;
    // Collect once the heap has grown by 20%. The default is 100%, and a heap
    // that runs into the limit fails without collecting first.
    lua.gc_inc(120, 800, 0);
    lua.set_interrupt(move |_| {
        if deadline.passed() {
            Err(mlua::Error::runtime("the decision took too long"))
        } else {
            Ok(VmState::Continue)
        }
    });

    let globals = lua.globals();
    // Libraries are trimmed in place: `("x"):find()` goes through the string
    // metatable, which points at the original table.
    for (name, allowed) in LIBRARIES {
        keep_only(&globals.raw_get(*name)?, allowed)?;
    }
    keep_only(&globals, GLOBALS)?;
    globals.raw_set(
        "host",
        create_host(&lua, plugin_name, config, log, deadline)?,
    )?;
    let describe = lua.create_function(describe)?;
    lua.load(PRELUDE)
        .set_name("=decision_prelude")
        .call::<()>((&globals, describe, MAX_SEARCH))?;
    interrupt_every_instruction(&lua)?;
    Ok(lua)
}

/// By itself, Luau runs the interrupt on calls, returns and loops only. A long
/// row of plain operators on huge strings would then run for minutes: `-text`
/// parses all of `text` as a number.
fn interrupt_every_instruction(lua: &Lua) -> mlua::Result<()> {
    unsafe extern "C-unwind" fn step(state: *mut ffi::lua_State, _: *mut ffi::lua_Debug) {
        // SAFETY: Luau passes the running state. The interrupt is the one mlua
        // installed, called as the VM calls it: -1 means "not from the
        // garbage collector". Luau allows this hook to raise an error.
        unsafe {
            if let Some(interrupt) = (*ffi::lua_callbacks(state)).interrupt {
                interrupt(state, -1);
            }
        }
    }
    // mlua 0.10.5 does not use `debugstep`. A version that does would lose its
    // own hook here, so that is an error.
    let mut taken = false;
    // SAFETY: this only reads and sets fields of a live state, and leaves its
    // stack as it was.
    unsafe {
        lua.exec_raw::<()>((), |state| {
            let callbacks = ffi::lua_callbacks(state);
            taken = (*callbacks).debugstep.is_some();
            if !taken {
                (*callbacks).debugstep = Some(step);
                ffi::lua_singlestep(state, 1);
            }
        })?;
    }
    if taken {
        return Err(mlua::Error::runtime(
            "the time limit cannot be enforced: the Lua step hook is already in use",
        ));
    }
    Ok(())
}

fn keep_only(table: &Table, allowed: &[&str]) -> mlua::Result<()> {
    let mut extra = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, _) = pair?;
        let keep = match &key {
            Value::String(name) => name.to_str().is_ok_and(|name| allowed.contains(&&*name)),
            _ => false,
        };
        if !keep {
            extra.push(key);
        }
    }
    for key in extra {
        table.raw_set(key, Value::Nil)?;
    }
    Ok(())
}

/// For the prelude's `tostring`: the real `__tostring` of a table (Lua code
/// only sees what `__metatable` shows), or the text of a caught Rust error.
fn describe(_: &Lua, value: Value) -> mlua::Result<(Value, Option<String>)> {
    Ok(match value {
        Value::Table(table) => match table.metatable() {
            Some(meta) => (meta.raw_get("__tostring")?, None),
            None => (Value::Nil, None),
        },
        Value::Error(error) => (Value::Nil, Some(shorten(&error.to_string()).to_string())),
        _ => (Value::Nil, None),
    })
}

/// The whole host API of a decision plugin. Anything added here must keep it
/// unable to act or to observe the machine; see `src/plugin_runtime/AGENTS.md`.
fn create_host(
    lua: &Lua,
    plugin_name: &str,
    config: Arc<HashMap<String, serde_json::Value>>,
    log: bool,
    deadline: Deadline,
) -> mlua::Result<Table> {
    let host = lua.create_table()?;
    host.raw_set("json_decode", lua.create_function(json_decode)?)?;
    host.raw_set(
        "json_encode",
        lua.create_function(move |lua, value| json_encode(lua, value, deadline))?,
    )?;
    host.raw_set(
        "config",
        lua.create_function(move |lua, key: String| match config.get(&key) {
            Some(value) => lua.to_value(value),
            None => Ok(Value::Nil),
        })?,
    )?;
    host.raw_set("log", create_log(lua, plugin_name, log)?)?;
    Ok(host)
}

fn json_decode(lua: &Lua, text: String) -> mlua::Result<Value> {
    if text.len() > MAX_JSON_BYTES {
        return Err(mlua::Error::runtime("json_decode: the text is too large"));
    }
    let value: serde_json::Value = serde_json::from_str(&text).map_err(mlua::Error::external)?;
    lua.to_value(&value)
}

fn json_encode(lua: &Lua, value: Value, deadline: Deadline) -> mlua::Result<String> {
    let mut budget = JsonBudget {
        lua,
        deadline,
        values: MAX_JSON_VALUES,
        bytes: MAX_JSON_BYTES,
    };
    let json = budget.convert(value, MAX_JSON_DEPTH)?;
    serde_json::to_string(&json).map_err(mlua::Error::external)
}

/// Converts for `json_encode` in one bounded walk: the result is outside the
/// Lua memory limit, and the walk recurses on the native stack. A table reached
/// twice is paid for twice, as it is written twice.
///
/// Empty slots cost time and are not counted: `table.create(9e5)` is one value,
/// and passing over its slots takes about a millisecond. So the deadline is
/// checked for each table.
struct JsonBudget<'a> {
    lua: &'a Lua,
    deadline: Deadline,
    values: usize,
    bytes: usize,
}

impl JsonBudget<'_> {
    /// What `lua.from_value` gives. A table is a list when it has a first item,
    /// or came from an empty JSON list, and a list ends at its first hole.
    fn convert(&mut self, value: Value, depth: usize) -> mlua::Result<serde_json::Value> {
        self.spend(&value)?;
        let Value::Table(table) = value else {
            return self.lua.from_value(value);
        };
        if self.deadline.passed() {
            return Err(mlua::Error::runtime("the decision took too long"));
        }
        let depth = depth.checked_sub(1).ok_or_else(too_large)?;
        let length = table.raw_len();
        if length > 0 || table.metatable() == Some(self.lua.array_metatable()) {
            let mut list = Vec::new();
            for index in 1..=length {
                let item: Value = table.raw_get(index)?;
                if item.is_nil() {
                    break;
                }
                list.push(self.convert(item, depth)?);
            }
            return Ok(list.into());
        }
        let mut map = serde_json::Map::new();
        for pair in table.pairs::<Value, Value>() {
            let (key, item) = pair?;
            self.spend(&key)?;
            let Value::String(key) = key else {
                return Err(mlua::Error::runtime(
                    "json_encode: the keys of a table that is no list must be strings",
                ));
            };
            let key = key.to_str()?.to_string();
            map.insert(key, self.convert(item, depth)?);
        }
        Ok(map.into())
    }

    fn spend(&mut self, value: &Value) -> mlua::Result<()> {
        self.values = self.values.checked_sub(1).ok_or_else(too_large)?;
        if let Value::String(text) = value {
            let length = text.as_bytes().len();
            self.bytes = self.bytes.checked_sub(length).ok_or_else(too_large)?;
        }
        Ok(())
    }
}

fn too_large() -> mlua::Error {
    mlua::Error::runtime("json_encode: the value is too large")
}

fn create_log(lua: &Lua, plugin_name: &str, enabled: bool) -> mlua::Result<Function> {
    let plugin = plugin_name.to_string();
    let lines = AtomicU32::new(0);
    lua.create_function(move |_, (level, message): (String, String)| {
        if !enabled || lines.fetch_add(1, Ordering::Relaxed) >= MAX_LOG_LINES {
            return Ok(());
        }
        let message = shorten(&message);
        match level.to_ascii_lowercase().as_str() {
            "error" => tracing::error!(target: "claudette::plugin", %plugin, "{message}"),
            "warn" | "warning" => tracing::warn!(target: "claudette::plugin", %plugin, "{message}"),
            "debug" => tracing::debug!(target: "claudette::plugin", %plugin, "{message}"),
            "trace" => tracing::trace!(target: "claudette::plugin", %plugin, "{message}"),
            _ => tracing::info!(target: "claudette::plugin", %plugin, "{message}"),
        }
        Ok(())
    })
}

/// Built by hand so a missing value is `nil`. Serde would turn it into a
/// `null` userdata, which is true in Lua.
fn question_to_lua(lua: &Lua, question: &AgentsQuestion) -> mlua::Result<Table> {
    let files = lua.create_table_with_capacity(question.files.len(), 0)?;
    for file in &question.files {
        let entry = lua.create_table()?;
        entry.raw_set("path", file.path.as_str())?;
        entry.raw_set("status", file.status.as_str())?;
        entry.raw_set("previous_path", file.previous_path.as_deref())?;
        entry.raw_set("lines_added", file.lines_added)?;
        entry.raw_set("lines_removed", file.lines_removed)?;
        files.raw_push(entry)?;
    }
    let task = lua.create_table()?;
    task.raw_set("title", question.task.title.as_str())?;
    task.raw_set("description", question.task.description.as_str())?;

    let args = lua.create_table()?;
    args.raw_set("files", files)?;
    args.raw_set("task", task)?;
    Ok(args)
}

/// Read the answer with raw access only, so no metamethod runs.
fn parse_answer(answer: &Value) -> Result<AgentsAnswer, DecisionError> {
    let malformed = |msg: &str| DecisionError::MalformedAnswer(msg.to_string());
    let Value::Table(answer) = answer else {
        return Err(malformed("expected a table with 'use' and 'reason'"));
    };
    for pair in answer.pairs::<Value, Value>() {
        let (key, _) = pair.map_err(|e| malformed(&e.to_string()))?;
        let known = matches!(&key, Value::String(k) if *k == "use" || *k == "reason");
        if !known {
            return Err(malformed("only 'use' and 'reason' are allowed"));
        }
    }

    let Ok(Value::Table(list)) = answer.raw_get::<Value>("use") else {
        return Err(malformed("'use' must be a list of bot handles"));
    };
    let bots = parse_bots(&list)?;

    let Ok(Value::String(reason)) = answer.raw_get::<Value>("reason") else {
        return Err(malformed("'reason' must be a string"));
    };
    let reason = checked_text(&reason, "reason", MAX_REASON_BYTES)?;
    Ok(AgentsAnswer { bots, reason })
}

fn parse_bots(list: &Table) -> Result<Vec<String>, DecisionError> {
    let malformed = |msg: &str| DecisionError::MalformedAnswer(msg.to_string());
    let mut entries = 0;
    for pair in list.pairs::<Value, Value>() {
        pair.map_err(|e| malformed(&e.to_string()))?;
        entries += 1;
        if entries > MAX_BOTS {
            return Err(DecisionError::AnswerTooLarge(format!(
                "more than {MAX_BOTS} bots"
            )));
        }
    }
    if entries == 0 {
        return Err(DecisionError::EmptyAnswer);
    }

    let mut bots = Vec::with_capacity(entries);
    let mut seen = HashSet::new();
    // With a gap or a named key, one of `1..=entries` is missing.
    for index in 1..=entries {
        let Ok(Value::String(handle)) = list.raw_get::<Value>(index) else {
            return Err(malformed("'use' must be a list of strings without gaps"));
        };
        let handle = checked_text(&handle, "bot handle", MAX_HANDLE_BYTES)?;
        if !seen.insert(handle.clone()) {
            return Err(malformed(&format!("'use' names '{handle}' twice")));
        }
        bots.push(handle);
    }
    Ok(bots)
}

fn checked_text(text: &mlua::String, what: &str, max: usize) -> Result<String, DecisionError> {
    if text.as_bytes().len() > max {
        return Err(DecisionError::AnswerTooLarge(format!(
            "the {what} is longer than {max} bytes"
        )));
    }
    match text.to_str() {
        Ok(text) if !text.trim().is_empty() => Ok(text.to_string()),
        Ok(_) => Err(DecisionError::MalformedAnswer(format!(
            "the {what} is blank"
        ))),
        Err(_) => Err(DecisionError::MalformedAnswer(format!(
            "the {what} is not UTF-8"
        ))),
    }
}

#[cfg(test)]
#[path = "decision_tests.rs"]
mod tests;
