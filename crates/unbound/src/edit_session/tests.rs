use super::{
    gui_commands::encode_project_settings_get,
    gui_encode::{encode_native_gui_command, encode_transform_set_op, parse_mcp_transform_set},
    gui_parsers::convert_native_scene,
    mcp::{ack_compile_completion, apply_mcp_tool_gui_revisions, resolve_compile_force},
    resolve_edit_frame_limit,
    session::{
        apply_atomic_play_state_transition, apply_prewarm_phase, claim_queued_mcp_command,
        phase_from_play_state_flags, play_state_flags_from_managed_status,
    },
};
use unbound_editor_ui::{NativeGuiCommand, state::SceneTree};
use unbound_mcp::{SessionPhase, SharedState};
use unbound_runtime::{
    FRAME_STATUS_ENTERING_PLAY, FRAME_STATUS_PAUSED, FRAME_STATUS_PLAYING,
    editor_gui_ffi::GuiOpCode,
};

#[test]
fn atomic_play_state_tracks_transitions_without_steady_state_polling() {
    let shared = SharedState::new();
    shared.set_phase(SessionPhase::Edit);
    let mut last_flags = 0u8;
    let mut full_sync_count = 0usize;

    // 120 steady-state Edit frames -> 0 transitions, 0 JSON-FFI syncs
    for _ in 0..120 {
        if apply_atomic_play_state_transition(&mut last_flags, 0, false, &shared) {
            full_sync_count += 1;
        }
    }
    assert_eq!(full_sync_count, 0);
    assert_eq!(shared.phase(), SessionPhase::Edit);

    // Transition Edit -> EnteringPlay -> Play
    assert!(apply_atomic_play_state_transition(
        &mut last_flags,
        FRAME_STATUS_ENTERING_PLAY,
        false,
        &shared
    ));
    full_sync_count += 1;
    assert_eq!(shared.phase(), SessionPhase::EnteringPlay);

    assert!(apply_atomic_play_state_transition(
        &mut last_flags,
        FRAME_STATUS_PLAYING,
        false,
        &shared
    ));
    full_sync_count += 1;
    assert_eq!(shared.phase(), SessionPhase::Play);
    assert!(shared.snapshot().is_playing);
    assert!(!shared.snapshot().is_paused);

    // 180 steady-state Play frames (3 seconds at 60 Hz) -> 0 transitions, 0 JSON-FFI syncs!
    for _ in 0..180 {
        if apply_atomic_play_state_transition(&mut last_flags, FRAME_STATUS_PLAYING, false, &shared)
        {
            full_sync_count += 1;
        }
    }
    assert_eq!(full_sync_count, 2);

    // Script or hotkey pauses Play mode -> 1 immediate transition
    let paused_flags = FRAME_STATUS_PLAYING | FRAME_STATUS_PAUSED;
    assert!(apply_atomic_play_state_transition(
        &mut last_flags,
        paused_flags,
        false,
        &shared
    ));
    full_sync_count += 1;
    assert_eq!(shared.phase(), SessionPhase::Paused);
    assert!(shared.snapshot().is_playing);
    assert!(shared.snapshot().is_paused);

    // 60 steady-state Paused frames -> 0 syncs
    for _ in 0..60 {
        assert!(!apply_atomic_play_state_transition(
            &mut last_flags,
            paused_flags,
            false,
            &shared
        ));
    }

    // Script exits Play mode -> 1 immediate transition back to Edit
    assert!(apply_atomic_play_state_transition(
        &mut last_flags,
        0,
        false,
        &shared
    ));
    full_sync_count += 1;
    assert_eq!(shared.phase(), SessionPhase::Edit);
    assert!(!shared.snapshot().is_playing);
    assert!(!shared.snapshot().is_paused);
    assert_eq!(full_sync_count, 4);

    // Managed `EnteringPlay` status (isPlaying=false, phase="EnteringPlay") must map to
    // `SessionPhase::EnteringPlay` rather than clobbering back to `Edit`.
    let entering_flags = play_state_flags_from_managed_status(false, false, Some("EnteringPlay"));
    assert_eq!(entering_flags, FRAME_STATUS_ENTERING_PLAY);
    assert_eq!(
        phase_from_play_state_flags(entering_flags, false),
        SessionPhase::EnteringPlay
    );

    // Quitting forces ShuttingDown phase regardless of flags
    assert_eq!(
        phase_from_play_state_flags(FRAME_STATUS_PLAYING, true),
        SessionPhase::ShuttingDown
    );
}

