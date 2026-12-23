//! The WebKit side. Everything here runs on the main thread; only reading a
//! document's HTML happens elsewhere. WebKit's callbacks never touch
//! [`Views`], which may be borrowed while they run: they leave an [`Event`]
//! for the next frame.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use block2::RcBlock;
use claudette::documents::csp::SchemeShape;
use claudette::documents::protocol::{
    self, BLOCK_PING_RULES, BLOCK_PING_RULES_ID, DocumentHtmlSource, DocumentResponse,
    FRAME_GUARD_JS, MAIN_WEBVIEW, SCHEME, ServePolicy, WebviewHardening,
};
use claudette::documents::serve_source::StoreDocuments;
use egui::{Color32, ColorImage, Context, Rect, TextureHandle, Ui, Vec2, pos2};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBitmapImageRep,
    NSDeviceRGBColorSpace, NSGraphicsContext, NSImage, NSView,
};
use objc2_foundation::{
    MainThreadMarker, NSData, NSDictionary, NSError, NSHTTPURLResponse, NSNumber, NSPoint, NSRect,
    NSSize, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKPreferences, WKScriptMessage, WKScriptMessageHandler,
    WKSnapshotConfiguration, WKURLSchemeHandler, WKURLSchemeTask, WKUserContentController,
    WKUserScript, WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::diagrams::{self, Said};
use super::messages::Gate;
use super::{Diagram, Look, Note, PICTURE, Shown, covered};
use claudette::documents::protocol::Unavailable;

/// The page of ours around a document. It is only reachable in these views.
const HOST: &str = "claudette-app";
const HOST_ORIGIN: &str = "claudette-app://localhost";
/// The one message handler. `FRAME_GUARD_JS` takes this name away from every
/// child frame, and [`Messages`] checks the sender's frame as well.
const CHANNEL: &str = "ipc";
/// Pictures drawn at once, and kept.
const DRAWING: usize = 3;
const PICTURES: usize = 64;
const PICTURE_BYTES: usize = 128 << 20;
/// A diagram's source must hold still this long: agents write it a word at a
/// time.
const STEADY: Duration = Duration::from_millis(250);
/// A document gets this long after loading to run its scripts, and this long
/// overall, before its picture is taken.
const SETTLE: Duration = Duration::from_millis(400);
const PATIENCE: Duration = Duration::from_secs(10);

static SOURCE: OnceLock<(StoreDocuments, PathBuf)> = OnceLock::new();
/// Documents read off the main thread, by request.
static READ: Mutex<Vec<(u64, DocumentResponse)>> = Mutex::new(Vec::new());

pub fn init(db_path: PathBuf) {
    let filters = db_path.with_file_name("webkit-filters");
    let documents = StoreDocuments::new(db_path, claudette::path::documents_dir());
    let _ = SOURCE.set((documents, filters));
}

enum Event {
    /// The rule list compiled, or did not.
    Rules(Option<Retained<WKContentRuleList>>),
    Message(u64, String),
    Picture(u64, Option<ColorImage>),
}

type Task = ProtocolObject<dyn WKURLSchemeTask>;

thread_local! {
    static CTX: RefCell<Option<Context>> = const { RefCell::new(None) };
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static TASKS: RefCell<HashMap<u64, Retained<Task>>> = RefCell::new(HashMap::new());
    /// Sources of diagrams whose page was not fetched yet, by page.
    static SOURCES: RefCell<HashMap<u64, (String, Look)>> = RefCell::new(HashMap::new());
    static SCRIPT_TEXT: RefCell<diagrams::Script> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(1) };
    static VIEWS: RefCell<Views> = RefCell::new(Views::default());
}

fn next() -> u64 {
    NEXT.with(|n| n.replace(n.get() + 1))
}

fn wake() {
    CTX.with_borrow(|c| {
        if let Some(ctx) = c {
            ctx.request_repaint();
        }
    });
}

