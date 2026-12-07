//! Host input method integration (`Input.imeIsSelected` via Carbon TIS and AppKit text-input
//! cleanup on macOS; X11 vs Wayland session detection on Linux).
//!
//! On macOS, `Input.imeIsSelected` reports whether the active keyboard input source's type is
//! not a plain keyboard layout (`kTISPropertyInputSourceType != kTISTypeKeyboardLayout`),
//! independent of `Input.imeCompositionMode` and active composition. Change notifications set a
//! dirty flag so per-frame polling costs a single atomic swap when the input source is unchanged.
//!
//! On Linux X11 (Unity 6000.0.71f1, `tests/projects/linuxime`), `Input.compositionString` stays
//! empty and `Input.imeIsSelected` stays false without warnings while committed text continues to
//! reach text fields and input callbacks; Wayland remains explicitly unmeasured.

/// The AppKit view backing the primary window, when running on macOS.
#[derive(Clone, Copy)]
pub(crate) enum ImeWindow {
    #[cfg(target_os = "macos")]
    AppKit(*mut std::ffi::c_void),
    #[allow(dead_code)]
    None,
}

impl ImeWindow {
    pub(crate) fn of(window: &winit::window::Window) -> Self {
        use wgpu::rwh::HasWindowHandle as _;
        match window.window_handle().ok().map(|handle| handle.as_raw()) {
            #[cfg(target_os = "macos")]
            Some(wgpu::rwh::RawWindowHandle::AppKit(appkit)) => {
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

/// Whether the Linux process environment selects X11 (rather than Wayland or no display),
/// matching `winit`'s Unix backend selection before the primary window handle exists.
#[cfg(target_os = "linux")]
pub(crate) fn is_x11_session() -> bool {
    is_x11_session_from(|name| std::env::var(name).ok())
}

#[cfg(any(target_os = "linux", test))]
fn is_x11_session_from(get: impl Fn(&str) -> Option<String>) -> bool {
    let has = |name| get(name).is_some_and(|value| !value.is_empty());
    if let Some(backend) = get("WINIT_UNIX_BACKEND") {
        if backend.eq_ignore_ascii_case("x11") {
            return has("DISPLAY");
        }
        if backend.eq_ignore_ascii_case("wayland") {
            return false;
        }
    }
    has("DISPLAY") && !has("WAYLAND_DISPLAY") && !has("WAYLAND_SOCKET")
}

/// Whether `XMODIFIERS` configures an external XIM server (such as `@im=ibus` or `@im=fcitx5`)
/// that is actively registered on the current X11 display (`XIM_SERVERS` property on the root
/// window with a live selection owner for `@server=<name>`). Returns `false` when `XMODIFIERS` is
/// unset / `@im=local` / `@im=none` or when no XIM server owns `@server=<name>` on the display.
#[cfg(target_os = "linux")]
pub(crate) fn has_active_external_xim() -> bool {
    let env_val = std::env::var("XMODIFIERS").ok();
    let Some(name) = external_xim_server_name(env_val.as_deref()) else {
        return false;
    };
    is_xim_server_registered_on_x11(name)
}

#[cfg(target_os = "linux")]
fn is_xim_server_registered_on_x11(server_name: &str) -> bool {
    use x11rb::{
        connection::Connection as _,
        protocol::xproto::{AtomEnum, ConnectionExt as _},
    };
    let Ok((conn, screen_num)) = x11rb::connect(None) else {
        return false;
    };
    let Some(screen) = conn.setup().roots.get(screen_num) else {
        return false;
    };
    let server_atom_name = format!("@server={server_name}");
    let Ok(server_cookie) = conn.intern_atom(true, server_atom_name.as_bytes()) else {
        return false;
    };
    let Ok(list_cookie) = conn.intern_atom(true, b"XIM_SERVERS") else {
        return false;
    };
    let Ok(server_reply) = server_cookie.reply() else {
        return false;
    };
    let Ok(list_reply) = list_cookie.reply() else {
        return false;
    };
    if server_reply.atom == 0 || list_reply.atom == 0 {
        return false;
    }
    let Ok(owner_cookie) = conn.get_selection_owner(server_reply.atom) else {
        return false;
    };
    let Ok(prop_cookie) =
        conn.get_property(false, screen.root, list_reply.atom, AtomEnum::ATOM, 0, 1024)
    else {
        return false;
    };
    let Ok(owner_reply) = owner_cookie.reply() else {
        return false;
    };
    if owner_reply.owner == 0 {
        return false;
    }
    let Ok(prop_reply) = prop_cookie.reply() else {
        return false;
    };
    prop_reply
        .value32()
        .is_some_and(|mut atoms| atoms.any(|atom| atom == server_reply.atom))
}

#[cfg(any(target_os = "linux", test))]
fn external_xim_server_name(xmodifiers: Option<&str>) -> Option<&str> {
    let raw = xmodifiers?;
    for part in raw.split('@').skip(1) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        if key != "im" && key != "server" {
            continue;
        }
        let name = value.trim();
        if !name.is_empty()
            && !name.eq_ignore_ascii_case("local")
            && !name.eq_ignore_ascii_case("none")
        {
            return Some(name);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_window_helpers_are_safe_noops() {
        discard_marked_text(ImeWindow::None);
        finish_external_commit(ImeWindow::None);
    }

    #[test]
    fn linux_x11_session_detection_respects_display_wayland_and_override() {
        let env = |pairs: &[(&str, &str)]| {
            let map: std::collections::HashMap<String, String> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            move |name: &str| map.get(name).cloned()
        };
        assert!(is_x11_session_from(env(&[("DISPLAY", ":0")])));
        assert!(!is_x11_session_from(env(&[])));
        assert!(!is_x11_session_from(env(&[
            ("DISPLAY", ":0"),
            ("WAYLAND_DISPLAY", "wayland-0"),
        ])));
        assert!(!is_x11_session_from(env(&[
            ("DISPLAY", ":0"),
            ("WAYLAND_SOCKET", "3"),
        ])));
        assert!(is_x11_session_from(env(&[
            ("DISPLAY", ":0"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("WINIT_UNIX_BACKEND", "x11"),
        ])));
        assert!(!is_x11_session_from(env(&[
            ("DISPLAY", ":0"),
            ("WINIT_UNIX_BACKEND", "wayland"),
        ])));
    }

    #[test]
    fn external_xim_detection_distinguishes_local_and_configured_servers() {
        assert_eq!(external_xim_server_name(None), None);
        assert_eq!(external_xim_server_name(Some("")), None);
        assert_eq!(external_xim_server_name(Some("@im=")), None);
        assert_eq!(external_xim_server_name(Some("@im=local")), None);
        assert_eq!(external_xim_server_name(Some("@im=none")), None);
        assert_eq!(external_xim_server_name(Some("@im=ibus")), Some("ibus"));
        assert_eq!(external_xim_server_name(Some("@im=fcitx5")), Some("fcitx5"));
        assert_eq!(external_xim_server_name(Some("@server=ibus")), Some("ibus"));
    }
}
