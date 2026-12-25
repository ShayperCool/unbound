use super::*;

/// How an asset loads (`asset-info`'s kind): "scripted" when a ScriptedImporter imports it
/// (with that importer), else [`listed_kind`] ("unknown": Unbound loads it as a DefaultAsset).
pub(super) fn effective_kind(
    s: &RuntimeState,
    asset: &unbound_project::assetdb::Asset,
) -> (&'static str, Option<(String, i64)>) {
    let summary = (!asset.is_folder).then(|| meta_summary(s, &asset.file));
    effective_kind_with_summary(s, asset, summary.as_ref())
}

pub(super) fn effective_kind_with_summary(
    s: &RuntimeState,
    asset: &unbound_project::assetdb::Asset,
    summary: Option<&unbound_assets::meta::MetaSummary>,
) -> (&'static str, Option<(String, i64)>) {
    let importer = summary.and_then(|summary| {
        effective_scripted_importer_with_summary(s, Some(&asset.path), &asset.file, summary)
    });
    match importer {
        Some(importer) => ("scripted", Some(importer)),
        None => {
            if !asset.is_folder && is_rejected_uitk(s, &asset.file) {
                ("unknown", None)
            } else {
                (listed_kind(asset), None)
            }
        }
    }
}

/// Whether a file of effective kind `kind` whose `.meta` names `importer` ([`asset_importer`]) is
/// the DefaultImporter's DefaultAsset: unknown to Unbound and imported by the DefaultImporter,
/// named or taking over from a ScriptedImporter that does not import the file
/// (tests/projects/resourcesnames b, c, i). A kind another importer imports that Unbound does
/// not load (a `.dds`, a `.avi`) is not one: it stays and loads as before.
pub(super) fn loads_as_default_asset(kind: &str, importer: &str) -> bool {
    kind == "unknown" && matches!(importer, "DefaultImporter" | "ScriptedImporter")
}

/// The order `Resources` gives files in: by their names without extension, letter case aside,
/// then by extension (matches the Unity 6000.0.71f1 Editor, tests/projects/resourcesnames
/// order.loadAll and a.loadAll: `a, B, c, c/d, Enemy, Enemy (1)`; `a.png` before `a.txt`; files
/// of several Resources folders are not measured).
pub(super) fn resources_order(path: &str) -> (String, String, &str) {
    let name_start = path.rfind('/').map_or(0, |i| i + 1);
    let (stem, extension) = match path[name_start..].rfind('.') {
        Some(dot) => path.split_at(name_start + dot),
        None => (path, ""),
    };
    (stem.to_lowercase(), extension.to_lowercase(), path)
}

/// The ScriptedImporter that imports `file`, as its script `(guid, file id)`: the extension
/// decides, not the `.meta` (matches the Unity 6000.0.71f1 Editor, tests/projects/importerpick):
/// the project's ScriptedImporter that declares the extension, whatever importer the `.meta` names;
/// for another extension the Editor's own scripted importer the `.meta` names (a SpeedTree 9 tree),
/// none for a project's ScriptedImporter the `.meta` names (the extension's native importer, or the
/// DefaultImporter, imports the file). Before the editor domain loaded, the `.meta` decides.
pub(super) fn effective_scripted_importer(
    s: &RuntimeState,
    asset_path: Option<&str>,
    file: &Path,
) -> Option<(String, i64)> {
    let summary = meta_summary(s, file);
    effective_scripted_importer_with_summary(s, asset_path, file, &summary)
}

pub(super) fn effective_scripted_importer_with_summary(
    s: &RuntimeState,
    asset_path: Option<&str>,
    file: &Path,
    summary: &unbound_assets::meta::MetaSummary,
) -> Option<(String, i64)> {
    let registry = s.scripted_extensions.read_or_recover();
    let named = summary.scripted_importer.clone();
    let override_hash = registry
        .as_ref()
        .filter(|r| !r.overrides.is_empty())
        .and_then(|_| summary.importer_override_hash.clone());
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let overridden = named.is_some() && summary.has_importer_override;
    resolve_effective_scripted(
        registry.as_ref(),
        asset_path,
        ext,
        named,
        override_hash,
        overridden,
    )
}

