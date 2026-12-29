//! Registers the `claudette-doc://` URI scheme that serves agent-written
//! documents into the sandboxed `DocumentFrame`.
//!
//! All request handling lives in `claudette::documents::protocol`; this module
//! only adapts it to Tauri: it picks the document source, works out the app
//! origins for `frame-ancestors`, and converts the response.
//!
//! Registering the scheme touches nothing that prompts at launch: it adds a
//! handler to the webview configuration and does no IO until a frame asks
//! for a document.
//!
//! The handler fails closed. Until setup has turned WebRTC off and blocked
//! `ping` loads in the main webview (see [`init_availability`]), and always
//! on Windows (D18), every request gets the 404 with `default-src 'none'`.
//!
//! [`isolation_plugin`] adds a navigation guard and an all-frames script
//! around the sandbox.

use std::sync::{Arc, OnceLock};

use std::path::PathBuf;

use claudette::documents::csp::SchemeShape;
use claudette::documents::protocol::{
    self, DocumentHtmlSource, DocumentResponse, MAIN_WEBVIEW, ServePolicy, Unavailable,
    WebviewHardening,
};
use claudette::documents::serve_source::StoreDocuments;
use claudette::documents::settings;
use claudette::model::DocumentsUnavailableReason;
use tauri::http::{Request, Response};
use tauri::{Manager, Runtime};

/// The source the protocol reads documents from, held in managed state.
///
/// Release builds read the document store ([`StoreDocuments`]); dev builds
/// put [`DebugDocuments`] in front of it so probe documents can be served
/// through the real handler.
#[derive(Clone)]
pub struct DocumentSourceState(pub Arc<dyn DocumentHtmlSource>);

/// Whether documents may be served, decided once in setup. Unset means
/// [`Unavailable::NotInitialized`].
#[derive(Default)]
pub struct DocumentsAvailability(OnceLock<Result<(), Unavailable>>);

impl DocumentsAvailability {
    pub fn get(&self) -> Result<(), Unavailable> {
        self.0
            .get()
            .copied()
            .unwrap_or(Err(Unavailable::NotInitialized))
    }
}

/// The origins the app itself is served from on this platform; see
/// [`protocol::app_origins`].
fn app_origins<R: Runtime>(app: &tauri::AppHandle<R>) -> Vec<String> {
    let dev_origin = if tauri::is_dev() {
        app.config()
            .build
            .dev_url
            .as_ref()
            .map(|url| url.origin().ascii_serialization())
    } else {
        None
    };
    protocol::app_origins(cfg!(windows), dev_origin.as_deref())
}

fn to_http(response: DocumentResponse) -> Response<Vec<u8>> {
    let mut builder = Response::builder().status(response.status);
    for (name, value) in response.headers {
        builder = builder.header(name, value);
    }
    builder.body(response.body).unwrap_or_else(|_| {
        Response::builder()
            .status(500)
            .header(
                "Content-Security-Policy",
                claudette::documents::csp::NOT_FOUND_POLICY,
            )
            .body(Vec::new())
            .expect("static response is valid")
    })
}

/// A plugin holding the isolation pieces that Tauri only exposes to plugins:
///
/// - an init script in every frame ([`protocol::FRAME_GUARD_JS`]), which removes the
///   IPC message handler from child frames and stops a document that loads
///   as the top-level page;
/// - a navigation guard ([`protocol::navigation_allowed`]): the app may only
///   be at its own origin, and a document frame only at a document URL,
///   `about:blank` or `about:srcdoc`. wry gives the guard no frame
///   information, so one allow-list covers both.
///
/// The host cannot refuse a document loaded as the top-level page, because
/// it cannot tell one from a frame load. wry passes the navigation guard
/// the URL only. The scheme request carries no `Sec-Fetch-Dest` or other
/// frame signal: checked on WKWebView in the app, and on WebKitGTK 2.50 in
/// a standalone page. The two loads differ only in `Referer`, which a frame
/// with `referrerpolicy="no-referrer"` drops as well. So the guard script
/// stops a top-level document in the page, and a core test
/// (`only_the_frame_builds_document_urls_in_the_ui`) pins that only the
/// frame's `src` builder makes document URLs in the UI.
#[cfg(not(windows))]
fn isolation_plugin<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("claudette-doc-isolation")
        .js_init_script_on_all_frames(protocol::FRAME_GUARD_JS)
        .on_navigation(|webview, url| {
            let allowed =
                protocol::navigation_allowed(url.as_str(), &app_origins(webview.app_handle()));
            if !allowed {
                tracing::warn!(
                    target: "claudette::documents",
                    scheme = url.scheme(),
                    "blocked a navigation outside the app"
                );
            }
            allowed
        })
        .build()
}