#[test]
fn encode_native_gui_commands_matches_binary_op_layout() {
    let (op, bytes) = encode_native_gui_command(&NativeGuiCommand::GameObjectCreate {
        name: "Sun".into(),
        primitive: None,
        parent_id: Some("go:1:10".into()),
        scene: None,
        position: Some([0.0, 3.0, 0.0]),
        local_euler: Some([50.0, -30.0, 0.0]),
        components: vec!["Light".into()],
        light_type: Some(1),
        select: true,
        undo_group_name: Some("Create Light".into()),
    });
    assert_eq!(op, GuiOpCode::GameObjectCreate);
    assert_eq!(&bytes[0..4], &0x3151_4255u32.to_le_bytes()); // "UBQ1"
    assert!(bytes.len() > 20);

    let (op_mod, mod_bytes) = encode_native_gui_command(&NativeGuiCommand::GameObjectModify {
        id: "go:1:42".into(),
        name: Some("Renamed".into()),
        active: Some(false),
        tag: None,
        layer: Some(5),
        is_static: Some(true),
        parent_id: Some(None), // clear to root => parentMode = 1
        world_position_stays: Some(true),
        sibling_index: Some(0),
        undo_group_name: None,
    });
    assert_eq!(op_mod, GuiOpCode::GameObjectModify);
    assert_eq!(&mod_bytes[0..4], &0x3151_4255u32.to_le_bytes());

    let (op_play, play_bytes) = encode_native_gui_command(&NativeGuiCommand::PlayEnter {
        save_prefab_before_play: false,
    });
    assert_eq!(op_play, GuiOpCode::PlayEnter);
    assert!(play_bytes.is_empty());

    let ps_bytes = encode_project_settings_get("asset", Some("AudioManager"));
    assert_eq!(&ps_bytes[0..4], &0x3151_4255u32.to_le_bytes());
}

#[test]
fn read_status_active_selection_matches_decoded_hierarchy_and_resolves_in_editor_state() {
    use unbound_runtime::editor_gui_ffi::{decode_hierarchy, decode_status};

    fn push_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    // Encode a binary hierarchy ("UBH1") for session generation 3 with GO -500 and Light -501.
    let mut hbuf = Vec::new();
    hbuf.extend_from_slice(&0x3148_4255u32.to_le_bytes()); // "UBH1"
    hbuf.extend_from_slice(&3u64.to_le_bytes()); // session_gen
    hbuf.extend_from_slice(&2u32.to_le_bytes()); // string table len
    push_str(&mut hbuf, "Untagged");
    push_str(&mut hbuf, "UnityEngine.Light");
    hbuf.extend_from_slice(&1u32.to_le_bytes()); // 1 scene
    push_str(&mut hbuf, "Main");
    push_str(&mut hbuf, "Assets/Main.unity");
    hbuf.push(1 | 4); // loaded | active
    hbuf.extend_from_slice(&1u32.to_le_bytes()); // 1 root
    hbuf.extend_from_slice(&(-500i32).to_le_bytes());
    push_str(&mut hbuf, "Directional Light");
    hbuf.extend_from_slice(&0u32.to_le_bytes()); // tag
    hbuf.extend_from_slice(&0i32.to_le_bytes()); // layer
    hbuf.push(1 | 2); // activeSelf | activeInHierarchy
    hbuf.extend_from_slice(&u32::MAX.to_le_bytes()); // no prefab path
    hbuf.extend_from_slice(&1u32.to_le_bytes()); // 1 component
    hbuf.extend_from_slice(&(-501i32).to_le_bytes());
    hbuf.extend_from_slice(&1u32.to_le_bytes()); // UnityEngine.Light
    hbuf.push(2); // enabled = true
    hbuf.extend_from_slice(&0u32.to_le_bytes()); // 0 children

    let decoded_scenes = decode_hierarchy(&hbuf).expect("decode hierarchy");
    let scenes: Vec<SceneTree> = decoded_scenes
        .into_iter()
        .map(convert_native_scene)
        .collect();
    assert_eq!(scenes[0].roots[0].id, "go:3:-500");
    assert_eq!(scenes[0].roots[0].components[0].id, "comp:3:-501");

    // Encode a binary ReadStatus ("UBS1") carrying MakeObjectHandle("go:3:-500") selection.
    let mut sbuf = Vec::new();
    sbuf.extend_from_slice(&0x3153_4255u32.to_le_bytes()); // "UBS1"
    push_str(&mut sbuf, "Edit");
    sbuf.push(0); // flags
    sbuf.extend_from_slice(&3u64.to_le_bytes()); // session_gen
    sbuf.push(0); // open_scenes = null
    sbuf.push(0); // undo = null
    sbuf.push(0); // editor_camera = null
    sbuf.extend_from_slice(&1u32.to_le_bytes()); // selected_ids len
    push_str(&mut sbuf, "go:3:-500");
    push_str(&mut sbuf, "go:3:-500"); // active_selection_id
    push_str(&mut sbuf, "move");
    push_str(&mut sbuf, "local");

    let status = decode_status(&sbuf).expect("decode status");
    let active_id = status
        .active_selection_id
        .as_deref()
        .expect("active selection id");
    assert_eq!(active_id, scenes[0].roots[0].id);

    let mut state =
        unbound_editor_ui::state::EditorState::new(unbound_editor_ui::ThemePreset::Noir);
    state.scenes = scenes;
    state.active_selection_id = status.active_selection_id.clone();
    state.selected_ids = status.selected_ids.clone();

    let found = state
        .find_gameobject(active_id)
        .expect("ReadStatus active_selection_id must resolve in EditorState::find_gameobject");
    assert_eq!(found.name, "Directional Light");
    assert_eq!(found.components[0].id, "comp:3:-501");
}

