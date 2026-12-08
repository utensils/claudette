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
//! The handler fails closed. Until setup has turned WebRTC off in the main
//! webview (see [`init_availability`]), and always on Windows (D18), every
//! request gets the 404 with `default-src 'none'`.

use std::sync::{Arc, OnceLock};

use claudette::documents::csp::DEFAULT_CDN_ALLOWLIST;
use claudette::documents::protocol::{
    self, DocumentHtmlSource, DocumentResponse, ServePolicy, Unavailable,
};
use tauri::http::{Request, Response};
use tauri::{Manager, Runtime};

/// The source the protocol reads documents from, held in managed state.
///
/// Release builds start with no documents until the storage module (#1088)
/// provides a real source; dev builds start with [`DebugDocuments`] so probe
/// documents can be served through the real handler.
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

/// The webview that may load documents. Requests from any other webview
/// (none exist today) get a 404.
const MAIN_WEBVIEW: &str = "main";

/// The origins the app itself is served from, listed in `frame-ancestors`.
/// WKWebView does not enforce that directive for this scheme (see
/// `claudette::documents::csp`), so it is defence in depth only.
fn app_origins<R: Runtime>(app: &tauri::AppHandle<R>) -> Vec<String> {
    let mut origins = vec![
        // macOS and Linux release builds.
        "tauri://localhost".to_string(),
        // Windows release builds (WebView2), with and without `useHttpsScheme`.
        "http://tauri.localhost".to_string(),
        "https://tauri.localhost".to_string(),
    ];
    if tauri::is_dev()
        && let Some(url) = app.config().build.dev_url.as_ref()
    {
        let origin = url.origin().ascii_serialization();
        if origin != "null" {
            origins.push(origin);
        }
    }
    origins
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

/// Adds the `claudette-doc` scheme and its managed state to the builder.
pub fn register<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    #[cfg(debug_assertions)]
    let (builder, source): (_, Arc<dyn DocumentHtmlSource>) = {
        let debug = Arc::new(DebugDocuments::default());
        (builder.manage(DebugDocumentsHandle(debug.clone())), debug)
    };
    #[cfg(not(debug_assertions))]
    let source: Arc<dyn DocumentHtmlSource> = Arc::new(protocol::NoDocuments);

    builder
        .manage(DocumentSourceState(source))
        .manage(DocumentsAvailability::default())
        .register_asynchronous_uri_scheme_protocol(
            protocol::SCHEME,
            |ctx, request: Request<Vec<u8>>, responder| {
                let app = ctx.app_handle().clone();
                let from_main = ctx.webview_label() == MAIN_WEBVIEW;
                let available = ctx.app_handle().state::<DocumentsAvailability>().get();
                let method = request.method().as_str().to_string();
                let uri = request.uri().to_string();
                tauri::async_runtime::spawn_blocking(move || {
                    let source = app.state::<DocumentSourceState>().0.clone();
                    let policy = ServePolicy {
                        cdn_hosts: DEFAULT_CDN_ALLOWLIST
                            .iter()
                            .map(|h| h.to_string())
                            .collect(),
                        frame_ancestors: app_origins(&app),
                    };
                    // Only the main webview may load documents.
                    let uri = if from_main { uri.as_str() } else { "" };
                    let response =
                        protocol::serve(available, &method, uri, source.as_ref(), &policy);
                    responder.respond(to_http(response));
                });
            },
        )
}

/// Decides once whether documents may be served, and turns WebRTC off in
/// the main webview where that is a precondition. Called from setup.
///
/// The app does not use WebRTC, so it is turned off for the whole app
/// webview (every frame), and documents are served only once that is done.
///
/// - macOS: the private `WKPreferences._setPeerConnectionEnabled:` (the app
///   already opts into private APIs), sent only when the selector exists.
///   If it is missing or cannot be applied, documents stay unavailable.
/// - Linux: WebKitGTK's `enable-webrtc` setting defaults to off, and wry
///   0.54 never sets it (`wry/src/webkitgtk/mod.rs` has no
///   `set_enable_webrtc` call). Source-read only; not probed on Linux.
/// - Windows: documents are off in v1 (D18), so every request is refused.
///
/// Nothing here touches a device or permission, so it cannot prompt.
pub fn init_availability<R: Runtime>(app: &tauri::AppHandle<R>) {
    #[cfg(target_os = "macos")]
    {
        let Some(window) = app.get_webview_window(MAIN_WEBVIEW) else {
            record(app, Err(Unavailable::WebRtcNotDisabled));
            return;
        };
        let handle = app.clone();
        let dispatched = window.with_webview(move |webview| {
            let disabled = disable_peer_connections(webview.inner());
            record(&handle, protocol::availability(true, disabled));
        });
        if let Err(e) = dispatched {
            tracing::warn!(target: "claudette::documents", error = %e, "could not reach the webview to disable WebRTC");
            record(app, Err(Unavailable::WebRtcNotDisabled));
        }
    }
    #[cfg(target_os = "linux")]
    record(app, protocol::availability(true, true));
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    record(app, protocol::availability(false, false));
}

