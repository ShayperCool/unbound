//! The X11 keyboard map behind the window's Input System keyboard.
use crate::KeyEvent;
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
};
use x11rb::{
    connection::Connection as _,
    protocol::{Event, xkb, xkb::ConnectionExt as _, xproto, xproto::ConnectionExt as _},
    rust_connection::RustConnection,
};

static CONNECTION: Mutex<Option<RustConnection>> = Mutex::new(None);
/// Per-XKB-group uncomposed `(unshifted, shifted)` characters keyed by Unity `KeyCode`, together
/// with the active XKB group index and locked CapsLock state (updated on startup, XKB map changes,
/// and `XkbStateNotify` without emitting Input System configuration events).
struct UncomposedState {
    groups: [HashMap<u16, (Option<char>, Option<char>)>; 4],
    active_group: u8,
    caps_locked: bool,
}
static UNCOMPOSED_STATE: Mutex<Option<UncomposedState>> = Mutex::new(None);
const CORE_KEYBOARD: xkb::DeviceSpec = 256;

/// Returns the active X11 XKB layout group's uncomposed character for `unity_key` at the
/// effective shift/CapsLock level, or `None` if unavailable or non-printable.
pub(crate) fn uncomposed_char(unity_key: u16, shifted: bool) -> Option<char> {
    let guard = UNCOMPOSED_STATE.lock().unwrap();
    let state = guard.as_ref()?;
    let group_idx = usize::from(state.active_group).min(3);
    let pair = state.groups[group_idx].get(&unity_key).copied()?;
    resolve_uncomposed_char(pair, shifted, state.caps_locked)
}

fn resolve_uncomposed_char(
    (unshifted, shift_ch): (Option<char>, Option<char>),
    shifted: bool,
    caps_locked: bool,
) -> Option<char> {
    let effective_shifted = if caps_locked && unshifted.is_some_and(char::is_alphabetic) {
        !shifted
    } else {
        shifted
    };
    if effective_shifted {
        shift_ch.or(unshifted)
    } else {
        unshifted
    }
}

pub(crate) fn initialize() {
    // Match the window backend's X11 display selection (including `WINIT_UNIX_BACKEND=x11`).
    if !crate::host_ime::is_x11_session() {
        return;
    }
    match connect() {
        Ok(connection) => *CONNECTION.lock().unwrap() = Some(connection),
        Err(error) => tracing::warn!("X11 keyboard configuration is unavailable: {error:#}"),
    }
}

fn connect() -> Result<RustConnection> {
    let (connection, _) = x11rb::connect(None)?;
    anyhow::ensure!(
        connection.xkb_use_extension(1, 0)?.reply()?.supported,
        "the X server has no XKB extension"
    );
    let mask = xkb::EventType::NEW_KEYBOARD_NOTIFY | xkb::EventType::MAP_NOTIFY;
    let map_parts = xkb::MapPart::KEY_TYPES
        | xkb::MapPart::KEY_SYMS
        | xkb::MapPart::MODIFIER_MAP
        | xkb::MapPart::EXPLICIT_COMPONENTS
        | xkb::MapPart::KEY_ACTIONS
        | xkb::MapPart::KEY_BEHAVIORS
        | xkb::MapPart::VIRTUAL_MODS
        | xkb::MapPart::VIRTUAL_MOD_MAP;
    let state_parts = xkb::StatePart::GROUP_STATE | xkb::StatePart::MODIFIER_LOCK;
    let aux = xkb::SelectEventsAux {
        state_notify: Some(xkb::SelectEventsAuxStateNotify {
            affect_state: state_parts,
            state_details: state_parts,
        }),
        ..Default::default()
    };
    connection
        .xkb_select_events(
            CORE_KEYBOARD,
            xkb::EventType::default(),
            mask,
            map_parts,
            map_parts,
            &aux,
        )?
        .check()?;
    refresh(&connection)?;
    Ok(connection)
}

