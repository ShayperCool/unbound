//! Thread-safe `UnitySendMessage` queue and iOS `UIApplicationDelegate` lifecycle event queue.
use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char};
use std::sync::{Mutex, OnceLock};

/// A message sent from Objective-C / Swift / C++ iOS plugins via `UnitySendMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnityMessage {
    pub game_object: String,
    pub method: String,
    pub message: String,
}

/// Optional C callback sink registered by a managed runtime host to receive drained messages.
pub type MessageCallback = unsafe extern "C" fn(*const c_char, *const c_char, *const c_char);

/// Numeric lifecycle event codes shared with `UnityAppController.mm`.
pub mod lifecycle_code {
    pub const DID_FINISH_LAUNCHING: i32 = 0;
    pub const DID_BECOME_ACTIVE: i32 = 1;
    pub const WILL_RESIGN_ACTIVE: i32 = 2;
    pub const DID_ENTER_BACKGROUND: i32 = 3;
    pub const WILL_ENTER_FOREGROUND: i32 = 4;
    pub const WILL_TERMINATE: i32 = 5;
    pub const OPEN_URL: i32 = 6;
    pub const CONTINUE_USER_ACTIVITY: i32 = 7;
    pub const MEMORY_WARNING: i32 = 8;
}

/// Lifecycle and deep-link events forwarded from `UnityAppController`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IosLifecycleEvent {
    DidFinishLaunching,
    DidBecomeActive,
    WillResignActive,
    DidEnterBackground,
    WillEnterForeground,
    WillTerminate,
    OpenUrl(String),
    ContinueUserActivity(String),
    MemoryWarning,
}

impl IosLifecycleEvent {
    pub fn from_code(code: i32, payload: Option<String>) -> Option<Self> {
        match code {
            lifecycle_code::DID_FINISH_LAUNCHING => Some(Self::DidFinishLaunching),
            lifecycle_code::DID_BECOME_ACTIVE => Some(Self::DidBecomeActive),
            lifecycle_code::WILL_RESIGN_ACTIVE => Some(Self::WillResignActive),
            lifecycle_code::DID_ENTER_BACKGROUND => Some(Self::DidEnterBackground),
            lifecycle_code::WILL_ENTER_FOREGROUND => Some(Self::WillEnterForeground),
            lifecycle_code::WILL_TERMINATE => Some(Self::WillTerminate),
            lifecycle_code::OPEN_URL => Some(Self::OpenUrl(payload.unwrap_or_default())),
            lifecycle_code::CONTINUE_USER_ACTIVITY => {
                Some(Self::ContinueUserActivity(payload.unwrap_or_default()))
            }
            lifecycle_code::MEMORY_WARNING => Some(Self::MemoryWarning),
            _ => None,
        }
    }

    pub fn to_code_and_payload(&self) -> (i32, Option<&str>) {
        match self {
            Self::DidFinishLaunching => (lifecycle_code::DID_FINISH_LAUNCHING, None),
            Self::DidBecomeActive => (lifecycle_code::DID_BECOME_ACTIVE, None),
            Self::WillResignActive => (lifecycle_code::WILL_RESIGN_ACTIVE, None),
            Self::DidEnterBackground => (lifecycle_code::DID_ENTER_BACKGROUND, None),
            Self::WillEnterForeground => (lifecycle_code::WILL_ENTER_FOREGROUND, None),
            Self::WillTerminate => (lifecycle_code::WILL_TERMINATE, None),
            Self::OpenUrl(url) => (lifecycle_code::OPEN_URL, Some(url.as_str())),
            Self::ContinueUserActivity(url) => {
                (lifecycle_code::CONTINUE_USER_ACTIVITY, Some(url.as_str()))
            }
            Self::MemoryWarning => (lifecycle_code::MEMORY_WARNING, None),
        }
    }
}

static MESSAGE_QUEUE: OnceLock<Mutex<VecDeque<UnityMessage>>> = OnceLock::new();
static LIFECYCLE_QUEUE: OnceLock<Mutex<VecDeque<IosLifecycleEvent>>> = OnceLock::new();
static MESSAGE_SINK: OnceLock<Mutex<Option<MessageCallback>>> = OnceLock::new();

fn message_queue() -> &'static Mutex<VecDeque<UnityMessage>> {
    MESSAGE_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn lifecycle_queue() -> &'static Mutex<VecDeque<IosLifecycleEvent>> {
    LIFECYCLE_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn message_sink() -> &'static Mutex<Option<MessageCallback>> {
    MESSAGE_SINK.get_or_init(|| Mutex::new(None))
}

/// Registers (or clears) a native/managed sink invoked when `UnitySendMessage` items are drained.
pub fn set_message_sink(sink: Option<MessageCallback>) {
    let mut guard = message_sink()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = sink;
}