/// Adds the `claudette-doc` scheme, its isolation plugin and its managed
/// state to the builder. Documents are read from the store in `db_path` and
/// the app's documents folder.
pub fn register<R: Runtime>(builder: tauri::Builder<R>, db_path: PathBuf) -> tauri::Builder<R> {
    let store: Arc<dyn DocumentHtmlSource> = Arc::new(StoreDocuments::new(
        db_path,
        claudette::path::documents_dir(),
    ));
    #[cfg(debug_assertions)]
    let (builder, source): (_, Arc<dyn DocumentHtmlSource>) = {
        let debug = Arc::new(DebugDocuments {
            probes: Default::default(),
            store,
        });
        (builder.manage(DebugDocumentsHandle(debug.clone())), debug)
    };
    #[cfg(not(debug_assertions))]
    let source = store;

    // Not on Windows: documents are off there (D18), and the guard would
    // only change the app's own navigation, unverified on WebView2.
    #[cfg(not(windows))]
    let builder = builder.plugin(isolation_plugin());

    builder
        .manage(DocumentSourceState(source))
        .manage(DocumentsAvailability::default())
        .register_asynchronous_uri_scheme_protocol(
            protocol::SCHEME,
            |ctx, request: Request<Vec<u8>>, responder| {
                let app = ctx.app_handle().clone();
                let webview_label = ctx.webview_label().to_string();
                let available = ctx.app_handle().state::<DocumentsAvailability>().get();
                let method = request.method().as_str().to_string();
                let uri = request.uri().to_string();
                tauri::async_runtime::spawn_blocking(move || {
                    let source = app.state::<DocumentSourceState>().0.clone();
                    let policy = ServePolicy {
                        cdn_hosts: source.cdn_allowlist(),
                        frame_ancestors: app_origins(&app),
                        shape: SchemeShape::current(),
                    };
                    // Read only for the kit's URL: in debug builds it is a
                    // file read.
                    let kit = protocol::is_kit_url(&uri)
                        .then(crate::doc_kit::kit_js)
                        .flatten();
                    let response = protocol::serve_request(
                        &webview_label,
                        available,
                        &method,
                        &uri,
                        source.as_ref(),
                        &policy,
                        kit.as_deref(),
                    );
                    responder.respond(to_http(response));
                });
            },
        )
}

/// Decides once whether documents may be served, and hardens the main
/// webview where that is a precondition. Called from setup.
///
/// The app uses neither WebRTC nor `ping` loads (`<a ping>`,
/// `<link rel=preconnect|dns-prefetch>`), so both are turned off for the
/// whole app webview (every frame). Documents are served only once both are
/// done; if either fails, or never reports back, they stay unavailable.
///
/// - macOS: WebRTC via the private `WKPreferences._setPeerConnectionEnabled:`
///   (the app already opts into private APIs), sent only when the selector
///   exists. `ping` loads via a `WKContentRuleList`, compiled asynchronously;
///   the decision is recorded in its completion handler.
/// - Linux: WebKitGTK's `enable-webrtc` setting defaults to off, and wry
///   0.54 never sets it (`wry/src/webkitgtk/mod.rs` has no
///   `set_enable_webrtc` call); it is read back here. `ping` loads via a
///   `WebKitUserContentFilter` with the same rule.
/// - Windows: documents are off in v1 (D18), so every request is refused.
///
/// Nothing here touches a device or permission, so it cannot prompt.
pub fn init_availability<R: Runtime>(app: &tauri::AppHandle<R>) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let Some(window) = app.get_webview_window(MAIN_WEBVIEW) else {
            record(app, Err(Unavailable::WebRtcNotDisabled));
            return;
        };
        #[cfg(target_os = "linux")]
        let Ok(filter_dir) = app
            .path()
            .app_cache_dir()
            .map(|dir| dir.join("content-filters"))
        else {
            record(app, Err(Unavailable::PingNotBlocked));
            return;
        };
        let handle = app.clone();
        let dispatched = window.with_webview(move |webview| {
            #[cfg(target_os = "macos")]
            macos::harden(webview.inner(), move |hardening| {
                record(
                    &handle,
                    protocol::availability(settings::available(), hardening),
                );
            });
            #[cfg(target_os = "linux")]
            linux::harden(&webview.inner(), &filter_dir, move |hardening| {
                record(
                    &handle,
                    protocol::availability(settings::available(), hardening),
                );
            });
        });
        if let Err(e) = dispatched {
            tracing::warn!(target: "claudette::documents", error = %e, "could not reach the webview to harden it");
            record(app, Err(Unavailable::WebRtcNotDisabled));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    record(
        app,
        protocol::availability(settings::available(), WebviewHardening::default()),
    );
}