#[test]
fn apply_prewarm_phase_pauses_during_play_and_compile_and_resumes_in_edit() {
    let progress = unbound_runtime::prewarm::PrewarmProgress::new();
    assert!(!progress.is_paused());
    assert!(!progress.is_cancelled());

    apply_prewarm_phase(&progress, SessionPhase::EnteringPlay);
    assert!(progress.is_paused());

    apply_prewarm_phase(&progress, SessionPhase::Play);
    assert!(progress.is_paused());

    apply_prewarm_phase(&progress, SessionPhase::Paused);
    assert!(progress.is_paused());

    apply_prewarm_phase(&progress, SessionPhase::ExitingPlay);
    assert!(progress.is_paused());

    apply_prewarm_phase(&progress, SessionPhase::Edit);
    assert!(!progress.is_paused());

    apply_prewarm_phase(&progress, SessionPhase::Compiling);
    assert!(progress.is_paused());

    apply_prewarm_phase(&progress, SessionPhase::Edit);
    assert!(!progress.is_paused());

    apply_prewarm_phase(&progress, SessionPhase::ShuttingDown);
    assert!(progress.is_cancelled());
}

#[test]
fn resolve_edit_frame_limit_defaults_to_five_for_screenshot_and_preserves_explicit_counts() {
    let shot = std::path::Path::new("shot.png");
    assert_eq!(resolve_edit_frame_limit(None, None), None);
    assert_eq!(resolve_edit_frame_limit(None, Some(shot)), Some(5));
    assert_eq!(resolve_edit_frame_limit(Some(20), Some(shot)), Some(20));
    assert_eq!(resolve_edit_frame_limit(Some(10), None), Some(10));
    assert_eq!(resolve_edit_frame_limit(Some(0), Some(shot)), Some(0));
}

