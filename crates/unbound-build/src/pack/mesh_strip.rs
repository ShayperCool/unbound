//! Conservative build-time vertex channel usage analyzer for Unity's
//! `PlayerSettings.stripUnusedMeshComponents` (`StripUnusedMeshComponents: 1`).
//!
//! Only strips optional channels (`Tangent`, `Color`, `UV1..UV7`) from non-readable
//! (`isReadable == 0`) models when every reference to the model in the build is statically bound
//! to known materials/shaders that provably do not read those channels. Any dynamic reference
//! (`Resources/`, `StreamingAssets/`, `preloadedAssets`, `MonoBehaviour` field, unpaired
//! `MeshFilter`, null material slot, unknown shader, `.shadergraph`, or unreadable file) falls
//! back conservatively to keeping all channels (`REQ_ALL`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use unbound_project::{AssetDb, Project};
use unbound_yaml::{Document, Guid, ObjectRef, Value};

pub(crate) const REQ_TANGENT: u32 = 1 << 0;
pub(crate) const REQ_COLOR: u32 = 1 << 1;
pub(crate) const REQ_UV1: u32 = 1 << 2;
pub(crate) const REQ_UV2: u32 = 1 << 3;
pub(crate) const REQ_ALL: u32 = (1 << 9) - 1;

/// Returns the required-channel bit for UV channel `ch` (`1..=7`), or `0` for `ch == 0` (UV0 is
/// never stripped) or `ch >= 8`.
#[inline]
pub(crate) const fn req_uv_bit(ch: usize) -> u32 {
    if ch >= 1 && ch <= 7 {
        1u32 << (1 + ch)
    } else {
        0
    }
}

/// Unity's built-in extra resources GUID (`0000000000000000f000000000000000`).
const BUILTIN_EXTRA_GUID: &str = "0000000000000000f000000000000000";

/// Returns `true` when `unity_path` lives inside a `Resources/` or `StreamingAssets/` folder
/// (case-insensitive) and may be loaded dynamically at runtime with arbitrary materials.
pub(crate) fn is_dynamic_load_path(unity_path: &str) -> bool {
    unity_path.split(['/', '\\']).any(|seg| {
        seg.eq_ignore_ascii_case("Resources") || seg.eq_ignore_ascii_case("StreamingAssets")
    })
}

/// Per-model channel stripping decision produced by [`MeshChannelStripPlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModelStripDecision {
    /// Bitmask of channels that must be kept (`REQ_*`). `REQ_ALL` disables stripping.
    pub(crate) required_channels: u32,
    /// True when the model is instantiated directly as a prefab (`PrefabInstance` -> `.fbx`) and
    /// unremapped embedded materials inside `ImportedModel` must also be checked for normal maps.
    pub(crate) check_embedded_materials: bool,
}

impl ModelStripDecision {
    pub(crate) const fn keep_all() -> Self {
        Self {
            required_channels: REQ_ALL,
            check_embedded_materials: false,
        }
    }

    /// Resolves the final required-channel bitmask after inspecting `imported.materials` (for
    /// direct model-prefab instantiations) and `imported.settings.is_readable`.
    pub(crate) fn resolve_for_imported(
        self,
        imported: &unbound_assets::model::ImportedModel,
    ) -> Option<u32> {
        if imported.settings.is_readable {
            return None;
        }
        let mut req = self.required_channels;
        if req == REQ_ALL {
            return None;
        }
        if self.check_embedded_materials {
            // Embedded Unity materials compile as `Standard`, which may use lightmap UVs and
            // requires tangents when any unremapped material carries a bump/normal texture.
            req |= REQ_UV1 | REQ_UV2;
            for mat in &imported.materials {
                if mat.remap.is_some() {
                    continue;
                }
                let has_bump = mat.description.textures.iter().any(|t| {
                    let p = t.property.to_ascii_lowercase();
                    p.contains("normal")
                        || p.contains("bump")
                        || p.contains("parallax")
                        || p.contains("height")
                });
                if has_bump {
                    req |= REQ_TANGENT;
                }
            }
        }
        if req == REQ_ALL { None } else { Some(req) }
    }

    /// Stable cache-key bytes for this stripping decision (before model import).
    pub(crate) fn cache_key_bytes(self) -> [u8; 5] {
        let mut out = [0u8; 5];
        out[0..4].copy_from_slice(&self.required_channels.to_le_bytes());
        out[4] = u8::from(self.check_embedded_materials);
        out
    }
}

/// Project-wide conservative vertex-channel stripping plan for `StripUnusedMeshComponents`.
#[derive(Debug, Default)]
pub(crate) struct MeshChannelStripPlan {
    enabled: bool,
    decisions: HashMap<Guid, ModelStripDecision>,
}

impl MeshChannelStripPlan {
    /// Disabled plan (keeps all channels on every model).
    pub(crate) fn disabled() -> Self {
        Self {
            enabled: false,
            decisions: HashMap::new(),
        }
    }

    /// Analyzes all scene, prefab, and YAML asset files known to `db` (plus enabled
    /// `project.settings.build_scenes`) for every model asset in `db`.
    pub(crate) fn analyze_from_db(project: &Project, db: &AssetDb) -> Self {
        if !project.settings.strip_unused_mesh_components {
            return Self::disabled();
        }
        let mut yaml_files = Vec::new();
        let mut model_guids = HashSet::new();
        for scene in &project.settings.build_scenes {
            if scene.enabled && !scene.path.is_empty() {
                yaml_files.push(crate::pack::resolve_unity_source_path(project, &scene.path));
            }
        }
        for asset in db.iter() {
            if asset.is_folder {
                continue;
            }
            let ext = asset
                .file
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            match ext.as_str() {
                "fbx" | "obj" | "dae" | "3ds" | "blend" | "glb" | "gltf" => {
                    model_guids.insert(asset.guid);
                }
                "unity" | "prefab" | "asset" | "controller" | "overridecontroller" | "playable" => {
                    yaml_files.push(asset.file.clone());
                }
                _ => {}
            }
        }
        Self::analyze(project, db, &yaml_files, &model_guids)
    }

    /// Returns the stripping decision for `model_guid` at `unity_path`.
    pub(crate) fn decision_for(&self, model_guid: Guid, unity_path: &str) -> ModelStripDecision {
        if !self.enabled || is_dynamic_load_path(unity_path) {
            return ModelStripDecision::keep_all();
        }
        self.decisions
            .get(&model_guid)
            .copied()
            .unwrap_or_else(ModelStripDecision::keep_all)
    }

    /// Analyzes all provided YAML files (scenes, prefabs, assets) in `project` to determine
    /// which optional mesh channels can be conservatively stripped from each model in
    /// `model_guids`.
    ///
    /// When `project.settings.strip_unused_mesh_components` is `false`, returns immediately
    /// without reading any YAML files.
    pub(crate) fn analyze(
        project: &Project,
        db: &AssetDb,
        yaml_files: &[PathBuf],
        model_guids: &HashSet<Guid>,
    ) -> Self {
        if !project.settings.strip_unused_mesh_components || model_guids.is_empty() {
            return Self::disabled();
        }

        let mut analyzer = MaterialShaderAnalyzer::new(project, db);

        // Map canonical disk path -> prefab GUID (for `.prefab` files) so `PrefabInstance`
        // overrides targeting a prefab propagate to all models used inside it.
        let mut path_to_prefab_guid: HashMap<PathBuf, Guid> = HashMap::new();
        for asset in db.iter() {
            if !asset.is_folder
                && asset
                    .file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("prefab"))
            {
                path_to_prefab_guid.insert(asset.file.clone(), asset.guid);
            }
        }

        #[derive(Default)]
        struct ModelAccum {
            has_binding: bool,
            required: u32,
            check_embedded_materials: bool,
        }