fn tell(event: Event) {
    EVENTS.with_borrow_mut(|e| e.push(event));
    wake();
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Scheme` does
    // not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct Scheme;

    unsafe impl NSObjectProtocol for Scheme {}

    unsafe impl WKURLSchemeHandler for Scheme {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _view: &WKWebView, task: &Task) {
            serve(task);
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _view: &WKWebView, task: &Task) {
            // WebKit throws if a stopped task is answered.
            TASKS.with_borrow_mut(|t| t.retain(|_, kept| !std::ptr::eq(&**kept, task)));
        }
    }
);

define_class!(
    // SAFETY: as for `Scheme`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = u64]
    struct Messages;

    unsafe impl NSObjectProtocol for Messages {}

    unsafe impl WKScriptMessageHandler for Messages {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn received(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: plain getters on a live message, on the main thread.
            let (main, body) = unsafe { (message.frameInfo().isMainFrame(), message.body()) };
            if main && let Ok(body) = body.downcast::<NSString>() {
                tell(Event::Message(*self.ivars(), body.to_string()));
            }
        }
    }
);

define_class!(
    // SAFETY: as for `Scheme`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct Navigation;

    unsafe impl NSObjectProtocol for Navigation {}

    unsafe impl WKNavigationDelegate for Navigation {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _view: &WKWebView,
            action: &WKNavigationAction,
            answer: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // SAFETY: plain getter on a live action, on the main thread.
            let url = unsafe { action.request() }.URL();
            let url = url.and_then(|u| u.absoluteString()).map(|u| u.to_string());
            // SAFETY: as above.
            let top = unsafe { action.targetFrame() }.is_some_and(|f| unsafe { f.isMainFrame() });
            let ok = url.as_deref().is_some_and(|u| may_load(u, top));
            if !ok {
                let url = url.unwrap_or_default();
                let scheme = url.split(':').next().unwrap_or_default();
                tracing::warn!(
                    target: "claudette::documents",
                    scheme,
                    "blocked a navigation outside the app"
                );
                #[cfg(any(debug_assertions, feature = "debug-server"))]
                super::probe::blocked(&url);
            }
            answer.call((if ok {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }
    }
);

/// Where a view may go. Its top level is only ever our page: a document
/// there would have the message handler and no sandbox around it.
fn may_load(url: &str, top: bool) -> bool {
    let ours = url.strip_prefix(HOST_ORIGIN);
    protocol::navigation_allowed(url, &[HOST_ORIGIN])
        && (!top || ours.is_some_and(|rest| rest.starts_with('/')))
}

/// Our page: the sandboxed frame, and a relay for what it posts.
fn host_page(doc: &str, look: &str) -> Option<String> {
    let url = format!("{SCHEME}://{doc}");
    protocol::parse_document_url(&url)?;
    let (scheme, colour) = look.split_once('-')?;
    let scheme = if scheme == "dark" { "dark" } else { "light" };
    if colour.len() != 6 || !colour.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!(
        r#"<!doctype html><meta charset="utf-8"><style>:root{{color-scheme:{scheme}}}html,body{{margin:0;height:100%;overflow:hidden;background:#{colour}}}iframe{{display:block;border:0;width:100%;height:100%}}</style><iframe id="d" sandbox="allow-scripts allow-popups" referrerpolicy="no-referrer"></iframe><script>
const d = document.getElementById("d"), app = webkit.messageHandlers.{CHANNEL};
addEventListener("message", (e) => {{
  if (e.source !== d.contentWindow) return;
  const a = navigator.userActivation;
  let body;
  try {{ body = JSON.stringify({{ data: e.data, active: !!a && a.isActive === true, focused: document.activeElement === d }}); }} catch {{ return; }}
  if (body && body.length < 20000) app.postMessage(body);
}});
d.addEventListener("load", () => app.postMessage('{{"loaded":true}}'));
d.src = "{url}";
</script>"#
    ))
}

fn page_response(uri: &str) -> DocumentResponse {
    let path = uri
        .strip_prefix(HOST_ORIGIN)
        .and_then(|rest| rest.strip_prefix('/'));
    let file = |mime: &str, body: Vec<u8>| DocumentResponse {
        status: 200,
        headers: vec![("Content-Type", mime.into())],
        body,
    };
    match path {
        Some(diagrams::FONT) => {
            return file("font/ttf", crate::theme::fonts::sans_bytes().to_vec());
        }
        Some(diagrams::SCRIPT) => {
            let script = SCRIPT_TEXT.with_borrow_mut(|s| s.serve(diagrams::script_path));
            return file("text/javascript", script);
        }
        _ => {}
    }
    let diagram = path
        .and_then(|p| p.strip_prefix("diagram/"))
        .and_then(|id| id.parse().ok())
        .and_then(|id| SOURCES.with_borrow_mut(|s| s.remove(&id)))
        .and_then(|(source, look)| diagrams::page(HOST_ORIGIN, &source, look));
    let (page, policy) = match diagram {
        Some((page, policy)) => (Some(page), policy),
        None => (
            path.and_then(|p| p.split_once('?'))
                .and_then(|(doc, look)| host_page(doc, look)),
            format!(
                "default-src 'none'; frame-src {SCHEME}:; script-src 'unsafe-inline'; style-src 'unsafe-inline'"
            ),
        ),
    };
    DocumentResponse {
        status: if page.is_some() { 200 } else { 404 },
        headers: vec![
            ("Content-Type", "text/html; charset=utf-8".into()),
            ("Content-Security-Policy", policy),
            ("Cache-Control", "no-store".into()),
        ],
        body: page.unwrap_or_default().into_bytes(),
    }
}

fn serve(task: &Task) {
    // SAFETY: plain getters on a live task, on the main thread.
    let request = unsafe { task.request() };
    let uri = request.URL().and_then(|u| u.absoluteString());
    let uri = uri.map(|u| u.to_string()).unwrap_or_default();
    let method = request.HTTPMethod().map(|m| m.to_string());
    if uri.starts_with(HOST_ORIGIN) {
        answer(task, page_response(&uri));
        return;
    }
    let id = next();
    // SAFETY: `task` is a live object; retaining it keeps it so.
    let Some(kept) = (unsafe { Retained::retain(std::ptr::from_ref(task).cast_mut()) }) else {
        return;
    };
    TASKS.with_borrow_mut(|t| t.insert(id, kept));
    let ctx = CTX.with_borrow(Clone::clone);
    let ctx_full = ctx.clone();
    if !serve_pool().dispatch(move || {
        let Some((source, _)) = SOURCE.get() else {
            return;
        };
        let policy = ServePolicy {
            cdn_hosts: source.cdn_allowlist(),
            frame_ancestors: vec![HOST_ORIGIN.into()],
            shape: SchemeShape::current(),
        };
        let kit = protocol::is_kit_url(&uri)
            .then(crate::backend::documents::kit_js)
            .flatten();
        // A view only exists once its hardening held ([`Views::build`]).
        let source: &dyn DocumentHtmlSource = source;
        #[cfg(any(debug_assertions, feature = "debug-server"))]
        let source = &super::probe::Over(source) as &dyn DocumentHtmlSource;
        let response = protocol::serve_request(
            MAIN_WEBVIEW,
            Ok(()),
            method.as_deref().unwrap_or_default(),
            &uri,
            source,
            &policy,
            kit.as_deref(),
        );
        if let Ok(mut read) = READ.lock() {
            read.push((id, response));
        }
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }) {
        if let Ok(mut read) = READ.lock() {
            read.push((
                id,
                DocumentResponse {
                    status: 503,
                    headers: vec![("Content-Type", "text/plain".into())],
                    body: b"busy".to_vec(),
                },
            ));
        }
        if let Some(ctx) = ctx_full {
            ctx.request_repaint();
        }
    }
}

/// Bounded worker pool for `claudette-doc://` requests so rapid requests
/// from an embedded document cannot exhaust OS threads.
struct ServePool {
    tx: std::sync::mpsc::SyncSender<Box<dyn FnOnce() + Send + 'static>>,
}

impl ServePool {
    fn dispatch(&self, job: impl FnOnce() + Send + 'static) -> bool {
        self.tx.try_send(Box::new(job)).is_ok()
    }
}

fn serve_pool() -> &'static ServePool {
    static POOL: OnceLock<ServePool> = OnceLock::new();
    POOL.get_or_init(|| {
        const WORKERS: usize = 4;
        const QUEUE_CAP: usize = 128;
        let (tx, rx) =
            std::sync::mpsc::sync_channel::<Box<dyn FnOnce() + Send + 'static>>(QUEUE_CAP);
        let rx = std::sync::Arc::new(Mutex::new(rx));
        for idx in 0..WORKERS {
            let rx = std::sync::Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("doc-serve-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let Ok(guard) = rx.lock() else { break };
                            guard.recv()
                        };
                        match job {
                            Ok(run) => run(),
                            Err(_) => break,
                        }
                    }
                });
        }
        ServePool { tx }
    })
}