/// Stores the decision (first one wins) and reports a refusal.
fn record<R: Runtime>(app: &tauri::AppHandle<R>, value: Result<(), Unavailable>) {
    if app.state::<DocumentsAvailability>().0.set(value).is_ok()
        && let Err(reason) = value
    {
        mark_unavailable(reason);
    }
}

/// The single place a refusal is reported. A hardening failure also marks
/// documents unavailable in storage, so agents and the CLI stop publishing
/// for the rest of the process.
fn mark_unavailable(reason: Unavailable) {
    tracing::warn!(target: "claudette::documents", reason = reason.reason(), "documents are unavailable on this machine");
    if let Some(storage_reason) = storage_reason(reason) {
        settings::mark_unavailable(storage_reason);
    }
}

/// The storage-side reason for a refusal, if storage should be told.
/// `UnsupportedPlatform` comes from storage itself, and `NotInitialized` is
/// never recorded.
fn storage_reason(reason: Unavailable) -> Option<DocumentsUnavailableReason> {
    match reason {
        Unavailable::WebRtcNotDisabled | Unavailable::PingNotBlocked => {
            Some(DocumentsUnavailableReason::WebviewHardening)
        }
        Unavailable::UnsupportedPlatform | Unavailable::NotInitialized => None,
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::WebviewHardening;
    use block::ConcreteBlock;
    use claudette::documents::protocol::{BLOCK_PING_RULES, BLOCK_PING_RULES_ID};
    use objc::runtime::{BOOL, NO, Object};
    use objc::{class, msg_send, sel, sel_impl};

    /// Turns WebRTC off, then compiles and installs the `ping` rule list,
    /// and calls `done` once with what took. `done` is not called if WebKit
    /// never completes the compile, which leaves documents unavailable.
    ///
    /// Must run on the main thread (inside `with_webview`).
    pub(super) fn harden(
        wk_webview: *mut std::ffi::c_void,
        done: impl Fn(WebviewHardening) + 'static,
    ) {
        let wk = wk_webview as *mut Object;
        if wk.is_null() {
            done(WebviewHardening::default());
            return;
        }
        // SAFETY: `wk` is the live WKWebView wry created, used on the main
        // thread inside `with_webview`. `configuration` returns the view's
        // own configuration (autoreleased); its `preferences` and
        // `userContentController` are shared with the live view.
        let (prefs, controller) = unsafe {
            let config: *mut Object = msg_send![wk, configuration];
            if config.is_null() {
                (std::ptr::null_mut(), std::ptr::null_mut())
            } else {
                let prefs: *mut Object = msg_send![config, preferences];
                let controller: *mut Object = msg_send![config, userContentController];
                (prefs, controller)
            }
        };
        let webrtc_disabled = disable_peer_connections(prefs);
        if !webrtc_disabled || controller.is_null() {
            done(WebviewHardening {
                webrtc_disabled,
                pings_blocked: false,
            });
            return;
        }
        install_ping_block(controller, move |pings_blocked| {
            done(WebviewHardening {
                webrtc_disabled,
                pings_blocked,
            })
        });
    }

    /// Sends `_setPeerConnectionEnabled:NO` to the preferences and reads it
    /// back. Returns whether it took.
    fn disable_peer_connections(prefs: *mut Object) -> bool {
        if prefs.is_null() {
            return false;
        }
        // SAFETY: `prefs` is the live view's WKPreferences on the main
        // thread. The private setter is only sent after `respondsToSelector:`
        // confirms both it and the getter exist.
        unsafe {
            let responds: BOOL =
                msg_send![prefs, respondsToSelector: sel!(_setPeerConnectionEnabled:)];
            let can_read: BOOL = msg_send![prefs, respondsToSelector: sel!(_peerConnectionEnabled)];
            if responds == NO || can_read == NO {
                return false;
            }
            let _: () = msg_send![prefs, _setPeerConnectionEnabled: NO];
            let still_on: BOOL = msg_send![prefs, _peerConnectionEnabled];
            still_on == NO
        }
    }

    /// A +1 retained `NSString` copy of `s`. The caller releases it.
    unsafe fn ns_string(s: &str) -> *mut Object {
        const NS_UTF8_STRING_ENCODING: usize = 4;
        unsafe {
            let alloc: *mut Object = msg_send![class!(NSString), alloc];
            msg_send![alloc,
                initWithBytes: s.as_ptr() as *const std::ffi::c_void
                length: s.len()
                encoding: NS_UTF8_STRING_ENCODING]
        }
    }

    /// Compiles [`BLOCK_PING_RULES`] with the public `WKContentRuleListStore`
    /// API and adds it to `controller`. Calls `done(true)` only when the
    /// list compiled and was added.
    fn install_ping_block(controller: *mut Object, done: impl Fn(bool) + 'static) {
        // SAFETY: main thread; every object is either a class method result,
        // an object retained here and released in the completion handler, or
        // a +1 string released before returning. WebKit calls the completion
        // handler on the main thread.
        unsafe {
            let store: *mut Object = msg_send![class!(WKContentRuleListStore), defaultStore];
            if store.is_null() {
                done(false);
                return;
            }
            let _: *mut Object = msg_send![controller, retain];
            let handler = ConcreteBlock::new(move |list: *mut Object, error: *mut Object| {
                let ok = error.is_null() && !list.is_null();
                if ok {
                    let _: () = msg_send![controller, addContentRuleList: list];
                } else {
                    tracing::warn!(target: "claudette::documents", "the ping content rule list did not compile");
                }
                let _: () = msg_send![controller, release];
                done(ok);
            });
            let handler = handler.copy();
            let identifier = ns_string(BLOCK_PING_RULES_ID);
            let rules = ns_string(BLOCK_PING_RULES);
            let _: () = msg_send![store,
                compileContentRuleListForIdentifier: identifier
                encodedContentRuleList: rules
                completionHandler: &*handler];
            let _: () = msg_send![identifier, release];
            let _: () = msg_send![rules, release];
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::WebviewHardening;
    use claudette::documents::protocol::{BLOCK_PING_RULES, BLOCK_PING_RULES_ID};
    use std::ffi::CString;
    use std::path::Path;
    use webkit2gtk::glib::translate::ToGlibPtr;
    use webkit2gtk::{SettingsExt, UserContentManager, WebViewExt, gio, glib};

    type Done = Box<dyn FnOnce(bool)>;

    /// What the save callback needs, boxed through `user_data`.
    struct Pending {
        manager: UserContentManager,
        done: Done,
    }

    /// Reads back that WebRTC is off, then compiles and installs the `ping`
    /// content filter, and calls `done` once with what took. `done` is not
    /// called if WebKit never completes the save, which leaves documents
    /// unavailable.
    ///
    /// Must run on the GTK main thread (inside `with_webview`).
    pub(super) fn harden(
        webview: &webkit2gtk::WebView,
        filter_dir: &Path,
        done: impl Fn(WebviewHardening) + 'static,
    ) {
        let webrtc_disabled = WebViewExt::settings(webview).is_some_and(|s| !s.enables_webrtc());
        let manager = webview.user_content_manager();
        let (true, Some(manager)) = (webrtc_disabled, manager) else {
            done(WebviewHardening {
                webrtc_disabled,
                pings_blocked: false,
            });
            return;
        };
        let installed = install_ping_block(
            manager,
            filter_dir,
            Box::new(move |pings_blocked| {
                done(WebviewHardening {
                    webrtc_disabled,
                    pings_blocked,
                })
            }),
        );
        if let Err(done) = installed {
            done(false);
        }
    }

    /// Starts compiling [`BLOCK_PING_RULES`] into a filter store under
    /// `filter_dir`. On success the save callback adds the filter to
    /// `manager` and calls `done(true)`. Hands `done` back if the save
    /// could not be started.
    fn install_ping_block(
        manager: UserContentManager,
        filter_dir: &Path,
        done: Done,
    ) -> Result<(), Done> {
        if std::fs::create_dir_all(filter_dir).is_err() {
            return Err(done);
        }
        let (Some(dir), Ok(identifier)) = (
            filter_dir.to_str().and_then(|d| CString::new(d).ok()),
            CString::new(BLOCK_PING_RULES_ID),
        ) else {
            return Err(done);
        };
        let rules = glib::Bytes::from_static(BLOCK_PING_RULES.as_bytes());
        // SAFETY: GTK main thread. The store is a new +1 reference passed to
        // the callback (through `source`) and dropped there by
        // `save_finish`'s caller unref; `identifier` and `rules` are copied
        // or referenced by the call; `user_data` is a leaked `Box<Pending>`
        // reclaimed exactly once in `on_saved`.
        unsafe {
            let store = webkit2gtk_sys::webkit_user_content_filter_store_new(dir.as_ptr());
            if store.is_null() {
                return Err(done);
            }
            let pending = Box::into_raw(Box::new(Pending { manager, done }));
            webkit2gtk_sys::webkit_user_content_filter_store_save(
                store,
                identifier.as_ptr(),
                rules.to_glib_none().0,
                std::ptr::null_mut(),
                Some(on_saved),
                pending.cast(),
            );
        }
        Ok(())
    }

    unsafe extern "C" fn on_saved(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        user_data: glib::ffi::gpointer,
    ) {
        // SAFETY: `user_data` is the `Box<Pending>` leaked in
        // `install_ping_block`, and GIO calls this exactly once. `source` is
        // the store that started the save, which this callback owns.
        unsafe {
            let pending = Box::from_raw(user_data as *mut Pending);
            let store = source as *mut webkit2gtk_sys::WebKitUserContentFilterStore;
            let mut error: *mut glib::ffi::GError = std::ptr::null_mut();
            let filter = webkit2gtk_sys::webkit_user_content_filter_store_save_finish(
                store, result, &mut error,
            );
            let ok = !filter.is_null() && error.is_null();
            if ok {
                let manager: *mut webkit2gtk_sys::WebKitUserContentManager =
                    pending.manager.to_glib_none().0;
                webkit2gtk_sys::webkit_user_content_manager_add_filter(manager, filter);
            } else {
                tracing::warn!(target: "claudette::documents", "the ping content filter did not compile");
            }
            if !filter.is_null() {
                webkit2gtk_sys::webkit_user_content_filter_unref(filter);
            }
            if !error.is_null() {
                glib::ffi::g_error_free(error);
            }
            glib::gobject_ffi::g_object_unref(source);
            (pending.done)(ok);
        }
    }
}

/// What the frontend reads to decide whether to offer documents.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentsAvailabilityInfo {
    pub available: bool,
    /// `unsupported_platform`, `webrtc_not_disabled`, `ping_not_blocked` or
    /// `not_initialized`.
    pub reason: Option<&'static str>,
}

/// Whether this machine can show documents, and why not.
#[tauri::command]
pub fn documents_availability(
    state: tauri::State<'_, DocumentsAvailability>,
) -> DocumentsAvailabilityInfo {
    match state.get() {
        Ok(()) => DocumentsAvailabilityInfo {
            available: true,
            reason: None,
        },
        Err(reason) => DocumentsAvailabilityInfo {
            available: false,
            reason: Some(reason.reason()),
        },
    }
}

/// The dev-build source: probe documents put by `debug_put_document` in
/// memory, over the real store. Lets the isolation probes
/// (`src/tests/fixtures/documents/`) run through the real handler without
/// writing to the user's store. Never compiled into release builds.
#[cfg(debug_assertions)]
pub struct DebugDocuments {
    probes: std::sync::Mutex<std::collections::HashMap<(String, u32), String>>,
    store: Arc<dyn DocumentHtmlSource>,
}

#[cfg(debug_assertions)]
impl DocumentHtmlSource for DebugDocuments {
    fn html(&self, document_id: &str, version: u32) -> Option<String> {
        let probe = self
            .probes
            .lock()
            .ok()
            .and_then(|p| p.get(&(document_id.to_string(), version)).cloned());
        probe.or_else(|| self.store.html(document_id, version))
    }

    /// Received documents come only from the store: a probe lives in the
    /// document namespace and is never served as a received one. Without
    /// this the trait default (`None`) hid every received document in dev
    /// builds.
    fn received_html(&self, received_id: &str, version: u32) -> Option<String> {
        self.store.received_html(received_id, version)
    }

    /// Probes have no resources; stored versions keep theirs (#1220).
    fn resources(&self, document_id: &str, version: u32) -> Option<String> {
        let is_probe = self
            .probes
            .lock()
            .is_ok_and(|p| p.contains_key(&(document_id.to_string(), version)));
        if is_probe {
            None
        } else {
            self.store.resources(document_id, version)
        }
    }

    fn cdn_allowlist(&self) -> Vec<String> {
        self.store.cdn_allowlist()
    }
}

/// Stores probe HTML for `claudette-doc://<documentId>/v<version>`. Dev builds
/// only.
#[cfg(debug_assertions)]
#[tauri::command]
pub fn debug_put_document(
    debug: tauri::State<'_, DebugDocumentsHandle>,
    document_id: String,
    version: u32,
    html: String,
) -> Result<(), String> {
    debug
        .0
        .probes
        .lock()
        .map_err(|e| e.to_string())?
        .insert((document_id, version), html);
    Ok(())
}

/// The dev-build source, managed under its concrete type so
/// `debug_put_document` can write to it.
#[cfg(debug_assertions)]
pub struct DebugDocumentsHandle(pub Arc<DebugDocuments>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardening_failures_mark_storage_unavailable() {
        assert_eq!(
            storage_reason(Unavailable::WebRtcNotDisabled),
            Some(DocumentsUnavailableReason::WebviewHardening)
        );
        assert_eq!(
            storage_reason(Unavailable::PingNotBlocked),
            Some(DocumentsUnavailableReason::WebviewHardening)
        );
        assert_eq!(storage_reason(Unavailable::UnsupportedPlatform), None);
        assert_eq!(storage_reason(Unavailable::NotInitialized), None);
    }

    #[test]
    fn availability_fails_closed_until_decided() {
        let state = DocumentsAvailability::default();
        assert_eq!(state.get(), Err(Unavailable::NotInitialized));
        state.0.set(Err(Unavailable::WebRtcNotDisabled)).unwrap();
        assert_eq!(state.get(), Err(Unavailable::WebRtcNotDisabled));
        assert!(state.0.set(Ok(())).is_err(), "the first decision is final");
        assert_eq!(state.get(), Err(Unavailable::WebRtcNotDisabled));
    }

    /// The dev wrapper hands on a stored version's resources (#1220), and
    /// none for a probe.
    #[cfg(debug_assertions)]
    #[test]
    fn debug_source_forwards_resources_but_not_for_probes() {
        struct Store;
        impl DocumentHtmlSource for Store {
            fn html(&self, _: &str, _: u32) -> Option<String> {
                Some("<p>stored</p>".into())
            }
            fn resources(&self, _: &str, _: u32) -> Option<String> {
                Some("{}".into())
            }
        }
        let debug = DebugDocuments {
            probes: Default::default(),
            store: Arc::new(Store),
        };
        assert_eq!(debug.resources("d", 1).as_deref(), Some("{}"));
        debug
            .probes
            .lock()
            .unwrap()
            .insert(("d".into(), 1), "<p>probe</p>".into());
        assert_eq!(debug.resources("d", 1), None);
        assert_eq!(debug.resources("d", 2).as_deref(), Some("{}"));
    }

    /// The dev wrapper hands on received documents, and a probe with the
    /// same id and version is not served as one.
    #[cfg(debug_assertions)]
    #[test]
    fn debug_source_forwards_received_documents_and_never_a_probe() {
        struct Store;
        impl DocumentHtmlSource for Store {
            fn html(&self, _: &str, _: u32) -> Option<String> {
                None
            }
            fn received_html(&self, id: &str, version: u32) -> Option<String> {
                (id == "r" && version == 1).then(|| "<p>received</p>".into())
            }
            fn resources(&self, _: &str, _: u32) -> Option<String> {
                None
            }
        }
        let debug = DebugDocuments {
            probes: Default::default(),
            store: Arc::new(Store),
        };
        debug
            .probes
            .lock()
            .unwrap()
            .insert(("r".into(), 1), "<p>probe</p>".into());
        debug
            .probes
            .lock()
            .unwrap()
            .insert(("p".into(), 1), "<p>probe</p>".into());
        assert_eq!(
            debug.received_html("r", 1).as_deref(),
            Some("<p>received</p>")
        );
        assert_eq!(debug.received_html("r", 2), None);
        assert_eq!(debug.received_html("p", 1), None);
    }
}