/// Stores the decision (first one wins) and reports a refusal.
fn record<R: Runtime>(app: &tauri::AppHandle<R>, value: Result<(), Unavailable>) {
    if app.state::<DocumentsAvailability>().0.set(value).is_ok()
        && let Err(reason) = value
    {
        mark_unavailable(reason);
    }
}

/// The single place a refusal is reported. When storage (#1088) lands this
/// also calls its "mark documents unavailable with a reason" API so the UI
/// can explain why.
fn mark_unavailable(reason: Unavailable) {
    tracing::warn!(target: "claudette::documents", reason = reason.reason(), "documents are unavailable on this machine");
}

/// Sends `_setPeerConnectionEnabled:NO` to the WKWebView's preferences.
/// Returns whether it was applied.
#[cfg(target_os = "macos")]
fn disable_peer_connections(wk_webview: *mut std::ffi::c_void) -> bool {
    use objc::runtime::{BOOL, NO, Object};
    use objc::{msg_send, sel, sel_impl};
    let wk = wk_webview as *mut Object;
    if wk.is_null() {
        return false;
    }
    // SAFETY: `wk` is the live WKWebView wry created, used on the main thread
    // inside `with_webview`. `configuration` and `preferences` are public
    // API (the preferences object is shared with the live view, not copied);
    // the private setter is only sent after `respondsToSelector:` confirms it
    // exists, and read back to confirm it took.
    unsafe {
        let config: *mut Object = msg_send![wk, configuration];
        if config.is_null() {
            return false;
        }
        let prefs: *mut Object = msg_send![config, preferences];
        if prefs.is_null() {
            return false;
        }
        let responds: BOOL = msg_send![prefs, respondsToSelector: sel!(_setPeerConnectionEnabled:)];
        let can_read: BOOL = msg_send![prefs, respondsToSelector: sel!(_peerConnectionEnabled)];
        if responds == NO || can_read == NO {
            return false;
        }
        let _: () = msg_send![prefs, _setPeerConnectionEnabled: NO];
        let still_on: BOOL = msg_send![prefs, _peerConnectionEnabled];
        still_on == NO
    }
}

/// What the frontend reads to decide whether to offer documents.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentsAvailabilityInfo {
    pub available: bool,
    /// `unsupported_platform`, `webrtc_not_disabled` or `not_initialized`.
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

/// Dev-build-only in-memory documents, filled by `debug_put_document`, so the
/// isolation probes can run through the real handler without storage. Never
/// compiled into release builds.
#[cfg(debug_assertions)]
#[derive(Default)]
pub struct DebugDocuments(std::sync::Mutex<std::collections::HashMap<(String, u32), String>>);

#[cfg(debug_assertions)]
impl DocumentHtmlSource for DebugDocuments {
    fn html(&self, document_id: &str, version: u32) -> Option<String> {
        self.0
            .lock()
            .ok()?
            .get(&(document_id.to_string(), version))
            .cloned()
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
        .0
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
    fn availability_fails_closed_until_decided() {
        let state = DocumentsAvailability::default();
        assert_eq!(state.get(), Err(Unavailable::NotInitialized));
        state.0.set(Err(Unavailable::WebRtcNotDisabled)).unwrap();
        assert_eq!(state.get(), Err(Unavailable::WebRtcNotDisabled));
        assert!(state.0.set(Ok(())).is_err(), "the first decision is final");
        assert_eq!(state.get(), Err(Unavailable::WebRtcNotDisabled));
    }
}
