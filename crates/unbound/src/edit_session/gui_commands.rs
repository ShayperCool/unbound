use super::{
    EditSession, PendingOp,
    gui_encode::encode_native_gui_command,
    gui_parsers::{
        parse_audio_mixer_state, parse_lighting_state, parse_navmesh_state, parse_occlusion_state,
    },
};
use serde_json::Value;
use unbound_editor_ui::{NativeGuiCommand, NativeGuiResponse, QueuedGuiCommand};
use unbound_mcp::{SessionPhase, ToolOutput};
use unbound_runtime::editor_gui_ffi::{BinOpWriter, GuiOpCode, NativeOpResponse};

impl EditSession {
    /// Executes one strongly typed Editor GUI authoring command directly over CoreCLR binary FFI
    /// (`EditorGuiNativeBridge.ExecuteGuiOp`) — zero JSON serialization and zero `McpCommand`
    /// dispatch, sharing the single Undo/Redo stack and dirty tracking with external MCP.
    pub(super) fn exec_native_gui_command(&mut self, mut queued: QueuedGuiCommand) {
        if matches!(
            queued.command,
            NativeGuiCommand::SceneNew { .. }
                | NativeGuiCommand::SceneOpen { .. }
                | NativeGuiCommand::SceneClose { .. }
                | NativeGuiCommand::SceneSave { .. }
                | NativeGuiCommand::SceneSaveAll
                | NativeGuiCommand::SceneSaveAs
                | NativeGuiCommand::EditorExit { .. }
        ) {
            let (op, mut payload) = encode_native_gui_command(&queued.command);
            if let Some(decision) = queued.decision.take() {
                decision.append_to(&mut payload);
            }
            let result = self
                .game
                .editor_gui_ffi()
                .and_then(|ffi| ffi.execute_document_op(op, &payload))
                .map_err(|e| format!("{e:#}"));
            if result.as_ref().is_ok_and(Vec::is_empty)
                && matches!(
                    queued.command,
                    NativeGuiCommand::SceneNew { .. } | NativeGuiCommand::SceneOpen { .. }
                )
            {
                self.gui_undo_group_open = false;
            }
            if let Some(bridge) = self.gui_bridge.as_ref() {
                if bridge.finish_documents(queued, result) {
                    // No later mutation or managed update may slip past the dirty check.
                    self.should_quit = true;
                    self.set_phase(SessionPhase::ShuttingDown);
                    return;
                }
                bridge.bump_mutation_revision();
                bridge.bump_asset_revision();
            }
            // Even an unsuccessful batch may have completed some writes.
            self.sync_status_from_managed();
            return;
        }
        let QueuedGuiCommand {
            command,
            label,
            refresh,
            selection_seq,
            ..
        } = queued;

        // Special commands handled on the Rust session layer (compile/reload & multi-frame play step).
        match command {
            NativeGuiCommand::ScriptsCompile { reload, force } => {
                let error = match self.run_compile_and_reload(reload, force) {
                    ToolOutput::Error { message, .. } => Some(message),
                    _ => None,
                };
                if let Some(bridge) = self.gui_bridge.as_ref() {
                    bridge.push_native_response(NativeGuiResponse::CommandApplied {
                        label,
                        refresh,
                        error,
                    });
                }
                return;
            }
            NativeGuiCommand::PlayStep { frames } => {
                let frames = frames.clamp(1, 1000);
                let result = self
                    .game
                    .editor_gui_ffi()
                    .and_then(|ffi| ffi.execute_op(GuiOpCode::PlayStep, &[]));
                match result {
                    Ok(NativeOpResponse::Ok(_)) => {
                        self.pending = Some(PendingOp::NativePlayStep {
                            remaining: frames,
                            label,
                            refresh,
                        });
                    }
                    Ok(NativeOpResponse::Err { message, .. }) => {
                        if let Some(bridge) = self.gui_bridge.as_ref() {
                            bridge.push_native_response(NativeGuiResponse::CommandApplied {
                                label,
                                refresh,
                                error: Some(message),
                            });
                        }
                    }
                    Err(err) => {
                        if let Some(bridge) = self.gui_bridge.as_ref() {
                            bridge.push_native_response(NativeGuiResponse::CommandApplied {
                                label,
                                refresh,
                                error: Some(format!("{err:#}")),
                            });
                        }
                    }
                }
                return;
            }
            _ => {}
        }

        match &command {
            NativeGuiCommand::UndoBeginGroup { .. } => self.gui_undo_group_open = true,
            NativeGuiCommand::UndoEndGroup { .. }
            | NativeGuiCommand::PlayEnter { .. }
            | NativeGuiCommand::PlayStop => self.gui_undo_group_open = false,
            _ => {}
        }

        if matches!(command, NativeGuiCommand::PlayEnter { .. }) {
            self.set_phase(SessionPhase::EnteringPlay);
        } else if matches!(command, NativeGuiCommand::PlayStop) {
            self.set_phase(SessionPhase::ExitingPlay);
        }

        if matches!(
            command,
            NativeGuiCommand::Undo { .. } | NativeGuiCommand::Redo { .. }
        ) && let Some(bridge) = self.gui_bridge.as_ref()
        {
            bridge.invalidate_editors(command.kind_key());
        }

        let is_inspector_only = matches!(
            command,
            NativeGuiCommand::TransformSet { .. }
                | NativeGuiCommand::MultiTransformSet { .. }
                | NativeGuiCommand::PropertySet { .. }
                | NativeGuiCommand::MultiPropertySet { .. }
                | NativeGuiCommand::AssetPropertySet { .. }
                | NativeGuiCommand::MaterialSetShader { .. }
                | NativeGuiCommand::ComponentReset { .. }
                | NativeGuiCommand::ObjectIconSet { .. }
                | NativeGuiCommand::ColliderEditSet { .. }
        );
        let is_structural = matches!(
            command,
            NativeGuiCommand::PlayEnter { .. }
                | NativeGuiCommand::PlayStop
                | NativeGuiCommand::PlayPause
                | NativeGuiCommand::PlayResume
                | NativeGuiCommand::SceneSetActive { .. }
                | NativeGuiCommand::EditorSelectionSet { .. }
                | NativeGuiCommand::Undo { .. }
                | NativeGuiCommand::Redo { .. }
                | NativeGuiCommand::GameObjectCreate { .. }
                | NativeGuiCommand::GameObjectDuplicate { .. }
                | NativeGuiCommand::GameObjectDelete { .. }
                | NativeGuiCommand::GameObjectModify { .. }
                | NativeGuiCommand::MultiGameObjectModify { .. }
                | NativeGuiCommand::ComponentAdd { .. }
                | NativeGuiCommand::MultiComponentAdd { .. }
                | NativeGuiCommand::ComponentPasteAsNew { .. }
                | NativeGuiCommand::ComponentRemove { .. }
                | NativeGuiCommand::ComponentSetEnabled { .. }
                | NativeGuiCommand::ComponentReorder { .. }
                | NativeGuiCommand::UiCreate { .. }
                | NativeGuiCommand::PrefabInstantiate { .. }
                | NativeGuiCommand::PrefabCreate { .. }
                | NativeGuiCommand::PrefabUnpack { .. }
                | NativeGuiCommand::PrefabOverrideApply { .. }
                | NativeGuiCommand::PrefabOverrideRevert { .. }
                | NativeGuiCommand::PrefabEditOpen { .. }
                | NativeGuiCommand::PrefabEditSave
                | NativeGuiCommand::PrefabEditClose { .. }
                | NativeGuiCommand::StageNavigateTo { .. }
                | NativeGuiCommand::PrefabStageSetOptions { .. }
                | NativeGuiCommand::TagsLayersSet { .. }
                | NativeGuiCommand::RenderSettingsSet { .. }
                | NativeGuiCommand::PhysicsSettingsSet { .. }
                | NativeGuiCommand::BuildSettingsSet { .. }
                | NativeGuiCommand::QualitySettingsSet { .. }
                | NativeGuiCommand::PlayerSettingsSet { .. }
                | NativeGuiCommand::ProjectSettingsSet { .. }
                | NativeGuiCommand::SetAsyncShaderCompilation { .. }
                | NativeGuiCommand::MenuExecute { .. }
                | NativeGuiCommand::CustomWindowClose { .. }
                | NativeGuiCommand::NavMeshBake { .. }
                | NativeGuiCommand::NavMeshClear
                | NativeGuiCommand::NavMeshSetArea { .. }
                | NativeGuiCommand::LightingSettingsSet { .. }
                | NativeGuiCommand::LightingBake
                | NativeGuiCommand::LightingClear
                | NativeGuiCommand::OcclusionBake { .. }
                | NativeGuiCommand::OcclusionClear
                | NativeGuiCommand::AudioMixerMasterSet { .. }
                | NativeGuiCommand::AudioMixerGroupSet { .. }
                | NativeGuiCommand::AudioMixerSnapshotSet { .. }
                | NativeGuiCommand::OpenSpriteEditor { .. }
        );
        let is_asset_mut = refresh.assets
            || matches!(
                command,
                NativeGuiCommand::AssetCreate { .. }
                    | NativeGuiCommand::AssetCopy { .. }
                    | NativeGuiCommand::AssetMove { .. }
                    | NativeGuiCommand::AssetDelete { .. }
                    | NativeGuiCommand::AssetRefresh
                    | NativeGuiCommand::AssetReimport { .. }
                    | NativeGuiCommand::ImporterApply { .. }
                    | NativeGuiCommand::MaterialSetShader { .. }
                    | NativeGuiCommand::PrefabCreate { .. }
                    | NativeGuiCommand::PrefabEditSave
            );
        let is_status_sync_only = matches!(
            command,
            NativeGuiCommand::EditorCameraSet { .. }
                | NativeGuiCommand::EditorCameraFocus { .. }
                | NativeGuiCommand::EditorToolSet { .. }
                | NativeGuiCommand::SceneDragPreview { .. }
                | NativeGuiCommand::UndoBeginGroup { .. }
                | NativeGuiCommand::UndoEndGroup { .. }
        );

        if let NativeGuiCommand::ImporterApply { data, action } = &command {
            let path = data.asset_path.clone();
            let apply_res = self
                .game
                .editor_gui_ffi()
                .and_then(|ffi| ffi.apply_importer(data, *action));
            self.sync_status_from_managed();
            if let Some(bridge) = self.gui_bridge.as_ref() {
                bridge.bump_inspector_revision();
                bridge.bump_asset_revision();
                let resp = match apply_res {
                    Ok(refreshed) => NativeGuiResponse::ImporterData {
                        path,
                        result: Ok(refreshed),
                    },
                    Err(err) => NativeGuiResponse::ImporterData {
                        path,
                        result: Err(format!("{err:#}")),
                    },
                };
                bridge.push_native_response(resp);
            }
            return;
        }

        let (op, payload) = encode_native_gui_command(&command);
        let exec_result = self
            .game
            .editor_gui_ffi()
            .and_then(|ffi| ffi.execute_op(op, &payload));

        if is_structural || is_inspector_only || is_status_sync_only {
            self.sync_status_from_managed();
        }
        if let Some(bridge) = self.gui_bridge.as_ref() {
            if let Some(seq) = selection_seq {
                bridge.ack_selection_seq(seq);
            }
            if is_structural {
                bridge.bump_mutation_revision();
            } else if is_inspector_only {
                bridge.bump_inspector_revision();
            }
            if is_asset_mut {
                bridge.bump_asset_revision();
            }

            let resp = match exec_result {
                Ok(NativeOpResponse::Ok(data)) => match command {
                    NativeGuiCommand::TagsLayersSet { .. } => {
                        NativeGuiResponse::TagsLayers { data }
                    }
                    NativeGuiCommand::RenderSettingsSet { .. } => {
                        NativeGuiResponse::RenderSettings { data }
                    }
                    NativeGuiCommand::PhysicsSettingsSet { .. } => {
                        NativeGuiResponse::PhysicsSettings { data }
                    }
                    NativeGuiCommand::BuildSettingsSet { .. } => {
                        NativeGuiResponse::BuildSettings { data }
                    }
                    NativeGuiCommand::QualitySettingsSet { .. } => {
                        NativeGuiResponse::QualitySettings { data }
                    }
                    NativeGuiCommand::PlayerSettingsSet { .. } => {
                        NativeGuiResponse::PlayerSettings { data }
                    }
                    NativeGuiCommand::ProjectSettingsSet { key, .. } => {
                        NativeGuiResponse::ProjectSettingsWritten { key, data }
                    }
                    NativeGuiCommand::AnimationClipSetCurve { path, .. } => {
                        NativeGuiResponse::AnimationClip { path, data }
                    }
                    NativeGuiCommand::AnimatorControllerEdit { path, .. } => {
                        NativeGuiResponse::AnimatorController { path, data }
                    }
                    NativeGuiCommand::NavMeshBake { .. }
                    | NativeGuiCommand::NavMeshClear
                    | NativeGuiCommand::NavMeshSetArea { .. } => NativeGuiResponse::NavMeshState {
                        data: parse_navmesh_state(&data),
                    },
                    NativeGuiCommand::LightingSettingsSet { .. }
                    | NativeGuiCommand::LightingBake
                    | NativeGuiCommand::LightingClear => NativeGuiResponse::LightingState {
                        data: parse_lighting_state(&data),
                    },
                    NativeGuiCommand::AudioMixerMasterSet { .. }
                    | NativeGuiCommand::AudioMixerGroupSet { .. }
                    | NativeGuiCommand::AudioMixerSnapshotSet { .. } => {
                        NativeGuiResponse::AudioMixerState {
                            data: parse_audio_mixer_state(&data),
                        }
                    }
                    NativeGuiCommand::OcclusionBake { .. } | NativeGuiCommand::OcclusionClear => {
                        NativeGuiResponse::OcclusionState {
                            data: parse_occlusion_state(&data),
                        }
                    }
                    _ => NativeGuiResponse::CommandApplied {
                        label,
                        refresh,
                        error: None,
                    },
                },
                Ok(NativeOpResponse::Err { message, .. }) => NativeGuiResponse::CommandApplied {
                    label,
                    refresh,
                    error: Some(message),
                },
                Err(err) => NativeGuiResponse::CommandApplied {
                    label,
                    refresh,
                    error: Some(format!("{err:#}")),
                },
            };
            bridge.push_native_response(resp);
        }
    }
}

pub(super) fn exec_op_value(
    ffi: &unbound_runtime::editor_gui_ffi::EditorGuiFfi,
    op: GuiOpCode,
    payload: &[u8],
) -> Value {
    match ffi.execute_op(op, payload) {
        Ok(NativeOpResponse::Ok(v)) => v,
        Ok(NativeOpResponse::Err { code, message }) => {
            tracing::warn!("native GUI op {op:?} returned error [{code}]: {message}");
            Value::Null
        }
        Err(err) => {
            tracing::warn!("native GUI op {op:?} FFI call failed: {err:#}");
            Value::Null
        }
    }
}

pub(super) fn encode_project_settings_get(section: &str, asset_name: Option<&str>) -> Vec<u8> {
    let mut w = BinOpWriter::new();
    w.write_str(section).write_opt_str(asset_name);
    w.finish()
}