#[test]
fn edit_session_claim_gate_skips_expired_and_cancelled_commands_and_claims_retry() {
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;
    use unbound_mcp::{CommandState, Router, ToolOutput};

    let shared = Arc::new(SharedState::new());
    shared.set_phase(SessionPhase::Edit);
    let (tx, rx) = mpsc::channel();
    let router = Arc::new(Router::new(Arc::clone(&shared), tx));

    let parse_error_code = |raw: &str| -> String {
        let v: serde_json::Value = serde_json::from_str(raw).expect("valid JSON-RPC response");
        assert_eq!(
            v["result"]["isError"], true,
            "expected error response: {raw}"
        );
        let inner: serde_json::Value =
            serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap())
                .expect("valid inner error JSON");
        inner["code"].as_str().unwrap().to_string()
    };

    // 1. Timed-out command stays in queue until resumed drain.
    let timed_out_resp = router
        .handle_message_for_session(
            "edit-client",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"G","timeoutMs":25}}}"#,
        )
        .unwrap();
    assert_eq!(parse_error_code(&timed_out_resp), "timeout");

    // 2. Cancelled command stays in queue until resumed drain.
    let r_cancel = Arc::clone(&router);
    let cancel_thread = thread::spawn(move || {
        r_cancel
            .handle_message_for_session(
                "edit-client",
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"G","timeoutMs":5000}}}"#,
            )
            .unwrap()
    });
    let expired_cmd = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let cancelled_cmd = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        router
            .handle_message_for_session(
                "edit-client",
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}"#,
            )
            .is_none()
    );
    assert_eq!(
        parse_error_code(&cancel_thread.join().unwrap()),
        "cancelled"
    );

    // 3. Valid retry command.
    let r_retry = Arc::clone(&router);
    let retry_thread = thread::spawn(move || {
        r_retry
            .handle_message_for_session(
                "edit-client",
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"G","timeoutMs":5000}}}"#,
            )
            .unwrap()
    });
    let retry_cmd = rx.recv_timeout(Duration::from_secs(5)).unwrap();

    // EditSession claim gate skips expired & cancelled commands and claims ONLY the valid retry.
    assert!(!claim_queued_mcp_command(&expired_cmd));
    assert_eq!(expired_cmd.state(), CommandState::Expired);

    assert!(!claim_queued_mcp_command(&cancelled_cmd));
    assert_eq!(cancelled_cmd.state(), CommandState::Cancelled);

    assert!(claim_queued_mcp_command(&retry_cmd));
    assert_eq!(retry_cmd.state(), CommandState::Claimed);
    retry_cmd.send_result(ToolOutput::Json(serde_json::json!({ "name": "G" })));
    let retry_resp: serde_json::Value =
        serde_json::from_str(&retry_thread.join().unwrap()).unwrap();
    assert_eq!(retry_resp["result"]["isError"], false);
}