        let mut accums: HashMap<Guid, ModelAccum> = HashMap::new();
        let mut prefab_models: HashMap<Guid, HashSet<Guid>> = HashMap::new();
        let mut prefab_children: HashMap<Guid, HashSet<Guid>> = HashMap::new();
        let mut prefab_override_req: HashMap<Guid, u32> = HashMap::new();

        // Any model listed in PlayerSettings.preloadedAssets may be used dynamically.
        for &(guid, _) in &project.settings.preloaded_assets {
            if model_guids.contains(&guid) {
                let entry = accums.entry(guid).or_default();
                entry.has_binding = true;
                entry.required = REQ_ALL;
            }
        }

        let mut seen_paths: HashSet<PathBuf> = HashSet::new();
        for file_path in yaml_files {
            if !seen_paths.insert(file_path.clone()) || !file_path.is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(file_path) else {
                continue;
            };
            // Fast pre-filter: skip files without any external GUID references.
            if !text.contains("guid:") {
                continue;
            }
            let Ok(docs) = unbound_yaml::parse_documents(&text) else {
                // Conservative: if an unparseable YAML file mentions a model's GUID textually,
                // mark that model as REQ_ALL.
                let lower = text.to_ascii_lowercase();
                for &mg in model_guids {
                    if lower.contains(&mg.to_string()) {
                        let e = accums.entry(mg).or_default();
                        e.has_binding = true;
                        e.required = REQ_ALL;
                    }
                }
                continue;
            };

            let current_prefab_guid = path_to_prefab_guid.get(file_path).copied();

            // Index MeshRenderer (class 23) by its m_GameObject.file_id within this file.
            struct RendererInfo<'a> {
                materials: Option<&'a [Value]>,
                lightmapped: bool,
            }
            let mut mesh_renderers: HashMap<i64, RendererInfo<'_>> = HashMap::new();
            for doc in &docs {
                if doc.class_id == 23 && !doc.stripped {
                    if let Some(go_ref) = doc.body.get("m_GameObject").and_then(Value::as_ref)
                        && go_ref.file_id != 0
                    {
                        let materials = doc.body.get("m_Materials").and_then(Value::as_seq);
                        let lightmapped = is_renderer_lightmapped(&doc.body);
                        mesh_renderers.insert(
                            go_ref.file_id,
                            RendererInfo {
                                materials,
                                lightmapped,
                            },
                        );
                    }
                }
            }

            for doc in &docs {
                match doc.class_id {
                    // MeshFilter
                    33 if !doc.stripped => {
                        if let Some(mesh_ref) = doc.body.get("m_Mesh").and_then(Value::as_ref)
                            && model_guids.contains(&mesh_ref.guid)
                        {
                            let entry = accums.entry(mesh_ref.guid).or_default();
                            entry.has_binding = true;
                            if let Some(pg) = current_prefab_guid {
                                prefab_models.entry(pg).or_default().insert(mesh_ref.guid);
                            }
                            let go_id = doc
                                .body
                                .get("m_GameObject")
                                .and_then(Value::as_ref)
                                .map(|r| r.file_id)
                                .unwrap_or(0);
                            if let Some(mr) = mesh_renderers.get(&go_id) {
                                entry.required |= analyzer.materials_required(mr.materials);
                                if mr.lightmapped {
                                    entry.required |= REQ_UV1;
                                }
                            } else {
                                // Unpaired MeshFilter (renderer may be added dynamically).
                                entry.required = REQ_ALL;
                            }
                        }
                    }
                    // SkinnedMeshRenderer
                    137 if !doc.stripped => {
                        if let Some(mesh_ref) = doc.body.get("m_Mesh").and_then(Value::as_ref)
                            && model_guids.contains(&mesh_ref.guid)
                        {
                            let entry = accums.entry(mesh_ref.guid).or_default();
                            entry.has_binding = true;
                            if let Some(pg) = current_prefab_guid {
                                prefab_models.entry(pg).or_default().insert(mesh_ref.guid);
                            }
                            let materials = doc.body.get("m_Materials").and_then(Value::as_seq);
                            entry.required |= analyzer.materials_required(materials);
                            if is_renderer_lightmapped(&doc.body) {
                                entry.required |= REQ_UV1;
                            }
                        }
                    }
                    // ParticleSystemRenderer
                    199 if !doc.stripped => {
                        let mut matched_models = Vec::new();
                        if let Some(r) = doc.body.get("m_Mesh").and_then(Value::as_ref)
                            && model_guids.contains(&r.guid)
                        {
                            matched_models.push(r.guid);
                        }
                        for key in ["m_Mesh1", "m_Mesh2", "m_Mesh3"] {
                            if let Some(r) = doc.body.get(key).and_then(Value::as_ref)
                                && model_guids.contains(&r.guid)
                            {
                                matched_models.push(r.guid);
                            }
                        }
                        if let Some(seq) = doc.body.get("m_Meshes").and_then(Value::as_seq) {
                            for item in seq {
                                if let Some(r) = item.as_ref()
                                    && model_guids.contains(&r.guid)
                                {
                                    matched_models.push(r.guid);
                                }
                            }
                        }
                        if !matched_models.is_empty() {
                            let materials = doc.body.get("m_Materials").and_then(Value::as_seq);
                            let req = analyzer.materials_required(materials);
                            for mg in matched_models {
                                let entry = accums.entry(mg).or_default();
                                entry.has_binding = true;
                                entry.required |= req;
                                if let Some(pg) = current_prefab_guid {
                                    prefab_models.entry(pg).or_default().insert(mg);
                                }
                            }
                        }
                    }
                    // MeshCollider: physics only consumes positions + triangle indices.
                    64 if !doc.stripped => {
                        if let Some(mesh_ref) = doc.body.get("m_Mesh").and_then(Value::as_ref)
                            && model_guids.contains(&mesh_ref.guid)
                        {
                            let entry = accums.entry(mesh_ref.guid).or_default();
                            entry.has_binding = true;
                        }
                    }
                    // PrefabInstance
                    1001 => {
                        if let Some(src_ref) = doc
                            .body
                            .get("m_SourcePrefab")
                            .or_else(|| doc.body.get("m_ParentPrefab"))
                            .and_then(Value::as_ref)
                            && !src_ref.guid.is_zero()
                        {
                            let override_req =
                                analyze_prefab_instance_material_overrides(doc, &mut analyzer);
                            if model_guids.contains(&src_ref.guid) {
                                let entry = accums.entry(src_ref.guid).or_default();
                                entry.has_binding = true;
                                entry.check_embedded_materials = true;
                                entry.required |= override_req;
                                if let Some(pg) = current_prefab_guid {
                                    prefab_models.entry(pg).or_default().insert(src_ref.guid);
                                }
                            } else {
                                if override_req != 0 {
                                    *prefab_override_req.entry(src_ref.guid).or_insert(0) |=
                                        override_req;
                                }
                                if let Some(pg) = current_prefab_guid {
                                    prefab_children.entry(pg).or_default().insert(src_ref.guid);
                                }
                            }
                        }
                        // Also check if any modification assigns a model GUID to an unknown field
                        // (e.g. a MonoBehaviour field overridden on a PrefabInstance).
                        if let Some(mods) = doc
                            .body
                            .path("m_Modification.m_Modifications")
                            .and_then(Value::as_seq)
                        {
                            for m in mods {
                                if let Some(obj_ref) =
                                    m.get("objectReference").and_then(Value::as_ref)
                                    && model_guids.contains(&obj_ref.guid)
                                {
                                    // Mesh or script-field override on a PrefabInstance target:
                                    // keep all channels conservatively.
                                    let entry = accums.entry(obj_ref.guid).or_default();
                                    entry.has_binding = true;
                                    entry.required = REQ_ALL;
                                }
                            }
                        }
                    }
                    // MeshRenderer: already handled via MeshFilter pairing; skip its own
                    // m_Materials refs when checking for unexpected model refs.
                    23 => {}
                    // Stripped prefab sub-objects only hold prefab bookkeeping links unless they
                    // have extra user fields.
                    _ if doc.stripped => {}
                    // Any other document (MonoBehaviour, ScriptableObject, etc.): if it directly
                    // references a model GUID anywhere, keep all channels conservatively.
                    _ => {
                        let mut found = Vec::new();
                        collect_referenced_guids(&doc.body, model_guids, &mut found);
                        for mg in found {
                            let entry = accums.entry(mg).or_default();
                            entry.has_binding = true;
                            entry.required = REQ_ALL;
                        }
                    }
                }
            }
        }

        // Propagate PrefabInstance material overrides transitively through nested prefabs.
        let mut queue: VecDeque<Guid> = prefab_override_req.keys().copied().collect();
        while let Some(pg) = queue.pop_front() {
            let req = prefab_override_req.get(&pg).copied().unwrap_or(0);
            if req == 0 {
                continue;
            }
            if let Some(children) = prefab_children.get(&pg) {
                for &child in children {
                    let slot = prefab_override_req.entry(child).or_insert(0);
                    let prev = *slot;
                    *slot |= req;
                    if *slot != prev {
                        queue.push_back(child);
                    }
                }
            }
        }
        for (pg, req) in &prefab_override_req {
            if *req == 0 {
                continue;
            }
            if let Some(models) = prefab_models.get(pg) {
                for &mg in models {
                    let entry = accums.entry(mg).or_default();
                    entry.has_binding = true;
                    entry.required |= *req;
                }
            }
        }

        // Finalize per-model decisions, also checking `ModelImporter.externalObjects` material
        // remaps for models instantiated directly as prefabs.
        let mut decisions = HashMap::with_capacity(model_guids.len());
        for &mg in model_guids {
            let Some(acc) = accums.get(&mg) else {
                decisions.insert(mg, ModelStripDecision::keep_all());
                continue;
            };
            if !acc.has_binding || acc.required == REQ_ALL {
                decisions.insert(mg, ModelStripDecision::keep_all());
                continue;
            }
            let mut req = acc.required;
            let mut check_embedded = acc.check_embedded_materials;
            if check_embedded {
                if let Some(asset) = db.by_guid(mg) {
                    if is_dynamic_load_path(&asset.path) {
                        decisions.insert(mg, ModelStripDecision::keep_all());
                        continue;
                    }
                    let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
                    if let Ok(meta_text) = fs::read_to_string(&meta_path)
                        && let Ok(meta_val) = unbound_yaml::parse_meta_value(&meta_text)
                        && let Some(ext_objs) = meta_val
                            .path("ModelImporter.externalObjects")
                            .and_then(Value::as_seq)
                    {
                        for entry in ext_objs {
                            let is_mat = entry
                                .path("first.type")
                                .and_then(Value::as_str)
                                .is_some_and(|t| t.ends_with("Material"));
                            if is_mat {
                                if let Some(mat_ref) = entry.get("second").and_then(Value::as_ref) {
                                    req |= analyzer.material_ref_required(mat_ref);
                                }
                            }
                        }
                    }
                } else {
                    req = REQ_ALL;
                    check_embedded = false;
                }
            }
            decisions.insert(
                mg,
                ModelStripDecision {
                    required_channels: req,
                    check_embedded_materials: check_embedded && req != REQ_ALL,
                },
            );
        }

        Self {
            enabled: true,
            decisions,
        }
    }
}