/// Pure core of [`effective_scripted_importer`]: resolves an importer override hash, excludes
/// non-overridden files in special default-imported folders (`StreamingAssets`, `WebGLTemplates`,
/// `WebPlayerTemplates`), and otherwise delegates to [`effective_of`].
pub(super) fn resolve_effective_scripted(
    registry: Option<&ScriptedExtensions>,
    asset_path: Option<&str>,
    ext: &str,
    named: Option<(String, i64)>,
    override_hash: Option<String>,
    overridden: bool,
) -> Option<(String, i64)> {
    if let Some(script) = registry.and_then(|r| override_of(r, override_hash, named.as_ref())) {
        return Some(script);
    }
    if !overridden
        && asset_path.is_some_and(unbound_project::assetdb::is_special_default_imported_folder)
    {
        return None;
    }
    effective_of(registry, named, ext, overridden)
}

/// The script of the loaded ScriptedImporter whose type hash an override names, if any: the one
/// the `.meta`'s section names when it stands for that class (a class of several files of its
/// name), else the class's own.
pub(super) fn override_of(
    registry: &ScriptedExtensions,
    hash: Option<String>,
    named: Option<&(String, i64)>,
) -> Option<(String, i64)> {
    let (own, scripts) = registry.overrides.get(&hash?.to_ascii_lowercase())?;
    match named {
        Some((guid, file_id))
            if *file_id == own.1 && scripts.contains(&guid.to_ascii_lowercase()) =>
        {
            Some((guid.to_ascii_lowercase(), *file_id))
        }
        _ => Some(own.clone()),
    }
}

/// [`effective_scripted_importer`] of a file of extension `ext` whose `.meta` names the
/// ScriptedImporter `named` (and sets an importer override: `overridden`), the project's
/// ScriptedImporters `registry` (None: not yet known).
pub(super) fn effective_of(
    registry: Option<&ScriptedExtensions>,
    named: Option<(String, i64)>,
    ext: &str,
    overridden: bool,
) -> Option<(String, i64)> {
    let named = named.map(|(guid, file_id)| (guid.to_ascii_lowercase(), file_id));
    let Some(registry) = registry else {
        return named;
    };
    // An importer override (`importerOverride:`, which SetImporterOverride writes) keeps the
    // importer the `.meta` names (matches the Unity 6000.0.71f1 Editor, tests/projects/importselfload).
    if overridden && named.is_some() {
        return named;
    }
    let ext = ext.to_ascii_lowercase();
    let builtin = |guid: &String| guid == unbound_assets::meta::BUILTIN_SCRIPT_GUID;
    // An extension two importers declare (the Editor's own SpeedTree 9 importer among them),
    // rejected for all (Unity's published ScriptedImporter.RegisterScriptedImporters): none of them
    // imports its files.
    if registry.rejected.contains(&ext) {
        return None;
    }
    // An extension only a plug-in's importer declares, which Unbound does not pick by: the
    // `.meta` decides, as before.
    if registry.keep_meta.contains(&ext) {
        return named;
    }
    if let Some(entry) = registry.defaults.get(&ext) {
        return Some(entry.clone());
    }
    // The Editor's own importer the `.meta` names (a SpeedTree 9 tree) is kept, and so is a project
    // script that is no ScriptedImporter Unbound loaded (missing, not compiled, no attribute): its
    // import then fails loudly. A loaded one does not import a file of an extension it does not
    // declare, nor of one a native importer has (the Manual's ScriptedImporters page: "Scripted
    // importers can't handle a file extension that Unity already natively handles").
    named.filter(|(guid, _)| builtin(guid) || !registry.loaded.contains(guid))
}

