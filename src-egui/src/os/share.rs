//! The system share sheet. macOS only: the menu item is not
//! offered elsewhere.

#[cfg(target_os = "macos")]
pub(super) fn show(path: &std::path::Path) {
    use objc2::AllocAnyThread;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSApplication, NSSharingServicePicker};
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL};

    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let Some(window) = NSApplication::sharedApplication(mtm).keyWindow() else {
        return;
    };
    let Some(view) = window.contentView() else {
        return;
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let item: &AnyObject = &url;
    let items = NSArray::from_slice(&[item]);
    // SAFETY: the one item is a file URL, which sharing services accept.
    let picker =
        unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
    // Where the menu was clicked.
    let at: NSPoint = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
    let rect = NSRect::new(at, NSSize::new(1.0, 1.0));
    picker.showRelativeToRect_ofView_preferredEdge(rect, &view, NSRectEdge::MinY);
}

#[cfg(not(target_os = "macos"))]
pub(super) fn show(_path: &std::path::Path) {}