fn answer(task: &Task, response: DocumentResponse) {
    let names: Vec<_> = response
        .headers
        .iter()
        .map(|(k, _)| NSString::from_str(k))
        .collect();
    let values: Vec<_> = response
        .headers
        .iter()
        .map(|(_, v)| NSString::from_str(v))
        .collect();
    let names: Vec<&NSString> = names.iter().map(|n| &**n).collect();
    let headers = NSDictionary::from_retained_objects(&names, &values);
    // SAFETY: the task is live and unanswered: a stopped one has left
    // [`TASKS`]. Main thread.
    unsafe {
        let Some(url) = task.request().URL() else {
            return;
        };
        let Some(head) = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
            NSHTTPURLResponse::alloc(),
            &url,
            response.status as isize,
            Some(&NSString::from_str("HTTP/1.1")),
            Some(&headers),
        ) else {
            return;
        };
        task.didReceiveResponse(&head);
        task.didReceiveData(&NSData::with_bytes(&response.body));
        task.didFinish();
    }
}

#[derive(Default)]
enum Rules {
    #[default]
    Untried,
    Compiling,
    Ready(Retained<WKContentRuleList>),
    /// Fail closed: documents keep the static preview.
    Refused,
}

struct Page {
    id: u64,
    doc: (String, u32),
    look: Look,
    /// Clips the web view to its place in the window.
    clip: Retained<NSView>,
    web: Retained<WKWebView>,
    /// WebKit holds its delegate weakly.
    _navigation: Retained<Navigation>,
    gate: Gate,
    notes: Vec<Note>,
    born: Instant,
    loaded: Option<Instant>,
    /// Asked for by the frame being drawn, and where.
    wanted: Option<(Rect, Rect)>,
    covered: bool,
    /// Drawn instead of the page while something covers it.
    still: Option<TextureHandle>,
    snapping: bool,
    /// Its picture's size.
    size: Vec2,
    /// [`Page::has_keys`] last frame.
    had_keys: bool,
}

impl Drop for Page {
    fn drop(&mut self) {
        SOURCES.with_borrow_mut(|s| {
            s.remove(&self.id);
        });
        self.give_back_keys();
        // SAFETY: main thread, where every `Page` lives (thread-local). The
        // controller retains its handler, so it is let go of here.
        unsafe {
            self.web.stopLoading();
            self.web.setNavigationDelegate(None);
            let controller = self.web.configuration().userContentController();
            controller.removeScriptMessageHandlerForName(&NSString::from_str(CHANNEL));
        }
        self.clip.removeFromSuperview();
    }
}

impl Page {
    /// Whether keys go to the page (it was clicked last).
    fn has_keys(&self) -> bool {
        let first = self.clip.window().and_then(|w| w.firstResponder());
        first
            .and_then(|r| r.downcast::<NSView>().ok())
            .is_some_and(|v| v.isDescendantOf(&self.clip))
    }

    /// Keys return to egui; AppKit would leave them with nobody.
    fn give_back_keys(&self) {
        if self.has_keys()
            && let Some(window) = self.clip.window()
        {
            // SAFETY: plain getter; the superview outlives this call.
            let view = unsafe { self.clip.superview() };
            window.makeFirstResponder(view.as_deref().map(|v| &**v));
        }
    }

