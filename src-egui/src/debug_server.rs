//! Opt-in automation driver: a localhost TCP server speaking JSON lines,
//! for automated UAT and debugging.
//!
//! **Disabled by default.** It only starts when `--debug-port <PORT>` or
//! `CLAUDETTE_EGUI_DEBUG_PORT=<PORT>` is set, and binds `127.0.0.1` only,
//! so release builds stay silent in normal use. It
//! executes no code: every command is a fixed verb.
//!
//! Protocol: one request per line, `{"id": 1, "cmd": "state", "params": {}}`;
//! one reply per line, `{"id": 1, "ok": true, "result": …}` or
//! `{"id": 1, "ok": false, "error": "…"}`.
//!
//! A connection thread parses the line and hands it to the UI thread
//! (waking it with `request_repaint`). Commands run inside `App::ui`;
//! mutating ones reply only after the frames that show the change have
//! been painted, so a screenshot taken after the reply is accurate.
//!
//! eframe skips `App::ui` while the window is fully occluded. Commands then
//! run in `App::logic`, where nothing is painted: what only happens while
//! drawing (layout, pane sizes, screenshots) needs a visible window. `ping`
//! and `window` are answered on the connection thread: `window` raises,
//! sizes and moves the window through viewport commands, which eframe still
//! applies in its logic-only passes. Drivers that capture call it first.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use claudette::model::{ChatMessage, ChatRole};
use serde_json::{Value, json};

use crate::state::{Action, AppState, Pane, RightTab, Transcript, View};
use crate::terminal::TermAction;

/// Set while the server runs; gates the transcript scroll hooks.
static ENABLED: AtomicBool = AtomicBool::new(false);
const PENDING_TIMEOUT: Duration = Duration::from_secs(30);
/// Cap each JSON-lines request so a rogue local client cannot OOM the process.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// The automation server exists in this build (debug, or `debug-server`).
const COMPILED_IN: bool = cfg!(any(debug_assertions, feature = "debug-server"));

/// Cap simultaneous debug-server client threads.
const MAX_CONNECTIONS: usize = 16;

// ---------------------------------------------------------------------------
// Transcript scroll hooks (no-ops unless enabled)
// ---------------------------------------------------------------------------

fn scroll_id(cs: &str) -> egui::Id {
    egui::Id::unique(("debug-bench-scroll", cs))
}

fn metrics_id(cs: &str) -> egui::Id {
    egui::Id::unique(("debug-bench-metrics", cs))
}

fn viewport_id(cs: &str) -> egui::Id {
    egui::Id::unique(("debug-bench-viewport", cs))
}

/// A scroll offset the driver wants applied to transcript `cs` this frame.
pub fn take_scroll_request(ctx: &egui::Context, cs: &str) -> Option<f32> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    ctx.data_mut(|d| d.remove_temp::<f32>(scroll_id(cs)))
}

/// The transcript's current offset, maximum offset and on-screen viewport.
pub fn store_scroll_metrics(
    ctx: &egui::Context,
    cs: &str,
    offset: f32,
    max: f32,
    viewport: egui::Rect,
) {
    if ENABLED.load(Ordering::Relaxed) {
        ctx.data_mut(|d| {
            d.insert_temp(metrics_id(cs), (offset, max.max(0.0)));
            d.insert_temp(viewport_id(cs), viewport);
        });
    }
}

// ---------------------------------------------------------------------------
// Startup telemetry
// ---------------------------------------------------------------------------

/// Milliseconds since process start, measured from the OS-reported start
/// time (so dyld / loader time counts, like `ri_proc_start_abstime`).
#[derive(Debug, Default, Clone, Copy)]
pub struct Startup {
    pub first_paint_ms: Option<f64>,
    pub initial_data_loaded_ms: Option<f64>,
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn process_start_ms(fallback: Instant) -> f64 {
    claudette::process_tree::start_time_ms(std::process::id())
        .map(|ms| ms as f64)
        .unwrap_or_else(|| now_ms() - fallback.elapsed().as_secs_f64() * 1000.0)
}

// ---------------------------------------------------------------------------
// Wire format
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: Value,
    pub cmd: String,
    pub params: Value,
}

pub fn parse_request(line: &str) -> Result<Request, (Value, String)> {
    let v: Value =
        serde_json::from_str(line).map_err(|e| (Value::Null, format!("bad JSON: {e}")))?;
    let id = v.get("id").cloned().unwrap_or(Value::Null);
    let cmd = v
        .get("cmd")
        .and_then(Value::as_str)
        .ok_or_else(|| (id.clone(), "missing \"cmd\"".to_string()))?
        .to_string();
    let params = v.get("params").cloned().unwrap_or_else(|| json!({}));
    Ok(Request { id, cmd, params })
}

pub fn reply_line(id: &Value, result: Result<Value, String>) -> String {
    match result {
        Ok(r) => json!({"id": id, "ok": true, "result": r}),
        Err(e) => json!({"id": id, "ok": false, "error": e}),
    }
    .to_string()
}

/// A request plus the channel its reply goes back on.
struct Envelope {
    req: Request,
    /// Data the connection thread loaded (keeps DB reads off the UI thread).
    preload: Option<Vec<ChatMessage>>,
    reply: Sender<Result<Value, String>>,
}

// ---------------------------------------------------------------------------
// Server (IO threads)
// ---------------------------------------------------------------------------

/// Resolve the port from `--debug-port` or `CLAUDETTE_EGUI_DEBUG_PORT`.
/// Disabled in release builds unless compiled with `--features debug-server`.
pub fn configured_port(flag: Option<u16>) -> Option<u16> {
    #[cfg(not(any(debug_assertions, feature = "debug-server")))]
    {
        if flag.is_some()
            || std::env::var("CLAUDETTE_EGUI_DEBUG_PORT")
                .ok()
                .is_some_and(|v| !v.trim().is_empty())
        {
            tracing::warn!(
                target: "claudette::egui",
                "debug automation server is disabled in release builds; rebuild with --features debug-server"
            );
        }
        None
    }
    #[cfg(any(debug_assertions, feature = "debug-server"))]
    {
        flag.or_else(|| {
            std::env::var("CLAUDETTE_EGUI_DEBUG_PORT")
                .ok()
                .and_then(|v| v.trim().parse().ok())
        })
        .filter(|p| *p != 0)
    }
}

fn start_server(
    port: u16,
    ctx: egui::Context,
    db_path: PathBuf,
) -> std::io::Result<Receiver<Envelope>> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let (tx, rx) = channel::<Envelope>();
    let active_conns = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new()
        .name("claudette-debug-accept".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if active_conns.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                    active_conns.fetch_sub(1, Ordering::AcqRel);
                    drop(stream);
                    continue;
                }
                let tx = tx.clone();
                let ctx = ctx.clone();
                let db = db_path.clone();
                let conns = Arc::clone(&active_conns);
                if std::thread::Builder::new()
                    .name("claudette-debug-conn".into())
                    .spawn(move || {
                        struct ConnGuard(Arc<AtomicUsize>);
                        impl Drop for ConnGuard {
                            fn drop(&mut self) {
                                self.0.fetch_sub(1, Ordering::AcqRel);
                            }
                        }
                        let _guard = ConnGuard(conns);
                        serve(stream, tx, ctx, db);
                    })
                    .is_err()
                {
                    active_conns.fetch_sub(1, Ordering::AcqRel);
                }
            }
        })?;
    Ok(rx)
}

