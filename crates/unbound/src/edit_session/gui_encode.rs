use serde_json::{Value, json};
use unbound_editor_ui::NativeGuiCommand;
use unbound_runtime::editor_gui_ffi::{BinOpWriter, GuiOpCode, encode_ubi1};

/// Strongly typed `TransformSet` command shared by both the Editor GUI (`NativeGuiCommand`)
/// and the external MCP `transform_set` boundary, encoded into the single `GuiOpCode::TransformSet`
/// binary FFI payload.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TransformSetOp {
    pub id: String,
    pub extra_ids: Vec<String>,
    pub space: String,
    pub position: Option<[f32; 3]>,
    pub local_position: Option<[f32; 3]>,
    pub rotation: Option<[f32; 4]>,
    pub local_rotation: Option<[f32; 4]>,
    pub euler_angles: Option<[f32; 3]>,
    pub local_euler_angles: Option<[f32; 3]>,
    pub local_scale: Option<[f32; 3]>,
    pub pos_mask: u8,
    pub rot_mask: u8,
    pub scale_mask: u8,
    pub undo_group_name: Option<String>,
    pub return_result: bool,
}

/// Encodes a typed [`TransformSetOp`] into the unified `GuiOpCode::TransformSet` binary payload.
pub(super) fn encode_transform_set_op(op: &TransformSetOp) -> (GuiOpCode, Vec<u8>) {
    let mut w = BinOpWriter::new();
    w.write_str(&op.id)
        .write_str(&op.space)
        .write_opt_vec3(op.position)
        .write_opt_vec3(op.local_position)
        .write_opt_vec3(op.euler_angles)
        .write_opt_vec3(op.local_euler_angles)
        .write_opt_vec3(op.local_scale)
        .write_opt_str(op.undo_group_name.as_deref())
        .write_str_slice(&op.extra_ids)
        .write_u8(op.pos_mask)
        .write_u8(op.rot_mask)
        .write_u8(op.scale_mask)
        .write_opt_quat(op.rotation)
        .write_opt_quat(op.local_rotation)
        .write_bool(op.return_result);
    (GuiOpCode::TransformSet, w.finish())
}

/// Parses external MCP `transform_set` JSON arguments at the Rust MCP boundary into the shared
/// typed [`TransformSetOp`] executed over binary FFI (`GuiOpCode::TransformSet`).
pub(super) fn parse_mcp_transform_set(
    args: &Value,
) -> Result<TransformSetOp, (&'static str, String)> {
    let obj = args.as_object().ok_or((
        "invalid_argument",
        "transform_set requires a JSON object arguments payload.".to_string(),
    ))?;

    let id = match obj.get("id") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(Value::Null) | None => {
            return Err((
                "invalid_argument",
                "Missing required string parameter 'id'.".to_string(),
            ));
        }
        Some(Value::String(_)) => {
            return Err((
                "invalid_argument",
                "Missing required string parameter 'id'.".to_string(),
            ));
        }
        Some(_) => {
            return Err((
                "invalid_argument",
                "Parameter 'id' must be a string.".to_string(),
            ));
        }
    };

    let extra_ids = match obj.get("extraIds") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str().filter(|s| !s.is_empty()) else {
                    return Err((
                        "invalid_argument",
                        "Each entry in 'extraIds' must be a non-empty string.".to_string(),
                    ));
                };
                out.push(s.to_string());
            }
            out
        }
        Some(_) => {
            return Err((
                "invalid_argument",
                "Parameter 'extraIds' must be an array of strings.".to_string(),
            ));
        }
    };

    let space = match obj.get("space") {
        None | Some(Value::Null) => "local".to_string(),
        Some(Value::String(s)) => {
            let lower = s.to_ascii_lowercase();
            if lower != "local" && lower != "world" {
                return Err((
                    "invalid_argument",
                    format!("Parameter 'space' must be 'local' or 'world', got '{s}'."),
                ));
            }
            lower
        }
        Some(_) => {
            return Err((
                "invalid_argument",
                "Parameter 'space' must be a string.".to_string(),
            ));
        }
    };

    let position = parse_opt_vec3(obj.get("position"), "position")?;
    let local_position = parse_opt_vec3(obj.get("localPosition"), "localPosition")?;
    let rotation = parse_opt_quat(obj.get("rotation"), "rotation")?;
    let local_rotation = parse_opt_quat(obj.get("localRotation"), "localRotation")?;
    let euler_angles = parse_opt_vec3(obj.get("eulerAngles"), "eulerAngles")?;
    let local_euler_angles = parse_opt_vec3(obj.get("localEulerAngles"), "localEulerAngles")?;
    let local_scale = parse_opt_vec3(obj.get("localScale"), "localScale")?;
    let pos_mask = parse_axis_mask(obj.get("posMask"), "posMask")?;
    let rot_mask = parse_axis_mask(obj.get("rotMask"), "rotMask")?;
    let scale_mask = parse_axis_mask(obj.get("scaleMask"), "scaleMask")?;

    let undo_group_name = match obj.get("undoGroupName") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return Err((
                "invalid_argument",
                "Parameter 'undoGroupName' must be a string.".to_string(),
            ));
        }
    };

    Ok(TransformSetOp {
        id,
        extra_ids,
        space,
        position,
        local_position,
        rotation,
        local_rotation,
        euler_angles,
        local_euler_angles,
        local_scale,
        pos_mask,
        rot_mask,
        scale_mask,
        undo_group_name,
        return_result: true,
    })
}