    /// Where pictures are drawn: WebKit does not draw a hidden view.
    fn beside_the_window(&self) {
        let size = NSSize::new(f64::from(self.size.x), f64::from(self.size.y));
        self.clip
            .setFrame(NSRect::new(NSPoint::new(-20_000., 0.), size));
        self.web.setFrame(NSRect::new(NSPoint::new(0., 0.), size));
    }

    fn snap(&mut self, width: f32) {
        if std::mem::replace(&mut self.snapping, true) {
            return;
        }
        let id = self.id;
        let done = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            // SAFETY: WebKit passes a live image or null.
            let image = unsafe { image.as_ref() };
            tell(Event::Picture(id, image.and_then(|i| pixels(i, width))));
        });
        // SAFETY: main thread; the block is copied by WebKit.
        unsafe {
            let config = WKSnapshotConfiguration::new(self.web.mtm());
            config.setSnapshotWidth(Some(&NSNumber::new_f64(f64::from(width))));
            self.web
                .takeSnapshotWithConfiguration_completionHandler(Some(&config), &done);
        }
    }
}

/// Draw an image into plain RGBA, `width` points wide at 2x.
fn pixels(image: &NSImage, width: f32) -> Option<ColorImage> {
    let size = image.size();
    if size.width < 1. || size.height < 1. {
        return None;
    }
    let w = (width * 2.).round().clamp(1., 6000.) as usize;
    let h = (w as f64 * size.height / size.width)
        .round()
        .clamp(1., 6000.) as usize;
    // SAFETY: a new 8-bit RGBA bitmap that owns its zeroed buffer of
    // `4 * w * h` bytes, drawn into and read before it is released.
    unsafe {
        let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w as isize,
            h as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            (w * 4) as isize,
            32,
        )?;
        let into = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&into));
        image.drawInRect(NSRect::new(
            NSPoint::new(0., 0.),
            NSSize::new(w as f64, h as f64),
        ));
        NSGraphicsContext::restoreGraphicsState_class();
        let data = rep.bitmapData();
        if data.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(data, w * h * 4);
        Some(ColorImage::from_rgba_premultiplied([w, h], bytes))
    }
}

/// What a picture is of.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Subject {
    Document(String, u32),
    Diagram(String),
}

type Key = (Subject, Look);

enum Picture {
    /// A diagram whose source may still be growing.
    Waiting(Instant),
    Drawing(Box<Page>),
    Done(TextureHandle, Vec2),
    Failed(String),
}

#[derive(Default)]
struct Views {
    rules: Rules,
    scheme: Option<Retained<Scheme>>,
    /// The window's view, once a frame was drawn.
    window: Option<Retained<NSView>>,
    pages: HashMap<egui::Id, Page>,
    pictures: HashMap<Key, (Picture, u64)>,
    /// Pictures asked for this frame that nothing draws yet.
    queue: Vec<Key>,
    frame: u64,
}

/// No camera or microphone for pages: `navigator.mediaDevices` is not there.
/// The frame's permissions policy refuses them too; this way nothing can get
/// as far as a prompt.
fn no_capture(prefs: &WKPreferences) -> bool {
    // SAFETY: private API, as for `no_webrtc`.
    unsafe {
        if !prefs.respondsToSelector(sel!(_setMediaDevicesEnabled:))
            || !prefs.respondsToSelector(sel!(_mediaDevicesEnabled))
        {
            return false;
        }
        let _: () = msg_send![prefs, _setMediaDevicesEnabled: false];
        let on: bool = msg_send![prefs, _mediaDevicesEnabled];
        !on
    }
}

fn no_webrtc(prefs: &WKPreferences) -> bool {
    // SAFETY: private API, sent only when both selectors exist and read back
    // after, as in the Tauri app (`doc_protocol.rs`).
    unsafe {
        if !prefs.respondsToSelector(sel!(_setPeerConnectionEnabled:))
            || !prefs.respondsToSelector(sel!(_peerConnectionEnabled))
        {
            return false;
        }
        let _: () = msg_send![prefs, _setPeerConnectionEnabled: false];
        let on: bool = msg_send![prefs, _peerConnectionEnabled];
        !on
    }
}

impl Views {
    fn refuse(&mut self, reason: Unavailable) {
        self.rules = Rules::Refused;
        super::refuse_documents(reason);
    }

