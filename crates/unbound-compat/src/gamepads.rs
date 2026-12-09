//! Per-family SDL game controller mapping overrides layered over the upstream
//! `SDL_GameControllerDB` (`data/profiles/sdl-gamecontrollerdb.txt`).
use crate::MeasuredFamily;

/// Minimal explicit mapping overrides matching measured Unity Editor controller device names on
/// Linux (matches the Unity 6000.0.71f1 Editor, `tests/projects/gamepad`).
const OVERRIDES_6000_0: &[&str] = &[
    "030000005e0400008e02000010010000,X360 Controller,a:b0,b:b1,back:b6,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,dpup:h0.1,guide:b8,leftshoulder:b4,leftstick:b9,lefttrigger:a2,leftx:a0,lefty:a1,rightshoulder:b5,rightstick:b10,righttrigger:a5,rightx:a3,righty:a4,start:b7,x:b2,y:b3,platform:Linux,",
];

/// Explicit SDL mapping lines applied after the upstream controller database for `family`.
/// Unmeasured families get no overrides and use the upstream database as-is.
pub fn sdl_controller_overrides(family: &str) -> &'static [&'static str] {
    match MeasuredFamily::from_family(family) {
        Some(MeasuredFamily::Unity6000_0) => OVERRIDES_6000_0,
        None => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_family_gets_xbox_360_name_override() {
        let overrides = sdl_controller_overrides("6000.0");
        assert!(
            overrides
                .iter()
                .any(|line| line.starts_with("030000005e0400008e02000010010000,X360 Controller,"))
        );
    }

    #[test]
    fn unmeasured_family_has_no_overrides() {
        assert!(sdl_controller_overrides("6000.3").is_empty());
        assert!(sdl_controller_overrides("2022.3").is_empty());
        assert!(sdl_controller_overrides("").is_empty());
    }
}