#[test]
fn pending_change_accumulator_preserves_events_across_play_pause_mid_compile_errors_and_no_watch() {
    use std::path::PathBuf;
    use unbound_runtime::watch::{Changes, PendingChangeAccumulator};

    let make_script_edit = |p: &str| {
        let mut c = Changes::default();
        c.scripts.insert(PathBuf::from(p));
        c
    };
    let make_asset_edit = |p: &str| {
        let mut c = Changes::default();
        c.content.insert(PathBuf::from(p));
        c
    };

    // 1. Script edit during Play -> exit Play triggers compile immediately without a second write.
    {
        let mut acc = PendingChangeAccumulator::new();
        acc.record_changes(&make_script_edit("Assets/DuringPlay.cs"));
        let during_play = acc.plan_edit_actions(SessionPhase::Play == SessionPhase::Edit);
        assert!(!during_play.compile);
        assert!(!during_play.refresh_assets);

        // Exit Play -> Edit mode: compiles with NO second write.
        let on_exit = acc.plan_edit_actions(SessionPhase::Edit == SessionPhase::Edit);
        assert!(on_exit.compile);
        assert!(!on_exit.force_reload);
        ack_compile_completion(&mut acc, on_exit.snapshot, true, false);
        assert!(acc.is_empty());
    }

    // 2. Script + asset edits during Paused -> exit Paused triggers refresh + compile without second write.
    {
        let mut acc = PendingChangeAccumulator::new();
        acc.record_changes(&make_script_edit("Assets/DuringPause.cs"));
        acc.record_changes(&make_asset_edit("Assets/Textures/UI.png.meta"));
        let during_pause = acc.plan_edit_actions(SessionPhase::Paused == SessionPhase::Edit);
        assert!(!during_pause.compile);
        assert!(!during_pause.refresh_assets);

        let on_exit = acc.plan_edit_actions(SessionPhase::Edit == SessionPhase::Edit);
        assert!(on_exit.refresh_assets);
        assert!(on_exit.compile);
        acc.ack_assets(on_exit.snapshot);
        ack_compile_completion(&mut acc, on_exit.snapshot, true, false);
        assert!(acc.is_empty());
    }

    // 3. Explicit reload request: retained across Play/Paused, retained across reload=false compile,
    //    and retained when compile returns compiled-reload-deferred-playmode.
    {
        let mut acc = PendingChangeAccumulator::new();
        acc.record_requests(false, true);
        assert!(!acc.plan_edit_actions(false).compile);

        // Manual scripts_compile(reload=false) must NOT clear the pending reload request.
        let snap_no_reload = acc.snapshot();
        ack_compile_completion(&mut acc, snap_no_reload, false, false);
        let after_no_reload = acc.plan_edit_actions(true);
        assert!(after_no_reload.compile);
        assert!(after_no_reload.force_reload);

        // Explicit reload request must force reload when `scripts_compile(reload=true, force=false)`
        // runs with unchanged sources, and must NOT be discarded if reloaded=false and errorCount=0.
        let mut acc_req = PendingChangeAccumulator::new();
        acc_req.record_requests(false, true);
        assert!(resolve_compile_force(&acc_req, true, false));
        assert!(!resolve_compile_force(&acc_req, false, false));
        let snap_req = acc_req.snapshot();
        // Simulated unchanged/no-reload completion (ack_reload = false) keeps reload_request pending.
        ack_compile_completion(&mut acc_req, snap_req, false, false);
        assert!(acc_req.has_pending_reload_request());
        // Actual reload (ack_reload = true) clears it.
        ack_compile_completion(&mut acc_req, snap_req, true, false);
        assert!(acc_req.is_empty());

        // Play-mode compile that returns compiled-reload-deferred-playmode retains a reload request
        // for when Play exits.
        let snap_deferred = acc.snapshot();
        ack_compile_completion(&mut acc, snap_deferred, true, true);
        assert!(!acc.plan_edit_actions(false).compile);
        let on_play_exit = acc.plan_edit_actions(true);
        assert!(on_play_exit.compile);
        assert!(on_play_exit.force_reload);
        ack_compile_completion(&mut acc, on_play_exit.snapshot, true, false);
        assert!(acc.is_empty());
    }

    // 4. Compile error recovery: failed compile acknowledges failed generation (no spin-loop),
    //    and a subsequent fix edit bumps generation and compiles cleanly.
    {
        let mut acc = PendingChangeAccumulator::new();
        acc.record_changes(&make_script_edit("Assets/Broken.cs"));
        let attempt1 = acc.plan_edit_actions(true);
        assert!(attempt1.compile);
        // Compile fails -> acknowledges snapshot so idle Edit frames do not spin-loop.
        ack_compile_completion(&mut acc, attempt1.snapshot, true, false);
        assert!(!acc.plan_edit_actions(true).compile);

        // User fixes Broken.cs -> immediately triggers compile #2.
        acc.record_changes(&make_script_edit("Assets/Broken.cs"));
        let attempt2 = acc.plan_edit_actions(true);
        assert!(attempt2.compile);
        ack_compile_completion(&mut acc, attempt2.snapshot, true, false);
        assert!(acc.is_empty());
    }

    // 5. Edit arriving mid-compile: snapshot taken before compile; edit arriving while compile
    //    runs bumps generation past snapshot and triggers a follow-up compile automatically.
    {
        let mut acc = PendingChangeAccumulator::new();
        acc.record_changes(&make_script_edit("Assets/Live.cs"));
        let snap1 = acc.plan_edit_actions(true);
        assert!(snap1.compile);

        // Mid-compile edit arrives before compile #1 completes!
        acc.record_changes(&make_script_edit("Assets/Live.cs"));
        ack_compile_completion(&mut acc, snap1.snapshot, true, false);

        // Must STILL need compile for the mid-compile edit!
        let snap2 = acc.plan_edit_actions(true);
        assert!(snap2.compile);
        ack_compile_completion(&mut acc, snap2.snapshot, true, false);
        assert!(acc.is_empty());
    }

    // 6. Watcher disabled (`watch = false`): filesystem watcher edits are not ingested, while
    //    explicit compile/reload requests still work and are retained across Play/Paused.
    {
        let watch_enabled = false;
        let mut acc = PendingChangeAccumulator::new();
        if watch_enabled {
            acc.record_changes(&make_script_edit("Assets/IgnoredWhenNoWatch.cs"));
        }
        assert!(acc.is_empty());

        // Explicit script compilation request during Play still triggers on returning to Edit.
        acc.record_requests(true, false);
        assert!(!acc.plan_edit_actions(false).compile);
        let on_exit = acc.plan_edit_actions(true);
        assert!(on_exit.compile);
        assert!(on_exit.force_reload);
        ack_compile_completion(&mut acc, on_exit.snapshot, true, false);
        assert!(acc.is_empty());
    }
}