fn is_renderer_lightmapped(body: &Value) -> bool {
    if let Some(idx) = body.get("m_LightmapIndex").and_then(Value::as_i64)
        && (0..65535).contains(&idx)
    {
        return true;
    }
    if let Some(idx) = body.get("m_LightmapIndexDynamic").and_then(Value::as_i64)
        && (0..65535).contains(&idx)
    {
        return true;
    }
    false
}

fn analyze_prefab_instance_material_overrides(
    doc: &Document,
    analyzer: &mut MaterialShaderAnalyzer<'_>,
) -> u32 {
    let mut req = 0u32;
    let Some(mods) = doc
        .body
        .path("m_Modification.m_Modifications")
        .and_then(Value::as_seq)
    else {
        return 0;
    };
    for m in mods {
        let prop = m
            .get("propertyPath")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if prop.contains("m_Materials") {
            if prop.ends_with(".Array.size") {
                continue;
            }
            if let Some(obj_ref) = m.get("objectReference").and_then(Value::as_ref) {
                req |= analyzer.material_ref_required(obj_ref);
            } else {
                req = REQ_ALL;
            }
        }
    }
    req
}

fn collect_referenced_guids(val: &Value, targets: &HashSet<Guid>, out: &mut Vec<Guid>) {
    if let Some(r) = val.as_ref() {
        if targets.contains(&r.guid) {
            out.push(r.guid);
        }
        return;
    }
    match val {
        Value::Seq(items) => {
            for item in items {
                collect_referenced_guids(item, targets, out);
            }
        }
        Value::Map(map) => {
            for (k, v) in map.iter() {
                // Skip Unity prefab bookkeeping references on sub-objects.
                if matches!(
                    k,
                    "m_CorrespondingSourceObject" | "m_PrefabInstance" | "m_PrefabAsset"
                ) {
                    continue;
                }
                collect_referenced_guids(v, targets, out);
            }
        }
        _ => {}
    }
}

struct MaterialShaderAnalyzer<'a> {
    project: &'a Project,
    db: &'a AssetDb,
    material_cache: HashMap<Guid, u32>,
    shader_cache: HashMap<Guid, u32>,
}

impl<'a> MaterialShaderAnalyzer<'a> {
    fn new(project: &'a Project, db: &'a AssetDb) -> Self {
        Self {
            project,
            db,
            material_cache: HashMap::new(),
            shader_cache: HashMap::new(),
        }
    }

    fn materials_required(&mut self, materials: Option<&[Value]>) -> u32 {
        let Some(mats) = materials else {
            return REQ_ALL;
        };
        if mats.is_empty() {
            return REQ_ALL;
        }
        let mut req = 0u32;
        for m in mats {
            let Some(r) = m.as_ref() else {
                return REQ_ALL;
            };
            req |= self.material_ref_required(r);
            if req == REQ_ALL {
                return REQ_ALL;
            }
        }
        req
    }

    fn material_ref_required(&mut self, r: ObjectRef) -> u32 {
        if r.file_id == 0 && r.guid.is_zero() {
            // Null material slot: may be populated dynamically at runtime.
            return REQ_ALL;
        }
        if r.guid.is_zero() || r.guid.to_string() == BUILTIN_EXTRA_GUID {
            // Unity's built-in Default-Material (10303) / Default-Diffuse (10302) use Standard /
            // Diffuse without normal maps; Sprites-Default (10754) uses Color.
            return match r.file_id {
                10302 | 10303 => REQ_UV1 | REQ_UV2,
                10754 => REQ_COLOR,
                _ => REQ_ALL,
            };
        }
        if let Some(&cached) = self.material_cache.get(&r.guid) {
            return cached;
        }
        let computed = self.analyze_material_guid(r.guid);
        self.material_cache.insert(r.guid, computed);
        computed
    }

    fn analyze_material_guid(&mut self, mat_guid: Guid) -> u32 {
        let Some(asset) = self.db.by_guid(mat_guid) else {
            return REQ_ALL;
        };
        let Ok(docs) = unbound_yaml::reads::read_documents(&asset.file) else {
            return REQ_ALL;
        };
        let Some(mat_doc) = docs.iter().find(|d| d.class_id == 21) else {
            return REQ_ALL;
        };
        self.analyze_material_body(&mat_doc.body)
    }