    /// Whether pages can be built. Compiles the rules on first use.
    fn ready(&mut self, mtm: MainThreadMarker) -> Option<bool> {
        match self.rules {
            Rules::Ready(_) => return Some(true),
            Rules::Refused => return Some(false),
            Rules::Compiling => return None,
            Rules::Untried => {}
        }
        let dir = SOURCE.get().map(|(_, filters)| filters);
        let dir = dir.filter(|d| std::fs::create_dir_all(d).is_ok());
        let Some(dir) = dir else {
            self.refuse(Unavailable::PingNotBlocked);
            return Some(false);
        };
        let done = RcBlock::new(|list: *mut WKContentRuleList, error: *mut NSError| {
            // SAFETY: WebKit passes a live list or null.
            let list = unsafe { Retained::retain(list) }.filter(|_| error.is_null());
            tell(Event::Rules(list));
        });
        // SAFETY: main thread; every argument is present.
        let store = unsafe {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
            WKContentRuleListStore::storeWithURL(Some(&url), mtm)
        };
        let Some(store) = store else {
            self.refuse(Unavailable::PingNotBlocked);
            return Some(false);
        };
        self.rules = Rules::Compiling;
        // SAFETY: as above.
        unsafe {
            store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&NSString::from_str(BLOCK_PING_RULES_ID)),
                Some(&NSString::from_str(BLOCK_PING_RULES)),
                Some(&done),
            );
        }
        None
    }

    /// A page for one document version, or for a diagram.
    fn build(&mut self, mtm: MainThreadMarker, subject: &Subject, look: Look) -> Option<Page> {
        let window = self.window.clone()?;
        let Rules::Ready(rules) = &self.rules else {
            return None;
        };
        let scheme = self.scheme.get_or_insert_with(|| {
            // SAFETY: `init` of NSObject.
            unsafe { msg_send![Scheme::alloc(mtm), init] }
        });
        let id = next();
        let messages = Messages::alloc(mtm).set_ivars(id);
        // SAFETY: `init` of NSObject.
        let messages: Retained<Messages> = unsafe { msg_send![super(messages), init] };
        // SAFETY: `init` of NSObject.
        let navigation: Retained<Navigation> = unsafe { msg_send![Navigation::alloc(mtm), init] };
        // SAFETY: main thread, live objects, and schemes WebKit does not
        // handle itself, set before the view exists.
        let web = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            let hardened = protocol::availability(
                claudette::documents::settings::available(),
                WebviewHardening {
                    webrtc_disabled: no_webrtc(&config.preferences()),
                    pings_blocked: true,
                },
            );
            if let Err(reason) = hardened {
                self.refuse(reason);
                return None;
            }
            if !no_capture(&config.preferences()) {
                tracing::warn!(target: "claudette::documents", "media devices stay available to pages");
            }
            // Cookies and storage live in memory and go with the view.
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            for name in [HOST, SCHEME] {
                config.setURLSchemeHandler_forURLScheme(
                    Some(ProtocolObject::from_ref(&**scheme)),
                    &NSString::from_str(name),
                );
            }
            let controller = config.userContentController();
            controller.addContentRuleList(rules);
            controller.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(FRAME_GUARD_JS),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    false,
                ),
            );
            controller.addScriptMessageHandler_name(
                ProtocolObject::from_ref(&*messages),
                &NSString::from_str(CHANNEL),
            );
            let zero = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1., 1.));
            let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), zero, &config);
            // A force click would load a link's target in a popover.
            web.setAllowsLinkPreview(false);
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*navigation)));
            let name = if look.dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            };
            let appearance = NSAppearance::appearanceNamed(name);
            let _: () = msg_send![&web, setAppearance: appearance.as_deref()];
            web
        };
        let clip = NSView::new(mtm);
        clip.setClipsToBounds(true);
        clip.addSubview(&web);
        window.addSubview(&clip);
        let [r, g, b, _] = look.background.to_array();
        let scheme = if look.dark { "dark" } else { "light" };
        let url = match subject {
            Subject::Document(doc, version) => {
                format!("{HOST_ORIGIN}/{doc}/v{version}?{scheme}-{r:02x}{g:02x}{b:02x}")
            }
            Subject::Diagram(source) => {
                SOURCES.with_borrow_mut(|s| s.insert(id, (source.clone(), look)));
                format!("{HOST_ORIGIN}/diagram/{id}")
            }
        };
        // SAFETY: main thread, live view.
        unsafe {
            if let Some(url) = NSURL::URLWithString(&NSString::from_str(&url)) {
                web.loadRequest(&NSURLRequest::requestWithURL(&url));
            } else {
                SOURCES.with_borrow_mut(|s| {
                    s.remove(&id);
                });
            }
        }
        Some(Page {
            id,
            doc: match subject {
                Subject::Document(doc, version) => (doc.clone(), *version),
                Subject::Diagram(_) => Default::default(),
            },
            look,
            clip,
            web,
            _navigation: navigation,
            gate: Gate::default(),
            // A new page has nothing selected.
            notes: vec![Note::Selection(String::new())],
            born: Instant::now(),
            loaded: None,
            wanted: None,
            covered: false,
            still: None,
            snapping: false,
            size: PICTURE,
            had_keys: false,
        })
    }

    fn page(&mut self, id: u64) -> Option<&mut Page> {
        let drawing = self.pictures.values_mut().filter_map(|(p, _)| match p {
            Picture::Drawing(page) => Some(&mut **page),
            _ => None,
        });
        self.pages
            .values_mut()
            .chain(drawing)
            .find(|page| page.id == id)
    }

    fn handle(&mut self, ctx: &Context, event: Event) {
        match event {
            Event::Rules(list) => match list {
                Some(list) => self.rules = Rules::Ready(list),
                None => self.refuse(Unavailable::PingNotBlocked),
            },
            Event::Message(id, raw) => {
                let diagram = self.pictures.iter_mut().find(|((subject, _), (p, _))| {
                    matches!(subject, Subject::Diagram(_))
                        && matches!(p, Picture::Drawing(page) if page.id == id)
                });
                if let Some((_, (slot, _))) = diagram {
                    match (diagrams::read(&raw), &mut *slot) {
                        (Some(Said::Drawn(size)), Picture::Drawing(page)) => {
                            page.size = size;
                            page.beside_the_window();
                            page.loaded = Some(Instant::now());
                        }
                        (Some(Said::Failed(why)), _) => *slot = Picture::Failed(why),
                        _ => {}
                    }
                } else if let Some(page) = self.page(id) {
                    if raw == r#"{"loaded":true}"# {
                        // More than one means the frame went somewhere else.
                        #[cfg(any(debug_assertions, feature = "debug-server"))]
                        super::probe::message(&raw, None);
                        page.loaded.get_or_insert_with(Instant::now);
                    } else {
                        let doc = (page.doc.0.as_str(), page.doc.1);
                        let note = page.gate.read(&raw, doc, Instant::now());
                        #[cfg(any(debug_assertions, feature = "debug-server"))]
                        super::probe::message(&raw, note.as_ref());
                        page.notes.extend(note);
                    }
                }
            }
            Event::Picture(id, image) => {
                let texture = image.map(|image| {
                    let options = egui::TextureOptions::LINEAR;
                    ctx.load_texture("document-picture", image, options)
                });
                if let Some(page) = self.pages.values_mut().find(|p| p.id == id) {
                    page.snapping = false;
                    page.still = texture.filter(|_| page.covered);
                    return;
                }
                let slot = self
                    .pictures
                    .values_mut()
                    .find(|(p, _)| matches!(p, Picture::Drawing(page) if page.id == id));
                if let Some((slot, _)) = slot {
                    let size = match slot {
                        Picture::Drawing(page) => page.size,
                        _ => PICTURE,
                    };
                    *slot = texture.map_or_else(
                        || Picture::Failed(String::new()),
                        |texture| Picture::Done(texture, size),
                    );
                }
            }
        }
    }

    /// Whether a diagram is waiting for its page or has one.
    fn drawing_diagrams(&self) -> bool {
        let diagram = |subject: &Subject| matches!(subject, Subject::Diagram(_));
        self.queue.iter().any(|(subject, _)| diagram(subject))
            || self.pictures.iter().any(|((subject, _), (picture, _))| {
                diagram(subject) && matches!(picture, Picture::Drawing(_))
            })
    }

    /// Start, watch and forget library pictures.
    fn draw_pictures(&mut self, mtm: MainThreadMarker, ctx: &Context) {
        let frame = self.frame;
        // Cards that scrolled away stop loading; finished ones are kept.
        self.pictures.retain(|_, (p, seen)| {
            matches!(p, Picture::Done(..) | Picture::Failed(_)) || *seen + 1 >= frame
        });
        let bytes = |p: &Picture| match p {
            Picture::Done(texture, _) => texture.byte_size(),
            _ => 0,
        };
        let mut held: usize = self.pictures.values().map(|(p, _)| bytes(p)).sum();
        while self.pictures.len() > PICTURES || held > PICTURE_BYTES {
            // Never what is on screen, or it would be drawn again and again.
            let oldest = self
                .pictures
                .iter()
                .filter(|(_, (_, seen))| *seen + 1 < frame)
                .min_by_key(|(_, (_, seen))| *seen)
                .map(|(k, _)| k.clone());
            let Some((gone, _)) = oldest.and_then(|key| self.pictures.remove(&key)) else {
                break;
            };
            held -= bytes(&gone);
        }
        let mut drawing = 0;
        for (slot, _) in self.pictures.values_mut() {
            let Picture::Drawing(page) = slot else {
                continue;
            };
            drawing += 1;
            let settled = page.loaded.is_some_and(|at| at.elapsed() >= SETTLE);
            let late = page.born.elapsed() >= PATIENCE;
            let document = !page.doc.0.is_empty();
            if settled || (late && document) {
                // A card is a quarter of the page's size.
                page.snap(if document {
                    page.size.x / 4.
                } else {
                    page.size.x
                });
            } else if late {
                *slot = Picture::Failed(String::new());
                continue;
            }
            ctx.request_repaint_after(SETTLE / 2);
        }
        for key in std::mem::take(&mut self.queue) {
            if drawing >= DRAWING {
                ctx.request_repaint_after(SETTLE / 2);
                break;
            }
            let Some(page) = self.build(mtm, &key.0, key.1) else {
                break;
            };
            page.beside_the_window();
            self.pictures
                .insert(key, (Picture::Drawing(Box::new(page)), frame));
            drawing += 1;
        }
    }
}

