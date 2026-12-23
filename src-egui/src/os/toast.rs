//! macOS banners through `UNUserNotificationCenter`, so a click opens the
//! workspace (`notification_macos.rs`). Only the packaged app can use it:
//! the framework raises an exception in a bare binary, which keeps the
//! `osascript` banner.
//!
//! Permission is asked for with the first notification, never at launch.
//! [`install`] only sets the delegate, which asks nothing, so that a click
//! that starts the app still arrives.

use std::sync::Mutex;

/// Workspaces whose banner was clicked.
static CLICKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Clicks since the last call, oldest first.
pub fn take() -> Vec<String> {
    CLICKED
        .lock()
        .map(|mut c| std::mem::take(&mut *c))
        .unwrap_or_default()
}

/// `/x/Claudette.app/Contents/MacOS/claudette-app`
#[cfg(any(target_os = "macos", test))]
fn in_app_bundle(exe: &std::path::Path) -> bool {
    let up = |n: usize| exe.ancestors().nth(n);
    up(2).is_some_and(|c| c.ends_with("Contents"))
        && up(3).is_some_and(|a| a.extension().is_some_and(|x| x == "app"))
}

#[cfg(not(target_os = "macos"))]
pub fn install(_ctx: &egui::Context) {}

#[cfg(target_os = "macos")]
pub use macos::{install, post};

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::OnceLock;

    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_foundation::{NSDictionary, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
        UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
        UNNotificationRequest, UNNotificationResponse, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };

    use super::super::notifications::{Banner, Sound};

    const WORKSPACE: &str = "workspace_id";

    static CTX: OnceLock<egui::Context> = OnceLock::new();

    fn center() -> Option<Retained<UNUserNotificationCenter>> {
        static PACKAGED: OnceLock<bool> = OnceLock::new();
        PACKAGED
            .get_or_init(|| std::env::current_exe().is_ok_and(|exe| super::in_app_bundle(&exe)))
            .then(UNUserNotificationCenter::currentNotificationCenter)
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and `Delegate`
        // does not implement `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                answer: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                // Whoever posts it already checked that the window is not
                // in front.
                answer.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::Sound
                    | UNNotificationPresentationOptions::List,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                done: &DynBlock<dyn Fn()>,
            ) {
                // SAFETY: a constant string of the linked framework.
                let clicked = unsafe { UNNotificationDefaultActionIdentifier };
                if *response.actionIdentifier() == *clicked {
                    let info = response.notification().request().content().userInfo();
                    let id = info.objectForKey(&NSString::from_str(WORKSPACE));
                    let id = id.and_then(|v| v.downcast::<NSString>().ok());
                    let id = id.map(|v| v.to_string()).unwrap_or_default();
                    if let Ok(mut c) = super::CLICKED.lock() {
                        c.push(id);
                    }
                    if let Some(ctx) = CTX.get() {
                        ctx.request_repaint();
                    }
                }
                done.call(());
            }
        }
    );

    /// Listen for clicks. Asks for nothing.
    pub fn install(ctx: &egui::Context) {
        let _ = CTX.set(ctx.clone());
        let (Some(center), Some(mtm)) = (center(), MainThreadMarker::new()) else {
            return;
        };
        // SAFETY: `init` of NSObject.
        let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(mtm), init] };
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        // The center holds it weakly, and it is needed until the app ends.
        let _ = Retained::into_raw(delegate);
    }

    /// Post a banner, with a system sound if it has one. `false` where the
    /// notification center cannot be used.
    pub fn post(workspace_id: Option<&str>, banner: &Banner, sound: &Sound) -> bool {
        let Some(center) = center() else {
            return false;
        };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&banner.title));
        content.setBody(&NSString::from_str(&banner.body));
        if let Some(id) = workspace_id {
            let id = NSString::from_str(id);
            content.setThreadIdentifier(&id);
            let info = NSDictionary::from_slices(&[&*NSString::from_str(WORKSPACE)], &[&*id]);
            // SAFETY: a dictionary of strings, as a property list needs.
            unsafe { content.setUserInfo(info.cast_unchecked()) };
        }
        // Leave notification audio to `notifications.rs` (`afplay`), which
        // resolves `/System/Library/Sounds/*.aiff`, honours `cesp_volume`, and
        // still plays if banner authorization was denied.
        let _ = sound;
        // A repeated identifier would replace the banner before it.
        let id = NSString::from_str(&uuid::Uuid::new_v4().to_string());
        let request =
            UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        let to = center.clone();
        let allowed = RcBlock::new(move |granted: Bool, _: *mut NSError| {
            if granted.as_bool() {
                to.addNotificationRequest_withCompletionHandler(&request, None);
            }
        });
        // Prompts the first time only; after that it reports the answer.
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &allowed,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn only_the_packaged_app_uses_the_notification_center() {
        assert!(in_app_bundle(Path::new(
            "/Applications/Claudette.app/Contents/MacOS/claudette-egui"
        )));
        assert!(!in_app_bundle(Path::new("/x/target/debug/claudette-egui")));
        assert!(!in_app_bundle(Path::new(
            "/x/Contents/MacOS/claudette-egui"
        )));
        #[cfg(target_os = "macos")]
        {
            use crate::os::notifications::{Banner, Sound};
            let banner = Banner {
                title: "t".into(),
                body: "b".into(),
            };
            assert!(!post(Some("w"), &banner, &Sound::None));
        }
    }

    #[test]
    fn a_click_is_taken_once() {
        CLICKED.lock().unwrap().push("w1".into());
        assert_eq!(take(), ["w1"]);
        assert!(take().is_empty());
    }
}
