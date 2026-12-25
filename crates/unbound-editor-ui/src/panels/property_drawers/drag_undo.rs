//! Coalesced live-drag Undo helpers and `PropTarget` edit dispatch for components and assets.

use crate::{
    bridge::{EditorBridge, NativeGuiCommand, RefreshFlags},
    state::{LiveDragUndoState, PickerTarget},
    widgets::DragChange,
};
use serde_json::Value;
use std::time::{Duration, Instant};

const LIVE_DRAG_PREVIEW_INTERVAL: Duration = Duration::from_millis(40);

/// Flushes any pending abandoned-drag write (saving dirty assets if needed) and closes an open
/// live-drag undo group.
fn close_abandoned_drag(prev: LiveDragUndoState, bridge: &EditorBridge) {
    if let Some(mut final_cmd) = prev.pending_abandon_cmd {
        if let NativeGuiCommand::AssetPropertySet { save, .. } = &mut final_cmd {
            *save = true;
        }
        bridge.coalesce_command(prev.key, final_cmd, prev.label.clone(), prev.refresh);
    }
    if let Some((pair_key, mut pair_cmd)) = prev.pending_abandon_pair {
        if let NativeGuiCommand::AssetPropertySet { save, .. } = &mut pair_cmd {
            *save = true;
        }
        bridge.coalesce_command(pair_key, pair_cmd, prev.label, prev.refresh);
    }
    if prev.undo_group_open {
        bridge.send_command(
            NativeGuiCommand::UndoEndGroup { collapse: true },
            "End Drag Undo",
            RefreshFlags::new(false, true, false),
        );
    }
}

/// Closes an active live-drag undo group if one is open (e.g. if pointer was released outside
/// the widget that started the drag).
pub fn finish_live_drag_if_pointer_up(
    active_live_drag: &mut Option<LiveDragUndoState>,
    pointer_any_down: bool,
    bridge: &EditorBridge,
) {
    if !pointer_any_down && let Some(prev) = active_live_drag.take() {
        close_abandoned_drag(prev, bridge);
    }
}

/// Coalesces continuous drag edits into throttled live preview writes inside a single Undo group
/// and commits the final value + collapsed Undo step on pointer release. Discrete edits (keyboard
/// entry, checkbox toggles, combo picks) commit immediately as one Undo step.
#[allow(clippy::too_many_arguments)]
pub fn commit_coalesced_edit(
    active_live_drag: &mut Option<LiveDragUndoState>,
    bridge: &EditorBridge,
    drag_key: &str,
    undo_group_name: &str,
    command: NativeGuiCommand,
    change: DragChange,
    refresh: RefreshFlags,
) {
    if change.dragging {
        if !change.changed {
            return;
        }
        let now = Instant::now();
        let need_open = active_live_drag.as_ref().is_none_or(|d| d.key != drag_key);
        let is_asset_prop = matches!(command, NativeGuiCommand::AssetPropertySet { .. });
        if need_open {
            if let Some(prev) = active_live_drag.take() {
                close_abandoned_drag(prev, bridge);
            }
            bridge.send_command(
                NativeGuiCommand::UndoBeginGroup {
                    name: undo_group_name.to_string(),
                },
                "Begin Drag Undo",
                RefreshFlags::NONE,
            );
            let pending_abandon_cmd = is_asset_prop.then(|| command.clone());
            bridge.coalesce_command(drag_key, command, undo_group_name, RefreshFlags::NONE);
            *active_live_drag = Some(LiveDragUndoState {
                key: drag_key.to_string(),
                label: undo_group_name.to_string(),
                undo_group_open: true,
                last_preview_sent: now,
                pending_abandon_cmd,
                pending_abandon_pair: None,
                refresh,
            });
        } else if let Some(cur) = active_live_drag.as_mut() {
            if now.saturating_duration_since(cur.last_preview_sent) >= LIVE_DRAG_PREVIEW_INTERVAL {
                cur.pending_abandon_cmd = is_asset_prop.then(|| command.clone());
                bridge.coalesce_command(drag_key, command, undo_group_name, RefreshFlags::NONE);
                cur.last_preview_sent = now;
            } else {
                // Keep the newest throttled value so an abandoned drag never drops the final delta.
                cur.pending_abandon_cmd = Some(command);
            }
        }
        return;
    }

    if change.stopped {
        let was_active = active_live_drag.as_ref().is_some_and(|d| d.key == drag_key);
        if was_active || change.changed {
            bridge.coalesce_command(drag_key, command, undo_group_name, refresh);
        }
        if was_active
            && let Some(prev) = active_live_drag.take()
            && prev.undo_group_open
        {
            bridge.send_command(
                NativeGuiCommand::UndoEndGroup { collapse: true },
                "End Drag Undo",
                RefreshFlags::NONE,
            );
        }
        return;
    }

    if change.changed {
        if active_live_drag.as_ref().is_some_and(|d| d.key == drag_key)
            && let Some(prev) = active_live_drag.take()
            && prev.undo_group_open
        {
            bridge.send_command(
                NativeGuiCommand::UndoEndGroup { collapse: true },
                "End Drag Undo",
                RefreshFlags::NONE,
            );
        }
        bridge.send_command(command, undo_group_name, refresh);
    }
}

