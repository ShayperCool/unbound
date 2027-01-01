use super::*;

pub(crate) fn dispatch_binary(
    method: &str,
    request: &str,
    blob: &[u8],
) -> Result<(String, Vec<u8>)> {
    match method {
        "baked-gi-bake" => {
            let r: crate::baked_gi::BakeRequest = serde_json::from_str(request)?;
            let (json, out_blob) = crate::baked_gi::bake_request_binary(r, blob)?;
            Ok((json.to_string(), out_blob))
        }
        "baked-gi-reflection-image" => {
            let r: crate::baked_gi::DefaultReflectionRequest = serde_json::from_str(request)?;
            let (json, out_blob) = crate::baked_gi::reflection_image_binary(r, blob)?;
            Ok((json.to_string(), out_blob))
        }
        "baked-gi-default-reflection" => {
            let r: crate::baked_gi::DefaultReflectionRequest = serde_json::from_str(request)?;
            let (json, out_blob) = crate::baked_gi::default_reflection_binary(r, blob)?;
            Ok((json.to_string(), out_blob))
        }
        "baked-gi-lighting-data" => {
            let r: crate::baked_gi::LightingDataRequest = serde_json::from_str(request)?;
            let (json, out_blob) = crate::baked_gi::lighting_data_file_binary(r)?;
            Ok((json.to_string(), out_blob))
        }
        "light-transport-populate" => {
            let r: crate::light_transport::PopulateRequest = serde_json::from_str(request)?;
            let json = crate::light_transport::populate_binary(r, blob)?;
            Ok((json.to_string(), Vec::new()))
        }
        "model-clip-curves" => {
            let s = state();
            if let Some(pack) = &s.standalone_pack {
                let curves = pack.rpc_model_clip_curves(request)?;
                return Ok(("{}".to_string(), curves));
            }
            #[derive(Deserialize)]
            struct Request {
                guid: String,
                index: usize,
            }
            let r: Request = serde_json::from_str(request)?;
            let guid = Guid::parse(&r.guid).context("bad guid")?;
            let model = imported_model(guid)?;
            let db = s.db();
            let path = db.by_guid(guid).map_or("", |a| a.path.as_str());
            let curves = crate::models::model_clip_curves_binary(&model, r.index, path, &db)?;
            Ok(("{}".to_string(), curves))
        }
        "bundle-open" => open_bundle_binary(request, blob).map(|json| (json, Vec::new())),
        "project-imports-stat" => {
            let out = project_imports_stat_binary(blob)?;
            Ok(("{}".to_string(), out))
        }
        "asset-main-types-batch" => {
            let out = asset_main_types_batch_binary(request, blob)?;
            Ok(("{}".to_string(), out))
        }
        other if other.starts_with("font-") => {
            let s = state();
            match crate::fonts::dispatch_binary(other, blob, &s.unity_data) {
                Some(res) => Ok((String::new(), res?)),
                None => anyhow::bail!("unknown binary font method `{other}`"),
            }
        }
        other => anyhow::bail!("unknown binary method `{other}`"),
    }
}