    fn analyze_material_body(&mut self, body: &Value) -> u32 {
        let mut mat_req = 0u32;

        // Check material texture bindings for bump/normal/parallax maps.
        if let Some(texs) = body
            .path("m_SavedProperties.m_TexEnvs")
            .and_then(Value::as_seq)
        {
            for entry in texs {
                if let Some(map) = entry.as_map() {
                    for (k, v) in map.iter() {
                        let kl = k.to_ascii_lowercase();
                        if kl.contains("bump")
                            || kl.contains("normal")
                            || kl.contains("parallax")
                            || kl.contains("height")
                        {
                            if let Some(tr) = v.get("m_Texture").and_then(Value::as_ref)
                                && (!tr.guid.is_zero() || tr.file_id != 0)
                            {
                                mat_req |= REQ_TANGENT;
                            }
                        }
                    }
                }
            }
        }

        // Check enabled material keywords (both 6000.0 `m_ValidKeywords` and legacy
        // `m_ShaderKeywords`).
        let mut check_kw = |kw: &str| {
            let ku = kw.to_ascii_uppercase();
            if ku.contains("NORMALMAP")
                || ku.contains("BUMPMAP")
                || ku.contains("PARALLAX")
                || ku.contains("TANGENT")
                || ku == "_DETAIL_MULX2"
            {
                mat_req |= REQ_TANGENT;
            }
            if ku.contains("LIGHTMAP") {
                mat_req |= REQ_UV1 | REQ_UV2;
            }
        };
        if let Some(seq) = body.get("m_ValidKeywords").and_then(Value::as_seq) {
            for item in seq {
                if let Some(kw) = item.as_str() {
                    check_kw(kw);
                }
            }
        }
        if let Some(legacy) = body.get("m_ShaderKeywords").and_then(Value::as_str) {
            for kw in legacy.split_whitespace() {
                check_kw(kw);
            }
        }

        let Some(shader_ref) = body.get("m_Shader").and_then(Value::as_ref) else {
            return REQ_ALL;
        };
        let guid_str = shader_ref.guid.to_string();
        let shader_req = if guid_str != "0000000000000000e000000000000000"
            && (shader_ref.guid.is_zero() || guid_str == BUILTIN_EXTRA_GUID || shader_ref.kind == 0)
        {
            match shader_ref.file_id {
                // Standard / Standard (Specular setup): tangents only needed when normal/parallax
                // map or keyword is active (`mat_req` above).
                45 | 46 => REQ_UV1 | REQ_UV2,
                // Unlit/Transparent (10750), Unlit/Transparent Cutout (10751),
                // Unlit/Texture (10752), Unlit/Color (10755).
                10750 | 10751 | 10752 | 10755 => 0,
                // Sprites/*, UI/*, Particles/*: read vertex Color, never Tangent.
                200..=211 | 10720..=10723 | 10753 | 10757 | 10770 | 10782 | 10783 => REQ_COLOR,
                // Legacy Shaders/Diffuse (7), Mobile/Diffuse (10703).
                7 | 10703 => REQ_UV1,
                _ => return REQ_ALL,
            }
        } else {
            self.shader_guid_required(shader_ref.guid)
        };
        shader_req | mat_req
    }

    fn shader_guid_required(&mut self, shader_guid: Guid) -> u32 {
        if let Some(&cached) = self.shader_cache.get(&shader_guid) {
            return cached;
        }
        let computed = self.analyze_shader_guid(shader_guid);
        self.shader_cache.insert(shader_guid, computed);
        computed
    }

    fn analyze_shader_guid(&self, shader_guid: Guid) -> u32 {
        let Some(asset) = self.db.by_guid(shader_guid) else {
            return REQ_ALL;
        };
        let ext = asset
            .file
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext != "shader" {
            // `.shadergraph` or unknown shader format: keep all channels conservatively.
            return REQ_ALL;
        }
        let mut visited = HashSet::new();
        self.analyze_shader_file_recursive(&asset.file, 0, &mut visited)
    }

    fn analyze_shader_file_recursive(
        &self,
        path: &Path,
        depth: usize,
        visited: &mut HashSet<PathBuf>,
    ) -> u32 {
        if depth > 8 {
            return REQ_ALL;
        }
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if !visited.insert(canonical) {
            return 0;
        }
        let Ok(source) = fs::read_to_string(path) else {
            return REQ_ALL;
        };
        let stripped = strip_c_comments(&source);
        let mut req = analyze_shader_source_channels(&stripped);
        if req == REQ_ALL {
            return REQ_ALL;
        }

        // Follow local `#include "..."` directives within the project/packages.
        let parent = path.parent().unwrap_or_else(|| Path::new(""));
        for line in stripped.lines() {
            let trimmed = line.trim();
            let Some(rest) = trimmed.strip_prefix("#include") else {
                continue;
            };
            let rest = rest.trim();
            let Some(quoted) = rest.strip_prefix('"') else {
                continue;
            };
            let Some(inc_rel) = quoted.split('"').next() else {
                continue;
            };
            if inc_rel.is_empty() {
                continue;
            }
            // Built-in Unity CG/HLSL includes (`UnityCG.cginc`, `Lighting.cginc`, etc.) are
            // well-known: only user-defined structs/calls in the shader itself invoke tangent
            // inputs (e.g. `appdata_tan`, `appdata_full`, `TANGENT_SPACE_ROTATION`).
            let candidate = if inc_rel.starts_with("Assets/") || inc_rel.starts_with("Packages/") {
                crate::pack::resolve_unity_source_path(self.project, inc_rel)
            } else {
                parent.join(inc_rel)
            };
            if candidate.is_file() {
                req |= self.analyze_shader_file_recursive(&candidate, depth + 1, visited);
                if req == REQ_ALL {
                    return REQ_ALL;
                }
            }
        }
        req
    }
}