/// Coalesces two coupled drag writes (such as stretched `RectTransform` `m_AnchoredPosition` and
/// `m_SizeDelta`) under ONE shared Undo group so interactive inset dragging never thrashes Undo
/// groups or drops either property on release.
#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_coalesced_pair(
    active_live_drag: &mut Option<LiveDragUndoState>,
    bridge: &EditorBridge,
    group_key: &str,
    undo_group_name: &str,
    key_a: &str,
    cmd_a: NativeGuiCommand,
    key_b: &str,
    cmd_b: NativeGuiCommand,
    change: DragChange,
    refresh: RefreshFlags,
) {
    if change.dragging {
        if !change.changed {
            return;
        }
        let now = Instant::now();
        let need_open = active_live_drag.as_ref().is_none_or(|d| d.key != group_key);
        if need_open {
            if let Some(prev) = active_live_drag.take() {
                close_abandoned_drag(prev, bridge);
            }
            bridge.send_command(
                NativeGuiCommand::UndoBeginGroup {
                    name: undo_group_name.to_string(),
                },
                "Begin Drag Undo",
                RefreshFlags::NONE,
            );
            bridge.coalesce_command(key_a, cmd_a, undo_group_name, RefreshFlags::NONE);
            bridge.coalesce_command(key_b, cmd_b, undo_group_name, RefreshFlags::NONE);
            *active_live_drag = Some(LiveDragUndoState {
                key: group_key.to_string(),
                label: undo_group_name.to_string(),
                undo_group_open: true,
                last_preview_sent: now,
                pending_abandon_cmd: None,
                pending_abandon_pair: None,
                refresh,
            });
        } else if let Some(cur) = active_live_drag.as_mut() {
            if now.saturating_duration_since(cur.last_preview_sent) >= LIVE_DRAG_PREVIEW_INTERVAL {
                cur.pending_abandon_cmd = None;
                cur.pending_abandon_pair = None;
                bridge.coalesce_command(key_a, cmd_a, undo_group_name, RefreshFlags::NONE);
                bridge.coalesce_command(key_b, cmd_b, undo_group_name, RefreshFlags::NONE);
                cur.last_preview_sent = now;
            } else {
                cur.pending_abandon_cmd = Some(cmd_a);
                cur.pending_abandon_pair = Some((key_b.to_string(), cmd_b));
            }
        }
        return;
    }

    if change.stopped {
        let was_active = active_live_drag
            .as_ref()
            .is_some_and(|d| d.key == group_key);
        if was_active || change.changed {
            bridge.coalesce_command(key_a, cmd_a, undo_group_name, RefreshFlags::NONE);
            bridge.coalesce_command(key_b, cmd_b, undo_group_name, refresh);
        }
        if was_active
            && let Some(prev) = active_live_drag.take()
            && prev.undo_group_open
        {
            bridge.send_command(
                NativeGuiCommand::UndoEndGroup { collapse: true },
                "End Drag Undo",
                RefreshFlags::NONE,
            );
        }
        return;
    }

    if change.changed {
        if active_live_drag
            .as_ref()
            .is_some_and(|d| d.key == group_key)
            && let Some(prev) = active_live_drag.take()
            && prev.undo_group_open
        {
            bridge.send_command(
                NativeGuiCommand::UndoEndGroup { collapse: true },
                "End Drag Undo",
                RefreshFlags::NONE,
            );
        }
        bridge.send_command(
            NativeGuiCommand::UndoBeginGroup {
                name: undo_group_name.to_string(),
            },
            "Begin Pair Undo",
            RefreshFlags::NONE,
        );
        bridge.send_command(cmd_a, undo_group_name, RefreshFlags::NONE);
        bridge.send_command(cmd_b, undo_group_name, refresh);
        bridge.send_command(
            NativeGuiCommand::UndoEndGroup { collapse: true },
            "End Pair Undo",
            RefreshFlags::NONE,
        );
    }
}

