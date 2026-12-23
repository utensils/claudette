//! macOS dock-icon reopen and Dock/logout termination interception. The
//! window's close button hides the window instead of quitting; a click on the dock icon must bring
//! it back, which AppKit reports through
//! `applicationShouldHandleReopen:hasVisibleWindows:`. Likewise, quitting
//! from the Dock or at logout sends `applicationShouldTerminate:`, which
//! would otherwise bypass the Quit confirmation guard. winit's application
//! delegate does not implement these selectors, so [`install`] adds them to
//! that class at runtime. Both handlers only set atomic flags and wake the
//! UI; the frame loop processes them ([`take`] / [`take_quit`]).

#[cfg(any(target_os = "macos", test))]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static PENDING: AtomicBool = AtomicBool::new(false);
static QUIT_PENDING: AtomicBool = AtomicBool::new(false);
static ALLOW_TERMINATE: AtomicBool = AtomicBool::new(false);
#[cfg(any(target_os = "macos", test))]
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// A reopen arrived since the last call.
pub fn take() -> bool {
    PENDING.swap(false, Ordering::AcqRel)
}

/// A macOS `applicationShouldTerminate:` arrived since the last call.
pub fn take_quit() -> bool {
    QUIT_PENDING.swap(false, Ordering::AcqRel)
}

/// Mark that the app has already passed its Quit guard and is terminating on
/// purpose so any subsequent `applicationShouldTerminate:` returns
/// `NSTerminateNow`.
pub fn allow_terminate() {
    ALLOW_TERMINATE.store(true, Ordering::Release);
}

#[cfg(any(target_os = "macos", test))]
fn on_reopen() {
    PENDING.store(true, Ordering::Release);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

#[cfg(any(target_os = "macos", test))]
fn on_quit() {
    QUIT_PENDING.store(true, Ordering::Release);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

#[cfg(target_os = "macos")]
pub fn install(ctx: &egui::Context) {
    use objc2::encode::Encode;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::sel;

    const NS_TERMINATE_CANCEL: usize = 0;
    const NS_TERMINATE_NOW: usize = 1;

    let _ = CTX.set(ctx.clone());
    extern "C-unwind" fn should_handle_reopen(
        _this: &AnyObject,
        _cmd: Sel,
        _app: &AnyObject,
        has_visible_windows: Bool,
    ) -> Bool {
        if !has_visible_windows.as_bool() {
            on_reopen();
        }
        Bool::YES
    }
    extern "C-unwind" fn should_terminate(_this: &AnyObject, _cmd: Sel, _app: &AnyObject) -> usize {
        if ALLOW_TERMINATE.load(Ordering::Acquire) {
            return NS_TERMINATE_NOW;
        }
        on_quit();
        NS_TERMINATE_CANCEL
    }
    let Some(cls) = AnyClass::get(c"WinitApplicationDelegate") else {
        tracing::warn!(target: "claudette::egui", "no winit app delegate; dock reopen/quit not handled");
        return;
    };
    let reopen_types = format!(
        "{}{}{}{}{}\0",
        Bool::ENCODING,
        <&AnyObject>::ENCODING,
        Sel::ENCODING,
        <&AnyObject>::ENCODING,
        Bool::ENCODING
    );
    let reopen_f: extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, Bool) -> Bool =
        should_handle_reopen;
    let term_types = format!(
        "{}{}{}{}\0",
        usize::ENCODING,
        <&AnyObject>::ENCODING,
        Sel::ENCODING,
        <&AnyObject>::ENCODING,
    );
    let term_f: extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> usize = should_terminate;
    // SAFETY: both IMPs match their declared type encodings and AppKit
    // selector signatures; `class_addMethod` leaves any existing
    // implementation in place (returning NO).
    unsafe {
        let reopen_imp: Imp = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, Bool) -> Bool,
            Imp,
        >(reopen_f);
        let reopen_added = objc2::ffi::class_addMethod(
            std::ptr::from_ref(cls).cast_mut(),
            sel!(applicationShouldHandleReopen:hasVisibleWindows:),
            reopen_imp,
            reopen_types.as_ptr().cast(),
        );
        if !reopen_added.as_bool() {
            tracing::warn!(
                target: "claudette::egui",
                "class_addMethod(applicationShouldHandleReopen:hasVisibleWindows:) returned NO"
            );
        }
        let term_imp: Imp = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> usize,
            Imp,
        >(term_f);
        let term_added = objc2::ffi::class_addMethod(
            std::ptr::from_ref(cls).cast_mut(),
            sel!(applicationShouldTerminate:),
            term_imp,
            term_types.as_ptr().cast(),
        );
        if !term_added.as_bool() {
            tracing::debug!(
                target: "claudette::egui",
                "class_addMethod(applicationShouldTerminate:) returned NO (delegate already implements it)"
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install(_ctx: &egui::Context) {}

#[cfg(test)]
mod tests {
    #[test]
    fn a_reopen_is_taken_once() {
        assert!(!super::take());
        super::on_reopen();
        assert!(super::take());
        assert!(!super::take());
    }

    #[test]
    fn a_quit_is_taken_once() {
        assert!(!super::take_quit());
        super::on_quit();
        assert!(super::take_quit());
        assert!(!super::take_quit());
    }
}