/// Enqueues a `UnitySendMessage(obj, method, msg)` call from any thread.
pub fn enqueue_unity_message(game_object: String, method: String, message: String) {
    let mut queue = message_queue()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    queue.push_back(UnityMessage {
        game_object,
        method,
        message,
    });
}

/// Enqueues a `UnitySendMessage` from raw C strings (null pointers treated as empty strings).
///
/// # Safety
/// Non-null pointers must reference valid NUL-terminated C strings for the duration of the call.
pub unsafe fn enqueue_unity_message_cstr(
    obj: *const c_char,
    method: *const c_char,
    msg: *const c_char,
) {
    let to_string = |ptr: *const c_char| -> String {
        if ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }
    };
    enqueue_unity_message(to_string(obj), to_string(method), to_string(msg));
}

/// Drains all pending `UnitySendMessage` entries in FIFO order.
pub fn drain_unity_messages() -> Vec<UnityMessage> {
    let mut queue = message_queue()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    queue.drain(..).collect()
}

/// Dispatches all queued `UnitySendMessage` entries to the registered sink (if any) and logs them.
pub fn dispatch_pending_unity_messages() -> usize {
    let drained = drain_unity_messages();
    let count = drained.len();
    let sink = *message_sink()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for msg in drained {
        crate::ios_log_info(&format!(
            "[UnitySendMessage] {}.{}({})",
            msg.game_object, msg.method, msg.message
        ));
        let _ = crate::managed::dispatch_send_message(&msg.game_object, &msg.method, &msg.message);
        if let Some(callback) = sink
            && let (Ok(c_obj), Ok(c_method), Ok(c_msg)) = (
                CString::new(msg.game_object),
                CString::new(msg.method),
                CString::new(msg.message),
            )
        {
            unsafe {
                callback(c_obj.as_ptr(), c_method.as_ptr(), c_msg.as_ptr());
            }
        }
    }
    count
}

/// Enqueues a lifecycle event forwarded from `UnityAppController`.
pub fn enqueue_lifecycle_event(event: IosLifecycleEvent) {
    let mut queue = lifecycle_queue()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    queue.push_back(event);
}

/// Drains all queued lifecycle events in FIFO order.
pub fn drain_lifecycle_events() -> Vec<IosLifecycleEvent> {
    let mut queue = lifecycle_queue()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    queue.drain(..).collect()
}

#[cfg(test)]
pub(crate) static LIFECYCLE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_send_message_is_fifo_and_thread_safe() {
        let _guard = LIFECYCLE_TEST_LOCK.lock().unwrap();
        let _ = drain_unity_messages();

        let h1 = std::thread::spawn(|| {
            enqueue_unity_message("Firebase".into(), "OnInit".into(), "ok".into());
        });
        h1.join().unwrap();
        unsafe {
            enqueue_unity_message_cstr(
                c"AppsFlyer".as_ptr(),
                c"OnDeepLink".as_ptr(),
                c"myapp://promo".as_ptr(),
            );
        }

        let msgs = drain_unity_messages();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].game_object, "Firebase");
        assert_eq!(msgs[0].method, "OnInit");
        assert_eq!(msgs[0].message, "ok");
        assert_eq!(msgs[1].game_object, "AppsFlyer");
        assert_eq!(msgs[1].method, "OnDeepLink");
        assert_eq!(msgs[1].message, "myapp://promo");
        assert!(drain_unity_messages().is_empty());
    }

    #[test]
    fn lifecycle_events_preserve_universal_links_and_open_urls() {
        let _guard = LIFECYCLE_TEST_LOCK.lock().unwrap();
        let _ = drain_lifecycle_events();

        enqueue_lifecycle_event(
            IosLifecycleEvent::from_code(lifecycle_code::DID_FINISH_LAUNCHING, None).unwrap(),
        );
        enqueue_lifecycle_event(
            IosLifecycleEvent::from_code(
                lifecycle_code::OPEN_URL,
                Some("myapp://auth?code=123".into()),
            )
            .unwrap(),
        );
        enqueue_lifecycle_event(
            IosLifecycleEvent::from_code(
                lifecycle_code::CONTINUE_USER_ACTIVITY,
                Some("https://example.com/invite/abc".into()),
            )
            .unwrap(),
        );

        let events = drain_lifecycle_events();
        assert_eq!(
            events,
            vec![
                IosLifecycleEvent::DidFinishLaunching,
                IosLifecycleEvent::OpenUrl("myapp://auth?code=123".into()),
                IosLifecycleEvent::ContinueUserActivity("https://example.com/invite/abc".into()),
            ]
        );
    }
}