/// Identifies whether a serialized property edit targets a scene Component/GameObject or an Asset.
#[derive(Clone, Copy, Debug)]
pub enum PropTarget<'a> {
    Component {
        go_id: &'a str,
        comp_id: &'a str,
        extra_comp_ids: &'a [String],
        comp_type: &'a str,
        is_prefab_instance: bool,
    },
    Asset {
        asset_path: &'a str,
    },
}

impl<'a> PropTarget<'a> {
    pub(crate) fn id_key(self) -> &'a str {
        match self {
            Self::Component { comp_id, .. } => comp_id,
            Self::Asset { asset_path } => asset_path,
        }
    }

    pub(crate) fn commit_drag(
        self,
        active_live_drag: &mut Option<LiveDragUndoState>,
        bridge: &EditorBridge,
        prop_path: &str,
        value: Value,
        label: &str,
        change: DragChange,
    ) {
        self.commit_coalesced(active_live_drag, bridge, prop_path, value, label, change);
    }

    pub(crate) fn commit_value(
        self,
        bridge: &EditorBridge,
        prop_path: &str,
        value: Value,
        label: &str,
    ) {
        self.commit(bridge, prop_path, value, label);
    }

    pub(super) fn picker_target(self) -> PickerTarget {
        match self {
            Self::Component {
                comp_id,
                extra_comp_ids,
                ..
            } => {
                if extra_comp_ids.is_empty() {
                    PickerTarget::Component(comp_id.to_string())
                } else {
                    let mut all = Vec::with_capacity(1 + extra_comp_ids.len());
                    all.push(comp_id.to_string());
                    all.extend_from_slice(extra_comp_ids);
                    PickerTarget::MultiComponent(all)
                }
            }
            Self::Asset { asset_path } => PickerTarget::Asset(asset_path.to_string()),
        }
    }

    fn make_component_cmd(
        comp_id: &str,
        extra_comp_ids: &[String],
        prop_path: &str,
        value: Value,
    ) -> NativeGuiCommand {
        if extra_comp_ids.is_empty() {
            NativeGuiCommand::PropertySet {
                target_id: comp_id.to_string(),
                property_path: prop_path.to_string(),
                value,
                undo_group_name: None,
            }
        } else {
            let mut target_ids = Vec::with_capacity(1 + extra_comp_ids.len());
            target_ids.push(comp_id.to_string());
            target_ids.extend_from_slice(extra_comp_ids);
            NativeGuiCommand::MultiPropertySet {
                target_ids,
                property_path: prop_path.to_string(),
                value,
                undo_group_name: None,
            }
        }
    }

    pub(super) fn commit_coalesced(
        self,
        active_live_drag: &mut Option<LiveDragUndoState>,
        bridge: &EditorBridge,
        prop_path: &str,
        value: Value,
        label: &str,
        change: DragChange,
    ) {
        let drag_key = format!("prop::{}::{prop_path}", self.id_key());
        match self {
            Self::Component {
                comp_id,
                extra_comp_ids,
                ..
            } => {
                commit_coalesced_edit(
                    active_live_drag,
                    bridge,
                    &drag_key,
                    label,
                    Self::make_component_cmd(comp_id, extra_comp_ids, prop_path, value),
                    change,
                    RefreshFlags::new(false, true, false),
                );
            }
            Self::Asset { asset_path } => {
                commit_coalesced_edit(
                    active_live_drag,
                    bridge,
                    &drag_key,
                    label,
                    NativeGuiCommand::AssetPropertySet {
                        path: asset_path.to_string(),
                        property_path: prop_path.to_string(),
                        value,
                        save: !change.dragging,
                    },
                    change,
                    RefreshFlags::new(false, true, true),
                );
            }
        }
    }

    pub(super) fn commit(self, bridge: &EditorBridge, prop_path: &str, value: Value, label: &str) {
        match self {
            Self::Component {
                comp_id,
                extra_comp_ids,
                ..
            } => {
                bridge.send_command(
                    Self::make_component_cmd(comp_id, extra_comp_ids, prop_path, value),
                    label,
                    RefreshFlags::new(false, true, false),
                );
            }
            Self::Asset { asset_path } => {
                bridge.send_command(
                    NativeGuiCommand::AssetPropertySet {
                        path: asset_path.to_string(),
                        property_path: prop_path.to_string(),
                        value,
                        save: true,
                    },
                    label,
                    RefreshFlags::new(false, true, true),
                );
            }
        }
    }
}