/// Input System configuration notifications are delivered before the next frame's key events.
/// The X11 read is nonblocking. Map queries occur only when a change was received.
/// Active group and CapsLock state notifications update only the uncomposed dead-key cache
/// without altering Input System configuration state.
pub(crate) fn configuration_events(events: &mut Vec<KeyEvent>) {
    let mut active = CONNECTION.lock().unwrap();
    let Some(connection) = active.as_ref() else {
        return;
    };
    let start = events.len();
    loop {
        match connection.poll_for_event() {
            Ok(Some(
                Event::XkbNewKeyboardNotify(_) | Event::XkbMapNotify(_) | Event::MappingNotify(_),
            )) => {
                events.push(KeyEvent::CONFIGURATION_CHANGED);
            }
            Ok(Some(Event::XkbStateNotify(state))) => {
                if let Some(uncomposed) = UNCOMPOSED_STATE.lock().unwrap().as_mut() {
                    uncomposed.active_group = u8::from(state.group);
                    uncomposed.caps_locked = state.locked_mods.contains(xproto::ModMask::LOCK);
                }
            }
            Ok(Some(_)) => continue,
            Ok(None) => break,
            Err(error) => {
                tracing::warn!("X11 keyboard configuration connection ended: {error}");
                *active = None;
                return;
            }
        }
    }
    if events.len() != start
        && let Err(error) = refresh(connection)
    {
        tracing::warn!("reading the updated X11 keyboard map: {error:#}");
    }
}

fn refresh(connection: &RustConnection) -> Result<()> {
    let state = connection.xkb_get_state(CORE_KEYBOARD)?.reply()?;
    let group = u8::from(state.group);
    let caps_locked = state.locked_mods.contains(xproto::ModMask::LOCK);
    let names = connection
        .xkb_get_names(
            CORE_KEYBOARD,
            xkb::NameDetail::GROUP_NAMES | xkb::NameDetail::KEY_NAMES,
        )?
        .reply()?;
    let layout = names.value_list.groups.as_ref().and_then(|atoms| {
        let mask = u8::from(names.group_names);
        let group_bit = 1u8.checked_shl(u32::from(group))?;
        (mask & group_bit != 0)
            .then(|| atoms.get((mask & (group_bit - 1)).count_ones() as usize))
            .flatten()
            .copied()
    });
    let layout = layout
        .map(|atom| -> Result<String> {
            let name = connection.get_atom_name(atom)?.reply()?.name;
            Ok(String::from_utf8_lossy(&name).into_owned())
        })
        .transpose()?;

    // Only the key mapping is requested, so the partial-range fields are unused.
    let mapping = connection
        .xkb_get_map(
            CORE_KEYBOARD,
            xkb::MapPart::KEY_SYMS,
            xkb::MapPart::default(),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            xkb::VMod::default(),
            0,
            0,
            0,
            0,
            0,
            0,
        )?
        .reply()?;
    let rows = mapping
        .map
        .syms_rtrn
        .context("XKB did not return the key mapping")?;
    let mut labels = BTreeMap::new();
    let mut groups: [HashMap<u16, (Option<char>, Option<char>)>; 4] = Default::default();
    for (index, name) in names
        .value_list
        .key_names
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        let code = usize::from(names.first_key) + index;
        let Some(row) = code
            .checked_sub(usize::from(mapping.first_key_sym))
            .and_then(|i| rows.get(i))
        else {
            continue;
        };
        if let Some(unity) = unity_key_from_xkb_name(name.name) {
            for (g, map) in groups.iter_mut().enumerate() {
                let level0 = level_char(row, g, 0);
                let level1 = level_char(row, g, 1);
                if level0.is_some() || level1.is_some() {
                    map.insert(unity, (level0, level1));
                }
            }
        }
        let Some(key) = input_system_key(name.name) else {
            continue;
        };
        let Some(key_value) = level_value(row, usize::from(group), 0) else {
            continue;
        };
        let Some(character) = xkeysym::Keysym::new(key_value)
            .key_char()
            .filter(|ch| !ch.is_control())
        else {
            continue;
        };
        // Display names use uppercase letters, without expanding one key into multiple characters.
        let mut uppercase = character.to_uppercase();
        let first = uppercase.next().unwrap_or(character);
        labels.insert(
            key,
            if uppercase.next().is_some() {
                character
            } else {
                first
            }
            .to_string(),
        );
    }
    *UNCOMPOSED_STATE.lock().unwrap() = Some(UncomposedState {
        groups,
        active_group: group,
        caps_locked,
    });
    unbound_runtime::keyboard_config::publish(layout, labels);
    Ok(())
}

fn level_value(row: &xkb::KeySymMap, group: usize, level: usize) -> Option<u32> {
    // The XKB group_info field holds the group count and the out-of-range group rule.
    let count = usize::from(row.group_info & 0x0f);
    if count == 0 {
        return None;
    }
    let width = usize::from(row.width);
    if level >= width {
        return None;
    }
    let effective = if group < count {
        group
    } else {
        match row.group_info & 0xc0 {
            0x40 => count - 1,
            0x80 => {
                let redirected = usize::from((row.group_info & 0x30) >> 4);
                if redirected < count { redirected } else { 0 }
            }
            _ => group % count,
        }
    };
    row.syms.get(effective * width + level).copied()
}

