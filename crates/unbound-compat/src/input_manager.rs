//! Default `ProjectSettings/InputManager.asset` generation from structured axis tables.
//!
//! Matches the Unity 6000.0.71f1 Editor's default 18 axes (`tests/projects/inputdefaults`).
use std::fmt::Write;
use std::sync::OnceLock;

/// Unity `InputAxis` `type` enum values in `InputManager.asset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum AxisType {
    KeyOrMouseButton = 0,
    MouseMovement = 1,
    JoystickAxis = 2,
}

/// One default axis entry in `InputManager.asset` (`m_Axes`).
#[derive(Debug, Clone, Copy)]
struct DefaultAxis {
    name: &'static str,
    negative_button: &'static str,
    positive_button: &'static str,
    alt_negative_button: &'static str,
    alt_positive_button: &'static str,
    gravity: f32,
    dead: f32,
    sensitivity: f32,
    snap: bool,
    invert: bool,
    axis_type: AxisType,
    axis: u8,
    joy_num: u8,
}

impl DefaultAxis {
    const fn directional_key(
        name: &'static str,
        negative_button: &'static str,
        positive_button: &'static str,
        alt_negative_button: &'static str,
        alt_positive_button: &'static str,
    ) -> Self {
        Self {
            name,
            negative_button,
            positive_button,
            alt_negative_button,
            alt_positive_button,
            gravity: 3.0,
            dead: 0.001,
            sensitivity: 3.0,
            snap: true,
            invert: false,
            axis_type: AxisType::KeyOrMouseButton,
            axis: 0,
            joy_num: 0,
        }
    }

    const fn button(
        name: &'static str,
        positive_button: &'static str,
        alt_positive_button: &'static str,
    ) -> Self {
        Self {
            name,
            negative_button: "",
            positive_button,
            alt_negative_button: "",
            alt_positive_button,
            gravity: 1000.0,
            dead: 0.001,
            sensitivity: 1000.0,
            snap: false,
            invert: false,
            axis_type: AxisType::KeyOrMouseButton,
            axis: 0,
            joy_num: 0,
        }
    }

    const fn mouse(name: &'static str, axis: u8) -> Self {
        Self {
            name,
            negative_button: "",
            positive_button: "",
            alt_negative_button: "",
            alt_positive_button: "",
            gravity: 0.0,
            dead: 0.0,
            sensitivity: 0.1,
            snap: false,
            invert: false,
            axis_type: AxisType::MouseMovement,
            axis,
            joy_num: 0,
        }
    }

    const fn joystick(name: &'static str, axis: u8, invert: bool) -> Self {
        Self {
            name,
            negative_button: "",
            positive_button: "",
            alt_negative_button: "",
            alt_positive_button: "",
            gravity: 0.0,
            dead: 0.19,
            sensitivity: 1.0,
            snap: false,
            invert,
            axis_type: AxisType::JoystickAxis,
            axis,
            joy_num: 0,
        }
    }
}

/// The 18 default axes written by Unity 6000.0 when a project has no `InputManager.asset`.
const AXES_6000_0: &[DefaultAxis] = &[
    DefaultAxis::directional_key("Horizontal", "left", "right", "a", "d"),
    DefaultAxis::directional_key("Vertical", "down", "up", "s", "w"),
    DefaultAxis::button("Fire1", "left ctrl", "mouse 0"),
    DefaultAxis::button("Fire2", "left alt", "mouse 1"),
    DefaultAxis::button("Fire3", "left shift", "mouse 2"),
    DefaultAxis::button("Jump", "space", ""),
    DefaultAxis::mouse("Mouse X", 0),
    DefaultAxis::mouse("Mouse Y", 1),
    DefaultAxis::mouse("Mouse ScrollWheel", 2),
    DefaultAxis::joystick("Horizontal", 0, false),
    DefaultAxis::joystick("Vertical", 1, true),
    DefaultAxis::button("Fire1", "joystick button 0", ""),
    DefaultAxis::button("Fire2", "joystick button 1", ""),
    DefaultAxis::button("Fire3", "joystick button 2", ""),
    DefaultAxis::button("Jump", "joystick button 3", ""),
    DefaultAxis::button("Submit", "return", "joystick button 0"),
    DefaultAxis::button("Submit", "enter", "space"),
    DefaultAxis::button("Cancel", "escape", "joystick button 1"),
];