fn parse_finite_f32(val: &Value, label: &str) -> Result<f32, (&'static str, String)> {
    let Some(n) = val.as_f64() else {
        return Err((
            "type_mismatch",
            format!("Expected finite numeric value in '{label}'."),
        ));
    };
    let f = n as f32;
    if !f.is_finite() {
        return Err((
            "type_mismatch",
            format!("Expected finite numeric value in '{label}'."),
        ));
    }
    Ok(f)
}

fn parse_opt_field_f32(
    map: &serde_json::Map<String, Value>,
    key: &str,
    default: f32,
) -> Result<f32, (&'static str, String)> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let Some(n) = v.as_f64() else {
                return Err((
                    "invalid_argument",
                    format!("Parameter '{key}' must be a finite number."),
                ));
            };
            let f = n as f32;
            if !f.is_finite() {
                return Err((
                    "invalid_argument",
                    format!("Parameter '{key}' must be a finite number."),
                ));
            }
            Ok(f)
        }
    }
}

fn parse_opt_vec3(
    val: Option<&Value>,
    label: &str,
) -> Result<Option<[f32; 3]>, (&'static str, String)> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    if let Some(arr) = v.as_array() {
        if arr.len() != 3 {
            return Err((
                "type_mismatch",
                format!("'{label}' must be [x, y, z] or {{x, y, z}}."),
            ));
        }
        return Ok(Some([
            parse_finite_f32(&arr[0], label)?,
            parse_finite_f32(&arr[1], label)?,
            parse_finite_f32(&arr[2], label)?,
        ]));
    }
    if let Some(map) = v.as_object() {
        return Ok(Some([
            parse_opt_field_f32(map, "x", 0.0)?,
            parse_opt_field_f32(map, "y", 0.0)?,
            parse_opt_field_f32(map, "z", 0.0)?,
        ]));
    }
    Err((
        "type_mismatch",
        format!("'{label}' must be [x, y, z] or {{x, y, z}}."),
    ))
}

fn parse_opt_quat(
    val: Option<&Value>,
    label: &str,
) -> Result<Option<[f32; 4]>, (&'static str, String)> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    if let Some(arr) = v.as_array() {
        if arr.len() != 4 {
            return Err((
                "type_mismatch",
                format!("'{label}' must be [x, y, z, w] or {{x, y, z, w}}."),
            ));
        }
        return Ok(Some([
            parse_finite_f32(&arr[0], label)?,
            parse_finite_f32(&arr[1], label)?,
            parse_finite_f32(&arr[2], label)?,
            parse_finite_f32(&arr[3], label)?,
        ]));
    }
    if let Some(map) = v.as_object() {
        return Ok(Some([
            parse_opt_field_f32(map, "x", 0.0)?,
            parse_opt_field_f32(map, "y", 0.0)?,
            parse_opt_field_f32(map, "z", 0.0)?,
            parse_opt_field_f32(map, "w", 1.0)?,
        ]));
    }
    Err((
        "type_mismatch",
        format!("'{label}' must be [x, y, z, w] or {{x, y, z, w}}."),
    ))
}

fn parse_axis_mask(val: Option<&Value>, label: &str) -> Result<u8, (&'static str, String)> {
    match val {
        None | Some(Value::Null) => Ok(7),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(m) if m <= 7 => Ok(m as u8),
            _ => Err((
                "invalid_argument",
                format!("Parameter '{label}' must be an integer in 0..=7."),
            )),
        },
        Some(_) => Err((
            "invalid_argument",
            format!("Parameter '{label}' must be an integer in 0..=7."),
        )),
    }
}