pub fn show(ui: &Ui, slot: egui::Id, rect: Rect, doc: (&str, u32), look: Look) -> Shown {
    let ctx = ui.ctx();
    let Some(mtm) = MainThreadMarker::new() else {
        return Shown::Unsupported;
    };
    // Replaced pages are dropped after the borrow: WebKit may call back.
    let mut old = None;
    let shown = VIEWS.with_borrow_mut(|v| {
        match v.ready(mtm) {
            Some(true) => {}
            Some(false) => return Shown::Unsupported,
            None => return Shown::Live(Vec::new()),
        }
        let fits = |p: &Page| p.doc.0 == doc.0 && p.doc.1 == doc.1 && p.look == look;
        if !v.pages.get(&slot).is_some_and(fits) {
            old = v.pages.remove(&slot);
            let subject = Subject::Document(doc.0.to_owned(), doc.1);
            match v.build(mtm, &subject, look) {
                Some(page) => {
                    v.pages.insert(slot, page);
                }
                None if matches!(v.rules, Rules::Refused) => return Shown::Unsupported,
                // The window is not known before the first frame ends.
                None => {
                    ctx.request_repaint();
                    return Shown::Live(Vec::new());
                }
            }
        }
        let Some(page) = v.pages.get_mut(&slot) else {
            return Shown::Unsupported;
        };
        page.wanted = Some((rect, rect.intersect(ui.clip_rect())));
        page.covered = covered(ctx, ui.layer_id(), rect);
        if !page.covered {
            page.still = None;
        } else if page.still.is_none() {
            page.snap(rect.width() * ctx.zoom_factor());
        }
        if let Some(still) = &page.still {
            let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
            ui.painter().image(still.id(), rect, uv, Color32::WHITE);
        }
        Shown::Live(std::mem::take(&mut page.notes))
    });
    drop(old);
    shown
}