/// The project's ScriptedImporters by the extensions they declare (lowercase, no dot), by their
/// script `(guid, file id)`: those one importer alone declares (no native importer's); the
/// extensions a `.meta` still decides for (a plug-in's importer's); those two or more declare;
/// the scripts of the importers loaded.
#[derive(Default)]
pub(super) struct ScriptedExtensions {
    pub(super) defaults: HashMap<String, (String, i64)>,
    pub(super) keep_meta: HashSet<String>,
    pub(super) rejected: HashSet<String>,
    pub(super) loaded: HashSet<String>,
    /// The loaded importers by their type hash (lowercase hex), which an importer override
    /// names: the class's script, and the GUIDs of every script file standing for the class.
    pub(super) overrides: HashMap<String, ((String, i64), HashSet<String>)>,
}

/// The importer the Editor has natively for a path by its extension (the measured lists of
/// [`importer_of_path`] and new `.meta` files), as its class name; None for an extension neither
/// knows. The UI Toolkit files' ScriptedImporters answer `ScriptedImporter`.
pub(super) fn native_importer(path: &str) -> Option<&'static str> {
    use unbound_assets::new_meta::NewImporter;
    if let Some(name) = importer_of_path(path) {
        return Some(name);
    }
    Some(
        match unbound_assets::new_meta::importer_for(Path::new(path), false)? {
            NewImporter::Folder | NewImporter::Default => "DefaultImporter",
            NewImporter::Script => "MonoImporter",
            NewImporter::Plugin => "PluginImporter",
            NewImporter::AssemblyDefinition => "AssemblyDefinitionImporter",
            NewImporter::TextScript => "TextScriptImporter",
            NewImporter::Shader => "ShaderImporter",
            NewImporter::ShaderInclude => "ShaderIncludeImporter",
            NewImporter::ComputeShader => "ComputeShaderImporter",
            NewImporter::NativeFormat { .. } => "NativeFormatImporter",
            NewImporter::Prefab => "PrefabImporter",
            NewImporter::Texture => "TextureImporter",
            NewImporter::IhvImage => "IHVImageFormatImporter",
            NewImporter::Model => "ModelImporter",
            NewImporter::Audio => "AudioImporter",
            NewImporter::Font => "TrueTypeFontImporter",
            NewImporter::SpriteAtlas => "SpriteAtlasImporter",
            NewImporter::VisualEffect => "VisualEffectImporter",
            NewImporter::SpeedTree7(_)
            | NewImporter::SpeedTree7Corrupt
            | NewImporter::SpeedTree8(_) => "SpeedTreeImporter",
            NewImporter::Scripted { .. } | NewImporter::ProjectScripted { .. } => {
                "ScriptedImporter"
            }
        },
    )
}

/// The extensions the Unity 6000.0 Manual lists as natively supported ("Supported asset type
/// reference", https://docs.unity3d.com/6000.0/Documentation/Manual/assets-supported-types.html)
/// beyond the ones Unbound's importer lists know: video, IHV image formats, the DCC model formats,
/// SketchUp, more native formats, text, shader, localization and plug-in
/// files. Left out: the Manual's `.svg` under the TextureImporter (in 6000.0 the Vector Graphics
/// package's ScriptedImporter declares and imports it, tests/projects/svgsprites), its `.sbsar`
/// SubstanceImporter (the 6000.0.71f1 installation's assemblies have no such class; Adobe's
/// Substance plug-in imports `.sbsar` with a ScriptedImporter) and the built-in scripted importers'
/// extensions (`.st9`: SpeedTree9Importer takes part in the extension check as a ScriptedImporter).
#[rustfmt::skip]
pub(super) const DOCUMENTED_NATIVE_EXTENSIONS: &[&str] = &[
    "c4d", "jas", "lxo", "ma", "mb", "max", "skp", "asf", "avi", "dv", "m4v", "mov", "mp4",
    "mpg", "mpeg", "ogv", "vp8", "webm", "wmv", "pvr", "blendtree",
    "buildreport", "colors", "curves", "curvesnormalized", "gradients", "ht", "mesh",
    "particlecurves", "particlecurvessigned", "particledoublecurves", "particledoublecurvessigned",
    "state", "statemachine", "texture2d", "transition", "webcamtexture", "cg", "po", "boo", "js",
    "manifest", "rsp", "unity", "bc", "config", "prx", "rpl", "suprx", "winmd", "xib",
];