#[test]
fn script_create_and_transform_set_bump_gui_revisions_even_without_watcher() {
    let bridge = unbound_editor_ui::EditorBridge::new(std::sync::Arc::new(SharedState::new()));
    let asset0 = bridge.asset_revision();
    let mut0 = bridge.mutation_revision();
    let insp0 = bridge.inspector_revision();

    // Failed script_create must not bump asset revision.
    apply_mcp_tool_gui_revisions(&bridge, "script_create", false);
    assert_eq!(bridge.asset_revision(), asset0);
    assert_eq!(bridge.mutation_revision(), mut0);
    assert_eq!(bridge.inspector_revision(), insp0);

    // Successful script_create must bump asset revision even with watcher disabled.
    apply_mcp_tool_gui_revisions(&bridge, "script_create", true);
    assert_eq!(bridge.asset_revision(), asset0 + 1);
    assert_eq!(bridge.mutation_revision(), mut0);
    assert_eq!(bridge.inspector_revision(), insp0);

    // Failed transform_set bumps nothing; successful transform_set bumps inspector revision only.
    apply_mcp_tool_gui_revisions(&bridge, "transform_set", false);
    assert_eq!(bridge.inspector_revision(), insp0);
    apply_mcp_tool_gui_revisions(&bridge, "transform_set", true);
    assert_eq!(bridge.inspector_revision(), insp0 + 1);
    assert_eq!(bridge.mutation_revision(), mut0);
    assert_eq!(bridge.asset_revision(), asset0 + 1);
}

