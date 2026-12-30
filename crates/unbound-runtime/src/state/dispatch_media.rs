use super::*;

pub(super) fn dispatch_media(s: &RuntimeState, method: &str, request: &str) -> Result<String> {
    match method {
        "texture-sampling-properties" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                handle: u64,
                filter_mode: i32,
                wrap_u: i32,
                wrap_v: i32,
                wrap_w: i32,
                aniso_level: i32,
            }
            let r: Request = serde_json::from_str(request)?;
            handle::plain(r.handle, method).map_err(anyhow::Error::msg)?;
            anyhow::ensure!(r.handle != 0, "sampler properties require a texture handle");
            backend().texture_sampler(
                r.handle,
                [r.filter_mode, r.wrap_u, r.wrap_v, r.wrap_w, r.aniso_level],
            );
            Ok("true".to_owned())
        }
        "texture-mipmap-limit" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                handle: u64,
                max_drop: u32,
                #[serde(default)]
                fixed: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            handle::plain(r.handle, method).map_err(anyhow::Error::msg)?;
            anyhow::ensure!(r.handle != 0, "a mipmap limit requires a texture handle");
            backend().texture_mip_limit(r.handle, r.max_drop, r.fixed);
            Ok("true".to_owned())
        }
        "texture-sampler-state" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                handle: u64,
                mip_bias: Option<f32>,
            }
            let r: Request = serde_json::from_str(request)?;
            handle::plain(r.handle, method).map_err(anyhow::Error::msg)?;
            if let Some(bias) = r.mip_bias {
                set_texture_mip_bias(r.handle, bias);
            }
            Ok(json!(
                s.texture_mip_biases
                    .read_or_recover()
                    .get(&r.handle)
                    .copied()
                    .unwrap_or(0.0)
            )
            .to_string())
        }
        "mesh-object" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                guid: String,
                file_id: i64,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(
                crate::lighting::mesh_object(&s.db(), &s.unity_data, &r.guid, r.file_id)?
                    .to_string(),
            )
        }
        "load-texture-object" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                guid: String,
                file_id: i64,
                handle: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            let backend = s.backend.read_or_recover();
            Ok(crate::lighting::load_texture_object(
                &s.db(),
                &s.unity_data,
                &r.guid,
                r.file_id,
                r.handle,
                |handle, texture| backend.upload_texture(handle, texture),
            )?
            .to_string())
        }
        "texture-platforms" => {
            // The installation's platform modules a texture's settings list, with each entry at
            // its defaults (what the Editor adds to a texture's .meta when it saves its settings).
            // Measured for the 6000.0 family only: nothing is added for another.
            let platforms: &[String] = if s.new_meta_measured { &s.new_meta.platforms } else { &[] };
            let entries: Vec<_> = platforms
                .iter()
                .map(|name| json!({ "name": name, "entry": unbound_assets::new_meta::texture_platform_entry(name) }))
                .collect();
            Ok(serde_json::Value::Array(entries).to_string())
        }
        "model-mesh" => {
            #[derive(Deserialize)]
            struct Request {
                guid: String,
                index: usize,
            }
            let r: Request = serde_json::from_str(request)?;
            let model = imported_model(Guid::parse(&r.guid).context("bad guid")?)?;
            Ok(model_mesh_json(&model, r.index)?.to_string())
        }
        "upload-model-mesh" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
                guid: String,
                index: usize,
            }
            let r: Request = serde_json::from_str(request)?;
            let guid = Guid::parse(&r.guid).context("bad guid")?;
            let model = imported_model(guid)?;
            let mesh = model.meshes.get(r.index).context("no such mesh")?;
            let owned = crate::models::model_mesh_owned(mesh);
            drop(model);
            if let Ok(mut sprite_cache) = unbound_world::sprite_batch::global_cache().write() {
                sprite_cache.remove_mesh(r.handle);
            }
            s.backend.read_or_recover().upload_mesh(r.handle, owned);
            let mut cache = s.models.lock_or_recover();
            cache.mark_mesh_uploaded(guid, r.index);
            if cache.is_empty() {
                s.models_non_empty.store(false, Ordering::Release);
            }
            Ok("{}".to_string())
        }
        "texture-pixels" => {
            // An imported texture's requested mip of one image (an array slice, a cube face; a
            // volume's level holds all its depth slices), rows bottom first, retaining float
            // precision.
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                guid: String,
                #[serde(default)]
                mip: usize,
                #[serde(default)]
                layer: Option<usize>,
                /// The pixels before any compression (what OnPostprocessTexture is given).
                #[serde(default)]
                before_compression: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            let texture = if r.before_compression {
                let guid = Guid::parse(&r.guid).context("bad guid")?;
                let db = s.db();
                let asset = db.by_guid(guid).context("no such asset")?;
                let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
                note_guid_only_texture(s, asset, &meta);
                let importer = TextureImporter {
                    before_compression: true,
                    ..texture_importer(s)
                };
                s.imports.get_or_import(&importer, &asset.file, &meta)?
            } else {
                imported_texture(s, &r.guid)?
            };
            let mip = match r.layer {
                // Without a layer: the n-th stored level, as 2D textures always asked.
                None => texture.mips.get(r.mip),
                Some(layer) => texture.level(layer, r.mip),
            }
            .context("the texture has no such mip")?;
            let format = match texture.format {
                unbound_assets::texture::TextureFormat::Rgba8 => 0,
                unbound_assets::texture::TextureFormat::Rgba32F => 2,
            };
            Ok(json!({ "width": mip.width, "height": mip.height, "format": format, "hasAlpha": texture.has_alpha,
                "rgba": crate::models::base64(&mip.data) }).to_string())
        }
        "texture-source" => {
            // What an imported texture's source image is: its size before scaling and whether
            // some pixel is not opaque (TextureImporter.GetSourceTextureWidthAndHeight and
            // DoesSourceTextureHaveAlpha), and the imported size.
            texture_source_json(s, request)
        }
        "texture-raw" => {
            // An imported block-compressed texture's mip chain as stored (none for others).
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let mut texture = imported_texture_shallow(s, &r.guid)?;
            if texture.blocks.is_none()
                && (texture.deferred_block_format.is_some()
                    || texture.deferred_crunch_format.is_some())
            {
                if r.guid.starts_with(crate::sprite_atlases::PAGE_KEY_PREFIX)
                    || r.guid.starts_with(GENERATED_KEY_PREFIX)
                {
                    let mut owned = (*texture).clone();
                    owned.ensure_mips(&s.imports)?;
                    let importer = texture_importer(s);
                    owned.materialize_deferred_blocks(&importer.project)?;
                    texture = Arc::new(owned);
                } else {
                    // Re-import regular asset textures with exact mobile compression on this
                    // thread so real ASTC/ETC2/Crunch blocks are encoded from original source
                    // pixels and cached under the distinct exact cache key.
                    let _guard =
                        unbound_assets::texture::ForceExactMobileCompressionGuard::enter();
                    texture = imported_texture_shallow(s, &r.guid)?;
                }
            }
            let blocks = texture
                .blocks
                .as_ref()
                .context("the texture is not block-compressed")?;
            let raw = if let Some(crunched) = &texture.crunched {
                crate::models::base64(&crunched.data)
            } else {
                crate::models::base64(&concat(&blocks.mips))
            };
            Ok(json!({ "format": blocks.format.unity_format(), "raw": raw }).to_string())
        }
        "texture-crunch-blocks" => {
            #[derive(Deserialize)]
            struct Request {
                data: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let data = crate::fonts::decode_base64(&r.data).context("data is not base64")?;
            let image = unbound_assets::texture::crunch::transcode(&data)?;
            Ok(
                json!({ "format": image.format.unity_format(), "width": image.width,
                "height": image.height, "mips": image.blocks.mips.len(),
                "blocks": crate::models::base64(&concat(&image.blocks.mips)) })
                .to_string(),
            )
        }
        "texture-decode-blocks" => {
            // One level of BC blocks (Unity's TextureFormat `format`) as RGBA8, as GetPixels32
            // reads it; with `floats`, BC6H and ASTC HDR as RGBA floats.
            #[derive(Deserialize)]
            struct Request {
                format: i32,
                width: u32,
                height: u32,
                data: String,
                #[serde(default)]
                floats: bool,
                #[serde(default)]
                eac16: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            let blocks = crate::fonts::decode_base64(&r.data).context("data is not base64")?;
            let rgba =
                decode_texture_blocks(r.format, r.width, r.height, r.floats, r.eac16, &blocks)?;
            Ok(json!({ "rgba": crate::models::base64(&rgba) }).to_string())
        }
        "texture-compress-blocks" => {
            // One RGBA8 level (rows as stored) block-compressed to Unity's TextureFormat
            // `format` (Texture2D.Compress).
            #[derive(Deserialize)]
            struct Request {
                format: i32,
                width: u32,
                height: u32,
                data: String,
                #[serde(default, rename = "highQuality")]
                high_quality: bool,
                /// With the import's encoder (pixels a texture's postprocessor changed).
                #[serde(default)]
                import: bool,
                /// Clamped 0..=100 editor compression quality (`EditorUtility.CompressTexture`).
                #[serde(default)]
                quality: Option<i32>,
                #[serde(default)]
                srgb: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            let rgba = crate::fonts::decode_base64(&r.data).context("data is not base64")?;
            let blocks = compress_texture_blocks(
                r.format,
                r.width,
                r.height,
                r.high_quality,
                r.import,
                r.quality,
                r.srgb,
                &rgba,
            )?;
            Ok(json!({ "blocks": crate::models::base64(&blocks) }).to_string())
        }
        "texture-layers" => {
            // An imported texture's images: slices of an array, depth of a volume, cube faces.
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let guid = Guid::parse(&r.guid).context("bad guid")?;
            let db = s.db();
            let asset = db.by_guid(guid).context("no such asset")?;
            let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
            note_guid_only_texture(s, asset, &meta);
            let texture = s
                .imports
                .get_or_import_shallow(&texture_importer(s), &asset.file, &meta)?;
            Ok(json!({
                "layers": texture.layers,
                "mipCount": texture.mip_count(),
                "dimension": texture.dimension(),
                "mipBias": texture.mip_bias,
            })
            .to_string())
        }
        "sprite-atlases" => {
            let all_guids: Vec<Guid> =
                with_atlas_index(s, |idx| idx.atlases.iter().map(|a| a.guid).collect());
            ensure_play_mode_atlases(s, &all_guids);
            let guard = s.atlases.read_or_recover();
            let json = match guard.as_ref() {
                Some(set) => crate::sprite_atlases::to_json_string(set),
                None => crate::sprite_atlases::to_json_string(
                    &crate::sprite_atlases::AtlasSet::default(),
                ),
            };
            Ok(json)
        }
        "sprite-atlases-index" => Ok(with_atlas_index(
            s,
            crate::sprite_atlases::index_to_json_string,
        )),
        "sprite-atlases-ensure" => {
            #[derive(Deserialize)]
            struct Request {
                #[serde(default)]
                guids: Vec<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            let target_guids: Vec<Guid> = r.guids.iter().filter_map(|g| Guid::parse(g)).collect();
            let requested: HashSet<Guid> = target_guids.iter().copied().collect();
            ensure_play_mode_atlases(s, &target_guids);
            let guard = s.atlases.read_or_recover();
            let json = match guard.as_ref() {
                Some(set) => crate::sprite_atlases::to_json_subset_string(set, &requested),
                None => crate::sprite_atlases::to_json_string(
                    &crate::sprite_atlases::AtlasSet::default(),
                ),
            };
            Ok(json)
        }
        "sprite-atlases-pack" => {
            #[derive(Deserialize)]
            struct Request {
                paths: Vec<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            if r.paths.iter().any(|p| s.db().by_path(p).is_none()) {
                let _ = s.refresh_assets();
            }
            let _pack_guard = s.atlas_pack_lock.lock_or_recover();
            let packed = crate::sprite_atlases::pack_all(
                &r.paths,
                &s.db(),
                &texture_importer(s),
                &s.imports,
            );
            let json = crate::sprite_atlases::to_json_string(&packed);
            let mut guard = s.atlases.write_or_recover();
            guard
                .get_or_insert_with(crate::sprite_atlases::AtlasSet::default)
                .merge(&packed);
            drop(guard);
            *s.atlas_index.write_or_recover() = None;
            *s.build_atlas_index.write_or_recover() = None;
            s.loaded_atlas_blobs.write_or_recover().clear();
            drop(_pack_guard);
            if packed.cancelled.is_none() {
                let mut recent = s.traced_texels.lock_or_recover();
                if let Some((key, _)) = recent.as_ref()
                    && let Some(page) = key.strip_prefix(crate::sprite_atlases::PAGE_KEY_PREFIX)
                    && let Some((guid, _)) = page.split_once(':')
                    && let Some(guid) = Guid::parse(guid)
                    && packed.atlases.iter().any(|(g, _)| *g == guid)
                {
                    *recent = None;
                }
            }
            Ok(json)
        }
        "sprite-geometry" => {
            // A sprite made at runtime (Sprite.Create), or an imported sprite's fallback outline:
            // its Tight mesh, texture rect and fallback physics shape, traced as the importer
            // traces them.
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                #[serde(flatten)]
                texels: TexelSource,
                rect: [f32; 4],
                pivot: [f32; 2],
                pixels_per_unit: f32,
                extrude: u32,
                tight: bool,
                physics: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            let texels = texel_source(s, &r.texels)?;
            let texture = texels.texture();
            let geometry = unbound_assets::sprite_mesh::sprite_geometry(
                &texture,
                &unbound_assets::sprite_mesh::SpriteSource {
                    rect: r.rect,
                    pivot: r.pivot,
                    pixels_per_unit: r.pixels_per_unit,
                    extrude: r.extrude,
                    tight: r.tight,
                    detail: -1.0,
                    outline: &[],
                    physics_shape: &[],
                    generate_physics_shape: r.physics,
                },
                false,
            );
            Ok(json!({
                "mesh": geometry.mesh,
                "textureRect": geometry.texture_rect,
                "physics": geometry.physics,
            })
            .to_string())
        }
        "sprite-outline" => {
            // SpriteUtility.GenerateOutline; with a sprite's pivot and pixels per unit,
            // SpriteUtility.GenerateOutlineFromSprite.
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                #[serde(flatten)]
                texels: TexelSource,
                rect: [f32; 4],
                detail: f32,
                tolerance: u8,
                holes: bool,
                sprite: Option<SpriteFrame>,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct SpriteFrame {
                pivot: [f32; 2],
                pixels_per_unit: f32,
            }
            let r: Request = serde_json::from_str(request)?;
            let texels = texel_source(s, &r.texels)?;
            let texture = texels.texture();
            let paths = match r.sprite {
                Some(sprite) => unbound_assets::sprite_mesh::sprite_outline(
                    &texture,
                    r.rect,
                    sprite.pivot,
                    sprite.pixels_per_unit,
                    r.detail,
                    r.tolerance,
                    r.holes,
                ),
                None => unbound_assets::sprite_mesh::rect_outline(
                    &texture,
                    r.rect,
                    r.detail,
                    r.tolerance,
                    r.holes,
                ),
            };
            Ok(json!({ "paths": paths }).to_string())
        }
        "sprite-mesh-boundary" => {
            // A Polygon-mode sprite's SpriteUtility.GenerateOutlineFromSprite: its mesh's boundary.
            #[derive(Deserialize)]
            struct Request {
                vertices: Vec<[f32; 2]>,
                triangles: Vec<u16>,
            }
            let r: Request = serde_json::from_str(request)?;
            let path = unbound_assets::sprite_mesh::mesh_boundary(&r.vertices, &r.triangles);
            let paths: Vec<_> = Some(path).filter(|p| !p.is_empty()).into_iter().collect();
            Ok(json!({ "paths": paths }).to_string())
        }
        "model-messages" => {
            // The errors a model's import logs (a file whose content does not read: see
            // `unbound_assets::model::ModelReadError`).
            // `root`: the directory the game sees the project in (`Application.dataPath`'s).
            #[derive(Deserialize)]
            struct Request {
                guid: String,
                root: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let guid = Guid::parse(&r.guid).context("bad guid")?;
            let model = imported_model(guid)?;
            let errors: Vec<String> = match &model.read_error {
                Some(error) => {
                    let db = state().db();
                    let asset = db.by_guid(guid).context("no such asset")?;
                    vec![error.message(&r.root, &asset.path)]
                }
                None => Vec::new(),
            };
            Ok(json!({ "errors": errors }).to_string())
        }
        "model-postprocess" => {
            // What a model's postprocessors are given beyond its prefab: the FBX user properties
            // of its nodes, by the nodes' GameObjects, the name the root had in the file when it
            // was its single top-level node, the file's order of the nodes and whether the
            // importer sorts the hierarchy by name.
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let model = imported_model(Guid::parse(&r.guid).context("bad guid")?)?;
            let nodes: Vec<serde_json::Value> = model
                .user_properties
                .iter()
                .filter_map(|(node, properties)| {
                    let game_object = model.nodes.get(*node as usize)?.game_object.id;
                    let properties: Vec<serde_json::Value> = properties
                        .iter()
                        .map(|p| {
                            use unbound_assets::model::UserValue;
                            let (kind, value) = match &p.value {
                                UserValue::Bool(b) => ("bool", json!(b)),
                                UserValue::Int(i) => ("int", json!(i)),
                                UserValue::Float(f) => ("float", json!(f)),
                                UserValue::String(t) => ("string", json!(t)),
                                UserValue::Vector(v) => ("vector", json!(v)),
                                UserValue::Color(c) => ("color", json!(c)),
                            };
                            json!({ "name": p.name, "type": kind, "value": value })
                        })
                        .collect();
                    Some(json!({ "gameObject": game_object.to_string(), "properties": properties }))
                })
                .collect();
            // The GameObjects in the file's depth-first order, which the postprocessors see.
            let file_order: Vec<String> = model
                .file_order
                .iter()
                .filter_map(|i| model.nodes.get(*i as usize))
                .map(|n| n.game_object.id.to_string())
                .collect();
            let serialize_desc = |d: &unbound_assets::model::NodeDescription| {
                json!({
                    "floats": d.floats.iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
                    "ints": d.ints.iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
                    "vectors": d.vectors.iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
                    "strings": d.strings.iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
                })
            };
            let cameras: Vec<serde_json::Value> = model
                .nodes
                .iter()
                .filter_map(|node| {
                    let cam = node.camera.as_ref()?;
                    Some(json!({
                        "gameObject": node.game_object.id.to_string(),
                        "description": serialize_desc(&cam.description),
                    }))
                })
                .collect();
            let lights: Vec<serde_json::Value> = model
                .nodes
                .iter()
                .filter_map(|node| {
                    let light = node.light.as_ref()?;
                    Some(json!({
                        "gameObject": node.game_object.id.to_string(),
                        "description": serialize_desc(&light.description),
                    }))
                })
                .collect();
            let animated_user_properties: Vec<serde_json::Value> = model
                .animated_user_properties
                .iter()
                .filter_map(|prop| {
                    let go = model.nodes.get(prop.node as usize)?.game_object.id;
                    let keys: Vec<serde_json::Value> = prop
                        .keys
                        .iter()
                        .map(|k| json!([k.time, k.value, k.in_slope, k.out_slope]))
                        .collect();
                    Some(json!({
                        "gameObject": go.to_string(),
                        "take": prop.take,
                        "name": prop.name,
                        "keys": keys,
                    }))
                })
                .collect();
            let takes: Vec<serde_json::Value> = model
                .takes
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "firstFrame": t.first_frame,
                        "lastFrame": t.last_frame,
                        "sampleRate": t.sample_rate,
                    })
                })
                .collect();
            let clips: Vec<serde_json::Value> = model
                .clips
                .iter()
                .filter(|c| !c.preview)
                .map(|c| {
                    json!({
                        "name": c.name,
                        "takeStart": c.human_clip_range.map_or(c.take_start, |(s, _)| s),
                        "length": c.length,
                        "sampleRate": c.sample_rate,
                    })
                })
                .collect();
            Ok(json!({
                "nodes": nodes,
                "rootNodeName": model.root_node_name,
                "fileOrder": file_order,
                "sorted": model.settings.sort_hierarchy_by_name,
                "cameras": cameras,
                "lights": lights,
                "animatedUserProperties": animated_user_properties,
                "takes": takes,
                "clips": clips,
            })
            .to_string())
        }
        "model-takes" => {
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let model = imported_model(Guid::parse(&r.guid).context("bad guid")?)?;
            let takes: Vec<serde_json::Value> = model
                .takes
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "firstFrame": t.first_frame,
                        "lastFrame": t.last_frame,
                        "sampleRate": t.sample_rate,
                    })
                })
                .collect();
            let clips: Vec<serde_json::Value> = model
                .clips
                .iter()
                .filter(|c| !c.preview)
                .map(|c| {
                    json!({
                        "name": c.name,
                        "takeStart": c.human_clip_range.map_or(c.take_start, |(s, _)| s),
                        "length": c.length,
                        "sampleRate": c.sample_rate,
                    })
                })
                .collect();
            Ok(json!({ "takes": takes, "clips": clips }).to_string())
        }
        "model-child-order" => {
            // The order the importer sorts children with these names into.
            #[derive(Deserialize)]
            struct Request {
                names: Vec<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            let names: Vec<&str> = r.names.iter().map(String::as_str).collect();
            Ok(json!({ "order": unbound_assets::model::hierarchy_name_sort(&names) }).to_string())
        }
        "model-file-ids" => {
            // The fileIDs of a model's hierarchy objects as its postprocessors left them.
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Object {
                class_id: i32,
                class_name: String,
                path: String,
            }
            #[derive(Deserialize)]
            struct Request {
                guid: String,
                objects: Vec<Object>,
            }
            let r: Request = serde_json::from_str(request)?;
            let model = imported_model(Guid::parse(&r.guid).context("bad guid")?)?;
            let objects: Vec<unbound_assets::model::HierarchyObject> = r
                .objects
                .iter()
                .map(|o| unbound_assets::model::HierarchyObject {
                    class_id: o.class_id,
                    class_name: &o.class_name,
                    below_root: &o.path,
                })
                .collect();
            let ids: Vec<String> = model
                .hierarchy_file_ids(&objects)
                .iter()
                .map(|id| id.to_string())
                .collect();
            Ok(json!({ "ids": ids }).to_string())
        }
        "generated-texture-release" => {
            #[derive(Deserialize)]
            struct Request {
                key: String,
            }
            let r: Request = serde_json::from_str(request)?;
            release_generated_texture(&r.key);
            Ok("{}".to_string())
        }
        "texture-sprites" => {
            #[derive(Deserialize)]
            struct Request {
                guid: String,
            }
            let r: Request = serde_json::from_str(request)?;
            let guid = texture_guid(&r.guid)?;
            let textures = s.textures.read_or_recover();
            let texture = textures.get(&guid).context("the texture is not imported")?;
            let polygon = texture.polygon;
            let sprites: Vec<_> = texture
                .sprites
                .iter()
                .map(|sp| {
                    json!({
                        "fileId": sp.file_id,
                        "name": sp.name,
                        "rect": [sp.texture_rect.x, sp.texture_rect.y, sp.texture_rect.width, sp.texture_rect.height],
                        "pivot": sp.pivot,
                        "border": sp.border,
                        "pixelsPerUnit": sp.texture_pixels_per_unit,
                        "meshType": sp.mesh_type as i32,
                        "polygon": polygon,
                        "mesh": sp.mesh,
                        "textureRectBounds": sp.texture_rect_bounds,
                        "physics": sp.physics,
                        "vertices": sp.vertices,
                        "indices": sp.indices,
                        "weights": sp.weights.iter().map(|w| json!({ "weights": w.weights, "bones": w.bones })).collect::<Vec<_>>(),
                        "bones": sp.bones.iter().map(|b| json!({
                            "name": b.name,
                            "guid": b.guid,
                            "position": b.position,
                            "rotation": b.rotation,
                            "length": b.length,
                            "parentId": b.parent_id,
                            "color": b.color,
                        })).collect::<Vec<_>>(),
                        "secondaryTextures": sp.secondary_textures.iter().map(|t| json!({ "name": t.name, "guid": t.guid })).collect::<Vec<_>>(),
                        "spriteId": sp.sprite_id,
                    })
                })
                .collect();
            Ok(json!({ "name": texture.name, "sprites": sprites }).to_string())
        }
        "font-open" => {
            let r: crate::fonts::OpenRequest = serde_json::from_str(request)?;
            Ok(crate::fonts::open(&r, &s.unity_data)?.to_string())
        }
        "font-face" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(crate::fonts::describe(r.handle)?.to_string())
        }
        "font-strike" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
                pixels: i32,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(crate::fonts::strike(r.handle, r.pixels)?.to_string())
        }
        "font-single-adjustments" => {
            let r: crate::fonts::SingleAdjustmentRequest = serde_json::from_str(request)?;
            Ok(crate::fonts::single_adjustments(&r)?.to_string())
        }
        "font-marks" => {
            let r: crate::fonts::MarkRequest = serde_json::from_str(request)?;
            Ok(crate::fonts::marks(&r)?.to_string())
        }
        "font-ligatures" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
                glyphs: Option<Vec<u32>>,
                lookup: Option<i32>,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(crate::fonts::ligatures(r.handle, r.glyphs.as_deref(), r.lookup)?.to_string())
        }
        "font-pair-adjustments" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
                glyphs: Option<Vec<u32>>,
                lookup: Option<i32>,
                second: Option<u32>,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(
                crate::fonts::pair_adjustments(r.handle, r.glyphs.as_deref(), r.lookup, r.second)?
                    .to_string(),
            )
        }
        "font-legacy-kerning" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
                pixels: i32,
                #[serde(default)]
                unscaled: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(crate::fonts::legacy_kerning(r.handle, r.pixels, r.unscaled)?.to_string())
        }
        "font-kerning" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
                /// The first glyphs of the pairs; absent: every glyph.
                firsts: Option<Vec<u16>>,
                /// The second glyphs; absent: every glyph.
                seconds: Option<Vec<u16>>,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(
                crate::fonts::kerning(r.handle, r.firsts.as_deref(), r.seconds.as_deref())?
                    .to_string(),
            )
        }
        "font-has-character" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
                codepoint: u32,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(json!(crate::fonts::has_char(r.handle, r.codepoint)).to_string())
        }
        "font-os-fonts" => {
            // Font.GetOSInstalledFontNames, Font.GetPathsToOSFonts and FontEngine's system fonts.
            let fonts = crate::fonts::os_fonts();
            let mut names: Vec<&str> = fonts.iter().map(|f| f.family.as_str()).collect();
            names.dedup();
            let paths: Vec<_> = fonts.iter().map(|f| &f.path).collect();
            let faces: Vec<_> = fonts
                .iter()
                .map(|f| json!({ "family": f.family, "style": f.style, "path": f.path, "index": f.index }))
                .collect();
            Ok(json!({ "names": names, "paths": paths, "faces": faces }).to_string())
        }
        "audio-settings" => {
            // The project's audio settings and the configuration in use.
            Ok(json!({
                "project": s.audio.settings,
                "configuration": s.audio.configuration(),
                "device": s.audio.has_device(),
                // `driverCapabilities` and the layout the mixer runs, which a device narrower
                // than the request lowers while the configuration keeps the request.
                "driverCapabilities": crate::audio::driver_capabilities(s.audio.device_channels()),
                "activeSpeakerMode": s.audio.active_speaker_mode(),
            })
            .to_string())
        }
        "audio-mixer-group" => {
            let group: crate::audio::effects::GroupSpec = serde_json::from_str(request)?;
            s.audio.configure_group(group)?;
            Ok("{}".to_owned())
        }
        "audio-load-clip" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            let ok = load_audio_clip_data(r.handle)?;
            Ok(json!({ "ok": ok }).to_string())
        }
        "audio-prefetch-clip" => Ok(json!({ "ok": true }).to_string()),
        "audio-clip-ready" => Ok(json!({ "ready": true }).to_string()),
        "audio-unload-clip" => {
            #[derive(Deserialize)]
            struct Request {
                handle: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            let unloaded = unload_audio_clip_data(r.handle);
            Ok(json!({ "unloaded": unloaded }).to_string())
        }
        "audio-reset" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                #[serde(flatten)]
                configuration: crate::audio::AudioConfiguration,
                #[serde(default)]
                finish_capture_buffer: bool,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(json!({ "ok": s.audio.reset_with_capture_tail(r.configuration, r.finish_capture_buffer) }).to_string())
        }
        "audio-renderer-start" => Ok(json!(s.audio.capture_start()).to_string()),
        "audio-renderer-stop" => Ok(json!(s.audio.capture_stop()).to_string()),
        "audio-renderer-count" => {
            let delta_time: f32 = serde_json::from_str(request)?;
            Ok(json!(s.audio.capture_sample_count(delta_time)).to_string())
        }
        "audio-renderer-render" => {
            #[derive(Deserialize)]
            struct Request {
                length: usize,
                sinks: Vec<crate::audio::capture::SinkRequest>,
                #[serde(rename = "deltaTime")]
                delta_time: f32,
            }
            let r: Request = serde_json::from_str(request)?;
            Ok(serde_json::to_string(&s.audio.capture_render(
                r.length,
                r.sinks,
                r.delta_time,
            )?)?)
        }
        "audio-mic-devices" => Ok(json!(s.audio.microphone_devices()).to_string()),
        "audio-mic-caps" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                device_name: Option<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            let (min_freq, max_freq) = s.audio.microphone_caps(r.device_name.as_deref());
            Ok(json!({ "minFreq": min_freq, "maxFreq": max_freq }).to_string())
        }
        "audio-mic-start" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                device_name: Option<String>,
                r#loop: bool,
                length_sec: i32,
                frequency: i32,
                clip_handle: u64,
            }
            let r: Request = serde_json::from_str(request)?;
            match s.audio.microphone_start(
                r.device_name.as_deref(),
                r.r#loop,
                r.length_sec,
                r.frequency,
                r.clip_handle,
            ) {
                Ok(started) => Ok(json!({
                    "ok": true,
                    "channels": started.channels,
                    "frames": started.frames,
                    "frequency": started.frequency,
                })
                .to_string()),
                Err(error) => Ok(json!({ "ok": false, "error": error }).to_string()),
            }
        }
        "audio-mic-end" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                device_name: Option<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            s.audio.microphone_end(r.device_name.as_deref());
            Ok("{}".to_owned())
        }
        "audio-spatializer-names" => Ok(json!(s.audio.spatializer_plugin_names()).to_string()),
        "audio-spatializer-name" => Ok(json!(s.audio.spatializer_plugin_name()).to_string()),
        "audio-spatializer-set" => {
            #[derive(Deserialize)]
            struct Request {
                name: Option<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            let ok = s
                .audio
                .set_spatializer_plugin_name(r.name.as_deref().unwrap_or(""));
            Ok(json!({ "ok": ok }).to_string())
        }
        "audio-mixer-effect-names" => Ok(json!(s.audio.mixer_effect_names()).to_string()),
        "audio-mixer-effect-params" => {
            #[derive(Deserialize)]
            struct Request {
                name: Option<String>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "camelCase")]
            struct ParamWire<'a> {
                name: &'a str,
                description: &'a str,
                units: &'a str,
                display_scale_bits: u32,
                display_exponent_bits: u32,
                min_range_bits: u32,
                max_range_bits: u32,
                default_value_bits: u32,
            }
            let r: Request = serde_json::from_str(request)?;
            let params = s.audio.mixer_effect_params(r.name.as_deref().unwrap_or(""));
            let wire: Option<Vec<ParamWire<'_>>> = params.as_ref().map(|defs| {
                defs.iter()
                    .map(|p| ParamWire {
                        name: &p.name,
                        description: &p.description,
                        units: &p.units,
                        display_scale_bits: p.display_scale.to_bits(),
                        display_exponent_bits: p.display_exponent.to_bits(),
                        min_range_bits: p.min_range.to_bits(),
                        max_range_bits: p.max_range.to_bits(),
                        default_value_bits: p.default_value.to_bits(),
                    })
                    .collect()
            });
            Ok(json!(wire).to_string())
        }
        "audio-mixer-effect-sidechain" => {
            #[derive(Deserialize)]
            struct Request {
                name: Option<String>,
            }
            let r: Request = serde_json::from_str(request)?;
            let ok = s
                .audio
                .mixer_effect_can_be_sidechain_target(r.name.as_deref().unwrap_or(""));
            Ok(json!({ "ok": ok }).to_string())
        }
        // A texture's importer section at the Editor's defaults, the installed platforms listed:
        // the order and the values of the settings a texture's section lacks.
        "texture-meta-template" => Ok(json!({
            "section": if s.new_meta_measured {
                meta_section(unbound_assets::new_meta::NewImporter::Texture, Path::new("Texture.png"), &s.new_meta.in_3d())
            } else {
                String::new()
            }
        })
        .to_string()),
        other => bail!("unknown native method `{other}`"),
    }
}