fn level_char(row: &xkb::KeySymMap, group: usize, level: usize) -> Option<char> {
    let sym = level_value(row, group, level)?;
    xkeysym::Keysym::new(sym)
        .key_char()
        .filter(|ch| !ch.is_control())
}

fn unity_key_from_xkb_name(name: [u8; 4]) -> Option<u16> {
    match &name {
        b"SPCE" => return Some(32),
        b"TLDE" => return Some(96),
        b"AE11" => return Some(45),
        b"AE12" => return Some(61),
        b"AD11" => return Some(91),
        b"AD12" => return Some(93),
        b"BKSL" => return Some(92),
        b"AC10" => return Some(59),
        b"AC11" => return Some(39),
        b"AB08" => return Some(44),
        b"AB09" => return Some(46),
        b"AB10" => return Some(47),
        _ => {}
    }
    let [_, _, tens, ones] = name;
    if !tens.is_ascii_digit() || !ones.is_ascii_digit() {
        return None;
    }
    let index = usize::from((tens - b'0') * 10 + (ones - b'0')).checked_sub(1)?;
    match &name[..2] {
        b"AE" if index < 10 => Some(if index == 9 { 48 } else { 49 + index as u16 }),
        b"AD" => b"qwertyuiop".get(index).map(|&b| u16::from(b)),
        b"AC" => b"asdfghjkl".get(index).map(|&b| u16::from(b)),
        b"AB" => b"zxcvbnm".get(index).map(|&b| u16::from(b)),
        _ => None,
    }
}

fn input_system_key(name: [u8; 4]) -> Option<u8> {
    // Input System keys identify physical positions. XKB names are independent of the layout.
    let special = match &name {
        b"TLDE" => 4,
        b"AC11" => 5,
        b"AC10" => 6,
        b"AB08" => 7,
        b"AB09" => 8,
        b"AB10" => 9,
        b"BKSL" => 10,
        b"AD11" => 11,
        b"AD12" => 12,
        b"AE11" => 13,
        b"AE12" => 14,
        b"LSGT" => 106,
        _ => 0,
    };
    if special != 0 {
        return Some(special);
    }
    let [_, _, tens, ones] = name;
    if !tens.is_ascii_digit() || !ones.is_ascii_digit() {
        return None;
    }
    let index = usize::from((tens - b'0') * 10 + (ones - b'0')).checked_sub(1)?;
    let row: &[u8] = match &name[..2] {
        b"AD" => b"QWERTYUIOP",
        b"AC" => b"ASDFGHJKL",
        b"AB" => b"ZXCVBNM",
        b"AE" => return (index < 10).then_some(41 + index as u8),
        _ => return None,
    };
    row.get(index).map(|letter| 15 + (letter - b'A'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xkb_key_names_map_to_unity_key_codes() {
        assert_eq!(unity_key_from_xkb_name(*b"AD03"), Some(u16::from(b'e')));
        assert_eq!(unity_key_from_xkb_name(*b"AC01"), Some(u16::from(b'a')));
        assert_eq!(unity_key_from_xkb_name(*b"AB07"), Some(u16::from(b'm')));
        assert_eq!(unity_key_from_xkb_name(*b"AE01"), Some(u16::from(b'1')));
        assert_eq!(unity_key_from_xkb_name(*b"AE10"), Some(u16::from(b'0')));
        assert_eq!(unity_key_from_xkb_name(*b"SPCE"), Some(u16::from(b' ')));
        assert_eq!(unity_key_from_xkb_name(*b"AC11"), Some(u16::from(b'\'')));
        assert_eq!(unity_key_from_xkb_name(*b"FK01"), None);
    }

    #[test]
    fn uncomposed_char_resolution_honors_shift_and_caps_lock() {
        let letter = (Some('e'), Some('E'));
        assert_eq!(resolve_uncomposed_char(letter, false, false), Some('e'));
        assert_eq!(resolve_uncomposed_char(letter, true, false), Some('E'));
        assert_eq!(resolve_uncomposed_char(letter, false, true), Some('E'));
        assert_eq!(resolve_uncomposed_char(letter, true, true), Some('e'));
        let digit = (Some('1'), Some('!'));
        assert_eq!(resolve_uncomposed_char(digit, false, true), Some('1'));
        assert_eq!(resolve_uncomposed_char(digit, true, true), Some('!'));
    }
}