fn serve(stream: TcpStream, tx: Sender<Envelope>, ctx: egui::Context, db_path: PathBuf) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(30)));
    let Ok(read) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read);
    let mut out = stream;
    let mut line = String::new();
    loop {
        line.clear();
        let n = match (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_line(&mut line)
        {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        if n > MAX_LINE_BYTES && !line.ends_with('\n') {
            let reply = reply_line(
                &Value::Null,
                Err(format!("request exceeds {MAX_LINE_BYTES}-byte limit")),
            );
            let _ = out
                .write_all(reply.as_bytes())
                .and_then(|_| out.write_all(b"\n"))
                .and_then(|_| out.flush());
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        // Fail closed on the first malformed/non-JSON line so cross-origin
        // HTTP POST smuggling (`POST / HTTP/1.1\r\n...\r\n{...}`) can never
        // reach later lines on the same TCP stream.
        let req = match parse_request(&line) {
            Ok(req) => req,
            Err((id, e)) => {
                let reply = reply_line(&id, Err(e));
                let _ = out
                    .write_all(reply.as_bytes())
                    .and_then(|_| out.write_all(b"\n"))
                    .and_then(|_| out.flush());
                break;
            }
        };
        let reply = match req {
            req if req.cmd == "ping" => reply_line(
                &req.id,
                Ok(
                    json!({"pong": true, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION")}),
                ),
            ),
            req if req.cmd == "window" => reply_line(&req.id, window_command(&ctx, &req.params)),
            req => {
                let preload = (req.cmd == "inject_transcript"
                    && req.params.get("from_db").and_then(Value::as_bool) == Some(true))
                .then(|| load_db_messages(&db_path));
                let wait = req
                    .params
                    .get("duration_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let (rtx, rrx) = channel();
                let id = req.id.clone();
                if tx
                    .send(Envelope {
                        req,
                        preload,
                        reply: rtx,
                    })
                    .is_err()
                {
                    break;
                }
                ctx.request_repaint();
                let timeout =
                    PENDING_TIMEOUT + Duration::from_millis(wait) + Duration::from_secs(5);
                let result = rrx
                    .recv_timeout(timeout)
                    .unwrap_or_else(|_| Err("timed out waiting for the UI thread".into()));
                reply_line(&id, result)
            }
        };
        if out
            .write_all(reply.as_bytes())
            .and_then(|_| out.write_all(b"\n"))
            .and_then(|_| out.flush())
            .is_err()
        {
            break;
        }
    }
}

/// `{"width", "height"}` (inner size), `{"x", "y"}` (outer position) and
/// `"focus"` (default true): raise the window so `App::ui` runs again.
/// Sizes are OS points (what `CGWindowListCopyWindowInfo` reports), not
/// egui points, which the UI zoom (`ui_font_size / 13`) scales.
fn window_command(ctx: &egui::Context, p: &Value) -> Result<Value, String> {
    let zoom = ctx.zoom_factor();
    let num = |k: &str| p.get(k).and_then(Value::as_f64).map(|v| v as f32 / zoom);
    let mut sent = Vec::new();
    if let (Some(w), Some(h)) = (num("width"), num("height")) {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
        sent.push("inner_size");
    }
    if let (Some(x), Some(y)) = (num("x"), num("y")) {
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
        sent.push("outer_position");
    }
    if p.get("focus").and_then(Value::as_bool).unwrap_or(true) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        sent.push("focus");
    }
    ctx.request_repaint();
    let (inner, outer, ppp) = ctx.input(|i| {
        (
            i.viewport().inner_rect,
            i.viewport().outer_rect,
            i.viewport().native_pixels_per_point,
        )
    });
    let rect = |r: Option<egui::Rect>| {
        r.map(|r| {
            json!({"x": r.min.x * zoom, "y": r.min.y * zoom,
                   "width": r.width() * zoom, "height": r.height() * zoom})
        })
    };
    Ok(
        json!({"sent": sent, "inner_rect": rect(inner), "outer_rect": rect(outer),
              "native_pixels_per_point": ppp, "zoom_factor": zoom}),
    )
}

/// Every chat message in the DB.
fn load_db_messages(db_path: &std::path::Path) -> Vec<ChatMessage> {
    let Ok(db) = claudette::db::Database::open(db_path) else {
        return Vec::new();
    };
    let Ok(workspaces) = db.list_workspaces() else {
        return Vec::new();
    };
    let mut all: Vec<ChatMessage> = workspaces
        .iter()
        .filter_map(|w| db.list_chat_messages(&w.id).ok())
        .flatten()
        .collect();
    all.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    all
}

// ---------------------------------------------------------------------------
// UI-thread side
// ---------------------------------------------------------------------------

enum Wait {
    Frames { until: u64 },
    TerminalOpen { workspace_id: String },
    TerminalText { needle: String },
    Bench(Bench),
    Wheel(Box<crate::debug_wheel::WheelBench>),
    Factory(crate::debug_factory::FactoryWait),
    Documents(crate::debug_documents::DocsWait),
    Scheduler(crate::debug_scheduler::SchedWait),
}

struct Pending {
    id: u64,
    wait: Wait,
    started: Instant,
    start_frame: u64,
    /// Build time (ms) of each frame painted while this command waited.
    build_ms: Vec<f64>,
    /// `center_pane_ready` after the first frame that ran the command, so a
    /// driver can tell "content painted in one frame" from a later load.
    ready_first_frame: Option<bool>,
    timeout: Duration,
    reply: Sender<Result<Value, String>>,
}

struct Bench {
    session: String,
    duration: Duration,
    step_px: Option<f32>,
    started: Option<Instant>,
    offset: f32,
    direction: f32,
    last: Option<Instant>,
    intervals: Vec<f64>,
}

/// What the app tells the driver about the frame being drawn.
pub struct FrameInfo<'a> {
    pub theme_id: &'a str,
}

pub struct Automation {
    /// For the factory verbs (`debug_factory`), e.g. `seed_factories`.
    db_path: PathBuf,
    rx: Option<Receiver<Envelope>>,
    pending: Vec<Pending>,
    next_pending: u64,
    frame: u64,
    frame_begin: Option<Instant>,
    last_begin: Option<Instant>,
    pub last_frame_ms: f64,
    pub last_frame_interval_ms: f64,
    recent: VecDeque<f64>,
    launched: Instant,
    process_start_ms: f64,
    pub startup: Startup,
    /// Original transcript of a session the driver replaced.
    injected: Option<(String, Transcript)>,
    /// `frame_log_start` … `frame_log_stop`: frame intervals and build times.
    frame_log: Option<FrameLog>,
    /// `scroll_transcript`: one-shot offset for the next frame.
    scroll_to: Option<(String, f32)>,
    /// Input events to inject next frame (`inject`).
    inject: Vec<egui::Event>,
    /// Files held over the window until told otherwise.
    held_files: Vec<egui::HoveredFile>,
    /// Pointer events to inject, one a frame.
    pointer: std::collections::VecDeque<egui::Event>,
    /// A key was sent: draw focus as in the front window.
    keyboard: bool,
    /// Widget to focus next frame (`editor_focus`).
    focus: Option<egui::Id>,
    /// Widget holding keyboard focus at the end of the last frame.
    focused_widget: Option<egui::Id>,
    focus_rect: Option<egui::Rect>,
    pub port: Option<u16>,
}

/// Frames recorded between `frame_log_start` and `frame_log_stop`.
#[derive(Default)]
struct FrameLog {
    started: Option<Instant>,
    intervals: Vec<f64>,
    build_ms: Vec<f64>,
    /// `file:line` of every repaint request made during the window
    /// (`Context::repaint_causes`), to find what keeps an idle app awake.
    causes: std::collections::BTreeMap<String, u32>,
    /// Whether a widget (e.g. the composer) held keyboard focus at the end.
    focused: bool,
}

/// `crates/egui/src/x.rs:12` → `egui/src/x.rs:12` (short, stable keys).
fn cause_key(c: &egui::RepaintCause) -> String {
    let file = c.file.rsplit_once("/src/").map_or(c.file, |(head, tail)| {
        let krate = head.rsplit('/').next().unwrap_or(head);
        let start = c.file.len() - tail.len() - "/src/".len() - krate.len();
        &c.file[start..]
    });
    if c.reason.is_empty() {
        format!("{file}:{}", c.line)
    } else {
        format!("{file}:{} ({})", c.line, c.reason)
    }
}

impl Automation {
    /// `port` = `None` keeps the server off (telemetry still records).
    pub fn new(
        port: Option<u16>,
        ctx: &egui::Context,
        db_path: PathBuf,
        launched: Instant,
    ) -> Self {
        // Compiled out of release builds without `debug-server`, so the
        // command handlers (and the debug_* modules they reach) are dead
        // code the linker drops (`configured_port` returns `None` there).
        let port = port.filter(|_| COMPILED_IN);
        let rx = port.and_then(|p| match start_server(p, ctx.clone(), db_path.clone()) {
            Ok(rx) => {
                ENABLED.store(true, Ordering::Relaxed);
                tracing::info!(target: "claudette::debug", "automation server on 127.0.0.1:{p}");
                Some(rx)
            }
            Err(e) => {
                tracing::error!(target: "claudette::debug", "debug port {p}: {e}");
                None
            }
        });
        Self {
            db_path,
            rx,
            pending: Vec::new(),
            next_pending: 0,
            frame: 0,
            frame_begin: None,
            last_begin: None,
            last_frame_ms: 0.0,
            last_frame_interval_ms: 0.0,
            recent: VecDeque::with_capacity(240),
            launched,
            process_start_ms: process_start_ms(launched),
            startup: Startup::default(),
            injected: None,
            frame_log: None,
            scroll_to: None,
            inject: Vec::new(),
            held_files: Vec::new(),
            pointer: Default::default(),
            keyboard: false,
            focus: None,
            focused_widget: None,
            focus_rect: None,
            port: port.filter(|_| ENABLED.load(Ordering::Relaxed)),
        }
    }

    pub fn begin_frame(&mut self) {
        let now = Instant::now();
        if let Some(prev) = self.last_begin {
            self.last_frame_interval_ms = (now - prev).as_secs_f64() * 1000.0;
            if self.recent.len() == 240 {
                self.recent.pop_front();
            }
            self.recent.push_back(self.last_frame_interval_ms);
            if let Some(log) = &mut self.frame_log {
                log.intervals.push(self.last_frame_interval_ms);
            }
        }
        self.last_begin = Some(now);
        self.frame_begin = Some(now);
    }

    /// Run queued commands (before layout, so their effects paint this frame).
    pub fn run_commands(&mut self, s: &mut AppState, info: &FrameInfo) {
        if !COMPILED_IN {
            return;
        }
        let Some(rx) = &self.rx else { return };
        let envelopes: Vec<Envelope> = rx.try_iter().collect();
        for env in envelopes {
            match self.dispatch(env.req, env.preload, s, info) {
                Ok(Outcome::Reply(v)) => {
                    let _ = env.reply.send(Ok(v));
                }
                Ok(Outcome::Wait(wait, timeout)) => {
                    self.next_pending += 1;
                    self.pending.push(Pending {
                        id: self.next_pending,
                        wait,
                        started: Instant::now(),
                        start_frame: self.frame,
                        build_ms: Vec::new(),
                        ready_first_frame: None,
                        timeout,
                        reply: env.reply,
                    });
                }
                Err(e) => {
                    let _ = env.reply.send(Err(e));
                }
            }
        }
    }

    /// Before the frame's input is processed: `bench_wheel` steps.
    pub fn raw_input_hook(&mut self, raw: &mut egui::RawInput) {
        raw.events.extend(self.pointer.pop_front());
        raw.focused |= self.keyboard;
        raw.hovered_files.extend(self.held_files.iter().cloned());
        for p in &mut self.pending {
            if let Wait::Wheel(w) = &mut p.wait {
                w.inject(raw);
            }
        }
    }

    /// A `bench_wheel` run with `stock: true` is measuring egui's own wheel
    /// handling, so the app skips `scroll_input` while it runs.
    pub fn bypass_trackpad_fix(&self) -> bool {
        self.pending
            .iter()
            .any(|p| matches!(&p.wait, Wait::Wheel(w) if w.stock))
    }

    /// Bench: set this frame's transcript offset (before layout).
    pub fn drive(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.focus.take() {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if !self.inject.is_empty() {
            let events = std::mem::take(&mut self.inject);
            ctx.input_mut(|i| i.events.extend(events));
        }
        if let Some((cs, y)) = self.scroll_to.take() {
            ctx.data_mut(|d| d.insert_temp(scroll_id(&cs), y));
        }
        for p in &mut self.pending {
            let Wait::Bench(b) = &mut p.wait else {
                continue;
            };
            let (_, max) = ctx
                .data(|d| d.get_temp::<(f32, f32)>(metrics_id(&b.session)))
                .unwrap_or((0.0, 0.0));
            let now = Instant::now();
            if b.started.is_none() {
                b.started = Some(now);
                b.offset = max;
            } else {
                let step = b.step_px.unwrap_or_else(|| {
                    // Sweep the whole transcript once over the duration.
                    let frames = (b.duration.as_secs_f32() * 120.0).max(1.0);
                    (max / frames).max(1.0)
                });
                b.offset += step * b.direction;
                if b.offset <= 0.0 {
                    b.offset = 0.0;
                    b.direction = 1.0;
                } else if b.offset >= max {
                    b.offset = max;
                    b.direction = -1.0;
                }
            }
            if let Some(last) = b.last {
                b.intervals.push((now - last).as_secs_f64() * 1000.0);
            }
            b.last = Some(now);
            ctx.data_mut(|d| d.insert_temp(scroll_id(&b.session), b.offset));
        }
    }

    /// After layout: record timings, resolve waits, keep frames coming
    /// while anything is pending.
    pub fn end_frame(&mut self, s: &mut AppState, ctx: &egui::Context) {
        self.frame += 1;
        self.focused_widget = ctx.memory(|m| m.focused());
        let focused = self.focused_widget.and_then(|id| ctx.read_response(id));
        self.focus_rect = focused.map(|r| r.rect);
        if let Some(b) = self.frame_begin.take() {
            self.last_frame_ms = b.elapsed().as_secs_f64() * 1000.0;
            if let Some(log) = &mut self.frame_log {
                log.build_ms.push(self.last_frame_ms);
            }
        }
        if let Some(log) = &mut self.frame_log {
            // Requests made during the previous pass (what woke this one).
            for c in ctx.repaint_causes() {
                *log.causes.entry(cause_key(&c)).or_default() += 1;
            }
            log.focused = ctx.memory(|m| m.focused().is_some());
        }
        let since_start = now_ms() - self.process_start_ms;
        if self.startup.first_paint_ms.is_none() {
            self.startup.first_paint_ms = Some(since_start);
            tracing::info!(target: "claudette::debug", startup_first_paint_ms = since_start, "first frame");
        }
        if self.startup.initial_data_loaded_ms.is_none() && s.hydrated {
            self.startup.initial_data_loaded_ms = Some(since_start);
            tracing::info!(
                target: "claudette::debug",
                startup_initial_data_loaded_ms = since_start,
                "initial data painted"
            );
        }
        let _ = self.launched;

        let mut done: Vec<(u64, Result<Value, String>)> = Vec::new();
        let ready = center_pane_ready(s);
        for p in &mut self.pending {
            let elapsed = p.started.elapsed();
            let frames = self.frame - p.start_frame;
            p.build_ms
                .push((self.last_frame_ms * 100.0).round() / 100.0);
            p.ready_first_frame.get_or_insert(ready.unwrap_or(false));
            let result = match &mut p.wait {
                Wait::Frames { until } => (self.frame >= *until).then(|| {
                    Ok(json!({"frames": frames, "elapsed_ms": ms(elapsed),
                              "build_ms": p.build_ms,
                              "center_pane_ready_first_frame": p.ready_first_frame}))
                }),
                Wait::TerminalOpen { workspace_id } => {
                    let tab = s.terminals.active_tab_id(workspace_id);
                    let pane = s.terminals.active_pane_id(workspace_id);
                    match (tab, pane, matches!(s.pane(workspace_id), Pane::Terminal)) {
                        // One extra frame so the pane has been laid out and sized.
                        (Some(tab), Some(pane), true) if frames >= 2 => {
                            Some(Ok(json!({"tab_id": tab, "pane_id": pane})))
                        }
                        _ => None,
                    }
                }
                Wait::TerminalText { needle } => {
                    let lines = active_pane_lines(s);
                    lines
                        .as_ref()
                        .is_some_and(|l| l.iter().any(|r| r.contains(needle.as_str())))
                        .then(|| Ok(json!({"rows": lines.unwrap_or_default(), "found": true})))
                }
                Wait::Bench(b) => b
                    .started
                    .is_some_and(|st| st.elapsed() >= b.duration)
                    .then(|| Ok(bench_stats(&b.intervals, b.started.map(|s| s.elapsed())))),
                Wait::Wheel(w) => {
                    let (offset, max) = ctx
                        .data(|d| d.get_temp::<(f32, f32)>(metrics_id(&w.session)))
                        .unwrap_or_default();
                    let viewport = ctx.data(|d| d.get_temp::<egui::Rect>(viewport_id(&w.session)));
                    match w.after_frame(offset, max, viewport) {
                        crate::debug_wheel::Step::Continue => None,
                        crate::debug_wheel::Step::PlaceAt(y) => {
                            ctx.data_mut(|d| d.insert_temp(scroll_id(&w.session), y));
                            None
                        }
                        crate::debug_wheel::Step::Done(v) => Some(Ok(v)),
                    }
                }
                Wait::Factory(w) => w.poll(s, frames),
                Wait::Documents(w) => w.poll(s, frames),
                Wait::Scheduler(w) => w.poll(s, frames),
            };
            let result = result.or_else(|| {
                (elapsed > p.timeout).then(|| Err(format!("timed out after {} ms", ms(elapsed))))
            });
            if let Some(r) = result {
                done.push((p.id, r));
            }
        }
        for (id, r) in done {
            if let Some(i) = self.pending.iter().position(|p| p.id == id) {
                let p = self.pending.remove(i);
                let _ = p.reply.send(r);
            }
        }
        if !self.pending.is_empty() {
            ctx.request_repaint();
        }
    }

    fn dispatch(
        &mut self,
        req: Request,
        preload: Option<Vec<ChatMessage>>,
        s: &mut AppState,
        info: &FrameInfo,
    ) -> Result<Outcome, String> {
        let p = &req.params;
        let after_paint =
            |frame: u64| Outcome::Wait(Wait::Frames { until: frame + 2 }, PENDING_TIMEOUT);
        let ws_param = |key: &str| p.get(key).and_then(Value::as_str).map(str::to_string);
        let selected = || {
            s.selected_workspace
                .clone()
                .ok_or("no workspace selected".to_string())
        };
        Ok(match req.cmd.as_str() {
            "ping" => Outcome::Reply(
                json!({"pong": true, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION")}),
            ),
            "state" => Outcome::Reply(self.state_json(s, info)),
            // Where the keyboard is, in points (`x, y, w, h`).
            "focus" => Outcome::Reply(json!(self.focus_rect.map(|r| [
                r.min.x,
                r.min.y,
                r.width(),
                r.height()
            ]))),
            "list_workspaces" => Outcome::Reply(Value::Array(
                s.workspaces
                    .iter()
                    .map(|w| {
                        json!({"id": w.id, "name": w.name, "repo_id": w.repository_id,
                               "branch": w.branch_name, "status": format!("{:?}", w.status)})
                    })
                    .collect(),
            )),
            "select_dashboard" => {
                s.act(Action::OpenDashboard);
                after_paint(self.frame)
            }
            "select_workspace" => {
                let id = ws_param("workspace_id").ok_or("missing workspace_id")?;
                if s.workspace(&id).is_none() {
                    return Err(format!("unknown workspace {id}"));
                }
                s.act(Action::SelectWorkspace(id));
                after_paint(self.frame)
            }
            "select_session" => {
                let workspace_id = s
                    .selected_workspace
                    .clone()
                    .ok_or("no selected workspace")?;
                let chat_session_id = ws_param("session_id").ok_or("missing session_id")?;
                if !s
                    .sessions
                    .get(&workspace_id)
                    .is_some_and(|sessions| sessions.iter().any(|cs| cs.id == chat_session_id))
                {
                    return Err("session not loaded in the selected workspace".into());
                }
                s.act(Action::SelectSession {
                    workspace_id,
                    chat_session_id,
                });
                after_paint(self.frame)
            }
            "open_settings" => {
                // `openSettings(section?)`: an optional section id.
                let section = ws_param("section").unwrap_or_else(|| s.settings_ui.section.clone());
                crate::views::settings::open_at(s, &section);
                after_paint(self.frame)
            }
            "settings_search" => {
                s.settings_ui.query = ws_param("query").unwrap_or_default();
                s.settings_ui.modified_only = p
                    .get("modified_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                after_paint(self.frame)
            }
            "settings_state" => Outcome::Reply(json!({
                "section": s.settings_ui.section,
                "query": s.settings_ui.query,
                "modified_only": s.settings_ui.modified_only,
                "modified_counts": crate::views::settings::registry::modified_count_by_section(&s.settings),
                "language": crate::i18n::language(),
            })),
            "close_settings" => {
                if s.view == View::Settings {
                    s.act(Action::OpenSettings);
                }
                after_paint(self.frame)
            }
            "open_usage" => {
                s.act(Action::OpenUsage);
                after_paint(self.frame)
            }
            "open_metric" => {
                let kind = p.get("kind").cloned().ok_or("missing kind")?;
                let kind: crate::views::metrics_modal::MetricKind = serde_json::from_value(kind)
                    .map_err(|_| "kind must be sessions|success|commits|churn|cost|tokens")?;
                s.act(Action::OpenMetric(kind));
                after_paint(self.frame)
            }
            "open_command_palette" => {
                s.act(Action::OpenPalette);
                after_paint(self.frame)
            }
            "open_fuzzy_finder" => {
                s.act(Action::OpenFinder);
                after_paint(self.frame)
            }
            "close_overlays" => {
                s.palette = None;
                s.finder = None;
                s.new_workspace = None;
                s.metric_modal = None;
                after_paint(self.frame)
            }
            "set_theme" => {
                let id = ws_param("theme_id").ok_or("missing theme_id")?;
                if crate::theme::theme_meta(&id).is_none() {
                    return Err(format!("unknown theme {id}"));
                }
                s.act(Action::SetTheme(id));
                after_paint(self.frame)
            }
            "set_left_sidebar" | "set_right_sidebar" => {
                let v = p
                    .get("visible")
                    .and_then(Value::as_bool)
                    .ok_or("missing visible")?;
                if req.cmd == "set_left_sidebar" {
                    s.left_open = v;
                } else {
                    s.right_open = v;
                }
                after_paint(self.frame)
            }
            "select_right_tab" => {
                s.right_tab = match p.get("tab").and_then(Value::as_str) {
                    Some("files") => RightTab::Files,
                    Some("changes") => RightTab::Changes,
                    Some("agents") => RightTab::Agents,
                    other => return Err(format!("unknown tab {other:?}")),
                };
                s.right_open = true;
                after_paint(self.frame)
            }
            "open_file" => {
                let path = ws_param("path").ok_or("missing path")?;
                s.act(Action::OpenFile {
                    workspace_id: selected()?,
                    path,
                });
                after_paint(self.frame)
            }
            // Focus the open file tab's code editor (UAT driver).
            "editor_focus" => {
                let ws = selected()?;
                let Pane::File { path } = s.pane(&ws) else {
                    return Err("no file tab is showing".into());
                };
                self.focus = Some(egui::Id::unique(("editor", ws.as_str(), path.as_str())));
                after_paint(self.frame)
            }
            // Inject input into the next frame: `{"text": "abc"}` and/or
            // `{"key": "S", "mods": ["cmd", "shift", "alt", "ctrl"]}`.
            "inject" => {
                if let Some(text) = ws_param("text") {
                    self.inject.push(egui::Event::Text(text));
                }
                if let Some(text) = ws_param("paste") {
                    self.pointer.push_back(egui::Event::Paste(text));
                }
                // `{"hold_file": "/a.png"}` holds a file over the window; "" ends it.
                if let Some(path) = ws_param("hold_file") {
                    self.held_files.clear();
                    if !path.is_empty() {
                        self.held_files.push(egui::HoveredFile {
                            path: Some(path.into()),
                            ..Default::default()
                        });
                    }
                }
                // `{"x": .., "y": .., "click": true}` moves the pointer there.
                if let (Some(x), Some(y)) = (
                    p.get("x").and_then(Value::as_f64),
                    p.get("y").and_then(Value::as_f64),
                ) {
                    let pos = egui::pos2(x as f32, y as f32);
                    self.pointer.push_back(egui::Event::PointerMoved(pos));
                    // `"scroll": dy` turns the wheel there, in points; a
                    // negative `dy` scrolls towards the end.
                    if let Some(dy) = p.get("scroll").and_then(Value::as_f64) {
                        self.pointer.push_back(egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, dy as f32),
                            phase: egui::TouchPhase::Move,
                            source: egui::MouseWheelSource::Unknown,
                            modifiers: egui::Modifiers::NONE,
                        });
                    }
                    // `"to_x"`, `"to_y"`: drag from there, one event a frame.
                    if let (Some(tx), Some(ty)) = (
                        p.get("to_x").and_then(Value::as_f64),
                        p.get("to_y").and_then(Value::as_f64),
                    ) {
                        let end = egui::pos2(tx as f32, ty as f32);
                        let button = |at, pressed| egui::Event::PointerButton {
                            pos: at,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        };
                        self.pointer.push_back(button(pos, true));
                        for step in 1..=8 {
                            let at = pos.lerp(end, step as f32 / 8.0);
                            self.pointer.push_back(egui::Event::PointerMoved(at));
                        }
                        self.pointer.push_back(button(end, false));
                    }
                    // `"right": true` makes it a right click.
                    let right = p.get("right").and_then(Value::as_bool) == Some(true);
                    if right || p.get("click").and_then(Value::as_bool) == Some(true) {
                        for pressed in [true, false] {
                            self.pointer.push_back(egui::Event::PointerButton {
                                pos,
                                button: if right {
                                    egui::PointerButton::Secondary
                                } else {
                                    egui::PointerButton::Primary
                                },
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            });
                        }
                    }
                }
                // `{"scroll": -600}` turns the wheel at the pointer.
                if let Some(dy) = p.get("scroll").and_then(Value::as_f64) {
                    self.pointer.push_back(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, dy as f32),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                if let Some(name) = ws_param("key") {
                    let key = egui::Key::from_name(&name).ok_or(format!("unknown key {name}"))?;
                    let mut m = egui::Modifiers::NONE;
                    for v in p
                        .get("mods")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        match v.as_str() {
                            Some("cmd") => m |= egui::Modifiers::COMMAND,
                            Some("shift") => m |= egui::Modifiers::SHIFT,
                            Some("alt") => m |= egui::Modifiers::ALT,
                            Some("ctrl") => m |= egui::Modifiers::CTRL,
                            other => return Err(format!("unknown modifier {other:?}")),
                        }
                    }
                    self.keyboard = true;
                    // Raw, so egui's own Tab and arrow handling sees it.
                    for pressed in [true, false] {
                        self.pointer.push_back(egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: m,
                        });
                    }
                }
                after_paint(self.frame)
            }
            v if crate::debug_editor::VERBS.contains(&v) => {
                Outcome::Reply(crate::debug_editor::state(s)?)
            }
            v if crate::debug_review::VERBS.contains(&v) => {
                crate::debug_review::dispatch(v, p, s)?;
                after_paint(self.frame)
            }
            "close_viewer" => {
                // A file pane closes its tab.
                let ws = selected()?;
                match s.panes.get(&ws) {
                    Some(crate::state::Pane::File { path, .. }) => {
                        let path = path.clone();
                        s.act(Action::CloseFileTab {
                            workspace_id: ws,
                            path,
                        })
                    }
                    _ => s.act(Action::ClosePane(ws)),
                }
                after_paint(self.frame)
            }
            "open_terminal" => {
                let ws = selected()?;
                s.act(Action::Terminal(TermAction::Show(ws.clone())));
                Outcome::Wait(
                    Wait::TerminalOpen { workspace_id: ws },
                    Duration::from_secs(10),
                )
            }
            "terminal_split" => {
                selected()?;
                let dir = match p.get("direction").and_then(Value::as_str) {
                    Some("vertical") => crate::terminal::pane_tree::SplitDirection::Vertical,
                    Some("horizontal") | None => {
                        crate::terminal::pane_tree::SplitDirection::Horizontal
                    }
                    Some(other) => return Err(format!("unknown direction {other}")),
                };
                s.act(Action::Terminal(TermAction::Split(dir)));
                after_paint(self.frame)
            }
            "terminal_close_pane" => {
                selected()?;
                s.act(Action::Terminal(TermAction::ClosePane));
                after_paint(self.frame)
            }
            "terminal_send" => {
                let text = ws_param("text").ok_or("missing text")?;
                let pane = active_pane_mut(s).ok_or("no active terminal pane")?;
                pane.write(text.as_bytes());
                after_paint(self.frame)
            }
            "terminal_snapshot" => {
                if let Some(needle) = ws_param("wait_for") {
                    let timeout = p
                        .get("timeout_ms")
                        .and_then(Value::as_u64)
                        .map(Duration::from_millis)
                        .unwrap_or(Duration::from_secs(10));
                    Outcome::Wait(Wait::TerminalText { needle }, timeout)
                } else {
                    let rows = active_pane_lines(s).ok_or("no active terminal pane")?;
                    Outcome::Reply(json!({"rows": rows}))
                }
            }
            "inject_transcript" => {
                let ws = selected()?;
                let cs = s
                    .active_session_id(&ws)
                    .map(str::to_string)
                    .ok_or("the workspace has no active session")?;
                let messages = match preload {
                    Some(m) => m,
                    None => parse_messages(p.get("messages").ok_or("missing messages")?)?,
                };
                let messages: Vec<ChatMessage> = messages
                    .into_iter()
                    .enumerate()
                    .map(|(i, mut m)| {
                        m.id = format!("bench-{i}");
                        m.workspace_id = ws.clone();
                        m.chat_session_id = cs.clone();
                        m
                    })
                    .collect();
                let count = messages.len();
                let chars: usize = messages.iter().map(|m| m.content.len()).sum();
                let original = s.transcripts.get(&cs).cloned().unwrap_or_default();
                if self.injected.as_ref().is_none_or(|(id, _)| *id != cs) {
                    self.clear_injected(s);
                    self.injected = Some((cs.clone(), original));
                }
                s.transcripts.insert(
                    cs.clone(),
                    Transcript {
                        messages,
                        loaded: true,
                        ..Transcript::default()
                    },
                );
                s.panes.insert(ws, Pane::Chat);
                let _ = (count, chars);
                Outcome::Wait(
                    Wait::Frames {
                        until: self.frame + 3,
                    },
                    PENDING_TIMEOUT,
                )
            }
            "clear_injected_transcript" => {
                self.clear_injected(s);
                after_paint(self.frame)
            }
            "bench_scroll" => {
                let ws = selected()?;
                let cs = s
                    .active_session_id(&ws)
                    .map(str::to_string)
                    .ok_or("the workspace has no active session")?;
                let duration = Duration::from_millis(
                    p.get("duration_ms").and_then(Value::as_u64).unwrap_or(2500),
                );
                let step_px = p.get("step_px").and_then(Value::as_f64).map(|v| v as f32);
                Outcome::Wait(
                    Wait::Bench(Bench {
                        session: cs,
                        duration,
                        step_px,
                        started: None,
                        offset: 0.0,
                        direction: -1.0,
                        last: None,
                        intervals: Vec::new(),
                    }),
                    duration + Duration::from_secs(10),
                )
            }
            // Replay a trackpad gesture into the transcript (`debug_wheel`).
            "bench_wheel" => {
                let ws = selected()?;
                let cs = s
                    .active_session_id(&ws)
                    .map(str::to_string)
                    .ok_or("the workspace has no active session")?;
                let num = |k: &str, d: f64| p.get(k).and_then(Value::as_f64).unwrap_or(d) as f32;
                let script = crate::debug_wheel::gesture(
                    num("finger_px", 14.0),
                    num("finger_frames", 40.0).max(1.0) as usize,
                    num("coast_px", 30.0),
                );
                let stock = p.get("stock").and_then(Value::as_bool).unwrap_or(false);
                Outcome::Wait(
                    Wait::Wheel(Box::new(crate::debug_wheel::WheelBench::new(
                        cs, stock, script,
                    ))),
                    PENDING_TIMEOUT,
                )
            }
            "scroll_transcript" => {
                let ws = selected()?;
                let cs = s
                    .active_session_id(&ws)
                    .map(str::to_string)
                    .ok_or("the workspace has no active session")?;
                let y = p
                    .get("offset")
                    .and_then(Value::as_f64)
                    .ok_or("missing offset")? as f32;
                self.scroll_to = Some((cs, y));
                after_paint(self.frame)
            }
            "frame_log_start" => {
                self.frame_log = Some(FrameLog {
                    started: Some(Instant::now()),
                    ..FrameLog::default()
                });
                Outcome::Reply(json!({"started": true, "frame": self.frame}))
            }
            "frame_log_stop" => {
                let log = self.frame_log.take().ok_or("frame log not started")?;
                Outcome::Reply(frame_log_stats(&log))
            }
            "wait_frames" => {
                let n = p.get("count").and_then(Value::as_u64).unwrap_or(1).max(1);
                Outcome::Wait(
                    Wait::Frames {
                        until: self.frame + n,
                    },
                    PENDING_TIMEOUT,
                )
            }
            v if crate::debug_scheduler::VERBS.contains(&v) => {
                use crate::debug_scheduler::Out as SchedOut;
                match crate::debug_scheduler::dispatch(v, p, s)? {
                    SchedOut::Reply(v) => Outcome::Reply(v),
                    SchedOut::Wait(w) => Outcome::Wait(Wait::Scheduler(w), PENDING_TIMEOUT),
                }
            }
            other => {
                use crate::debug_factory::Out;
                match crate::debug_factory::dispatch(other, p, s, &self.db_path) {
                    Some(Ok(Out::Reply(v))) => Outcome::Reply(v),
                    Some(Ok(Out::Frames)) => after_paint(self.frame),
                    Some(Ok(Out::Wait(w))) => Outcome::Wait(Wait::Factory(w), PENDING_TIMEOUT),
                    Some(Err(e)) => return Err(e),
                    None => {
                        use crate::debug_documents::Out as DocOut;
                        match crate::debug_documents::dispatch(other, p, s, &self.db_path) {
                            Some(Ok(DocOut::Reply(v))) => Outcome::Reply(v),
                            Some(Ok(DocOut::Frames)) => after_paint(self.frame),
                            Some(Ok(DocOut::Wait(w))) => {
                                Outcome::Wait(Wait::Documents(w), PENDING_TIMEOUT)
                            }
                            Some(Err(e)) => return Err(e),
                            None => {
                                use crate::debug_workspace::Out as WsOut;
                                match crate::debug_workspace::dispatch(other, p, s) {
                                    Some(Ok(WsOut::Reply(v))) => Outcome::Reply(v),
                                    Some(Ok(WsOut::Frames)) => after_paint(self.frame),
                                    Some(Err(e)) => return Err(e),
                                    None => {
                                        use crate::debug_os::Out as OsOut;
                                        match crate::debug_os::dispatch(other, p, s) {
                                            Some(Ok(OsOut::Reply(v))) => Outcome::Reply(v),
                                            Some(Ok(OsOut::Frames)) => after_paint(self.frame),
                                            Some(Err(e)) => return Err(e),
                                            None => {
                                                return Err(format!("unknown command {other:?}"));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        })
    }

    fn clear_injected(&mut self, s: &mut AppState) {
        if let Some((cs, original)) = self.injected.take() {
            s.transcripts.insert(cs, original);
        }
    }

    fn state_json(&self, s: &AppState, info: &FrameInfo) -> Value {
        let ws = s.selected_workspace.clone();
        let session = ws
            .as_deref()
            .and_then(|w| s.active_session_id(w))
            .map(str::to_string);
        let message_count = session
            .as_deref()
            .and_then(|cs| s.transcripts.get(cs))
            .map_or(0, |t| t.messages.len());
        let view = match s.foreground_view() {
            View::Dashboard => "dashboard",
            View::Workspace => "workspace",
            View::Settings => "settings",
            View::Portfolio => "portfolio",
            View::Documents => "documents",
            View::Scheduler => "scheduler",
            View::Usage => "usage",
            View::ScmLists => "scm_lists",
        };
        let center = ws.as_deref().map(|w| match s.pane(w) {
            Pane::Chat => "chat",
            Pane::File { .. } => "file",
            Pane::Diff(_) => "diff",
            Pane::Checkpoint(_) => "checkpoint",
            Pane::Terminal => "terminal",
        });
        json!({
            "view": view,
            "center_pane": center,
            "selected_workspace_id": ws,
            "active_session_id": session,
            "active_terminal_tab_id": ws.as_deref().and_then(|w| s.terminals.active_tab_id(w)),
            "terminal_pane_count": s.terminals.panes.len(),
            "theme_id": info.theme_id,
            "left_sidebar_visible": s.left_open,
            "right_sidebar_visible": s.right_open,
            "right_sidebar_tab": match s.right_tab {
                RightTab::Files => "files",
                RightTab::Changes => "changes",
                RightTab::Agents => "agents",
            },
            "palette_open": s.palette.is_some(),
            "finder_open": s.finder.is_some(),
            "hydrated": s.hydrated,
            "workspace_count": s.workspaces.len(),
            "repo_count": s.repos.len(),
            "message_count": message_count,
            "transcript_loaded": session
                .as_deref()
                .and_then(|cs| s.transcripts.get(cs))
                .is_some_and(|t| t.loaded),
            // Whether the center pane's async content (file text, diff,
            // transcript) has arrived, so the driver can time open latency.
            "center_pane_ready": center_pane_ready(s),
            "startup_first_paint_ms": self.startup.first_paint_ms,
            "startup_initial_data_loaded_ms": self.startup.initial_data_loaded_ms,
            "last_frame_ms": self.last_frame_ms,
            "last_frame_interval_ms": self.last_frame_interval_ms,
            "frame": self.frame,
            "terminal_panes_in_active_tab": ws.as_deref()
                .and_then(|w| s.terminals.active_tab_id(w).and_then(|t| s.terminals.tab(w, t)))
                .map(|t| t.tree.leaf_ids().len()),
            "debug_port": self.port,
            "editor": editor_json(s, self.focused_widget),
            "file_explorer": s.selected_workspace.as_deref().map(|ws| {
                let edit = s.explorer.edit.as_ref().filter(|e| e.ws == ws);
                json!({
                    "selected": s.selected_file.get(ws),
                    "focused": self.focused_widget == Some(egui::Id::unique(("files-tree", ws))),
                    "editing": edit.map(|e| &e.name),
                    "error": edit.and_then(|e| e.error.as_ref()),
                    "pending": s.explorer.busy(ws),
                    "undo_depth": s.explorer.undo_depth(ws),
                })
            }),
            "diff": crate::debug_review::diff_json(s),
            "confirm": s.confirm.as_ref().map(|c| c.title.clone()),
            "metric_modal": crate::views::metrics_modal::debug_json(s),
            "factory": crate::debug_factory::state_json(s),
            "documents": crate::debug_documents::state_json(s),
        })
    }
}

enum Outcome {
    Reply(Value),
    Wait(Wait, Duration),
}

/// The open file tab's editor state (dirty flag, caret, find, gutter).
fn editor_json(s: &AppState, focused: Option<egui::Id>) -> Value {
    let Some(w) = s.selected_workspace.as_deref() else {
        return Value::Null;
    };
    let Pane::File { path } = s.pane(w) else {
        return Value::Null;
    };
    let Some(d) = s.docs.get(&crate::editor::key(w, path)) else {
        return Value::Null;
    };
    json!({
        "path": path,
        "dirty": d.is_dirty(),
        "markdown_preview": d.preview,
        "symlink": d.symlink,
        "preview": match &d.status {
            crate::editor::DocStatus::Image{image,bytes}=>json!({"type":"image","dimensions":image.size,"texture_size":image.texture.resolution(),"bytes":bytes}),
            crate::editor::DocStatus::Large(text)=>json!({"type":"large","agent":text.agent,"bytes":text.size,"truncated":text.truncated,"rows":text.rows.len()}),
            crate::editor::DocStatus::Failed(e)=>json!({"type":"error","message":e}),
            _=>Value::Null,
        },
        "externally_changed": d.externally_changed,
        "lines": d.buf.line_count(),
        "first_line": crate::editor::view::first_line(d),
        "paged": d.pages.is_some(),
        "version": d.version,
        "caret": [d.sel.head.line + 1, d.sel.head.col + 1],
        "find_matches": d.find.as_ref().map(|f| f.matches.len()),
        "find_query": d.find.as_ref().map(|f| f.query.clone()),
        "find_current": d.find.as_ref().and_then(|f| f.current),
        "goto": d.goto.clone(),
        "selection": [[d.sel.anchor.line + 1, d.sel.anchor.col + 1], [d.sel.head.line + 1, d.sel.head.col + 1]],
        "focus": focus_name(focused, w, path),
        "gutter_marks": d.gutter.marks.len(),
        "word_wrap": s.editor_prefs.word_wrap,
        "minimap": s.editor_prefs.minimap,
        "font_zoom": s.editor_prefs.font_zoom,
    })
}

/// Which editor widget holds keyboard focus, if any.
fn focus_name(focused: Option<egui::Id>, ws: &str, path: &str) -> Value {
    let Some(f) = focused else {
        return Value::Null;
    };
    let find = egui::Id::unique(("find", ws, path));
    let name = if f == egui::Id::unique(("editor", ws, path)) {
        "editor"
    } else if f == find.with("q") {
        "find"
    } else if f == find.with("r") {
        "replace"
    } else if f == egui::Id::unique(("goto", ws, path)) {
        "goto"
    } else {
        "other"
    };
    json!(name)
}

/// Whether the selected workspace's center pane has its async content
/// (transcript, file text, diff); `None` with no workspace selected.
fn center_pane_ready(s: &AppState) -> Option<bool> {
    let w = s.selected_workspace.as_deref()?;
    Some(match s.pane(w) {
        Pane::Chat => s
            .active_session_id(w)
            .and_then(|cs| s.transcripts.get(cs))
            .is_some_and(|t| t.loaded),
        Pane::File { path } => s
            .docs
            .get(&crate::editor::key(w, path))
            .is_some_and(|d| d.status != crate::editor::DocStatus::Loading),
        Pane::Diff(d) => d.diff.is_some(),
        Pane::Checkpoint(c) => c.summary.is_some(),
        Pane::Terminal => true,
    })
}

fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1000.0 * 100.0).round() / 100.0
}

fn active_pane_mut(s: &mut AppState) -> Option<&mut crate::terminal::TerminalPane> {
    let ws = s.selected_workspace.clone()?;
    let id = s.terminals.active_pane_id(&ws)?;
    s.terminals.panes.get_mut(&id)
}

fn active_pane_lines(s: &mut AppState) -> Option<Vec<String>> {
    active_pane_mut(s).map(|p| p.visible_lines())
}

/// `[{role, content}]` → chat messages (other fields defaulted).
fn parse_messages(v: &Value) -> Result<Vec<ChatMessage>, String> {
    let arr = v.as_array().ok_or("messages must be an array")?;
    arr.iter()
        .map(|m| {
            let role = m
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("assistant")
                .parse::<ChatRole>()
                .map_err(|e| e.to_string())?;
            let content = m
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Ok(ChatMessage {
                id: String::new(),
                workspace_id: String::new(),
                chat_session_id: String::new(),
                role,
                content,
                cost_usd: None,
                duration_ms: None,
                created_at: String::new(),
                thinking: m
                    .get("thinking")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_creation_tokens: None,
                scheduled_task_id: None,
            })
        })
        .collect()
}

/// Stats for a `frame_log_*` window. egui paints on demand, so an interval
/// over 100 ms is an idle gap (nothing asked for a repaint), not a dropped
/// frame; `active` excludes those gaps.
fn frame_log_stats(log: &FrameLog) -> Value {
    let active: Vec<f64> = log
        .intervals
        .iter()
        .copied()
        .filter(|&f| f < 100.0)
        .collect();
    let mut build = log.build_ms.clone();
    build.sort_by(f64::total_cmp);
    let bpct = |p: f64| {
        if build.is_empty() {
            0.0
        } else {
            let i = ((build.len() as f64 - 1.0) * p).round() as usize;
            (build[i] * 100.0).round() / 100.0
        }
    };
    json!({
        "all": bench_stats(&log.intervals, log.started.map(|s| s.elapsed())),
        "active": bench_stats(&active, None),
        "idle_gaps": log.intervals.len() - active.len(),
        "causes": log.causes,
        "focused": log.focused,
        "build_ms": {"p50": bpct(0.5), "p95": bpct(0.95), "p99": bpct(0.99),
                     "max": build.last().copied().unwrap_or(0.0)},
    })
}

/// Frame-interval statistics. A missed frame is one over 1.5× the 120 Hz
/// budget (12.5 ms).
pub fn bench_stats(intervals: &[f64], elapsed: Option<Duration>) -> Value {
    let mut v = intervals.to_vec();
    v.sort_by(f64::total_cmp);
    let pct = |p: f64| {
        if v.is_empty() {
            0.0
        } else {
            let i = ((v.len() as f64 - 1.0) * p).round() as usize;
            (v[i] * 100.0).round() / 100.0
        }
    };
    let duration_ms = elapsed.map_or_else(|| intervals.iter().sum(), |d| d.as_secs_f64() * 1000.0);
    let frames = intervals.len();
    json!({
        "frames": frames,
        "duration_ms": (duration_ms * 100.0).round() / 100.0,
        "fps": if duration_ms > 0.0 { ((frames as f64 / (duration_ms / 1000.0)) * 10.0).round() / 10.0 } else { 0.0 },
        "p50_ms": pct(0.50),
        "p95_ms": pct(0.95),
        "p99_ms": pct(0.99),
        "max_ms": v.last().copied().unwrap_or(0.0),
        "missed_frames": intervals.iter().filter(|&&f| f > 12.5).count(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto() -> Automation {
        Automation::new(
            None,
            &egui::Context::default(),
            PathBuf::from("/nonexistent"),
            Instant::now(),
        )
    }

    fn run(a: &mut Automation, s: &mut AppState, line: &str) -> Result<Outcome, String> {
        let req = parse_request(line).map_err(|(_, e)| e)?;
        a.dispatch(req, None, s, &FrameInfo { theme_id: "dark" })
    }

    fn reply(o: Result<Outcome, String>) -> Value {
        match o {
            Ok(Outcome::Reply(v)) => v,
            Ok(Outcome::Wait(..)) => panic!("expected an immediate reply"),
            Err(e) => panic!("error: {e}"),
        }
    }

    #[test]
    fn parses_requests_and_formats_replies() {
        let r = parse_request(r#"{"id": 7, "cmd": "state"}"#).unwrap();
        assert_eq!(r.id, json!(7));
        assert_eq!(r.params, json!({}));
        let (id, e) = parse_request(r#"{"id": 3}"#).unwrap_err();
        assert_eq!(id, json!(3));
        assert!(e.contains("cmd"));
        assert!(parse_request("not json").is_err());
        assert_eq!(
            reply_line(&json!(1), Ok(json!({"a": 1}))),
            r#"{"id":1,"ok":true,"result":{"a":1}}"#
        );
        assert_eq!(
            reply_line(&json!("x"), Err("boom".into())),
            r#"{"error":"boom","id":"x","ok":false}"#
        );
    }

    #[test]
    fn port_comes_from_flag_or_env() {
        assert_eq!(configured_port(Some(4555)), Some(4555));
        assert_eq!(configured_port(Some(0)), None);
    }

    #[test]
    fn dispatches_state_and_ui_commands() {
        let mut a = auto();
        let mut s = AppState::default();
        let st = reply(run(&mut a, &mut s, r#"{"id":1,"cmd":"state"}"#));
        assert_eq!(st["view"], "dashboard");
        assert_eq!(st["workspace_count"], 0);
        assert_eq!(st["theme_id"], "dark");
        assert!(matches!(
            run(
                &mut a,
                &mut s,
                r#"{"id":2,"cmd":"set_left_sidebar","params":{"visible":false}}"#
            ),
            Ok(Outcome::Wait(Wait::Frames { .. }, _))
        ));
        assert!(!s.left_open);
        run(
            &mut a,
            &mut s,
            r#"{"id":3,"cmd":"select_right_tab","params":{"tab":"changes"}}"#,
        )
        .ok();
        assert_eq!(s.right_tab, RightTab::Changes);
        run(&mut a, &mut s, r#"{"id":4,"cmd":"open_command_palette"}"#).ok();
        assert!(s.actions.iter().any(|x| matches!(x, Action::OpenPalette)));
        assert!(run(&mut a, &mut s, r#"{"id":5,"cmd":"nope"}"#).is_err());
        assert!(
            run(
                &mut a,
                &mut s,
                r#"{"id":6,"cmd":"select_workspace","params":{"workspace_id":"x"}}"#
            )
            .is_err()
        );
        assert!(
            run(
                &mut a,
                &mut s,
                r#"{"id":7,"cmd":"terminal_send","params":{"text":"x"}}"#
            )
            .is_err()
        );
        let list = reply(run(&mut a, &mut s, r#"{"id":8,"cmd":"list_workspaces"}"#));
        assert_eq!(list, json!([]));
    }

    #[test]
    fn injects_and_restores_a_transcript() {
        let mut a = auto();
        let mut s = AppState {
            selected_workspace: Some("w".into()),
            ..AppState::default()
        };
        s.active_session.insert("w".into(), "cs".into());
        s.transcripts.insert("cs".into(), Transcript::default());
        let line = r#"{"id":1,"cmd":"inject_transcript","params":{"messages":[{"role":"user","content":"hi"},{"role":"assistant","content":"yo"}]}}"#;
        assert!(run(&mut a, &mut s, line).is_ok());
        assert_eq!(s.transcripts["cs"].messages.len(), 2);
        assert_eq!(s.transcripts["cs"].messages[1].id, "bench-1");
        run(
            &mut a,
            &mut s,
            r#"{"id":2,"cmd":"clear_injected_transcript"}"#,
        )
        .ok();
        assert!(s.transcripts["cs"].messages.is_empty());
    }

    #[test]
    fn frame_log_separates_idle_gaps() {
        let mut a = auto();
        let mut s = AppState::default();
        assert!(run(&mut a, &mut s, r#"{"id":1,"cmd":"frame_log_stop"}"#).is_err());
        reply(run(&mut a, &mut s, r#"{"id":2,"cmd":"frame_log_start"}"#));
        let log = a.frame_log.as_mut().unwrap();
        log.intervals = vec![8.3, 8.4, 250.0, 8.3];
        log.build_ms = vec![1.0, 2.0, 3.0, 4.0];
        let v = reply(run(&mut a, &mut s, r#"{"id":3,"cmd":"frame_log_stop"}"#));
        assert_eq!(v["idle_gaps"], 1);
        assert_eq!(v["active"]["frames"], 3);
        assert_eq!(v["active"]["missed_frames"], 0);
        assert_eq!(v["build_ms"]["max"], 4.0);
        let st = reply(run(&mut a, &mut s, r#"{"id":4,"cmd":"state"}"#));
        assert_eq!(st["center_pane_ready"], Value::Null);
        assert_eq!(st["transcript_loaded"], false);
    }

    #[test]
    fn bench_stats_percentiles() {
        let v = bench_stats(&[8.3, 8.4, 8.3, 30.0], Some(Duration::from_millis(55)));
        assert_eq!(v["frames"], 4);
        assert_eq!(v["max_ms"], 30.0);
        assert_eq!(v["missed_frames"], 1);
        assert_eq!(v["p50_ms"], 8.4);
    }

    #[test]
    fn serve_closes_immediately_on_http_smuggling() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, _rx) = channel();
        let ctx = egui::Context::default();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            serve(stream, tx, ctx, PathBuf::new());
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(b"POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n{\"id\":1,\"cmd\":\"ping\"}\n")
            .unwrap();
        let _ = client.shutdown(std::net::Shutdown::Write);
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        handle.join().unwrap();
        let lines: Vec<&str> = response.lines().collect();
        assert_eq!(
            lines.len(),
            1,
            "must close after first malformed line: {response:?}"
        );
        assert!(lines[0].contains("\"ok\":false"));
        assert!(!response.contains("\"pong\":true"));
    }
}