/// Ask for a picture this frame.
fn wanted<T>(key: Key, read: impl FnOnce(Option<&Picture>) -> T) -> T {
    let Some(mtm) = MainThreadMarker::new() else {
        return read(None);
    };
    VIEWS.with_borrow_mut(|v| {
        if v.ready(mtm) != Some(true) {
            return read(None);
        }
        let frame = v.frame;
        let start = match v.pictures.get_mut(&key) {
            Some((picture, seen)) => {
                *seen = frame;
                matches!(picture, Picture::Waiting(since) if since.elapsed() >= STEADY)
            }
            None if matches!(key.0, Subject::Diagram(_)) => {
                let waiting = Picture::Waiting(Instant::now());
                v.pictures.insert(key.clone(), (waiting, frame));
                false
            }
            None => true,
        };
        let out = read(v.pictures.get(&key).map(|(p, _)| p));
        if start && !v.queue.contains(&key) {
            v.queue.push(key);
        }
        out
    })
}

pub fn picture(doc: (&str, u32), look: Look) -> Option<TextureHandle> {
    let key = (Subject::Document(doc.0.to_owned(), doc.1), look);
    wanted(key, |p| match p {
        Some(Picture::Done(texture, _)) => Some(texture.clone()),
        _ => None,
    })
}

pub fn diagram(ctx: &Context, source: &str, look: Look) -> Diagram {
    static SCRIPT: OnceLock<bool> = OnceLock::new();
    let refused = VIEWS.with_borrow(|v| matches!(v.rules, Rules::Refused));
    if refused || !SCRIPT.get_or_init(|| diagrams::script_path().is_some()) {
        return Diagram::Unsupported;
    }
    if source.len() > diagrams::MAX_SOURCE {
        return Diagram::Failed("Diagram is too large to draw".into());
    }
    wanted((Subject::Diagram(source.to_owned()), look), |p| match p {
        Some(Picture::Done(texture, size)) => Diagram::Drawn(texture.clone(), *size),
        Some(Picture::Failed(why)) => Diagram::Failed(why.clone()),
        _ => {
            ctx.request_repaint_after(STEADY);
            Diagram::Drawing
        }
    })
}

/// The view egui draws into.
fn window_view(frame: &eframe::Frame) -> Option<Retained<NSView>> {
    let handle = frame.window_handle().ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    // SAFETY: winit's view is alive while the window is; retaining it keeps
    // it alive for as long as we hold it. Main thread.
    unsafe { Retained::retain(appkit.ns_view.cast::<NSView>().as_ptr()) }
}

/// egui rectangle to a view's frame. winit's view counts down from the top,
/// as egui does.
fn place(rect: Rect, zoom: f32, origin: Vec2) -> NSRect {
    let at = (rect.min - origin).to_vec2() * zoom;
    NSRect::new(
        NSPoint::new(f64::from(at.x), f64::from(at.y)),
        NSSize::new(
            f64::from(rect.width() * zoom),
            f64::from(rect.height() * zoom),
        ),
    )
}

fn set_frame(view: &NSView, want: NSRect) {
    if view.frame() != want {
        view.setFrame(want);
    }
}

pub fn pump(ctx: &Context, frame: &eframe::Frame) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    CTX.with_borrow_mut(|c| {
        if c.is_none() {
            *c = Some(ctx.clone());
        }
    });
    for (id, response) in READ
        .lock()
        .map(|mut r| std::mem::take(&mut *r))
        .into_iter()
        .flatten()
    {
        let task = TASKS.with_borrow_mut(|t| t.remove(&id));
        if let Some(task) = task {
            answer(&task, response);
        }
    }
    let events = EVENTS.with_borrow_mut(std::mem::take);
    let gone = VIEWS.with_borrow_mut(|v| {
        v.frame += 1;
        if v.window.is_none() {
            v.window = window_view(frame);
        }
        for event in events {
            v.handle(ctx, event);
        }
        let closed: Vec<egui::Id> = v
            .pages
            .iter()
            .filter(|(_, p)| p.wanted.is_none())
            .map(|(id, _)| *id)
            .collect();
        let gone: Vec<Page> = closed.iter().filter_map(|id| v.pages.remove(id)).collect();
        let zoom = ctx.zoom_factor();
        for page in v.pages.values_mut() {
            let Some((rect, clip)) = page.wanted.take() else {
                continue;
            };
            set_frame(&page.clip, place(clip, zoom, Vec2::ZERO));
            set_frame(&page.web, place(rect, zoom, clip.min.to_vec2()));
            // SAFETY: plain property of a live view, on the main thread.
            unsafe {
                if (page.web.pageZoom() - f64::from(zoom)).abs() > 1e-3 {
                    page.web.setPageZoom(f64::from(zoom));
                }
            }
            // A still stands in; until it is there the page stays.
            let hide = page.still.is_some() || !clip.is_positive();
            if page.clip.isHidden() != hide {
                if hide {
                    page.give_back_keys();
                }
                page.clip.setHidden(hide);
            }
            // A click in the page takes the caret from egui's fields.
            // A field focused later (Choose, "Ask about this") takes it back.
            let has = page.has_keys();
            if has && let Some(id) = ctx.memory(|m| m.focused()) {
                if page.had_keys {
                    page.give_back_keys();
                } else {
                    ctx.memory_mut(|m| m.surrender_focus(id));
                }
            }
            page.had_keys = has;
        }
        // The readers have drawn already; they hear of these next frame.
        if v.pages.values().any(|p| !p.notes.is_empty()) {
            ctx.request_repaint();
        }
        v.draw_pictures(mtm, ctx);
        if !v.drawing_diagrams() {
            SCRIPT_TEXT.with_borrow_mut(diagrams::Script::forget);
        }
        gone
    });
    drop(gone);
}

