//! macOS App Nap opt-out via `NSProcessInfo` activity tokens.
//!
//! When a windowed game session is unfocused, occluded, or running while the display is dimmed or
//! asleep, macOS App Nap can demote the process to background QoS (`PRIO_DARWIN_BG`, `PRI=4`,
//! efficiency cores only) and throttle timers/I/O. Holding an `NSProcessInfo` activity with
//! `NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical` keeps the session
//! out of App Nap and avoids timer coalescing throttling without blocking idle system or display
//! sleep, and releases the activity cleanly on shutdown via [`Drop`].

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

const ACTIVITY_REASON: &str = "Unbound active game session";

/// Activity options for an active game session on macOS: prevents App Nap, background QoS
/// demotion, and timer coalescing while still allowing idle system and display sleep.
const ACTIVITY_OPTIONS: NSActivityOptions = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
    .union(NSActivityOptions::LatencyCritical);

/// RAII guard for a macOS `NSProcessInfo` activity assertion.
///
/// Calls `-[NSProcessInfo endActivity:]` when dropped.
#[must_use = "the macOS App Nap opt-out ends as soon as this guard is dropped"]
pub(crate) struct AppNapGuard {
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl AppNapGuard {
    /// Begins an `NSProcessInfo` activity preventing App Nap until the returned guard is dropped.
    pub(crate) fn begin() -> Self {
        Self::begin_with_reason(ACTIVITY_REASON)
    }

    fn begin_with_reason(reason: &str) -> Self {
        let reason = if reason.is_empty() {
            ACTIVITY_REASON
        } else {
            reason
        };
        autoreleasepool(|_| {
            let process_info = NSProcessInfo::processInfo();
            let ns_reason = NSString::from_str(reason);
            let token = process_info.beginActivityWithOptions_reason(ACTIVITY_OPTIONS, &ns_reason);
            Self { token }
        })
    }
}

impl Drop for AppNapGuard {
    fn drop(&mut self) {
        autoreleasepool(|_| {
            let process_info = NSProcessInfo::processInfo();
            // SAFETY: `self.token` was returned verbatim by
            // `NSProcessInfo::beginActivityWithOptions_reason` on this process and is ended once
            // here before `self.token` is released.
            unsafe {
                process_info.endActivity(&self.token);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_options_prevent_app_nap_without_blocking_idle_sleep() {
        assert!(ACTIVITY_OPTIONS.contains(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep));
        assert!(ACTIVITY_OPTIONS.contains(NSActivityOptions::LatencyCritical));
        assert!(!ACTIVITY_OPTIONS.contains(NSActivityOptions::IdleSystemSleepDisabled));
        assert!(!ACTIVITY_OPTIONS.contains(NSActivityOptions::IdleDisplaySleepDisabled));
    }

    #[test]
    fn app_nap_guard_acquires_and_releases_cleanly() {
        // Sequential acquire/drop cycles (including empty-reason fallback) must not panic or leak.
        for _ in 0..8 {
            let guard = AppNapGuard::begin();
            drop(guard);
        }
        let fallback = AppNapGuard::begin_with_reason("");
        // Overlapping guards should also begin and end independently without interfering.
        let nested = AppNapGuard::begin();
        drop(nested);
        drop(fallback);
    }
}
