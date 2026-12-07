//! macOS: system notifications for agent tasks (spec 08). A bundled app (one with a bundle
//! identifier) posts them through the User Notifications framework, and clicking one brings
//! that task forward. A bare `cargo run` build has no bundle identifier and the framework
//! refuses it, so the Dock icon bounces instead (`requestUserAttention`).

use std::cell::RefCell;

use objc2::{
    AllocAnyThread, MainThreadMarker, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, NSObject, ProtocolObject},
};
use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
use objc2_foundation::{NSBundle, NSError, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions, UNNotificationRequest,
    UNNotificationResponse, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use crate::{agent::worker::WorkerEvent, browser};

/// A notification's identifier is this plus its task's id.
const ID_PREFIX: &str = "task-";

define_class!(
    /// Shows notifications while the app is in front too, and reports clicks.
    #[unsafe(super(NSObject))]
    #[name = "BrowserNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            done: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, done: &block2::DynBlock<dyn Fn()>) {
            let id = response.notification().request().identifier().to_string();
            if let Some(task) = id.strip_prefix(ID_PREFIX).and_then(|n| n.parse().ok()) {
                browser::post_from_worker(WorkerEvent::NotificationClicked(task));
            }
            done.call(());
        }
    }
);

impl Delegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    /// `None` until the first notification; then the center and its delegate, or `Err` when
    /// the app isn't bundled.
    static CENTER: RefCell<Option<Result<(Retained<UNUserNotificationCenter>, Retained<Delegate>), ()>>> =
        const { RefCell::new(None) };
}

/// Show a notification for task `task`. True if it's a real notification (whose click comes
/// back as `WorkerEvent::NotificationClicked`); false if the Dock icon bounced instead.
pub fn notify(title: &str, body: &str, task: u64) -> bool {
    let center = CENTER.with(|c| c.borrow_mut().get_or_insert_with(center).as_ref().map(|(c, _)| c.clone()).ok());
    let Some(center) = center else {
        bounce();
        return false;
    };
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    let id = NSString::from_str(&format!("{ID_PREFIX}{task}"));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
    center.addNotificationRequest_withCompletionHandler(&request, None);
    true
}

/// The notification center, if the app is bundled; asks for permission the first time.
fn center() -> Result<(Retained<UNUserNotificationCenter>, Retained<Delegate>), ()> {
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        browser::log("notification: not a bundled app; bouncing the Dock icon instead");
        return Err(());
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let delegate = Delegate::new();
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let asked = block2::RcBlock::new(|granted: Bool, _error: *mut NSError| {
        if !granted.as_bool() {
            browser::log("notification: not allowed in System Settings");
        }
    });
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &asked);
    Ok((center, delegate))
}

/// Bounce the Dock icon once.
fn bounce() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
    }
}