/// Press, move or release the mouse at a point through AppKit, so a page
/// sees a real gesture (`native_mouse` on the debug server).
#[cfg(debug_assertions)]
pub fn mouse(phase: &str, at: egui::Pos2) -> Result<(), String> {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
    let kind = match phase {
        "down" => NSEventType::LeftMouseDown,
        "drag" => NSEventType::LeftMouseDragged,
        "up" => NSEventType::LeftMouseUp,
        _ => return Err("phase is down, drag or up".into()),
    };
    let window = VIEWS.with_borrow(|v| v.window.as_ref().and_then(|w| w.window()));
    let window = window.ok_or("no window")?;
    let height = window.contentView().map_or(0., |v| v.frame().size.height);
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        NSPoint::new(f64::from(at.x), height - f64::from(at.y)),
        NSEventModifierFlags::empty(),
        objc2_foundation::NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        0,
        1,
        1.,
    );
    let event = event.ok_or("no event")?;
    window.sendEvent(&event);
    Ok(())
}

/// What the probes need to aim a click: each shown page's place in the window.
#[cfg(any(debug_assertions, feature = "debug-server"))]
pub fn shown_pages() -> Vec<[f64; 4]> {
    VIEWS.with_borrow(|v| {
        let frames = v.pages.values().map(|p| p.clip.frame());
        frames
            .map(|f| [f.origin.x, f.origin.y, f.size.width, f.size.height])
            .collect()
    })
}

/// Try to make a shown page's top level a document, which [`may_load`] refuses.
#[cfg(any(debug_assertions, feature = "debug-server"))]
pub fn load_top(doc: &str, version: u32) -> Result<(), String> {
    let url = format!("{SCHEME}://{doc}/v{version}");
    let url = NSURL::URLWithString(&NSString::from_str(&url)).ok_or("bad url")?;
    let web = VIEWS.with_borrow(|v| v.pages.values().next().map(|p| p.web.clone()));
    // SAFETY: main thread, live view.
    unsafe {
        web.ok_or("no document is shown")?
            .loadRequest(&NSURLRequest::requestWithURL(&url));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";

    #[test]
    fn our_page_frames_one_document_and_nothing_else() {
        let get = |path: &str| page_response(&format!("{HOST_ORIGIN}/{path}"));
        let page = get(&format!("{DOC}/v2?dark-101010"));
        assert_eq!(page.status, 200);
        let html = String::from_utf8(page.body).unwrap();
        assert!(html.contains(&format!("claudette-doc://{DOC}/v2")));
        assert!(html.contains(r#"sandbox="allow-scripts allow-popups""#));
        assert!(html.contains("color-scheme:dark"));
        for bad in [
            format!("{DOC}/v2"),
            format!("{DOC}/v0?dark-101010"),
            "\"><script>x</script>/v1?dark-101010".into(),
            format!("{DOC}/v2?dark-10101;"),
            format!("{DOC}/v2?dark-\"onload"),
        ] {
            assert_eq!(get(&bad).status, 404, "{bad}");
        }
    }

    /// The page around a document is what stops its frame from navigating
    /// to another site, so it frames the document scheme and nothing else.
    #[test]
    fn our_pages_policy_frames_only_the_document_scheme() {
        let page = page_response(&format!("{HOST_ORIGIN}/{DOC}/v2?dark-101010"));
        let policy = page
            .headers
            .iter()
            .find(|(name, _)| *name == "Content-Security-Policy")
            .map(|(_, value)| value.as_str())
            .unwrap();
        let directives: Vec<&str> = policy.split(';').map(str::trim).collect();
        let framing: Vec<&&str> = directives
            .iter()
            .filter(|d| d.starts_with("frame-src") || d.starts_with("child-src"))
            .collect();
        assert_eq!(framing, [&"frame-src claudette-doc:"]);
        assert!(directives.contains(&"default-src 'none'"));
    }

    #[test]
    fn a_views_top_level_is_only_our_page() {
        let doc = format!("claudette-doc://{DOC}/v2");
        assert!(may_load(&doc, false));
        assert!(!may_load(&doc, true));
        assert!(!may_load("about:blank", true));
        assert!(!may_load("https://example.com", false));
        assert!(may_load(&format!("{HOST_ORIGIN}/diagram/1"), true));
    }

    #[test]
    fn a_document_cannot_navigate_anywhere_else() {
        let ok = |url: &str| protocol::navigation_allowed(url, &[HOST_ORIGIN]);
        assert!(ok(&format!("{HOST_ORIGIN}/{DOC}/v2?dark-101010")));
        assert!(ok(&format!("claudette-doc://{DOC}/v2")));
        for bad in [
            "https://example.com",
            "data:text/html,x",
            "file:///etc/passwd",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }
}