/// Strips `//` line comments and `/* ... */` block comments while preserving quoted string
/// literals.
fn strip_c_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let mut in_str = false;
    while i < bytes.len() {
        if in_str {
            let b = bytes[i];
            out.push(b);
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            out.push(b'"');
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push(b'\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(b' ');
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| src.to_string())
}

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn contains_word_ci(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() || nb.len() > hb.len() {
        return false;
    }
    for i in 0..=hb.len() - nb.len() {
        if hb[i..i + nb.len()].eq_ignore_ascii_case(nb) {
            let left_ok = i == 0 || !is_ident_byte(hb[i - 1]);
            let right_ok = i + nb.len() == hb.len() || !is_ident_byte(hb[i + nb.len()]);
            if left_ok && right_ok {
                return true;
            }
        }
    }
    false
}

/// Returns `true` when `haystack` contains `: <semantic>` (case-insensitive, optional whitespace)
/// that is NOT preceded by `)` (filtering out fragment return semantics like `frag(...) : COLOR`).
fn contains_input_semantic_ci(haystack: &str, semantic: &str) -> bool {
    let hb = haystack.as_bytes();
    let sb = semantic.as_bytes();
    for i in 0..hb.len() {
        if hb[i] != b':' {
            continue;
        }
        // Check preceding non-whitespace character: `)` marks a function return semantic.
        let mut p = i;
        while p > 0 && hb[p - 1].is_ascii_whitespace() {
            p -= 1;
        }
        if p > 0 && hb[p - 1] == b')' {
            continue;
        }
        let mut j = i + 1;
        while j < hb.len() && hb[j].is_ascii_whitespace() {
            j += 1;
        }
        if j + sb.len() <= hb.len() && hb[j..j + sb.len()].eq_ignore_ascii_case(sb) {
            let right_ok = j + sb.len() == hb.len() || !is_ident_byte(hb[j + sb.len()]);
            if right_ok {
                return true;
            }
        }
    }
    false
}

fn contains_member_ci(haystack: &str, member: &str) -> bool {
    let hb = haystack.as_bytes();
    let mb = member.as_bytes();
    if mb.is_empty() || mb.len() + 1 > hb.len() {
        return false;
    }
    for i in 0..hb.len() - mb.len() {
        if hb[i] != b'.' {
            continue;
        }
        let start = i + 1;
        if hb[start..start + mb.len()].eq_ignore_ascii_case(mb) {
            let right_ok = start + mb.len() == hb.len() || !is_ident_byte(hb[start + mb.len()]);
            if right_ok {
                return true;
            }
        }
    }
    false
}

/// Conservatively determines which optional vertex channels (`REQ_TANGENT`, `REQ_COLOR`,
/// `REQ_UV1..REQ_UV7`) a comment-stripped ShaderLab/HLSL source may read.
pub(crate) fn analyze_shader_source_channels(stripped: &str) -> u32 {
    // Non-ShadowCaster `UsePass` pulls in an external shader pass we don't inline here.
    for line in stripped.lines() {
        let trimmed = line.trim();
        if trimmed.len() > 7
            && trimmed[..7].eq_ignore_ascii_case("UsePass")
            && trimmed[7..].starts_with(|c: char| c.is_ascii_whitespace() || c == '"')
        {
            if let Some(first_q) = trimmed.find('"')
                && let Some(end_q) = trimmed[first_q + 1..].find('"')
            {
                let pass = &trimmed[first_q + 1..first_q + 1 + end_q];
                if !pass.to_ascii_uppercase().ends_with("/SHADOWCASTER") {
                    return REQ_ALL;
                }
            } else {
                return REQ_ALL;
            }
        }
    }

    let mut req = 0u32;

    // 1. Tangents
    let uses_tangent = contains_input_semantic_ci(stripped, "TANGENT")
        || contains_word_ci(stripped, "appdata_full")
        || contains_word_ci(stripped, "appdata_tan")
        || contains_word_ci(stripped, "TANGENT_SPACE_ROTATION")
        || contains_word_ci(stripped, "tangentOS")
        || contains_word_ci(stripped, "tangentWS")
        || contains_word_ci(stripped, "UnpackNormal")
        || contains_word_ci(stripped, "UnpackScaleNormal")
        || contains_word_ci(stripped, "UnpackNormalWithScale")
        || contains_word_ci(stripped, "UnpackNormalRGorAG")
        || contains_word_ci(stripped, "UnpackNormalmapRGorAG")
        || contains_word_ci(stripped, "UnpackNormalDXT5nm")
        || contains_word_ci(stripped, "SampleNormal")
        || contains_member_ci(stripped, "tangent")
        || (stripped.contains("#pragma surface") && contains_member_ci(stripped, "Normal"));
    if uses_tangent {
        req |= REQ_TANGENT;
    }

    // 2. Vertex Color
    let uses_color = contains_input_semantic_ci(stripped, "COLOR")
        || contains_input_semantic_ci(stripped, "COLOR0")
        || contains_input_semantic_ci(stripped, "COLOR1")
        || contains_word_ci(stripped, "appdata_full")
        || contains_word_ci(stripped, "vertexColor")
        || contains_word_ci(stripped, "colorOS")
        || contains_member_ci(stripped, "color");
    if uses_color {
        req |= REQ_COLOR;
    }

    // 3. UV1..UV7 (lightmap UVs + secondary UVs)
    if stripped.contains("#pragma surface")
        || contains_word_ci(stripped, "appdata_full")
        || contains_word_ci(stripped, "LIGHTMAP_ON")
        || contains_word_ci(stripped, "DYNAMICLIGHTMAP_ON")
        || contains_word_ci(stripped, "lightmapUV")
        || contains_word_ci(stripped, "staticLightmapUV")
        || contains_word_ci(stripped, "dynamicLightmapUV")
    {
        req |= REQ_UV1 | REQ_UV2;
    }
    const UV_NAMES: [(usize, &[&str]); 7] = [
        (1, &["TEXCOORD1", "uv1", "uv2"]),
        (2, &["TEXCOORD2", "uv2", "uv3"]),
        (3, &["TEXCOORD3", "uv3", "uv4"]),
        (4, &["TEXCOORD4", "uv4", "uv5"]),
        (5, &["TEXCOORD5", "uv5", "uv6"]),
        (6, &["TEXCOORD6", "uv6", "uv7"]),
        (7, &["TEXCOORD7", "uv7", "uv8"]),
    ];
    for (ch, names) in UV_NAMES {
        if names.iter().any(|name| contains_word_ci(stripped, name)) {
            req |= req_uv_bit(ch);
        }
    }
    // Surface shader UV convention: `uv2_<Prop>` -> UV1, `uv3_<Prop>` -> UV2, ...
    if stripped.contains("#pragma surface") {
        for ch in 1..=7usize {
            let prefix = format!("uv{}_", ch + 1);
            if contains_prefix_ci(stripped, &prefix) {
                req |= req_uv_bit(ch);
            }
        }
    }

    req
}

fn contains_prefix_ci(haystack: &str, prefix: &str) -> bool {
    let hb = haystack.as_bytes();
    let pb = prefix.as_bytes();
    if pb.is_empty() || pb.len() > hb.len() {
        return false;
    }
    for i in 0..=hb.len() - pb.len() {
        if hb[i..i + pb.len()].eq_ignore_ascii_case(pb) && (i == 0 || !is_ident_byte(hb[i - 1])) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn model_meta(guid: &str, is_readable: bool) -> String {
        let r = u8::from(is_readable);
        format!(
            r#"fileFormatVersion: 2
guid: {guid}
ModelImporter:
  serializedVersion: 21300
  meshes:
    isReadable: {r}
    tangentImportMode: 1
    normalImportMode: 0
    meshCompression: 0
"#
        )
    }

    fn default_meta(guid: &str) -> String {
        format!("fileFormatVersion: 2\nguid: {guid}\nDefaultImporter:\n")
    }

    fn simple_obj() -> &'static str {
        "v 0 0 0\n\
         v 1 0 0\n\
         v 0 1 0\n\
         v 1 1 0\n\
         vt 0 0\n\
         vt 1 0\n\
         vt 0 1\n\
         vt 1 1\n\
         vn 0 0 1\n\
         vn 0 0 1\n\
         vn 0 0 1\n\
         vn 0 0 1\n\
         f 1/1/1 2/2/2 3/3/3\n\
         f 2/2/2 4/4/4 3/3/3\n"
    }

    fn write_base_project(root: &Path, mask: u32, strip: bool) {
        write_file(
            &root.join("Packages/manifest.json"),
            "{ \"dependencies\": {} }\n",
        );
        write_file(
            &root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        );
        write_file(
            &root.join("ProjectSettings/EditorBuildSettings.asset"),
            r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1045 &1
EditorBuildSettings:
  m_Scenes:
  - enabled: 1
    path: Assets/Scenes/Main.unity
    guid: 99999999999999999999999999999999
"#,
        );
        let strip_flag = u8::from(strip);
        write_file(
            &root.join("ProjectSettings/ProjectSettings.asset"),
            &format!(
                r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!129 &1
PlayerSettings:
  productName: StripFixture
  VertexChannelCompressionMask: {mask}
  StripUnusedMeshComponents: {strip_flag}
"#
            ),
        );
    }

    #[test]
    fn shader_source_analyzer_distinguishes_tangent_color_and_uv_usage() {
        // Pure Unlit vertex/fragment shader (return semantic `: COLOR` must NOT require vertex COLOR).
        let unlit = r#"
            Shader "Custom/PureUnlit" {
                SubShader { Pass { CGPROGRAM
                    struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
                    struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
                    v2f vert(appdata v) { v2f o; o.pos = UnityObjectToClipPos(v.vertex); o.uv = v.uv; return o; }
                    fixed4 frag(v2f i) : COLOR { return fixed4(1,1,1,1); }
                ENDCG } }
            }
        "#;
        assert_eq!(analyze_shader_source_channels(&strip_c_comments(unlit)), 0);

        // Commented-out TANGENT must not trigger REQ_TANGENT.
        let commented = r#"
            Shader "Custom/Commented" {
                SubShader { Pass { CGPROGRAM
                    // float4 tangent : TANGENT;
                    /* UnpackNormal(n); */
                    struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
                ENDCG } }
            }
        "#;
        assert_eq!(
            analyze_shader_source_channels(&strip_c_comments(commented)),
            0
        );

        // Real TANGENT + COLOR + TEXCOORD1 input semantics.
        let bumped = r#"
            Shader "Custom/Bumped" {
                SubShader { Pass { CGPROGRAM
                    struct appdata {
                        float4 vertex : POSITION;
                        float4 tangent : TANGENT;
                        fixed4 color : COLOR;
                        float2 uv1 : TEXCOORD1;
                    };
                ENDCG } }
            }
        "#;
        let req = analyze_shader_source_channels(&strip_c_comments(bumped));
        assert_ne!(req & REQ_TANGENT, 0);
        assert_ne!(req & REQ_COLOR, 0);
        assert_ne!(req & REQ_UV1, 0);
        assert_eq!(req & req_uv_bit(3), 0);
    }

    #[test]
    fn strip_unused_mesh_components_matrix_and_android_cache_invalidation() {
        let root_buf =
            std::env::temp_dir().join(format!("unbound-mesh-strip-matrix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root_buf);
        fs::create_dir_all(&root_buf).unwrap();
        let root = root_buf.as_path();
        write_base_project(root, 4054, true);

        // GUIDs for 7 models covering every control case:
        let g_unlit = "10000000000000000000000000000001";
        let g_std_nobump = "10000000000000000000000000000002";
        let g_std_bump = "10000000000000000000000000000003";
        let g_custom_tan = "10000000000000000000000000000004";
        let g_readable = "10000000000000000000000000000005";
        let g_resources = "10000000000000000000000000000006";
        let g_monobehav = "10000000000000000000000000000007";
        let g_prefab_ovr = "10000000000000000000000000000008";

        let models = [
            ("Assets/Models/UnlitModel.obj", g_unlit, false),
            ("Assets/Models/StdNoBump.obj", g_std_nobump, false),
            ("Assets/Models/StdBump.obj", g_std_bump, false),
            ("Assets/Models/CustomTan.obj", g_custom_tan, false),
            ("Assets/Models/Readable.obj", g_readable, true),
            ("Assets/Resources/ResModel.obj", g_resources, false),
            ("Assets/Models/MonoRef.obj", g_monobehav, false),
            ("Assets/Models/PrefabOvr.obj", g_prefab_ovr, false),
        ];
        for (rel, guid, readable) in models {
            write_file(&root.join(rel), simple_obj());
            write_file(
                &root.join(format!("{rel}.meta")),
                &model_meta(guid, readable),
            );
        }

        // Custom shader with `#include` reading `TANGENT`.
        let g_sh_tan = "20000000000000000000000000000001";
        write_file(
            &root.join("Assets/Shaders/TanHelper.cginc"),
            "struct TanInput { float4 vertex : POSITION; float4 tangent : TANGENT; };\n",
        );
        write_file(
            &root.join("Assets/Shaders/TanShader.shader"),
            "Shader \"Custom/Tan\" { SubShader { Pass { CGPROGRAM\n#include \"TanHelper.cginc\"\nENDCG } } }\n",
        );
        write_file(
            &root.join("Assets/Shaders/TanShader.shader.meta"),
            &default_meta(g_sh_tan),
        );

        // Materials:
        // 1. Unlit/Texture (fileID 10752)
        let g_mat_unlit = "30000000000000000000000000000001";
        write_file(
            &root.join("Assets/Materials/Unlit.mat"),
            r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  m_Name: Unlit
  m_Shader: {fileID: 10752, guid: 0000000000000000f000000000000000, type: 0}
  m_ValidKeywords: []
  m_SavedProperties:
    m_TexEnvs: []
"#,
        );
        write_file(
            &root.join("Assets/Materials/Unlit.mat.meta"),
            &default_meta(g_mat_unlit),
        );

        // 2. Standard without normal map (fileID 46)
        let g_mat_std_nobump = "30000000000000000000000000000002";
        write_file(
            &root.join("Assets/Materials/StdNoBump.mat"),
            r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  m_Name: StdNoBump
  m_Shader: {fileID: 46, guid: 0000000000000000f000000000000000, type: 0}
  m_ValidKeywords: []
  m_SavedProperties:
    m_TexEnvs:
    - _BumpMap:
        m_Texture: {fileID: 0}
"#,
        );
        write_file(
            &root.join("Assets/Materials/StdNoBump.mat.meta"),
            &default_meta(g_mat_std_nobump),
        );

        // 3. Standard WITH _BumpMap & _NORMALMAP
        let g_mat_std_bump = "30000000000000000000000000000003";
        write_file(
            &root.join("Assets/Materials/StdBump.mat"),
            r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  m_Name: StdBump
  m_Shader: {fileID: 46, guid: 0000000000000000f000000000000000, type: 0}
  m_ValidKeywords:
  - _NORMALMAP
  m_SavedProperties:
    m_TexEnvs:
    - _BumpMap:
        m_Texture: {fileID: 2800000, guid: 40000000000000000000000000000001, type: 3}
"#,
        );
        write_file(
            &root.join("Assets/Materials/StdBump.mat.meta"),
            &default_meta(g_mat_std_bump),
        );

        // 4. Custom tangent-reading material
        let g_mat_custom_tan = "30000000000000000000000000000004";
        write_file(
            &root.join("Assets/Materials/CustomTan.mat"),
            &format!(
                r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  m_Name: CustomTan
  m_Shader: {{fileID: 4800000, guid: {g_sh_tan}, type: 3}}
  m_ValidKeywords: []
  m_SavedProperties:
    m_TexEnvs: []
"#
            ),
        );
        write_file(
            &root.join("Assets/Materials/CustomTan.mat.meta"),
            &default_meta(g_mat_custom_tan),
        );

        // Prefab using `PrefabOvr.obj` with Unlit material (overridden to StdBump in scene!).
        let g_prefab = "50000000000000000000000000000001";
        write_file(
            &root.join("Assets/Prefabs/Prop.prefab"),
            &format!(
                r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_Name: Prop
--- !u!33 &101
MeshFilter:
  m_GameObject: {{fileID: 100}}
  m_Mesh: {{fileID: 4300000, guid: {g_prefab_ovr}, type: 3}}
--- !u!23 &102
MeshRenderer:
  m_GameObject: {{fileID: 100}}
  m_Materials:
  - {{fileID: 2100000, guid: {g_mat_unlit}, type: 2}}
"#
            ),
        );
        write_file(
            &root.join("Assets/Prefabs/Prop.prefab.meta"),
            &default_meta(g_prefab),
        );

        // Scene placing all models + PrefabInstance overriding material to StdBump + MonoBehaviour ref.
        write_file(
            &root.join("Assets/Scenes/Main.unity"),
            &format!(
                r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &10
GameObject:
  m_Name: UnlitObj
--- !u!33 &11
MeshFilter:
  m_GameObject: {{fileID: 10}}
  m_Mesh: {{fileID: 4300000, guid: {g_unlit}, type: 3}}
--- !u!23 &12
MeshRenderer:
  m_GameObject: {{fileID: 10}}
  m_LightmapIndex: 65535
  m_Materials:
  - {{fileID: 2100000, guid: {g_mat_unlit}, type: 2}}
--- !u!1 &20
GameObject:
  m_Name: StdNoBumpObj
--- !u!33 &21
MeshFilter:
  m_GameObject: {{fileID: 20}}
  m_Mesh: {{fileID: 4300000, guid: {g_std_nobump}, type: 3}}
--- !u!23 &22
MeshRenderer:
  m_GameObject: {{fileID: 20}}
  m_LightmapIndex: 0
  m_Materials:
  - {{fileID: 2100000, guid: {g_mat_std_nobump}, type: 2}}
--- !u!1 &30
GameObject:
  m_Name: StdBumpObj
--- !u!33 &31
MeshFilter:
  m_GameObject: {{fileID: 30}}
  m_Mesh: {{fileID: 4300000, guid: {g_std_bump}, type: 3}}
--- !u!23 &32
MeshRenderer:
  m_GameObject: {{fileID: 30}}
  m_Materials:
  - {{fileID: 2100000, guid: {g_mat_std_bump}, type: 2}}
--- !u!1 &40
GameObject:
  m_Name: CustomTanObj
--- !u!33 &41
MeshFilter:
  m_GameObject: {{fileID: 40}}
  m_Mesh: {{fileID: 4300000, guid: {g_custom_tan}, type: 3}}
--- !u!23 &42
MeshRenderer:
  m_GameObject: {{fileID: 40}}
  m_Materials:
  - {{fileID: 2100000, guid: {g_mat_custom_tan}, type: 2}}
--- !u!1 &50
GameObject:
  m_Name: ReadableObj
--- !u!33 &51
MeshFilter:
  m_GameObject: {{fileID: 50}}
  m_Mesh: {{fileID: 4300000, guid: {g_readable}, type: 3}}
--- !u!23 &52
MeshRenderer:
  m_GameObject: {{fileID: 50}}
  m_Materials:
  - {{fileID: 2100000, guid: {g_mat_unlit}, type: 2}}
--- !u!1 &60
GameObject:
  m_Name: MonoObj
--- !u!33 &61
MeshFilter:
  m_GameObject: {{fileID: 60}}
  m_Mesh: {{fileID: 4300000, guid: {g_monobehav}, type: 3}}
--- !u!23 &62
MeshRenderer:
  m_GameObject: {{fileID: 60}}
  m_Materials:
  - {{fileID: 2100000, guid: {g_mat_unlit}, type: 2}}
--- !u!114 &63
MonoBehaviour:
  m_GameObject: {{fileID: 60}}
  runtimeMesh: {{fileID: 4300000, guid: {g_monobehav}, type: 3}}
--- !u!1001 &70
PrefabInstance:
  m_SourcePrefab: {{fileID: 100100000, guid: {g_prefab}, type: 3}}
  m_Modification:
    m_Modifications:
    - target: {{fileID: 102, guid: {g_prefab}, type: 3}}
      propertyPath: m_Materials.Array.data[0]
      value: 
      objectReference: {{fileID: 2100000, guid: {g_mat_std_bump}, type: 2}}
"#
            ),
        );
        write_file(
            &root.join("Assets/Scenes/Main.unity.meta"),
            &default_meta("99999999999999999999999999999999"),
        );

        let open_test_project = |p: &Path| {
            Project::open_with_options(
                p,
                &unbound_project::OpenOptions {
                    allow_unreplaced_unity: true,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let project = open_test_project(root);
        let db = project.asset_db();
        let plan = MeshChannelStripPlan::analyze_from_db(&project, &db);

        // 1. UnlitModel: strips tangents, colors, uv1..7!
        let d_unlit = plan.decision_for(
            Guid::parse(g_unlit).unwrap(),
            "Assets/Models/UnlitModel.obj",
        );
        assert_eq!(d_unlit.required_channels, 0);

        // 2. StdNoBump (Standard without bump, lightmapped): strips tangents, keeps uv1|uv2!
        let d_std_nobump = plan.decision_for(
            Guid::parse(g_std_nobump).unwrap(),
            "Assets/Models/StdNoBump.obj",
        );
        assert_ne!(d_std_nobump.required_channels, REQ_ALL);
        assert_eq!(
            d_std_nobump.required_channels & REQ_TANGENT,
            0,
            "StdNoBump must strip tangents"
        );
        assert_ne!(
            d_std_nobump.required_channels & REQ_UV1,
            0,
            "StdNoBump must keep UV1"
        );

        // 3. StdBump: KEEPS tangents!
        let d_std_bump = plan.decision_for(
            Guid::parse(g_std_bump).unwrap(),
            "Assets/Models/StdBump.obj",
        );
        assert_ne!(
            d_std_bump.required_channels & REQ_TANGENT,
            0,
            "StdBump must keep tangents"
        );

        // 4. CustomTan (#include reads TANGENT): KEEPS tangents!
        let d_custom_tan = plan.decision_for(
            Guid::parse(g_custom_tan).unwrap(),
            "Assets/Models/CustomTan.obj",
        );
        assert_ne!(
            d_custom_tan.required_channels & REQ_TANGENT,
            0,
            "CustomTan must keep tangents"
        );

        // 5. Resources model: conservative REQ_ALL (keep all channels).
        assert_eq!(
            plan.decision_for(
                Guid::parse(g_resources).unwrap(),
                "Assets/Resources/ResModel.obj"
            )
            .required_channels,
            REQ_ALL
        );

        // 6. MonoBehaviour-referenced model: conservative REQ_ALL (keep all channels).
        assert_eq!(
            plan.decision_for(
                Guid::parse(g_monobehav).unwrap(),
                "Assets/Models/MonoRef.obj"
            )
            .required_channels,
            REQ_ALL
        );

        // 7. PrefabInstance material override to StdBump: KEEPS tangents!
        let d_prefab = plan.decision_for(
            Guid::parse(g_prefab_ovr).unwrap(),
            "Assets/Models/PrefabOvr.obj",
        );
        assert_ne!(
            d_prefab.required_channels & REQ_TANGENT,
            0,
            "PrefabInstance material override to StdBump must keep tangents"
        );

        // 8. End-to-end Android model bake verifying UMB4 + stripped tangents + isReadable lossless + cache invalidation!
        let run_android_bake = |proj: &Project| {
            let db_now = proj.asset_db();
            let mut packed_assets = Vec::new();
            let mut asset_index = Vec::new();
            let mut staged_sources = std::collections::BTreeMap::new();
            staged_sources.insert(
                "scenes/0.unity".to_string(),
                root.join("Assets/Scenes/Main.unity"),
            );
            packed_assets.push("assets/Assets/Prefabs/Prop.prefab".to_string());
            asset_index.push(crate::build_android::PackedAssetEntry {
                guid: g_prefab.into(),
                unity_path: "Assets/Prefabs/Prop.prefab".into(),
                pack_path: "assets/Assets/Prefabs/Prop.prefab".into(),
                kind: "prefab".into(),
                main_file_id: 100,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            });
            staged_sources.insert(
                "assets/Assets/Prefabs/Prop.prefab".to_string(),
                root.join("Assets/Prefabs/Prop.prefab"),
            );
            for (rel, guid, _) in models {
                let pack_path = format!("assets/{rel}");
                packed_assets.push(pack_path.clone());
                asset_index.push(crate::build_android::PackedAssetEntry {
                    guid: guid.into(),
                    unity_path: rel.into(),
                    pack_path: pack_path.clone(),
                    kind: "model".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                });
                staged_sources.insert(pack_path, root.join(rel));
            }
            crate::build_android::bake_android_models_incremental(
                proj,
                &db_now,
                &mut packed_assets,
                &mut asset_index,
                &mut staged_sources,
            )
            .unwrap();
            staged_sources
        };
        let staged = run_android_bake(&project);

        let read_mesh0 = |staged_map: &std::collections::BTreeMap<String, PathBuf>, key: &str| {
            let bytes = fs::read(staged_map.get(key).expect(key)).unwrap();
            let payload = unbound_bundle::umesh::read_mesh_payload(&bytes, 0).unwrap();
            let decoded = unbound_bundle::umesh::decode_binary_mesh(&payload).unwrap();
            let docs_len = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
            let off = u32::from_le_bytes(bytes[24 + docs_len..28 + docs_len].try_into().unwrap())
                as usize;
            let magic: [u8; 4] = bytes[off + 5..off + 9].try_into().unwrap();
            (magic, decoded.tangents.len(), decoded.normals.len())
        };

        let (m_unlit, tan_unlit, norm_unlit) =
            read_mesh0(&staged, "assets/Assets/Models/UnlitModel.obj.umesh");
        assert_eq!(&m_unlit, unbound_bundle::umesh::UMB4_MAGIC);
        assert_eq!(tan_unlit, 0, "UnlitModel tangents must be stripped");
        assert!(norm_unlit > 0, "UnlitModel normals must stay");

        let (m_nobump, tan_nobump, _) =
            read_mesh0(&staged, "assets/Assets/Models/StdNoBump.obj.umesh");
        assert_eq!(&m_nobump, unbound_bundle::umesh::UMB4_MAGIC);
        assert_eq!(tan_nobump, 0, "StdNoBump tangents must be stripped");

        let (m_bump, tan_bump, _) = read_mesh0(&staged, "assets/Assets/Models/StdBump.obj.umesh");
        assert_eq!(&m_bump, unbound_bundle::umesh::UMB4_MAGIC);
        assert!(tan_bump > 0, "StdBump tangents must be kept");

        let (m_ctan, tan_ctan, _) = read_mesh0(&staged, "assets/Assets/Models/CustomTan.obj.umesh");
        assert_eq!(&m_ctan, unbound_bundle::umesh::UMB4_MAGIC);
        assert!(tan_ctan > 0, "CustomTan tangents must be kept");

        let (m_read, tan_read, _) = read_mesh0(&staged, "assets/Assets/Models/Readable.obj.umesh");
        assert_eq!(
            &m_read,
            unbound_bundle::umesh::UMB3_MAGIC,
            "isReadable=1 model must stay lossless UMB3"
        );
        assert!(tan_read > 0, "isReadable=1 model must keep tangents");

        let (_, tan_res, _) = read_mesh0(&staged, "assets/Assets/Resources/ResModel.obj.umesh");
        assert!(tan_res > 0, "Resources model must keep tangents");

        let (_, tan_mono, _) = read_mesh0(&staged, "assets/Assets/Models/MonoRef.obj.umesh");
        assert!(
            tan_mono > 0,
            "MonoBehaviour-referenced model must keep tangents"
        );

        let (_, tan_prefab, _) = read_mesh0(&staged, "assets/Assets/Models/PrefabOvr.obj.umesh");
        assert!(
            tan_prefab > 0,
            "PrefabInstance bump override must keep tangents"
        );

        // 9. Cache invalidation control A: adding `_NORMALMAP` to `StdNoBump.mat` invalidates cache
        // and restores tangents on `StdNoBump.obj.umesh`.
        write_file(
            &root.join("Assets/Materials/StdNoBump.mat"),
            r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  m_Name: StdNoBump
  m_Shader: {fileID: 46, guid: 0000000000000000f000000000000000, type: 0}
  m_ValidKeywords:
  - _NORMALMAP
  m_SavedProperties:
    m_TexEnvs: []
"#,
        );
        let staged_after_mat = run_android_bake(&project);
        let (_, tan_nobump_after, _) = read_mesh0(
            &staged_after_mat,
            "assets/Assets/Models/StdNoBump.obj.umesh",
        );
        assert!(
            tan_nobump_after > 0,
            "updating StdNoBump.mat to _NORMALMAP must invalidate cache and restore tangents"
        );

        // 10. Cache invalidation control B: disabling `StripUnusedMeshComponents` AND clearing
        // `VertexChannelCompressionMask: 0` invalidates cache and emits lossless UMB3 with tangents.
        write_base_project(root, 0, false);
        let project_disabled = open_test_project(root);
        let staged_disabled = run_android_bake(&project_disabled);
        let (m_unlit_off, tan_unlit_off, _) = read_mesh0(
            &staged_disabled,
            "assets/Assets/Models/UnlitModel.obj.umesh",
        );
        assert_eq!(
            &m_unlit_off,
            unbound_bundle::umesh::UMB3_MAGIC,
            "VertexChannelCompressionMask: 0 must emit lossless UMB3"
        );
        assert!(
            tan_unlit_off > 0,
            "StripUnusedMeshComponents: 0 must preserve tangents"
        );

        let _ = fs::remove_dir_all(&root_buf);
    }

    #[test]
    fn builtin_shader_file_id_channel_requirements_match_unity_6000_ids() {
        let root_buf = std::env::temp_dir().join(format!(
            "unbound_mesh_strip_builtin_ids_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root_buf);
        fs::create_dir_all(&root_buf).unwrap();
        let root = root_buf.as_path();
        write_base_project(root, 0, true);
        let write_mat = |name: &str, guid: &str, fid: i64, sh_guid: &str| {
            write_file(
                &root.join(format!("Assets/Materials/{name}.mat")),
                &format!(
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: {name}\n  m_Shader: {{fileID: {fid}, guid: {sh_guid}, type: 0}}\n  m_ValidKeywords: []\n  m_SavedProperties:\n    m_TexEnvs: []\n"
                ),
            );
            write_file(
                &root.join(format!("Assets/Materials/{name}.mat.meta")),
                &default_meta(guid),
            );
        };
        let extra = "0000000000000000f000000000000000";
        let default = "0000000000000000e000000000000000";
        let g_unlit_color = "40000000000000000000000000000001";
        let g_sprites_mask = "40000000000000000000000000000002";
        let g_ui_etc1 = "40000000000000000000000000000003";
        let g_mobile_diffuse = "40000000000000000000000000000004";
        let g_default_10755 = "40000000000000000000000000000005";
        let g_particle_premult = "40000000000000000000000000000006";
        let g_mobile_particle = "40000000000000000000000000000007";
        write_mat("UnlitColor", g_unlit_color, 10755, extra);
        write_mat("SpritesMask", g_sprites_mask, 10757, extra);
        write_mat("UiEtc1", g_ui_etc1, 10783, extra);
        write_mat("MobileDiffuse", g_mobile_diffuse, 10703, extra);
        write_mat("Default10755", g_default_10755, 10755, default);
        write_mat("ParticlePremult", g_particle_premult, 207, extra);
        write_mat("MobileParticle", g_mobile_particle, 10721, extra);

        let project = Project::open_with_options(
            root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let db = project.asset_db();
        let mut analyzer = MaterialShaderAnalyzer::new(&project, &db);

        assert_eq!(
            analyzer.analyze_material_guid(Guid::parse(g_unlit_color).unwrap()),
            0,
            "extra fileID 10755 is Unlit/Color (needs no color/tangent channels)"
        );
        assert_eq!(
            analyzer.analyze_material_guid(Guid::parse(g_sprites_mask).unwrap()),
            REQ_COLOR,
            "extra fileID 10757 is Sprites/Mask (reads vertex color)"
        );
        assert_eq!(
            analyzer.analyze_material_guid(Guid::parse(g_ui_etc1).unwrap()),
            REQ_COLOR,
            "extra fileID 10783 is UI/DefaultETC1 (reads vertex color)"
        );
        assert_eq!(
            analyzer.analyze_material_guid(Guid::parse(g_mobile_diffuse).unwrap()),
            REQ_UV1,
            "extra fileID 10703 is Mobile/Diffuse (needs UV1)"
        );
        assert_eq!(
            analyzer.analyze_material_guid(Guid::parse(g_default_10755).unwrap()),
            REQ_ALL,
            "default fileID 10755 is Hidden/FrameDebuggerRenderTargetDisplay, not Unlit/Color"
        );
        assert_eq!(
            analyzer.analyze_material_guid(Guid::parse(g_particle_premult).unwrap()),
            REQ_COLOR,
            "extra fileID 207 is Legacy Shaders/Particles/Alpha Blended Premultiply (reads vertex color)"
        );
        assert_eq!(
            analyzer.analyze_material_guid(Guid::parse(g_mobile_particle).unwrap()),
            REQ_COLOR,
            "extra fileID 10721 is Mobile/Particles/Alpha Blended (reads vertex color)"
        );

        let _ = fs::remove_dir_all(&root_buf);
    }
}