/// Whether Unity handles an extension natively: an importer of the Editor's own, which a project's
/// ScriptedImporter declaring it does not replace (the Manual's ScriptedImporters page, 6000.0:
/// "Scripted importers can't handle a file extension that Unity already natively handles"; such
/// an importer can add itself only through `overrideFileExtensions`).
pub(super) fn has_native_importer(ext: &str) -> bool {
    let ext = ext.to_ascii_lowercase();
    DOCUMENTED_NATIVE_EXTENSIONS.contains(&ext.as_str())
        || native_importer(&format!("x.{ext}")).is_some_and(|name| name != "DefaultImporter")
}

/// The extensions the Editor's own ScriptedImporters declare that Unbound has no class for
/// (Unity's C# for 6000.0: SearchDatabaseImporter `.index`, its search index entries
/// `.~aindex00` to `.~aindex0F`, DeviceInfoImporter `.device`, GraphicsStateCollectionImporter
/// `.graphicsstate`): a new file of one gets no `.meta` (said), not the DefaultImporter's.
pub(super) fn editor_scripted_extension(ext: &str) -> bool {
    matches!(ext, "index" | "device" | "graphicsstate")
        || ext
            .strip_prefix("~aindex0")
            .is_some_and(|digit| digit.len() == 1 && digit.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The importer a new file of an extension no importer of the Editor's own claims gets, once the
/// project's ScriptedImporters are known (matches the Unity 6000.0.71f1 Editor,
/// tests/projects/importerpick `open/New.*` as the project opens, `session/*` by Refresh and
/// ImportAsset): the ScriptedImporter of the project's scripts that declares it, else the
/// DefaultImporter (an extension no importer declares). An extension that a plug-in's or the
/// Editor's own importer declares (also beside a project's: [`editor_scripted_extension`]), that
/// two importers declare, or a file without an extension: none, not measured.
pub(super) fn project_new_importer(file: &Path) -> Option<unbound_assets::new_meta::NewImporter> {
    let ext = file.extension()?.to_str()?.to_ascii_lowercase();
    let registry = state().scripted_extensions.read_or_recover();
    new_importer_of(&ext, registry.as_ref()?)
}

/// [`project_new_importer`] of a lowercase extension under the project's `registry`.
pub(super) fn new_importer_of(
    ext: &str,
    registry: &ScriptedExtensions,
) -> Option<unbound_assets::new_meta::NewImporter> {
    use unbound_assets::new_meta::NewImporter;
    if ext.is_empty()
        || editor_scripted_extension(ext)
        || registry.keep_meta.contains(ext)
        || registry.rejected.contains(ext)
    {
        return None;
    }
    if let Some((guid, file_id)) = registry.defaults.get(ext) {
        return Some(NewImporter::ProjectScripted {
            script: Guid::parse(guid)?,
            file_id: *file_id,
        });
    }
    (!has_native_importer(ext)).then_some(NewImporter::Default)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DropBuiltin {
    None,
    UiToolkit,
    All,
}

/// `meta` with the section of the importer that imports its file
/// ([`effective_scripted_importer`]): a ScriptedImporter's own section kept, another importer's
/// section replaced by that ScriptedImporter's with its defaults (its script alone); a project
/// ScriptedImporter's section left out where none imports the file (the extension's importer then
/// reads its defaults).
#[cfg(test)]
pub(super) fn with_effective_importer(
    meta: &mut unbound_yaml::Value,
    effective: Option<(String, i64)>,
    drop_builtin: DropBuiltin,
) {
    with_effective_importer_canonical(meta, effective, drop_builtin, |guid| {
        guid.to_ascii_lowercase()
    });
}

pub(super) fn with_effective_importer_canonical<F>(
    meta: &mut unbound_yaml::Value,
    effective: Option<(String, i64)>,
    drop_builtin: DropBuiltin,
    canonical_guid: F,
) where
    F: Fn(&str) -> String,
{
    let Some(map) = meta.as_map_mut() else { return };
    let named = map.get("ScriptedImporter").and_then(|section| {
        let script = section.get("script")?;
        Some((
            script.get("guid")?.as_str()?.to_ascii_lowercase(),
            script.get("fileID")?.as_str()?.parse::<i64>().ok()?,
        ))
    });
    match effective {
        Some((guid, file_id)) => {
            let eff_canonical = canonical_guid(&guid);
            if named
                .as_ref()
                .is_some_and(|(ng, nf)| *nf == file_id && canonical_guid(ng) == eff_canonical)
            {
                return;
            }
            let importers: Vec<String> = map
                .iter()
                .filter(|(k, _)| k.ends_with("Importer"))
                .map(|(k, _)| k.to_string())
                .collect();
            for key in importers {
                map.remove(&key);
            }
            let kind = if guid.eq_ignore_ascii_case(unbound_assets::meta::BUILTIN_SCRIPT_GUID) {
                0
            } else {
                3
            };
            let section = format!(
                "ScriptedImporter:\n  script: {{fileID: {file_id}, guid: {guid}, type: {kind}}}\n"
            );
            if let Some(fresh) = unbound_yaml::parse_value(&section)
                .ok()
                .and_then(|v| v.get("ScriptedImporter").cloned())
            {
                map.insert("ScriptedImporter", fresh);
            }
        }
        None => {
            if named.is_some_and(|(guid, file_id)| {
                guid != unbound_assets::meta::BUILTIN_SCRIPT_GUID
                    || match drop_builtin {
                        DropBuiltin::None => false,
                        DropBuiltin::UiToolkit => matches!(file_id, 12385 | 12388 | 13804),
                        DropBuiltin::All => true,
                    }
            }) {
                map.remove("ScriptedImporter");
            }
        }
    }
}

/// Whether `ext` is a built-in UI Toolkit extension (`.uss`, `.tss`, `.uxml`) that was rejected
/// because a project `ScriptedImporter` also declared the same extension.
pub(super) fn is_rejected_uitk_ext(registry: Option<&ScriptedExtensions>, ext: &str) -> bool {
    let ext = ext.to_ascii_lowercase();
    unbound_assets::new_meta::builtin_uitk_importer(&ext).is_some()
        && registry.is_some_and(|r| r.rejected.contains(&ext))
}

/// Whether `file` has a built-in UI Toolkit extension (`.uss`, `.tss`, `.uxml`) that was rejected
/// because a project `ScriptedImporter` also declared the same extension.
pub(super) fn is_rejected_uitk(s: &RuntimeState, file: &Path) -> bool {
    let Some(ext) = file.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    is_rejected_uitk_ext(s.scripted_extensions.read_or_recover().as_ref(), ext)
}

/// Built-in UI Toolkit ScriptedImporter script `(guid, file_id)` for `.uss`, `.tss`, `.uxml`
/// assets on measured release families (Unity 6000.0: `tests/projects/importerpick`,
/// `tests/projects/scenesave` `label-metas`, `tests/projects/uitkimporters`), unless the file
/// lives in a special default-imported folder (`StreamingAssets`, `WebGLTemplates`,
/// `WebPlayerTemplates`) or the extension was rejected by a duplicate declaration.
pub(super) fn builtin_uitk_of(
    registry: Option<&ScriptedExtensions>,
    asset_path: &str,
    ext: &str,
    new_meta_measured: bool,
) -> Option<(String, i64)> {
    if !new_meta_measured
        || unbound_project::assetdb::is_special_default_imported_folder(asset_path)
    {
        return None;
    }
    let ext = ext.to_ascii_lowercase();
    let file_id = unbound_assets::new_meta::builtin_uitk_importer(&ext)?;
    if registry.is_some_and(|r| r.rejected.contains(&ext)) {
        return None;
    }
    Some((
        unbound_assets::meta::BUILTIN_SCRIPT_GUID.to_string(),
        file_id,
    ))
}

/// Applies the effective `ScriptedImporter` (project, built-in UI Toolkit, or none for special
/// default-imported folders and rejected collisions) to a loaded `.meta` map.
#[cfg(test)]
pub(super) fn apply_effective_importer_meta(
    meta: &mut unbound_yaml::Value,
    asset_path: &str,
    ext: &str,
    named: Option<(String, i64)>,
    override_hash: Option<String>,
    overridden: bool,
    registry: Option<&ScriptedExtensions>,
    new_meta_measured: bool,
) {
    apply_effective_importer_meta_canonical(
        meta,
        asset_path,
        ext,
        named,
        override_hash,
        overridden,
        registry,
        new_meta_measured,
        |guid| guid.to_ascii_lowercase(),
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_effective_importer_meta_canonical<F>(
    meta: &mut unbound_yaml::Value,
    asset_path: &str,
    ext: &str,
    named: Option<(String, i64)>,
    override_hash: Option<String>,
    overridden: bool,
    registry: Option<&ScriptedExtensions>,
    new_meta_measured: bool,
    canonical_guid: F,
) where
    F: Fn(&str) -> String,
{
    let effective = resolve_effective_scripted(
        registry,
        Some(asset_path),
        ext,
        named,
        override_hash,
        overridden,
    )
    .or_else(|| builtin_uitk_of(registry, asset_path, ext, new_meta_measured));
    let drop_builtin = if unbound_project::assetdb::is_special_default_imported_folder(asset_path) {
        DropBuiltin::All
    } else if is_rejected_uitk_ext(registry, ext) {
        DropBuiltin::UiToolkit
    } else {
        DropBuiltin::None
    };
    with_effective_importer_canonical(meta, effective, drop_builtin, canonical_guid);
}

/// Stores the on-demand import context for `unbound run --player` sessions (or `None` otherwise).
pub fn set_player_import_context(ctx: Option<crate::player_import::OnDemandImportContext>) {
    if let Some(s) = STATE.get() {
        *s.player_import_ctx.write_or_recover() = ctx;
    }
}

/// Applies a pre-computed `scripted-importers` JSON payload from the isolated `--player` import
/// phase directly into `RuntimeState::scripted_extensions` without touching project `.meta` files.
pub fn apply_scripted_importers_payload(request: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Script {
        guid: String,
        #[serde(rename = "fileId")]
        file_id: i64,
    }
    #[derive(Deserialize)]
    struct Override {
        guid: String,
        #[serde(rename = "fileId")]
        file_id: i64,
        #[serde(default)]
        scripts: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Request {
        extensions: HashMap<String, Script>,
        #[serde(default)]
        unsupported: Vec<String>,
        #[serde(default)]
        rejected: Vec<String>,
        #[serde(default)]
        loaded: Vec<String>,
        #[serde(default)]
        overrides: HashMap<String, Override>,
    }
    let r: Request = serde_json::from_str(request)?;
    let (mut registry, _native) = scripted_registry(
        r.extensions
            .into_iter()
            .map(|(ext, s)| (ext, (s.guid, s.file_id))),
        &r.unsupported,
        &r.rejected,
        &r.loaded,
    );
    registry.overrides = r
        .overrides
        .into_iter()
        .map(|(hash, o)| {
            let scripts = o.scripts.iter().map(|g| g.to_ascii_lowercase()).collect();
            (
                hash.to_ascii_lowercase(),
                ((o.guid.to_ascii_lowercase(), o.file_id), scripts),
            )
        })
        .collect();
    let s = state();
    *s.scripted_extensions.write_or_recover() = Some(registry);
    s.scene_prefetch.lock_or_recover().clear(0);
    s.session_yaml_epoch.fetch_add(1, Ordering::AcqRel);
    Ok(())
}

/// Filters candidate asset GUIDs (after Editor `ScriptedImports.RegisterExtensions`) to those
/// whose effective importer is a non-built-in project `ScriptedImporter` outside `Editor/` / `Tests/`.
pub(super) fn scripted_asset_candidates(request: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Request {
        #[serde(default)]
        guids: Vec<String>,
    }
    let r: Request = serde_json::from_str(request)?;
    let s = state();
    let db = s.db();
    let mut out = Vec::new();
    let builtin = unbound_assets::meta::BUILTIN_SCRIPT_GUID;
    let is_runtime_path = |path: &str| {
        !path.split('/').any(|seg| {
            seg.eq_ignore_ascii_case("Editor")
                || seg.eq_ignore_ascii_case("Tests")
                || seg.eq_ignore_ascii_case("Samples~")
        })
    };
    let mut consider = |asset: &unbound_project::assetdb::Asset| {
        if asset.is_folder || !is_runtime_path(&asset.path) {
            return;
        }
        if let ("scripted", Some((imp_guid, _))) = effective_kind(s, asset)
            && !imp_guid.eq_ignore_ascii_case(builtin)
        {
            out.push(asset.guid.to_string().to_ascii_lowercase());
        }
    };
    if r.guids.is_empty() {
        for asset in db.iter() {
            consider(asset);
        }
    } else {
        for raw in &r.guids {
            if let Some(guid) = Guid::parse(raw)
                && let Some(asset) = db.by_guid(guid)
            {
                consider(asset);
            }
        }
    }
    Ok(json!({ "guids": out }).to_string())
}

/// On-demand isolated child-process import for a scripted asset loaded dynamically during
/// `unbound run --player` (e.g. from a non-build scene or dynamic `Shader.Find`).
pub(super) fn player_import_scripted_asset(request: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Request {
        guid: String,
    }
    let r: Request = serde_json::from_str(request)?;
    let guid = r.guid.trim().to_ascii_lowercase();
    if guid.is_empty() {
        return Ok(json!({ "ok": false }).to_string());
    }
    let s = state();
    let ctx = s.player_import_ctx.read_or_recover().clone();
    let Some(ctx) = ctx else {
        return Ok(json!({ "ok": false }).to_string());
    };
    let _import_guard = crate::player_import::manifest_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    crate::player_import::spawn_import_subprocess(
        &ctx.project_root,
        Some(&ctx.unbound_dir),
        Some(&ctx.unity_data),
        &ctx.target,
        ctx.graphics_device,
        ctx.code_optimization,
        None,
        std::slice::from_ref(&guid),
        &ctx.manifest_path,
    )?;
    if let Some(decls) = s.shader_declarations.read_or_recover().as_ref() {
        decls.invalidate();
    }
    if let Some(manifest) = crate::player_import::load_manifest(&ctx.manifest_path) {
        if s.scripted_extensions.read_or_recover().is_none()
            && !manifest.scripted_extensions_payload.is_empty()
            && let Err(err) =
                apply_scripted_importers_payload(&manifest.scripted_extensions_payload)
        {
            tracing::warn!("applying on-demand scripted-importers registry: {err:#}");
        }
        if let Some(entry) = manifest.assets.get(&guid) {
            return Ok(json!({
                "ok": true,
                "entry": {
                    "guid": entry.guid,
                    "path": entry.path,
                    "cachePath": entry.cache_path,
                    "fallbackYamlPath": entry.fallback_yaml_path,
                    "mainFileId": entry.main_file_id,
                }
            })
            .to_string());
        }
    }
    Ok(json!({ "ok": false }).to_string())
}

/// The project's ScriptedImporters by their extensions, from the editor domain
/// ([`effective_scripted_importer`]); answers the assets whose `.meta` names another
/// ScriptedImporter than their extension's, which the Editor writes again as the project opens
/// (tests/projects/importerpick open.*).
pub(super) fn set_scripted_importers(request: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Script {
        guid: String,
        #[serde(rename = "fileId")]
        file_id: i64,
    }
    #[derive(Deserialize)]
    struct Override {
        guid: String,
        #[serde(rename = "fileId")]
        file_id: i64,
        #[serde(default)]
        scripts: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Request {
        extensions: HashMap<String, Script>,
        #[serde(default)]
        unsupported: Vec<String>,
        #[serde(default)]
        rejected: Vec<String>,
        #[serde(default)]
        loaded: Vec<String>,
        /// Type hash -> script of each loaded importer an override can name.
        #[serde(default)]
        overrides: HashMap<String, Override>,
    }
    let r: Request = serde_json::from_str(request)?;
    let (mut registry, native) = scripted_registry(
        r.extensions
            .into_iter()
            .map(|(ext, s)| (ext, (s.guid, s.file_id))),
        &r.unsupported,
        &r.rejected,
        &r.loaded,
    );
    registry.overrides = r
        .overrides
        .into_iter()
        .map(|(hash, o)| {
            let scripts = o.scripts.iter().map(|g| g.to_ascii_lowercase()).collect();
            (
                hash.to_ascii_lowercase(),
                ((o.guid.to_ascii_lowercase(), o.file_id), scripts),
            )
        })
        .collect();
    let s = state();
    let first = s.scripted_extensions.read_or_recover().is_none();
    let mut stale = Vec::new();
    {
        let db = s.db();
        for asset in db.iter() {
            if asset.is_folder
                || unbound_project::assetdb::is_special_default_imported_folder(&asset.path)
            {
                continue;
            }
            let Some(ext) = asset.file.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let ext = ext.to_ascii_lowercase();
            let declared = registry.defaults.get(&ext).cloned().or_else(|| {
                (s.new_meta_measured && !registry.rejected.contains(&ext))
                    .then(|| {
                        unbound_assets::new_meta::builtin_uitk_importer(&ext)
                            .map(|id| (unbound_assets::meta::BUILTIN_SCRIPT_GUID.to_string(), id))
                    })
                    .flatten()
            });
            let Some(declared) = declared else {
                continue;
            };
            let summary = if first {
                meta_summary_from_asset(asset)
            } else {
                meta_summary(s, &asset.file)
            };
            if let Some((guid, file_id)) = summary.scripted_importer {
                let named = (guid.to_ascii_lowercase(), file_id);
                if registry.loaded.contains(&named.0)
                    && named != declared
                    && !summary.has_importer_override
                {
                    stale.push(asset.path.clone());
                }
            }
        }
    }
    *s.scripted_extensions.write_or_recover() = Some(registry);
    s.scene_prefetch.lock_or_recover().clear(0);
    s.session_yaml_epoch.fetch_add(1, Ordering::AcqRel);
    // The files left without a .meta as the project opened, whose importer only the project's
    // scripts decide: imported now, as the Editor imports them when it opens the project.
    let found = if first { s.import_found() } else { Vec::new() };
    Ok(json!({ "stale": stale, "native": native, "found": found }).to_string())
}

/// The registry of [`set_scripted_importers`] from the extensions one project importer alone
/// declares, with its script; the extensions only a plug-in's (or the Editor's own) importer
/// declares; those two or more declare; the loaded importers' scripts. A native importer's
/// extension is the native importer's, whoever declares it: answered apart (sorted).
pub(super) fn scripted_registry(
    extensions: impl IntoIterator<Item = (String, (String, i64))>,
    unsupported: &[String],
    rejected: &[String],
    loaded: &[String],
) -> (ScriptedExtensions, Vec<String>) {
    let key = |ext: &str| ext.trim_matches('.').to_ascii_lowercase();
    let mut registry = ScriptedExtensions {
        keep_meta: unsupported
            .iter()
            .map(|e| key(e))
            .filter(|e| !has_native_importer(e))
            .collect(),
        rejected: rejected.iter().map(|e| key(e)).collect(),
        loaded: loaded.iter().map(|g| g.to_ascii_lowercase()).collect(),
        ..Default::default()
    };
    let mut native = Vec::new();
    for (ext, (guid, file_id)) in extensions {
        let ext = key(&ext);
        if has_native_importer(&ext) {
            native.push(ext);
            continue;
        }
        registry
            .defaults
            .insert(ext, (guid.to_ascii_lowercase(), file_id));
    }
    native.sort();
    (registry, native)
}