#[test]
fn mcp_transform_set_parses_and_encodes_same_binary_op_as_gui() {
    use serde_json::json;

    // 1. Single-target GUI vs MCP binary wire layout parity (identical bytes except trailing return_result).
    let (gui_op, gui_bytes) = encode_native_gui_command(&NativeGuiCommand::TransformSet {
        id: "go:1:42".into(),
        space: "world".into(),
        position: Some([1.5, 2.5, -3.5]),
        local_position: None,
        euler_angles: Some([10.0, 20.0, 30.0]),
        local_euler_angles: None,
        local_scale: Some([2.0, 2.0, 2.0]),
        undo_group_name: Some("Move Hero".into()),
    });
    let mcp_parsed = parse_mcp_transform_set(&json!({
        "id": "go:1:42",
        "space": "WORLD",
        "position": [1.5, 2.5, -3.5],
        "eulerAngles": { "x": 10.0, "y": 20.0, "z": 30.0 },
        "localScale": [2.0, 2.0, 2.0],
        "undoGroupName": "Move Hero"
    }))
    .expect("valid MCP transform_set");
    let (mcp_op, mcp_bytes) = encode_transform_set_op(&mcp_parsed);
    assert_eq!(gui_op, GuiOpCode::TransformSet);
    assert_eq!(mcp_op, GuiOpCode::TransformSet);
    assert_eq!(gui_bytes.len(), mcp_bytes.len());
    assert_eq!(
        &gui_bytes[..gui_bytes.len() - 1],
        &mcp_bytes[..mcp_bytes.len() - 1]
    );
    assert_eq!(*gui_bytes.last().unwrap(), 0); // GUI skips result payload
    assert_eq!(*mcp_bytes.last().unwrap(), 1); // MCP returns transform summary

    // 2. Multi-target + axis masks GUI vs MCP parity.
    let (gui_multi_op, gui_multi_bytes) =
        encode_native_gui_command(&NativeGuiCommand::MultiTransformSet {
            ids: vec!["go:1:10".into(), "go:1:11".into(), "go:1:12".into()],
            space: "local".into(),
            local_position: Some([7.0, 0.0, 0.0]),
            pos_mask: 1,
            local_euler_angles: Some([0.0, 45.0, 0.0]),
            rot_mask: 2,
            local_scale: Some([1.0, 1.0, 3.0]),
            scale_mask: 4,
            undo_group_name: None,
        });
    let mcp_multi = parse_mcp_transform_set(&json!({
        "id": "go:1:10",
        "extraIds": ["go:1:11", "go:1:12"],
        "localPosition": [7.0, 0.0, 0.0],
        "posMask": 1,
        "localEulerAngles": [0.0, 45.0, 0.0],
        "rotMask": 2,
        "localScale": [1.0, 1.0, 3.0],
        "scaleMask": 4
    }))
    .expect("valid multi MCP transform_set");
    let (mcp_multi_op, mcp_multi_bytes) = encode_transform_set_op(&mcp_multi);
    assert_eq!(gui_multi_op, mcp_multi_op);
    assert_eq!(
        &gui_multi_bytes[..gui_multi_bytes.len() - 1],
        &mcp_multi_bytes[..mcp_multi_bytes.len() - 1]
    );

    // 3. Quaternions (array + object with default w=1).
    let quat_op = parse_mcp_transform_set(&json!({
        "id": "go:1:5",
        "rotation": [0.0, 0.70710677, 0.0, 0.70710677],
        "localRotation": { "x": 0.0, "y": 0.0, "z": 0.0 }
    }))
    .expect("quaternion parse");
    assert_eq!(quat_op.rotation, Some([0.0, 0.70710677, 0.0, 0.70710677]));
    assert_eq!(quat_op.local_rotation, Some([0.0, 0.0, 0.0, 1.0]));

    // 4. Error semantics match MCP contract.
    assert_eq!(
        parse_mcp_transform_set(&json!({})).unwrap_err().0,
        "invalid_argument"
    );
    assert_eq!(
        parse_mcp_transform_set(&json!({ "id": "go:1:5", "space": "screen" }))
            .unwrap_err()
            .0,
        "invalid_argument"
    );
    assert_eq!(
        parse_mcp_transform_set(&json!({ "id": "go:1:5", "space": "" }))
            .unwrap_err()
            .0,
        "invalid_argument"
    );
    assert_eq!(
        parse_mcp_transform_set(&json!({ "id": "go:1:5", "posMask": 8 }))
            .unwrap_err()
            .0,
        "invalid_argument"
    );
    assert_eq!(
        parse_mcp_transform_set(&json!({ "id": "go:1:5", "position": [1.0, 2.0] }))
            .unwrap_err()
            .0,
        "type_mismatch"
    );
    assert_eq!(
        parse_mcp_transform_set(&json!({ "id": "go:1:5", "rotation": [1.0, "bad", 0.0, 1.0] }))
            .unwrap_err()
            .0,
        "type_mismatch"
    );
    assert_eq!(
        parse_mcp_transform_set(&json!({ "id": "go:1:5", "extraIds": ["go:1:6", ""] }))
            .unwrap_err()
            .0,
        "invalid_argument"
    );
}

#[test]
fn camera_motion_matches_binary_status_finite_values_and_layout() {
    use unbound_runtime::editor_gui_ffi::NativeCameraMotion;

    assert_eq!(size_of::<NativeCameraMotion>(), 80);
    assert_eq!(std::mem::offset_of!(NativeCameraMotion, marquee_active), 76);
    let motion = super::session::camera_motion(NativeCameraMotion {
        position: [1., f32::NAN, 3.],
        rotation: [0., 0., 0., 1.],
        euler_angles: [0., 10., 20.],
        pivot: [1., 2., f32::NEG_INFINITY],
        orthographic_size: 4.,
        fly_speed: f32::INFINITY,
        marquee_rect: [0., 0., 0.25, 0.5],
        marquee_active: 1,
    });
    let shared = SharedState::new();
    shared.publish_camera_motion(motion, 41, Some(unbound_mcp::DOTNET_UNIX_EPOCH_TICKS));
    let snapshot = shared.snapshot();
    assert_eq!(snapshot.gpu_frames_rendered, 41);
    assert_eq!(
        snapshot.virtual_clock_utc.as_deref(),
        Some("1970-01-01T00:00:00Z")
    );
    assert_eq!(
        snapshot.editor_camera,
        serde_json::json!({
            "position": [1., 0., 3.], "rotation": [0., 0., 0., 1.],
            "eulerAngles": [0., 10., 20.], "pivot": [1., 2., 0.],
            "orthographicSize": 4., "flySpeed": 0.,
            "marqueeRect": [0., 0., 0.25, 0.5], "marqueeActive": true
        })
    );
}
