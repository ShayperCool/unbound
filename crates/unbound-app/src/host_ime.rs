//! macOS input method integration (`Input.imeIsSelected` via Carbon TIS and AppKit text-input
//! cleanup for the game window).
//!
//! On macOS, `Input.imeIsSelected` reports whether the active keyboard input source's type is
//! not a plain keyboard layout (`kTISPropertyInputSourceType != kTISTypeKeyboardLayout`),
//! independent of `Input.imeCompositionMode` and active composition. Change notifications set a
//! dirty flag so per-frame polling costs a single atomic swap when the input source is unchanged.

/// The AppKit view backing the primary window, when running on macOS.
#[derive(Clone, Copy)]
pub(crate) enum ImeWindow {
    #[cfg(target_os = "macos")]
    AppKit(*mut std::ffi::c_void),
    #[allow(dead_code)]
    None,
}

impl ImeWindow {
    pub(crate) fn of(handle: &bevy::window::RawHandleWrapper) -> Self {
        match handle.get_window_handle() {
            #[cfg(target_os = "macos")]
            wgpu::rwh::RawWindowHandle::AppKit(appkit) => {
                ImeWindow::AppKit(appkit.ns_view.as_ptr())
            }
            _ => ImeWindow::None,
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::ImeWindow;
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use std::ffi::c_void;
    use std::sync::{
        Once,
        atomic::{AtomicBool, Ordering},
    };

    const CF_NOTIFICATION_DELIVER_IMMEDIATELY: isize = 4;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyInputSourceType: *const c_void;
        static kTISTypeKeyboardLayout: *const c_void;
        static kTISNotifySelectedKeyboardInputSourceChanged: *const c_void;

        fn TISCopyCurrentKeyboardInputSource() -> *mut c_void;
        fn TISGetInputSourceProperty(
            source: *mut c_void,
            property_key: *const c_void,
        ) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCompare(a: *const c_void, b: *const c_void, options: usize) -> isize;
        fn CFRelease(cf: *const c_void);
        fn CFNotificationCenterGetDistributedCenter() -> *mut c_void;
        fn CFNotificationCenterGetLocalCenter() -> *mut c_void;
        fn CFNotificationCenterAddObserver(
            center: *mut c_void,
            observer: *const c_void,
            callback: extern "C" fn(
                *mut c_void,
                *mut c_void,
                *const c_void,
                *const c_void,
                *const c_void,
            ),
            name: *const c_void,
            object: *const c_void,
            suspension_behavior: isize,
        );
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSTextInputContextKeyboardSelectionDidChangeNotification: *const c_void;
    }

    static INIT: Once = Once::new();
    static SELECTION_DIRTY: AtomicBool = AtomicBool::new(true);

    extern "C" fn on_input_source_changed(
        _center: *mut c_void,
        _observer: *mut c_void,
        _name: *const c_void,
        _object: *const c_void,
        _user_info: *const c_void,
    ) {
        SELECTION_DIRTY.store(true, Ordering::Release);
    }

    /// Registers Carbon TIS and AppKit notifications for keyboard input-source changes.
    pub(crate) fn initialize() {
        INIT.call_once(|| {
            // SAFETY: Both notification centers and constant CFStringRef names are valid
            // process-lifetime constants; the callback only writes an atomic bool.
            unsafe {
                let distributed = CFNotificationCenterGetDistributedCenter();
                if !distributed.is_null() {
                    CFNotificationCenterAddObserver(
                        distributed,
                        std::ptr::null(),
                        on_input_source_changed,
                        kTISNotifySelectedKeyboardInputSourceChanged,
                        std::ptr::null(),
                        CF_NOTIFICATION_DELIVER_IMMEDIATELY,
                    );
                }
                let local = CFNotificationCenterGetLocalCenter();
                if !local.is_null() {
                    CFNotificationCenterAddObserver(
                        local,
                        std::ptr::null(),
                        on_input_source_changed,
                        NSTextInputContextKeyboardSelectionDidChangeNotification,
                        std::ptr::null(),
                        CF_NOTIFICATION_DELIVER_IMMEDIATELY,
                    );
                }
            }
            SELECTION_DIRTY.store(true, Ordering::Release);
        });
    }

    /// Queries Carbon TIS for whether the current keyboard input source is an IME (not a plain
    /// keyboard layout). Must be called on the main thread.
    pub(crate) fn is_ime_selected() -> bool {
        // SAFETY: Called on the main thread; null checks guard every Carbon/CF handle and the
        // retained input source is always released.
        unsafe {
            let source = TISCopyCurrentKeyboardInputSource();
            if source.is_null() {
                return false;
            }
            let source_type = TISGetInputSourceProperty(source, kTISPropertyInputSourceType);
            let selected = !source_type.is_null()
                && CFStringCompare(source_type, kTISTypeKeyboardLayout, 0) != 0;
            CFRelease(source);
            selected
        }
    }

    /// Refreshes `unbound_runtime::ime::set_selected` when the input source changed.
    pub(crate) fn poll_selected() {
        if SELECTION_DIRTY.swap(false, Ordering::AcqRel) {
            unbound_runtime::ime::set_selected(is_ime_selected());
        }
    }

    /// Discards any active macOS IME composition session when IME input is turned off.
    pub(crate) fn discard_marked_text(window: ImeWindow) {
        let ImeWindow::AppKit(view) = window else {
            return;
        };
        let view = view.cast::<AnyObject>();
        if view.is_null() {
            return;
        }
        objc2::rc::autoreleasepool(|_| unsafe {
            let context: *mut AnyObject = msg_send![view, inputContext];
            if !context.is_null() {
                let _: () = msg_send![context, discardMarkedText];
            }
        });
    }

    /// Clears leftover marked text on the AppKit view when `insertText:replacementRange:` was
    /// invoked outside `keyDown:` (for example when clicking an IME candidate window item).
    pub(crate) fn finish_external_commit(window: ImeWindow) {
        let ImeWindow::AppKit(view) = window else {
            return;
        };
        let view = view.cast::<AnyObject>();
        if view.is_null() {
            return;
        }
        objc2::rc::autoreleasepool(|_| unsafe {
            let has_marked: bool = msg_send![view, hasMarkedText];
            if has_marked {
                let _: () = msg_send![view, unmarkText];
            }
        });
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{discard_marked_text, finish_external_commit, initialize, poll_selected};

#[cfg(not(target_os = "macos"))]
pub(crate) fn initialize() {}

#[cfg(not(target_os = "macos"))]
pub(crate) fn poll_selected() {}

#[cfg(not(target_os = "macos"))]
pub(crate) fn discard_marked_text(_window: ImeWindow) {}

#[cfg(not(target_os = "macos"))]
pub(crate) fn finish_external_commit(_window: ImeWindow) {}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::macos;

    #[test]
    fn carbon_tis_query_does_not_crash() {
        // Smoke-test Carbon TIS linkage and null-safe querying on macOS.
        let _ = macos::is_ime_selected();
    }
}