pub(super) fn encode_native_gui_command(cmd: &NativeGuiCommand) -> (GuiOpCode, Vec<u8>) {
    match cmd {
        NativeGuiCommand::PlayEnter {
            save_prefab_before_play,
        } => {
            if *save_prefab_before_play {
                let mut w = BinOpWriter::new();
                w.write_bool(true);
                (GuiOpCode::PlayEnter, w.finish())
            } else {
                (GuiOpCode::PlayEnter, Vec::new())
            }
        }
        NativeGuiCommand::PlayStop => (GuiOpCode::PlayStop, Vec::new()),
        NativeGuiCommand::PlayPause => (GuiOpCode::PlayPause, Vec::new()),
        NativeGuiCommand::PlayResume => (GuiOpCode::PlayResume, Vec::new()),
        NativeGuiCommand::PlayStep { .. } => (GuiOpCode::PlayStep, Vec::new()),
        NativeGuiCommand::Undo { steps } => {
            let mut w = BinOpWriter::new();
            w.write_i32(*steps);
            (GuiOpCode::Undo, w.finish())
        }
        NativeGuiCommand::Redo { steps } => {
            let mut w = BinOpWriter::new();
            w.write_i32(*steps);
            (GuiOpCode::Redo, w.finish())
        }
        NativeGuiCommand::UndoBeginGroup { name } => {
            let mut w = BinOpWriter::new();
            w.write_str(name);
            (GuiOpCode::UndoBeginGroup, w.finish())
        }
        NativeGuiCommand::UndoEndGroup { collapse } => {
            let mut w = BinOpWriter::new();
            w.write_bool(*collapse);
            (GuiOpCode::UndoEndGroup, w.finish())
        }
        NativeGuiCommand::EditorSelectionSet {
            clear,
            ids,
            active_id,
        } => {
            let mut w = BinOpWriter::new();
            w.write_bool(*clear)
                .write_str_slice(ids)
                .write_opt_str(active_id.as_deref());
            (GuiOpCode::EditorSelectionSet, w.finish())
        }
        NativeGuiCommand::EditorToolSet { tool, pivot_space } => {
            let mut w = BinOpWriter::new();
            w.write_opt_str(tool.as_deref())
                .write_opt_str(pivot_space.as_deref());
            (GuiOpCode::EditorToolSet, w.finish())
        }
        NativeGuiCommand::EditorCameraSet { patch } => {
            let mut w = BinOpWriter::new();
            w.write_editor_camera_patch(patch);
            (GuiOpCode::EditorCameraSet, w.finish())
        }
        NativeGuiCommand::EditorCameraFocus { target_id } => {
            let mut w = BinOpWriter::new();
            w.write_opt_str(target_id.as_deref());
            (GuiOpCode::EditorCameraFocus, w.finish())
        }
        NativeGuiCommand::SceneDragPreview {
            asset_path,
            viewport_u,
            viewport_v,
            cancel,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(asset_path)
                .write_f32(*viewport_u)
                .write_f32(*viewport_v)
                .write_bool(*cancel);
            (GuiOpCode::SceneDragPreview, w.finish())
        }
        NativeGuiCommand::SceneDragCommit {
            asset_path,
            viewport_u,
            viewport_v,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(asset_path)
                .write_f32(*viewport_u)
                .write_f32(*viewport_v);
            (GuiOpCode::SceneDragCommit, w.finish())
        }
        NativeGuiCommand::SceneMarqueeSelect {
            u_min,
            v_min,
            u_max,
            v_max,
            mode,
        } => {
            let mut w = BinOpWriter::new();
            w.write_f32(*u_min)
                .write_f32(*v_min)
                .write_f32(*u_max)
                .write_f32(*v_max)
                .write_u8(*mode);
            (GuiOpCode::SceneMarqueeSelect, w.finish())
        }
        NativeGuiCommand::SceneNew { setup, mode } => {
            let mut w = BinOpWriter::new();
            w.write_str(setup).write_str(mode);
            (GuiOpCode::SceneNew, w.finish())
        }
        NativeGuiCommand::SceneOpen { path, mode } => {
            let mut w = BinOpWriter::new();
            w.write_str(path).write_str(mode);
            (GuiOpCode::SceneOpen, w.finish())
        }
        NativeGuiCommand::SceneClose { scene, remove } => {
            let mut w = BinOpWriter::new();
            w.write_opt_str(scene.as_deref()).write_bool(*remove);
            (GuiOpCode::SceneClose, w.finish())
        }
        NativeGuiCommand::SceneSetActive { scene } => {
            let mut w = BinOpWriter::new();
            w.write_str(scene);
            (GuiOpCode::SceneSetActive, w.finish())
        }
        NativeGuiCommand::SceneSave { scene, path } => {
            let mut w = BinOpWriter::new();
            w.write_opt_str(scene.as_deref())
                .write_opt_str(path.as_deref());
            (GuiOpCode::SceneSave, w.finish())
        }
        NativeGuiCommand::SceneSaveAll => (GuiOpCode::SceneSaveAll, BinOpWriter::new().finish()),
        NativeGuiCommand::EditorExit { .. } => (GuiOpCode::EditorExit, BinOpWriter::new().finish()),
        NativeGuiCommand::SceneSaveAs => {
            let mut w = BinOpWriter::new();
            w.write_opt_str(None);
            (GuiOpCode::SceneSaveAs, w.finish())
        }
        NativeGuiCommand::GameObjectCreate {
            name,
            primitive,
            parent_id,
            scene,
            position,
            local_euler,
            components,
            light_type,
            select,
            undo_group_name,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(name)
                .write_opt_str(primitive.as_deref())
                .write_opt_str(parent_id.as_deref())
                .write_opt_str(scene.as_deref())
                .write_opt_vec3(*position)
                .write_opt_vec3(*local_euler)
                .write_str_slice(components)
                .write_opt_i32(*light_type)
                .write_bool(*select)
                .write_opt_str(undo_group_name.as_deref());
            (GuiOpCode::GameObjectCreate, w.finish())
        }
        NativeGuiCommand::GameObjectDuplicate { id } => {
            let mut w = BinOpWriter::new();
            w.write_str(id);
            (GuiOpCode::GameObjectDuplicate, w.finish())
        }
        NativeGuiCommand::GameObjectDelete { id } => {
            let mut w = BinOpWriter::new();
            w.write_str(id);
            (GuiOpCode::GameObjectDelete, w.finish())
        }
        NativeGuiCommand::GameObjectModify {
            id,
            name,
            active,
            tag,
            layer,
            is_static,
            parent_id,
            world_position_stays,
            sibling_index,
            undo_group_name,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(id)
                .write_opt_str(name.as_deref())
                .write_opt_bool(*active)
                .write_opt_str(tag.as_deref())
                .write_opt_i32(*layer)
                .write_opt_bool(*is_static);
            match parent_id {
                None => {
                    w.write_u8(0);
                }
                Some(None) => {
                    w.write_u8(1);
                }
                Some(Some(pid)) => {
                    w.write_u8(2).write_str(pid);
                }
            }
            w.write_opt_bool(*world_position_stays)
                .write_opt_i32(*sibling_index)
                .write_opt_str(undo_group_name.as_deref());
            (GuiOpCode::GameObjectModify, w.finish())
        }
        NativeGuiCommand::TransformSet {
            id,
            space,
            position,
            local_position,
            euler_angles,
            local_euler_angles,
            local_scale,
            undo_group_name,
        } => encode_transform_set_op(&TransformSetOp {
            id: id.clone(),
            extra_ids: Vec::new(),
            space: space.clone(),
            position: *position,
            local_position: *local_position,
            rotation: None,
            local_rotation: None,
            euler_angles: *euler_angles,
            local_euler_angles: *local_euler_angles,
            local_scale: *local_scale,
            pos_mask: 7,
            rot_mask: 7,
            scale_mask: 7,
            undo_group_name: undo_group_name.clone(),
            return_result: false,
        }),
        NativeGuiCommand::ComponentAdd {
            game_object_id,
            type_name,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(game_object_id).write_str(type_name);
            (GuiOpCode::ComponentAdd, w.finish())
        }
        NativeGuiCommand::ComponentRemove { id } => {
            let mut w = BinOpWriter::new();
            w.write_str(id);
            (GuiOpCode::ComponentRemove, w.finish())
        }
        NativeGuiCommand::ComponentSetEnabled { id, enabled } => {
            let mut w = BinOpWriter::new();
            w.write_str(id).write_bool(*enabled);
            (GuiOpCode::ComponentSetEnabled, w.finish())
        }
        NativeGuiCommand::ComponentReorder { id, direction } => {
            let mut w = BinOpWriter::new();
            w.write_str(id).write_str(direction);
            (GuiOpCode::ComponentReorder, w.finish())
        }
        NativeGuiCommand::PropertySet {
            target_id,
            property_path,
            value,
            undo_group_name,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(target_id)
                .write_str(property_path)
                .write_value(value)
                .write_opt_str(undo_group_name.as_deref());
            (GuiOpCode::PropertySet, w.finish())
        }
        NativeGuiCommand::MultiGameObjectModify {
            ids,
            name,
            active,
            tag,
            layer,
            static_flags_set_mask,
            static_flags_clear_mask,
            apply_to_children,
            undo_group_name,
        } => {
            let mut w = BinOpWriter::new();
            let first = ids.first().map(String::as_str).unwrap_or("");
            let extra = if ids.len() > 1 { &ids[1..] } else { &[] };
            w.write_str(first)
                .write_opt_str(name.as_deref())
                .write_opt_bool(*active)
                .write_opt_str(tag.as_deref())
                .write_opt_i32(*layer)
                .write_opt_bool(None)
                .write_u8(0) // parent_mode = None
                .write_opt_bool(None)
                .write_opt_i32(None)
                .write_opt_str(undo_group_name.as_deref())
                .write_str_slice(extra)
                .write_u32(*static_flags_set_mask)
                .write_u32(*static_flags_clear_mask)
                .write_bool(*apply_to_children);
            (GuiOpCode::GameObjectModify, w.finish())
        }
        NativeGuiCommand::MultiTransformSet {
            ids,
            space,
            local_position,
            local_euler_angles,
            local_scale,
            pos_mask,
            rot_mask,
            scale_mask,
            undo_group_name,
        } => {
            let first = ids.first().cloned().unwrap_or_default();
            let extra = if ids.len() > 1 {
                ids[1..].to_vec()
            } else {
                Vec::new()
            };
            encode_transform_set_op(&TransformSetOp {
                id: first,
                extra_ids: extra,
                space: space.clone(),
                position: None,
                local_position: *local_position,
                rotation: None,
                local_rotation: None,
                euler_angles: None,
                local_euler_angles: *local_euler_angles,
                local_scale: *local_scale,
                pos_mask: *pos_mask,
                rot_mask: *rot_mask,
                scale_mask: *scale_mask,
                undo_group_name: undo_group_name.clone(),
                return_result: false,
            })
        }
        NativeGuiCommand::MultiComponentAdd {
            game_object_ids,
            type_name,
        } => {
            let mut w = BinOpWriter::new();
            let first = game_object_ids.first().map(String::as_str).unwrap_or("");
            let extra = if game_object_ids.len() > 1 {
                &game_object_ids[1..]
            } else {
                &[]
            };
            w.write_str(first)
                .write_str(type_name)
                .write_str_slice(extra);
            (GuiOpCode::ComponentAdd, w.finish())
        }
        NativeGuiCommand::ComponentReset { comp_ids } => {
            let mut w = BinOpWriter::new();
            w.write_str_slice(comp_ids);
            (GuiOpCode::ComponentReset, w.finish())
        }
        NativeGuiCommand::ComponentPasteAsNew {
            game_object_ids,
            type_name,
            source_comp_id,
            fallback_props,
        } => {
            let mut w = BinOpWriter::new();
            let arr = Value::Array(
                fallback_props
                    .iter()
                    .map(|(p, v)| json!({ "path": p, "value": v }))
                    .collect(),
            );
            w.write_str_slice(game_object_ids)
                .write_str(type_name)
                .write_opt_str(source_comp_id.as_deref())
                .write_value(&arr);
            (GuiOpCode::ComponentPasteAsNew, w.finish())
        }
        NativeGuiCommand::MultiPropertySet {
            target_ids,
            property_path,
            value,
            undo_group_name,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str_slice(target_ids)
                .write_str(property_path)
                .write_value(value)
                .write_opt_str(undo_group_name.as_deref());
            (GuiOpCode::MultiPropertySet, w.finish())
        }
        NativeGuiCommand::ObjectIconSet {
            target_ids,
            preset_id,
            asset_path,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str_slice(target_ids)
                .write_i32(*preset_id)
                .write_opt_str(asset_path.as_deref());
            (GuiOpCode::ObjectIconSet, w.finish())
        }
        NativeGuiCommand::ColliderEditSet { comp_id } => {
            let mut w = BinOpWriter::new();
            w.write_opt_str(comp_id.as_deref());
            (GuiOpCode::ColliderEditSet, w.finish())
        }
        NativeGuiCommand::SceneVisibilitySet {
            action,
            include_descendants,
            ids,
        } => {
            let mut w = BinOpWriter::new();
            w.write_u8(*action)
                .write_bool(*include_descendants)
                .write_str_slice(ids);
            (GuiOpCode::SceneVisibilitySet, w.finish())
        }
        NativeGuiCommand::ScenePickingSet {
            action,
            include_descendants,
            ids,
        } => {
            let mut w = BinOpWriter::new();
            w.write_u8(*action)
                .write_bool(*include_descendants)
                .write_str_slice(ids);
            (GuiOpCode::ScenePickingSet, w.finish())
        }
        NativeGuiCommand::GameObjectCopyPaste {
            action,
            target_parent_id,
            target_scene,
            ids,
        } => {
            let mut w = BinOpWriter::new();
            w.write_u8(*action)
                .write_opt_str(target_parent_id.as_deref())
                .write_opt_str(target_scene.as_deref())
                .write_str_slice(ids);
            (GuiOpCode::GameObjectCopyPaste, w.finish())
        }
        NativeGuiCommand::UiCreate {
            kind,
            parent_id,
            scene,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(kind)
                .write_opt_str(parent_id.as_deref())
                .write_opt_str(scene.as_deref());
            (GuiOpCode::UiCreate, w.finish())
        }
        NativeGuiCommand::PrefabInstantiate {
            asset_path,
            parent_id,
            scene,
            position,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(asset_path)
                .write_opt_str(parent_id.as_deref())
                .write_opt_str(scene.as_deref())
                .write_opt_vec3(*position);
            (GuiOpCode::PrefabInstantiate, w.finish())
        }
        NativeGuiCommand::PrefabCreate {
            game_object_id,
            asset_path,
            connect,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(game_object_id)
                .write_str(asset_path)
                .write_bool(*connect);
            (GuiOpCode::PrefabCreate, w.finish())
        }
        NativeGuiCommand::PrefabUnpack { id, mode } => {
            let mut w = BinOpWriter::new();
            w.write_str(id).write_str(mode);
            (GuiOpCode::PrefabUnpack, w.finish())
        }
        NativeGuiCommand::PrefabOverrideApply {
            id,
            target_id,
            property_path,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(id)
                .write_opt_str(target_id.as_deref())
                .write_opt_str(property_path.as_deref());
            (GuiOpCode::PrefabOverrideApply, w.finish())
        }
        NativeGuiCommand::PrefabOverrideRevert {
            id,
            target_id,
            property_path,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(id)
                .write_opt_str(target_id.as_deref())
                .write_opt_str(property_path.as_deref());
            (GuiOpCode::PrefabOverrideRevert, w.finish())
        }
        NativeGuiCommand::PrefabEditOpen {
            asset_path,
            opened_from_instance_id,
            mode,
            save_current_before_open,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(asset_path)
                .write_opt_str(opened_from_instance_id.as_deref())
                .write_u8(*mode)
                .write_bool(*save_current_before_open);
            (GuiOpCode::PrefabEditOpen, w.finish())
        }
        NativeGuiCommand::PrefabEditSave => {
            (GuiOpCode::PrefabEditSave, BinOpWriter::new().finish())
        }
        NativeGuiCommand::PrefabEditClose { save_before_exit } => {
            let mut w = BinOpWriter::new();
            w.write_bool(*save_before_exit);
            (GuiOpCode::PrefabEditClose, w.finish())
        }
        NativeGuiCommand::StageNavigateTo {
            index,
            save_before_exit,
        } => {
            let mut w = BinOpWriter::new();
            w.write_u32(*index).write_bool(*save_before_exit);
            (GuiOpCode::StageNavigateTo, w.finish())
        }
        NativeGuiCommand::PrefabStageSetOptions {
            context_mode,
            auto_save,
        } => {
            let mut w = BinOpWriter::new();
            w.write_u8(context_mode.unwrap_or(255))
                .write_u8(auto_save.map(u8::from).unwrap_or(255));
            (GuiOpCode::PrefabStageSetOptions, w.finish())
        }
        NativeGuiCommand::AssetPropertySet {
            path,
            property_path,
            value,
            save,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(path)
                .write_str(property_path)
                .write_value(value)
                .write_bool(*save);
            (GuiOpCode::AssetPropertySet, w.finish())
        }
        NativeGuiCommand::AssetCreate {
            kind,
            path,
            shader,
            contents,
            type_name,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(kind)
                .write_str(path)
                .write_opt_str(shader.as_deref())
                .write_opt_str(contents.as_deref())
                .write_opt_str(type_name.as_deref());
            (GuiOpCode::AssetCreate, w.finish())
        }
        NativeGuiCommand::AssetCopy {
            source_path,
            dest_path,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(source_path).write_str(dest_path);
            (GuiOpCode::AssetCopy, w.finish())
        }
        NativeGuiCommand::AssetMove {
            source_path,
            dest_path,
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(source_path).write_str(dest_path);
            (GuiOpCode::AssetMove, w.finish())
        }
        NativeGuiCommand::AssetDelete { path } => {
            let mut w = BinOpWriter::new();
            w.write_str(path);
            (GuiOpCode::AssetDelete, w.finish())
        }
        NativeGuiCommand::AssetRefresh => (GuiOpCode::AssetRefresh, Vec::new()),
        NativeGuiCommand::AssetReimport { path } => {
            let mut w = BinOpWriter::new();
            w.write_str(path);
            (GuiOpCode::AssetReimport, w.finish())
        }
        NativeGuiCommand::ImporterApply { data, action } => {
            (GuiOpCode::ImporterApply, encode_ubi1(data, *action))
        }
        NativeGuiCommand::MaterialSetShader { path, shader_name } => {
            let mut w = BinOpWriter::new();
            w.write_str(path).write_str(shader_name);
            (GuiOpCode::MaterialSetShader, w.finish())
        }
        NativeGuiCommand::MenuExecute { path } => {
            let mut w = BinOpWriter::new();
            w.write_str(path);
            (GuiOpCode::MenuExecute, w.finish())
        }
        NativeGuiCommand::CustomWindowClose { instance_id, .. } => {
            let mut w = BinOpWriter::new();
            w.write_i32(*instance_id);
            (GuiOpCode::CustomWindowClose, w.finish())
        }
        NativeGuiCommand::OpenSpriteEditor { asset_path } => {
            let mut w = BinOpWriter::new();
            w.write_str(asset_path);
            (GuiOpCode::OpenSpriteEditor, w.finish())
        }
        NativeGuiCommand::ScriptsCompile { .. } => (GuiOpCode::AssetRefresh, Vec::new()),
        NativeGuiCommand::TagsLayersSet { patch } => {
            let mut w = BinOpWriter::new();
            w.write_value(patch);
            (GuiOpCode::TagsLayersSet, w.finish())
        }
        NativeGuiCommand::RenderSettingsSet { patch } => {
            let mut w = BinOpWriter::new();
            w.write_value(patch);
            (GuiOpCode::RenderSettingsSet, w.finish())
        }
        NativeGuiCommand::PhysicsSettingsSet { patch } => {
            let mut w = BinOpWriter::new();
            w.write_value(patch);
            (GuiOpCode::PhysicsSettingsSet, w.finish())
        }
        NativeGuiCommand::BuildSettingsSet { patch } => {
            let mut w = BinOpWriter::new();
            w.write_value(patch);
            (GuiOpCode::BuildSettingsSet, w.finish())
        }
        NativeGuiCommand::QualitySettingsSet { patch } => {
            let mut w = BinOpWriter::new();
            w.write_value(patch);
            (GuiOpCode::QualitySettingsSet, w.finish())
        }
        NativeGuiCommand::PlayerSettingsSet { patch } => {
            let mut w = BinOpWriter::new();
            w.write_value(patch);
            (GuiOpCode::PlayerSettingsSet, w.finish())
        }
        NativeGuiCommand::ProjectSettingsSet {
            section,
            asset_name,
            property_path,
            values,
            ..
        } => {
            let mut w = BinOpWriter::new();
            w.write_str(section)
                .write_opt_str(asset_name.as_deref())
                .write_opt_str(property_path.as_deref())
                .write_value(values);
            (GuiOpCode::ProjectSettingsSet, w.finish())
        }
        NativeGuiCommand::SetAsyncShaderCompilation { enabled } => {
            let mut w = BinOpWriter::new();
            w.write_bool(*enabled);
            (GuiOpCode::AsyncShaderCompilationSet, w.finish())
        }
        NativeGuiCommand::AnimationClipSetCurve { patch, .. } => {
            let mut w = BinOpWriter::new();
            w.write_value(patch);
            (GuiOpCode::AnimationClipSetCurve, w.finish())
        }
        NativeGuiCommand::AnimatorControllerEdit { patch, .. } => {
            let mut w = BinOpWriter::new();
            w.write_value(patch);
            (GuiOpCode::AnimatorControllerEdit, w.finish())
        }
        NativeGuiCommand::NavMeshBake {
            agent_radius,
            agent_height,
            agent_slope,
            agent_climb,
            static_only,
            collect_geometry,
        } => {
            let mut w = BinOpWriter::new();
            let geom = if *collect_geometry == 1 {
                "PhysicsColliders"
            } else {
                "RenderMeshes"
            };
            w.write_value(&json!({
                "agentRadius": agent_radius,
                "agentHeight": agent_height,
                "agentSlope": agent_slope,
                "agentClimb": agent_climb,
                "staticOnly": static_only,
                "collectGeometry": geom,
            }));
            (GuiOpCode::NavMeshBake, w.finish())
        }
        NativeGuiCommand::NavMeshClear => (GuiOpCode::NavMeshClear, Vec::new()),
        NativeGuiCommand::NavMeshSetArea { index, name, cost } => {
            let mut w = BinOpWriter::new();
            w.write_value(&json!({
                "index": index,
                "name": name,
                "cost": cost,
            }));
            (GuiOpCode::NavMeshSetArea, w.finish())
        }
        NativeGuiCommand::LightingSettingsSet {
            baked_gi,
            realtime_gi,
            lightmaps_mode,
            lightmap_max_size,
            lightmap_resolution,
            max_bounces,
            ambient_occlusion,
        } => {
            let mut map = serde_json::Map::new();
            if let Some(v) = baked_gi {
                map.insert("bakedGI".into(), json!(v));
            }
            if let Some(v) = realtime_gi {
                map.insert("realtimeGI".into(), json!(v));
            }
            if let Some(v) = lightmaps_mode {
                map.insert("lightmapsMode".into(), json!(v));
            }
            if let Some(v) = lightmap_max_size {
                map.insert("lightmapMaxSize".into(), json!(v));
            }
            if let Some(v) = lightmap_resolution {
                map.insert("lightmapResolution".into(), json!(v));
            }
            if let Some(v) = max_bounces {
                map.insert("maxBounces".into(), json!(v));
            }
            if let Some(v) = ambient_occlusion {
                map.insert("ambientOcclusion".into(), json!(v));
            }
            let mut w = BinOpWriter::new();
            w.write_value(&Value::Object(map));
            (GuiOpCode::LightingSettingsSet, w.finish())
        }
        NativeGuiCommand::LightingBake => (GuiOpCode::LightingBake, Vec::new()),
        NativeGuiCommand::LightingClear => (GuiOpCode::LightingClear, Vec::new()),
        NativeGuiCommand::AnimationPreviewSample {
            go_id,
            clip_path,
            time,
            active,
        } => {
            let mut w = BinOpWriter::new();
            w.write_value(&json!({
                "goId": go_id,
                "clipPath": clip_path,
                "time": time,
                "active": active,
            }));
            (GuiOpCode::AnimationPreviewSample, w.finish())
        }
        NativeGuiCommand::AudioMixerMasterSet { volume_db, paused } => {
            let mut map = serde_json::Map::new();
            map.insert("op".into(), json!("master"));
            if let Some(v) = volume_db {
                map.insert("volumeDb".into(), json!(v));
            }
            if let Some(v) = paused {
                map.insert("paused".into(), json!(v));
            }
            let mut w = BinOpWriter::new();
            w.write_value(&Value::Object(map));
            (GuiOpCode::AudioMixerSet, w.finish())
        }
        NativeGuiCommand::AudioMixerGroupSet {
            mixer_path,
            mixer_name,
            group_path,
            group_name,
            volume_db,
            pitch,
            muted,
            solo,
            bypass_effects,
        } => {
            let mut map = serde_json::Map::new();
            map.insert("op".into(), json!("group"));
            map.insert("mixerPath".into(), json!(mixer_path));
            map.insert("mixerName".into(), json!(mixer_name));
            map.insert("groupPath".into(), json!(group_path));
            map.insert("groupName".into(), json!(group_name));
            if let Some(v) = volume_db {
                map.insert("volumeDb".into(), json!(v));
            }
            if let Some(v) = pitch {
                map.insert("pitch".into(), json!(v));
            }
            if let Some(v) = muted {
                map.insert("muted".into(), json!(v));
            }
            if let Some(v) = solo {
                map.insert("solo".into(), json!(v));
            }
            if let Some(v) = bypass_effects {
                map.insert("bypassEffects".into(), json!(v));
            }
            let mut w = BinOpWriter::new();
            w.write_value(&Value::Object(map));
            (GuiOpCode::AudioMixerSet, w.finish())
        }
        NativeGuiCommand::AudioMixerSnapshotSet {
            mixer_path,
            mixer_name,
            snapshot,
            time,
        } => {
            let mut w = BinOpWriter::new();
            w.write_value(&json!({
                "op": "snapshot",
                "mixerPath": mixer_path,
                "mixerName": mixer_name,
                "snapshot": snapshot,
                "time": time,
            }));
            (GuiOpCode::AudioMixerSet, w.finish())
        }
        NativeGuiCommand::OcclusionBake {
            smallest_occluder,
            smallest_hole,
            backface_threshold,
        } => {
            let mut w = BinOpWriter::new();
            w.write_value(&json!({
                "smallestOccluder": smallest_occluder,
                "smallestHole": smallest_hole,
                "backfaceThreshold": backface_threshold,
            }));
            (GuiOpCode::OcclusionBake, w.finish())
        }
        NativeGuiCommand::OcclusionClear => (GuiOpCode::OcclusionClear, Vec::new()),
    }
}