fn render_input_manager(axes: &[DefaultAxis], use_physical_keys: bool) -> String {
    let mut out = String::with_capacity(6000);
    out.push_str("%YAML 1.1\n");
    out.push_str("%TAG !u! tag:unity3d.com,2011:\n");
    out.push_str("--- !u!13 &1\n");
    out.push_str("InputManager:\n");
    out.push_str("  m_ObjectHideFlags: 0\n");
    out.push_str("  serializedVersion: 2\n");
    out.push_str("  m_Axes:\n");
    for axis in axes {
        let _ = writeln!(out, "  - serializedVersion: 3");
        let _ = writeln!(out, "    m_Name: {}", axis.name);
        let _ = writeln!(out, "    descriptiveName: ");
        let _ = writeln!(out, "    descriptiveNegativeName: ");
        let _ = writeln!(out, "    negativeButton: {}", axis.negative_button);
        let _ = writeln!(out, "    positiveButton: {}", axis.positive_button);
        let _ = writeln!(out, "    altNegativeButton: {}", axis.alt_negative_button);
        let _ = writeln!(out, "    altPositiveButton: {}", axis.alt_positive_button);
        let _ = writeln!(out, "    gravity: {}", axis.gravity);
        let _ = writeln!(out, "    dead: {}", axis.dead);
        let _ = writeln!(out, "    sensitivity: {}", axis.sensitivity);
        let _ = writeln!(out, "    snap: {}", u8::from(axis.snap));
        let _ = writeln!(out, "    invert: {}", u8::from(axis.invert));
        let _ = writeln!(out, "    type: {}", axis.axis_type as u8);
        let _ = writeln!(out, "    axis: {}", axis.axis);
        let _ = writeln!(out, "    joyNum: {}", axis.joy_num);
    }
    let _ = writeln!(out, "  m_UsePhysicalKeys: {}", u8::from(use_physical_keys));
    out
}

/// The default `InputManager.asset` text for Unity 6000.0 (cached for zero-allocation reuse).
pub(crate) fn default_6000_0() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| render_input_manager(AXES_6000_0, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FNV-1a 64-bit hash to guard byte-for-byte stability of the rendered Unity YAML.
    fn fnv1a_64(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    #[test]
    fn default_input_manager_matches_unity_6000_0_schema_and_bytes() {
        let text = default_6000_0();
        assert_eq!(text.len(), 5816);
        assert!(!text.contains('\r'));
        assert!(text.ends_with("  m_UsePhysicalKeys: 1\n"));
        assert_eq!(text.matches("  - serializedVersion: 3\n").count(), 18);
        assert_eq!(
            text.lines().take(7).collect::<Vec<_>>(),
            [
                "%YAML 1.1",
                "%TAG !u! tag:unity3d.com,2011:",
                "--- !u!13 &1",
                "InputManager:",
                "  m_ObjectHideFlags: 0",
                "  serializedVersion: 2",
                "  m_Axes:",
            ]
        );
        // Empty string fields keep Unity's single trailing space after ':'.
        assert!(text.contains("    descriptiveName: \n"));
        assert!(text.contains("    negativeButton: \n"));
        assert!(text.contains("    altPositiveButton: \n"));
        // Verify exact byte stability against the measured Unity 6000.0.71f1 output
        // (SHA-256: d0f454ddb880912abcae92e3e12957a7446786ba89e24937e019ff3bbc0d4300).
        assert_eq!(fnv1a_64(text.as_bytes()), 0x71af_6055_e935_c9b6);
    }

    #[test]
    fn profile_default_input_manager_returns_generated_defaults() {
        let profile = crate::Profile::for_version("6000.0.71f1".parse().unwrap()).unwrap();
        assert_eq!(profile.default_input_manager(), default_6000_0());
        let approx = crate::Profile::for_version("6000.3.0f1".parse().unwrap()).unwrap();
        assert_eq!(approx.default_input_manager(), default_6000_0());
    }
}