pub fn dispatch(method: &str, request: &str) -> Result<String> {
    let s = state();
    if let Some(pack) = &s.standalone_pack
        && let Some(res) = pack.dispatch(s, method, request)
    {
        return res;
    }
    match method {
        "scene-prefetch" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                key: String,
                #[serde(default)]
                pack_atlases: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            let (generation, guids, warm_prefabs) =
                prefetch_scene_assets_async(s, &r.key, r.pack_atlases)?;
            Ok(json!({ "generation": generation, "guids": guids, "warmPrefabs": warm_prefabs })
                .to_string())
        }
        "assets-prefetch" => {
            #[derive(Deserialize)]
            struct Request {
                guids: Vec<String>,
                #[serde(default)]
                wait: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            let generation = if r.wait {
                prefetch_assets_by_guids(s, &r.guids)?
            } else {
                prefetch_assets_by_guids_async(s, r.guids)
            };
            Ok(json!({ "generation": generation }).to_string())
        }
        "warm-prefab" => {
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let warmed = if let Some(guid) = Guid::parse(&r.guid) {
                if s.loader.is_prefab_cached(guid) {
                    true
                } else {
                    use unbound_scene::PrefabSource;
                    s.loader.prefab(guid, &mut Vec::new()).is_ok()
                }
            } else {
                false
            };
            Ok(if warmed { "true" } else { "false" }.to_owned())
        }
        "scene-prefetch-clear" => {
            #[derive(Deserialize)]
            struct Request {
                #[serde(default)]
                generation: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            s.scene_prefetch.lock_or_recover().clear(r.generation);
            Ok("true".to_owned())
        }
        "lighting-data" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                guid: String,
                file_id: i64,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(
                crate::lighting::lighting_data(&s.db(), &s.unity_data, &r.guid, r.file_id)?
                    .to_string(),
            )
        }
        "realtime-gi-load" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                guid: String,
                file_id: i64,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(crate::realtime_gi::load(&s.db(), &s.unity_data, &r.guid, r.file_id)?.to_string())
        }
        "realtime-gi-bake" => {
            let r: crate::realtime_gi::BakeRequest = serde_json::from_str(request)?;
            Ok(crate::realtime_gi::bake_request(r)?.to_string())
        }
        "baked-gi-reflection-image" => {
            let r: crate::baked_gi::DefaultReflectionRequest = serde_json::from_str(request)?;
            Ok(crate::baked_gi::reflection_image(r)?.to_string())
        }
        "baked-gi-lighting-data" => {
            let r: crate::baked_gi::LightingDataRequest = serde_json::from_str(request)?;
            Ok(crate::baked_gi::lighting_data_file(r)?.to_string())
        }
        "baked-gi-default-reflection" => {
            let r: crate::baked_gi::DefaultReflectionRequest = serde_json::from_str(request)?;
            Ok(crate::baked_gi::default_reflection(r)?.to_string())
        }
        // Why the lightmapper's denoiser cannot be had (null: it can), resolved once per process.
        "baked-gi-denoiser" => Ok(serde_json::json!({
            "unavailable": unbound_project::denoiser::library().err().map(|e| format!("{e:#}")),
        })
        .to_string()),
        "baked-gi-bake" => {
            let r: crate::baked_gi::BakeRequest = serde_json::from_str(request)?;
            Ok(crate::baked_gi::bake_request(r)?.to_string())
        }
        "light-transport-populate" => {
            let r: crate::light_transport::PopulateRequest = serde_json::from_str(request)?;
            Ok(crate::light_transport::populate(r)?.to_string())
        }
        "light-transport-release" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                world_id: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::light_transport::release(r.world_id);
            Ok("null".into())
        }
        "light-transport-integrate" => {
            let r: crate::light_transport::IntegrateRequest = serde_json::from_str(request)?;
            Ok(crate::light_transport::integrate(r)?.to_string())
        }
        "light-transport-dering" => {
            let r: crate::light_transport::DeringRequest = serde_json::from_str(request)?;
            Ok(crate::light_transport::dering(r)?.to_string())
        }
        "light-transport-assign-channels" => {
            let r: crate::light_transport::AssignChannelsRequest = serde_json::from_str(request)?;
            Ok(crate::light_transport::assign_channels(r)?.to_string())
        }
        "realtime-gi-release" => {
            #[derive(serde::Deserialize)]
            struct Request {
                handle: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::realtime_gi::release(r.handle);
            Ok("null".into())
        }
        "video-probe" => {
            #[derive(serde::Deserialize)]
            struct Request {
                path: String,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(crate::video::probe(&r.path)?.to_string())
        }
        "video-probe-start" => {
            #[derive(serde::Deserialize)]
            struct Request {
                path: String,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(json!({ "id": crate::video::probe_start(&r.path) }).to_string())
        }
        "video-probe-poll" => {
            #[derive(serde::Deserialize)]
            struct Request {
                id: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(match crate::video::probe_poll(r.id) {
                None => json!({ "done": false }),
                Some(Ok(result)) => json!({ "done": true, "result": result }),
                Some(Err(error)) => json!({ "done": true, "error": error }),
            }
            .to_string())
        }
        "video-probe-forget" => {
            #[derive(serde::Deserialize)]
            struct Request {
                id: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::video::probe_forget(r.id);
            Ok("{}".into())
        }
        "video-open" => {
            #[derive(serde::Deserialize)]
            struct Request {
                path: String,
                width: usize,
                height: usize,
                fps: f64,
                #[serde(default)]
                alpha: bool,
                #[serde(default)]
                codec: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let (id, alpha) = crate::video::open(&r.path, r.width, r.height, r.fps, r.alpha, &r.codec);
            Ok(json!({ "id": id, "alpha": alpha }).to_string())
        }
        "video-audio-open" => {
            // A video's audio track decoded by ffmpeg: when `clip != 0`, attached as the data of
            // streamed clip `clip` (AudioSource/Direct); when `clip == 0`, pulled directly by
            // `video_audio_pull` (APIOnly).
            #[derive(serde::Deserialize)]
            struct Request {
                clip: u64,
                path: String,
                track: usize,
                channels: usize,
                rate: u32,
            }
            let r: Request = serde_json::from_str(request)?;
            let (id, stream) = crate::video::audio_open(&r.path, r.track, r.channels, r.rate);
            if r.clip != 0 {
                let provider = crate::audio::StreamProvider(std::sync::Arc::new(move |out: &mut [f32]| stream.provide(out)));
                if !state().audio.set_clip_provider(r.clip, provider) {
                    crate::video::audio_close(id);
                    anyhow::bail!("no streamed clip {} for a video's audio", r.clip);
                }
            }
            Ok(json!({ "id": id }).to_string())
        }
        "video-audio-control" => {
            #[derive(serde::Deserialize)]
            struct Request {
                id: u64,
                playing: Option<bool>,
                speed: Option<f64>,
                restart: Option<f64>,
                sync: Option<f64>,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::video::audio_control(r.id, r.playing, r.speed, r.restart, r.sync)?;
            Ok("{}".into())
        }
        "video-audio-close" => {
            #[derive(serde::Deserialize)]
            struct Request {
                id: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::video::audio_close(r.id);
            Ok("{}".into())
        }
        "video-close" => {
            #[derive(serde::Deserialize)]
            struct Request {
                id: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::video::close(r.id);
            Ok("{}".into())
        }
        "cursor" => crate::cursor::set(request),
        "vsync" => crate::presentation::set(request),
        "screen-resolution" => crate::presentation::set_resolution(request),
        "display-info" => crate::display::query(request),
        "mac-system-info" => crate::mac_sysinfo::query_system_info(),
        "mac-battery" => crate::mac_sysinfo::query_battery(),
        "keyboard-configuration" => Ok(crate::keyboard_config::snapshot()),
        "gamepads-poll" => {
            #[derive(serde::Deserialize)]
            struct Request {
                family: String,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(crate::gamepads::poll(&r.family).to_string())
        }
        "ime-state" => crate::ime::state(request),
        "ime-request" => crate::ime::request(request),
        "stage-profile-counters" => {
            if request == "sync" {
                crate::stage_profile::sync_burst_watermark();
            }
            Ok(crate::stage_profile::format_rpc_counters())
        }
        "bundle-audio-prepare" => {
            prepare_bundle_audio(request);
            Ok(String::new())
        }
        "bundle-audio-release" => {
            release_bundle_audio(request);
            Ok(String::new())
        }
        "bundle-open" => open_bundle(request),
        "bundle-cache-form" => bundle_cache_form(request),
        "bundle-close" => {
            #[derive(serde::Deserialize)]
            struct Request {
                id: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::bundles::close(r.id);
            Ok("{}".into())
        }
        "bundle-trim-caches" | "trim-native-caches" => {
            let open_freed = crate::bundles::evict_all_caches();
            let global_freed = unbound_assets::bundle::evict_global_block_cache();
            let freed = open_freed.saturating_add(global_freed);
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            {
                unsafe extern "C" {
                    fn malloc_trim(pad: usize) -> std::ffi::c_int;
                }
                unsafe {
                    let _ = malloc_trim(0);
                }
            }
            Ok(serde_json::json!({ "freedBytes": freed }).to_string())
        }
        "content-build-inspect-asset" => crate::content_build::inspect_asset(s, request),
        "content-build-write-serialized" => crate::content_build::write_serialized(s, request),
        "content-build-archive-bundle" => crate::content_build::archive_bundle(request),
        "build-player-compile-request" => build_player_compile_request(s, request),
        // What shaders declare, served directly by `RuntimeState` (with or without a renderer).
        "shader-declarations" => s.shader_declarations_req()?.shader_request(request),
        "compute-declarations" => s.shader_declarations_req()?.compute_request(request),
        "observe-compute-pragmas" => {
            #[cfg(feature = "runtime-shader-compile")]
            if let Some(decls) = s.shader_declarations() {
                decls.observe_compute_pragmas(Path::new(request));
            }
            Ok(String::new())
        }
        "shader-list" => Ok(s.shader_declarations_req()?.all_shaders()),
        "shader-messages" => s.shader_declarations_req()?.shader_messages_request(request),
        "compute-messages" => s.shader_declarations_req()?.compute_messages_request(request),
        "graphics-fence" => backend()
            .graphics_fence(request == "insert")
            .map(|sequence| sequence.to_string())
            .map_err(|e| anyhow::anyhow!("{e}")),
        "shader-passes" => dispatch_shader_passes(s, backend().as_ref(), request),
        "shader-warmup" => backend()
            .shader_warmup(serde_json::from_str(request)?)
            .map_err(|e| anyhow::anyhow!("{e}")),
        "compute-kernel-threads" => {
            #[derive(serde::Deserialize)]
            struct Request {
                file: String,
                kernel: String,
                #[serde(default)]
                keywords: Vec<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            dispatch_compute_kernel_threads(s, backend().as_ref(), &r.file, &r.kernel, &r.keywords)
        }
        "asset-info" => asset_info_json(s, request),
        "resources-find" => {
            let r: ResourcesRequest = serde_json::from_str(request)?;
            let key = r.path.to_lowercase();
            let mut found = Vec::new();
            if r.folder {
                let prefix = if key.is_empty() {
                    String::new()
                } else {
                    format!("{key}/")
                };
                for (k, guids) in s.resources.read_or_recover().iter() {
                    if k.starts_with(&prefix) || *k == key {
                        found.extend(guids.iter().copied());
                    }
                }
            } else if let Some(guids) = s.resources.read_or_recover().get(&key) {
                found.extend(guids.iter().copied());
            }
            let db = s.db();
            // A file the DefaultImporter imports as a DefaultAsset (no ScriptedImporter taking
            // it) is no Resources asset, whatever its name shares with other files
            // (matches the Unity 6000.0.71f1 Editor, tests/projects/resourcesnames b, c, d, e, g,
            // h, i). `Load` takes the first that loads, `LoadAll` lists them in order.
            let mut assets: Vec<_> = found
                .into_iter()
                .filter_map(|g| db.by_guid(g))
                .filter(|a| !loads_as_default_asset(effective_kind(s, a).0, asset_importer(a)))
                .collect();
            assets.sort_by(|a, b| resources_order(&a.path).cmp(&resources_order(&b.path)));
            let list: Vec<_> = assets
                .into_iter()
                .map(|a| json!({ "guid": a.guid.to_string(), "path": a.path }))
                .collect();
            Ok(serde_json::Value::Array(list).to_string())
        }
        "asset-import" => {
            // Editor APIs that made, moved or deleted asset files: the database follows.
            #[derive(Deserialize)]
            struct Request {
                paths: Vec<ImportPath>,
            }
            let r: Request = serde_json::from_str(request)?;
            let (assets, shaders) = s.import_with_shader_changes(&r.paths);
            Ok(json!({ "assets": assets, "shadersChanged": shaders }).to_string())
        }
        // ImportAsset on an existing path reimports in place on the managed side, without
        // asking asset-import to create metadata or change the asset listing.
        "shader-source-changed" => {
            let changed = if shader_source(request) == Some(ShaderSource::Root) {
                s.invalidate_shaders();
                true
            } else {
                s.file_of(request).is_some_and(|p| s.refresh_shader_includes(Some(&HashSet::from([p])), &[]))
            };
            Ok(if changed { "1" } else { "0" }.into())
        }
        "asset-refresh" => {
            let (assets, shaders) = s.refresh_for_managed();
            Ok(json!({ "assets": assets, "shadersChanged": shaders }).to_string())
        }
        "startup-new-metas" => {
            let paths = std::mem::take(&mut *s.startup_new_metas.lock_or_recover());
            Ok(json!(paths).to_string())
        }
        "importer-layout" => {
            // The Editor's layout of an importer's settings, which it writes whole whenever it
            // saves them (tests/projects/importermeta). Measured for the 6000.0 family only.
            #[derive(Deserialize)]
            struct Request {
                importer: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let layout = s
                .new_meta_measured
                .then(|| unbound_assets::new_meta::importer_layout(&r.importer))
                .flatten();
            Ok(match layout {
                Some((section, entry)) => json!({ "section": section, "platformEntry": entry }),
                None => json!({ "section": null, "platformEntry": null }),
            }
            .to_string())
        }
        "script-meta-section" => Ok(json!({
            "section": if s.new_meta_measured { unbound_assets::new_meta::MONO_IMPORTER_SECTION } else { "" }
        })
        .to_string()),
        "asset-roots" => {
            // The asset database's roots, and whether the project holds each (where editor APIs write).
            let roots: Vec<_> = s
                .asset_roots
                .iter()
                .map(|(dir, path)| {
                    json!({
                        "path": path,
                        "editable": s.editable_roots.iter().any(|root| root == dir),
                    })
                })
                .collect();
            Ok(serde_json::Value::Array(roots).to_string())
        }
        "asset-header" => {
            // What a .meta a script's save wrote holds (AssetImporter.assetBundleName, its
            // importer's section): read again into the database as a rescan reads it, without
            // importing the asset; its importer and labels as the listing gives them, null for a
            // path of no asset.
            #[derive(Deserialize)]
            struct Request {
                path: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let Some(file) = s.db().by_path(&r.path).map(|a| a.file.clone()) else {
                return Ok("null".into());
            };
            let mut meta = file.into_os_string();
            meta.push(".meta");
            let header = unbound_project::assetdb::read_meta_header(std::path::Path::new(&meta));
            let mut answer = serde_json::Value::Null;
            s.update_db(false, |db| {
                if let Some(a) = db.set_header(&r.path, header) {
                    answer = json!({
                        "importer": asset_importer(a),
                        "labels": a.labels,
                        "bundle": a.bundle.name,
                        "variant": a.bundle.variant,
                    });
                }
            });
            Ok(answer.to_string())
        }
        "asset-list" => asset_list_json(s),
        "asset-script" => {
            // The script (GUID, fileID) of a YAML asset's first MonoBehaviour (a ScriptableObject's
            // class). Stream line-by-line so multi-MB YAML or binary `.asset` files stop on the
            // header without reading the entire file into RAM.
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let db = s.db();
            let asset = db
                .by_guid(Guid::parse(&r.guid).context("bad guid")?)
                .context("no such asset")?;
            let (script, file_id) = read_asset_script_ref(&asset.file).unwrap_or_default();
            Ok(json!({ "script": script, "fileId": file_id }).to_string())
        }
        "asset-main-type" => {
            // Lightweight header-only inspection of an unloaded texture or native-format asset's
            // main object without decoding pixels, building a YAML DOM or loading PPtr graphs.
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let db = s.db();
            let asset = db
                .by_guid(Guid::parse(&r.guid).context("bad guid")?)
                .context("no such asset")?;
            let (kind, _) = effective_kind(s, asset);
            let answer = match peek_main_type_cached(s, kind, asset) {
                MainTypePeek::Default => json!({ "status": "default" }),
                MainTypePeek::Texture2D => json!({ "status": "texture", "shape": "2d" }),
                MainTypePeek::Cubemap => json!({ "status": "texture", "shape": "cube" }),
                MainTypePeek::Texture2DArray => json!({ "status": "texture", "shape": "2darray" }),
                MainTypePeek::Texture3D => json!({ "status": "texture", "shape": "3d" }),
                MainTypePeek::Object {
                    class_id,
                    file_id,
                    script_guid,
                    script_file_id,
                } => json!({
                    "status": "object",
                    "classId": class_id,
                    "fileId": file_id,
                    "scriptGuid": script_guid,
                    "scriptFileId": script_file_id,
                }),
                MainTypePeek::Fallback => json!({ "status": "fallback" }),
            };
            Ok(answer.to_string())
        }
        "editor-resource" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                path: Option<String>,
                path_id: Option<i64>,
                // A resource by its bare name (no folder, no extension).
                name: Option<String>,
                // An object of a built-in resource file by `{guid, fileId}`.
                guid: Option<String>,
                file_id: Option<i64>,
            }
            let r: Request = serde_json::from_str(request)?;
            if let Some(guid) = r.guid {
                anyhow::ensure!(
                    r.path.is_none() && r.path_id.is_none(),
                    "an editor resource request by guid takes a fileId, not a path or a path id"
                );
                let file_id = r
                    .file_id
                    .context("an editor resource request by guid needs a fileId")?;
                Ok(
                    crate::editor_resources::builtin_object(
                        &s.db(),
                        &s.unity_data,
                        &guid,
                        file_id,
                    )?
                    .to_string(),
                )
            } else if let Some(path) = r.path {
                Ok(crate::editor_resources::find(&s.unity_data, &path)?.to_string())
            } else if let Some(name) = r.name {
                Ok(crate::editor_resources::find_by_name(&s.unity_data, &name)?.to_string())
            } else {
                let id = r
                    .path_id
                    .context("an editor resource request needs a path or a path id")?;
                Ok(crate::editor_resources::object(&s.unity_data, id)?.to_string())
            }
        }
        "builtin-shader-source" => {
            #[derive(Deserialize)]
            struct Request {
                name: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let source = s
                .builtin_shader_file(&r.name)
                .and_then(|f| std::fs::read_to_string(f).ok())
                .unwrap_or_default();
            Ok(json!(source).to_string())
        }
        "shader-find" => {
            #[derive(Deserialize)]
            struct Request {
                name: String,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(json!(
                s.shader_guid(&r.name)
                    .map(|g| g.to_string())
                    .unwrap_or_default()
            )
            .to_string())
        }
        "memory-stats" => {
            let (clips, clip_bytes) = s.audio.clip_memory();
            let sprites = s.textures.read_or_recover().len();
            let (prefabs, prefab_bytes) = s.loader.cached_prefabs();
            let (models, model_bytes) = s.models.lock_or_recover().stats();
            Ok(json!({
                "audioClips": clips,
                "audioBytes": clip_bytes,
                "spriteTextures": sprites,
                "cachedPrefabs": prefabs,
                "cachedPrefabBytes": prefab_bytes,
                "cachedModels": models,
                "cachedModelBytes": model_bytes,
            })
            .to_string())
        }
        "request-script-compilation" => {
            // CompilationPipeline.RequestScriptCompilation: compiled and reloaded between frames.
            crate::game::request_compilation();
            Ok("{}".to_string())
        }
        "has-pending-compile-request" => Ok(json!({
            "pending": crate::game::has_pending_compile_request(),
            "canRestart": crate::game::can_startup_compile_restart(),
        })
        .to_string()),
        "request-startup-compile-restart" => {
            #[derive(Deserialize, Default)]
            struct Request {
                #[serde(rename = "sessionState")]
                session_state: Option<String>,
            }
            let r: Request = serde_json::from_str(request).unwrap_or_default();
            let restarting = crate::game::request_startup_compile_restart(r.session_state);
            Ok(json!({ "restarting": restarting }).to_string())
        }
        "request-script-reload" => {
            // EditorUtility.RequestScriptReload: reloaded without recompilation between frames.
            crate::game::request_script_reload();
            Ok("{}".to_string())
        }
        "import-settings" => set_import_settings(s, request),
        "clear-import-settings" => clear_import_settings(s, request),
        "prefab-written" => {
            // Editor APIs wrote a prefab file: the prefabs and scenes nesting it expand it again.
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let guid = Guid::parse(&r.guid).context("bad guid")?;
            s.loader.invalidate(Some(guid));
            crate::imported_prefabs::forget_preprocessed_prefab(Some(guid));
            s.scene_prefetch.lock_or_recover().clear(0);
            s.session_yaml_epoch.fetch_add(1, Ordering::AcqRel);
            Ok("{}".to_string())
        }
        "postprocessors" => {
            // Which imports the editor domain's AssetPostprocessors change (models: the model
            // callbacks; prefabs: OnPostprocessPrefab; preprocess_prefabs: OnPreprocessAsset
            // without OnPostprocessPrefab); a document-mutating change forgets expanded prefabs.
            #[derive(Deserialize)]
            struct Request {
                models: bool,
                prefabs: bool,
                #[serde(default)]
                preprocess_prefabs: bool,
                #[serde(default)]
                assemblies_hash: Option<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            if crate::imported_prefabs::set_postprocessing_full(
                r.models,
                r.prefabs,
                r.preprocess_prefabs,
                r.assemblies_hash.as_deref(),
            ) {
                s.loader.invalidate(None);
                s.scene_prefetch.lock_or_recover().clear(0);
                s.session_yaml_epoch.fetch_add(1, Ordering::AcqRel);
            }
            Ok("{}".to_string())
        }
        "script-reload" => {
            // The reload a locked session deferred (EditorApplication.UnlockReloadAssemblies).
            #[derive(Deserialize)]
            struct Request {
                #[serde(default)]
                optimized: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::game::request_restart(r.optimized);
            Ok("{}".to_string())
        }
        "scripting-defines" => {
            // PlayerSettings.SetScriptingDefineSymbols: the group's defines for the run's
            // compilations (the caller asks for the compilation when the active group changed).
            #[derive(Deserialize)]
            struct Request {
                group: String,
                defines: String,
            }
            let r: Request = serde_json::from_str(request)?;
            crate::game::set_scripting_defines(&r.group, &r.defines);
            Ok("{}".to_string())
        }
        // The PluginImporter section the Editor writes into a plug-in's `.meta` that has no
        // platform settings when it writes the file again; "" when the `.meta` has them.
        "plugin-meta-section" => plugin_default_section(request),
        // The importer section the Editor writes into a `.meta` that holds a GUID alone when it
        // writes the file again (its labels set); "" where that is not measured.
        "label-meta-section" => label_meta_section(request),
        "scripted-importers" => set_scripted_importers(request),
        "scripted-asset-candidates" => scripted_asset_candidates(request),
        "player-import-scripted-asset" => player_import_scripted_asset(request),
        // The importer the Editor gives an asset's extension (its native importer, the
        // DefaultImporter for an extension none declares), and that importer's section of a new
        // asset where it is measured ("" where not): what a `.meta` naming another importer is
        // written with (tests/projects/importerpick labels.*).
        "extension-importer" => extension_importer(request),
        // Batch filter for SpriteImports.Imported: returns the subset of texture asset paths
        // whose .meta may need a Single sprite ID (or could not be fast-skipped).
        "textures-needing-sprite-id" => textures_needing_sprite_id(request),
        // The system clipboard's text (`GUIUtility.systemCopyBuffer`).
        "clipboard-get" => crate::clipboard::get(request),
        "clipboard-set" => crate::clipboard::set(request),
        // Lightweight validation tokens for the opt-in Play Mode decoded-document RAM cache.
        "yaml-docs-stamp" => yaml_docs_stamp(s, request),
        "yaml-docs-stamp-valid" => yaml_docs_stamp_valid(s, request),
        other => dispatch_media(s, other, request),
    }
}
