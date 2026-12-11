//! iOS `UnitySendMessage` and lifecycle queue re-exports backed by `unbound_mobile_runtime::lifecycle`.

pub use unbound_mobile_runtime::lifecycle::{
    LIFECYCLE_TEST_LOCK, MessageCallback, MobileLifecycleEvent as IosLifecycleEvent, UnityMessage,
    dispatch_pending_unity_messages, drain_lifecycle_events, drain_unity_messages,
    enqueue_lifecycle_event, enqueue_unity_message, enqueue_unity_message_cstr, lifecycle_code,
    set_message_sink,
};
