//! Disk and in-memory shader indexing (`ShaderIndex`), `UsePass` resolution, and content keys.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use super::selection::{
    Selection, pass_dropped_by_excluded_siblings, pass_light_mode, pipeline_tag_names,
};
use super::types::{PassInfo, SelectionRules, ShaderLab};

/// Shaders by name (the project's Assets and packages, then Unity's built-in ones), parsed on
/// first use.
#[derive(Default)]
pub struct ShaderIndex {
    pub(super) files: HashMap<String, PathBuf>,
    /// Generated shaders by their ShaderLab name without their source key (see
    /// [`generated_base`]): the most recently written file of that name, which answers to the
    /// name where no project or package shader does (a `Fallback`, `UsePass` or lookup by name).
    aliases: HashMap<String, (PathBuf, Option<std::time::SystemTime>)>,
    pub(super) parsed: HashMap<String, Option<ShaderLab>>,
    /// Unselected parsed `ShaderLab` cache keyed by `(file_path, pragma_renderer)`, avoiding
    /// repeated disk reads and full ShaderLab re-parsing across `UsePass` resolution and
    /// `set_pipeline` switches.
    raw_parsed: std::sync::Mutex<HashMap<(PathBuf, &'static str), Option<ShaderLab>>>,
    /// The active render pipeline's tag (empty: built-in): which SubShader shaders run.
    pipeline: String,
    /// Roots that gain shaders while the game runs (the ShaderLab importers generate, Shader
    /// Graph's: `Library/Unbound/GeneratedShaders`), with the modification time last scanned.
    pub(super) live: Vec<(PathBuf, Option<std::time::SystemTime>)>,
    /// Compatibility rules for the project's Unity release (`None` for unmeasured families).
    rules: Option<SelectionRules>,
    /// Recognizes a project's per-project Unbound directory (`unbound_project::is_unbound_dir`)
    /// so its [`GENERATED_SHADERS`] child is scanned and refreshed as a live generated root.
    is_unbound_dir: Option<fn(&Path) -> bool>,
    /// Roots originally passed to [`Self::scan_with`], retained so live asset refreshes can
    /// re-index added, modified, or removed `.shader` files without restarting the process.
    roots: Vec<PathBuf>,
    /// In-memory stripped ShaderLab texts loaded from a precompiled mobile shader bundle.
    in_memory: std::sync::Arc<HashMap<PathBuf, String>>,
}

/// The substitution warnings given so far: each once per process (a shader is loaded again for
/// every pipeline change, `UsePass` and selection).
static SUBSTITUTIONS_WARNED: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Whether a substitution warning is given for the first time in this process (and records it).
pub(super) fn first_substitution_warning(message: &str) -> bool {
    SUBSTITUTIONS_WARNED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(message.to_string())
}

/// Warns of a SubShader substitution unless the same was warned before.
fn warn_substitution_once(message: &str) {
    if first_substitution_warning(message) {
        tracing::warn!("{message}");
    }
}

/// The folder of Unbound's project directory where the managed side writes the ShaderLab source
/// importers generate (`ShaderUtil.CreateShaderAsset`).
pub const GENERATED_SHADERS: &str = "GeneratedShaders";

/// That folder inside Unbound's per-project directory (`unbound_project::unbound_dir`).
pub fn generated_shaders_in(unbound_dir: &Path) -> PathBuf {
    unbound_dir.join(GENERATED_SHADERS)
}

/// Whether `root` is a project's folder of generated shaders under an Unbound directory
/// recognized by `is_unbound_dir`.
pub fn is_generated_shaders_of(root: &Path, is_unbound_dir: impl Fn(&Path) -> bool) -> bool {
    root.file_name().is_some_and(|n| n == GENERATED_SHADERS)
        && root.parent().is_some_and(is_unbound_dir)
}

impl ShaderIndex {
    /// Indexes every `.shader` file below the roots (an earlier root's shader wins a name) using
    /// the measured Unity 6000.0 selection rules.
    pub fn scan(roots: &[PathBuf]) -> ShaderIndex {
        Self::scan_with(roots, Some(SelectionRules::Unity6000_0), None)
    }

    /// Indexes every `.shader` file below the roots under `rules` (`None` preserves unmeasured
    /// release-family behavior).
    pub fn scan_for(roots: &[PathBuf], rules: Option<SelectionRules>) -> ShaderIndex {
        Self::scan_with(roots, rules, None)
    }

    /// Indexes every `.shader` file below the roots under `rules`, treating any root matching
    /// [`is_generated_shaders_of`] with `is_unbound_dir` as a live generated-shaders directory.
    pub fn scan_with(
        roots: &[PathBuf],
        rules: Option<SelectionRules>,
        is_unbound_dir: Option<fn(&Path) -> bool>,
    ) -> ShaderIndex {
        let mut index = ShaderIndex {
            rules,
            is_unbound_dir,
            roots: roots.to_vec(),
            ..Default::default()
        };
        index.scan_configured_roots();
        tracing::debug!("indexed {} project shaders", index.files.len());
        index
    }

    /// Rescans all configured disk roots and clears parsed ShaderLab caches so newly imported,
    /// replaced, or deleted `.shader` files take effect immediately in a running session.
    pub fn reload(&mut self) {
        if self.roots.is_empty() && !self.in_memory.is_empty() {
            return;
        }
        self.files.clear();
        self.aliases.clear();
        self.parsed.clear();
        self.raw_parsed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.live.clear();
        self.scan_configured_roots();
        tracing::debug!("reloaded {} project shaders", self.files.len());
    }

    fn scan_configured_roots(&mut self) {
        let roots = self.roots.clone();
        for root in &roots {
            if self.is_generated_root(root) {
                self.scan_generated(root);
                self.live.push((root.clone(), modified(root)));
            } else {
                scan_dir(root, &mut self.files);
            }
        }
    }

    /// Builds an in-memory shader index from `(shader_name, virtual_path, stripped_shaderlab)`
    /// entries (e.g. from a precompiled `shaders.ushader` bundle on mobile).
    pub fn from_in_memory(
        entries: Vec<(String, PathBuf, String)>,
        rules: Option<SelectionRules>,
    ) -> ShaderIndex {
        let mut index = ShaderIndex {
            rules,
            ..Default::default()
        };
        let mut in_memory = HashMap::with_capacity(entries.len());
        for (name, path, source) in entries {
            index.files.entry(name).or_insert_with(|| path.clone());
            in_memory.insert(path, source);
        }
        index.in_memory = std::sync::Arc::new(in_memory);
        tracing::debug!(
            "indexed {} in-memory precompiled shaders",
            index.files.len()
        );
        index
    }

    fn is_generated_root(&self, root: &Path) -> bool {
        self.is_unbound_dir
            .is_some_and(|check| is_generated_shaders_of(root, check))
    }

    /// Indexes the generated shaders below `dir`: each by the keyed name its file declares, and
    /// by its plain ShaderLab name the most recently written of that name (unless a project or
    /// package shader has the name). Files that declare no key were written before keys and are
    /// passed over: a graph's current source always has a file of its own.
    fn scan_generated(&mut self, dir: &Path) {
        let mut found = HashMap::new();
        scan_files(dir, &mut found, false);
        for (name, path) in found {
            let Some(base) = generated_base(&name) else {
                continue;
            };
            let written = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let newer = match self.aliases.get(base) {
                Some((known, when)) => known != &path && written > *when,
                None => true,
            };
            if newer && (!self.files.contains_key(base) || self.aliases.contains_key(base)) {
                self.files.insert(base.to_string(), path.clone());
                self.aliases
                    .insert(base.to_string(), (path.clone(), written));
                self.parsed.retain(|key, _| Selection::parse(key).0 != base);
            }
            self.raw_parsed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|(p, _), _| p != &path);
            self.files.entry(name).or_insert(path);
        }
    }

    /// Picks up shaders generated since the last look (a name not found, or found missing).
    fn rescan_live(&mut self) -> bool {
        let mut changed = false;
        let live = std::mem::take(&mut self.live);
        let mut kept = Vec::with_capacity(live.len());
        for (root, seen) in live {
            let now = modified(&root);
            if now != seen {
                self.scan_generated(&root);
                changed = true;
            }
            kept.push((root, now));
        }
        self.live = kept;
        if changed {
            self.parsed.retain(|_, lab| lab.is_some());
        }
        changed
    }

    /// The number of shader names indexed (keys a shader is also known by not counted).
    pub fn len(&self) -> usize {
        self.files
            .keys()
            .filter(|n| generated_base(n).is_none())
            .count()
    }

    /// Every indexed shader's name, sorted, without the keys shaders are also known by (each
    /// shader once).
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .files
            .keys()
            .filter(|n| generated_base(n).is_none())
            .cloned()
            .collect();
        names.sort();
        names
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Whether the Unity 6000.0 measured SubShader selection rules are enabled for this index.
    pub fn measured_selection(&self) -> bool {
        self.rules.is_some()
    }

    /// Clones the scanned file index (`files`, `aliases`, `live`, `rules`) and shares the
    /// immutable in-memory ShaderLab table without duplicating source strings.
    pub fn clone_metadata(&self) -> ShaderIndex {
        ShaderIndex {
            files: self.files.clone(),
            aliases: self.aliases.clone(),
            parsed: HashMap::new(),
            raw_parsed: std::sync::Mutex::new(HashMap::new()),
            pipeline: self.pipeline.clone(),
            live: self.live.clone(),
            rules: self.rules,
            is_unbound_dir: self.is_unbound_dir,
            roots: self.roots.clone(),
            in_memory: std::sync::Arc::clone(&self.in_memory),
        }
    }

    /// Clones the scanned file index (`files`, `aliases`, `live`, `rules`) and indexes additional
    /// lower-priority roots (`extra_roots`) without re-walking the original roots.
    pub fn clone_scanned_with_extra_roots(&self, extra_roots: &[PathBuf]) -> ShaderIndex {
        let mut roots = self.roots.clone();
        roots.extend_from_slice(extra_roots);
        let mut index = ShaderIndex {
            files: self.files.clone(),
            aliases: self.aliases.clone(),
            parsed: HashMap::new(),
            raw_parsed: std::sync::Mutex::new(HashMap::new()),
            pipeline: String::new(),
            live: self.live.clone(),
            rules: self.rules,
            is_unbound_dir: self.is_unbound_dir,
            roots,
            in_memory: std::sync::Arc::clone(&self.in_memory),
        };
        // Refresh live GeneratedShaders roots before scanning lower-priority extra roots so a
        // newly generated shader takes precedence over a same-named shader in extra_roots.
        index.rescan_live();
        for root in extra_roots {
            if index.is_generated_root(root) {
                index.scan_generated(root);
                index.live.push((root.clone(), modified(root)));
            } else {
                scan_dir(root, &mut index.files);
            }
        }
        index
    }

    /// Resolves the `.shader` file path that [`Self::get`] would load for `name` without reading
    /// or parsing the shader file.
    pub fn path_of(&mut self, name: &str) -> Option<&PathBuf> {
        let base = Selection::parse(name).0;
        if !self.live.is_empty()
            && (!self.files.contains_key(base) || self.aliases.contains_key(base))
        {
            self.rescan_live();
        }
        self.files
            .get(base)
            .or_else(|| generated_base(base).and_then(|plain| self.files.get(plain)))
            .or_else(|| self.files.get(&format!("Legacy Shaders/{base}")))
    }

    pub fn get(&mut self, name: &str) -> Option<&ShaderLab> {
        let base = Selection::parse(name).0;
        if !self.live.is_empty() && !self.files.contains_key(base) {
            self.rescan_live();
        }
        if !self.parsed.contains_key(name) {
            let mut parsed = self.load(name);
            if let Some(lab) = &mut parsed {
                self.resolve_use_passes(lab, 0);
            }
            self.parsed.insert(name.to_string(), parsed);
        }
        self.parsed.get(name).and_then(Option::as_ref)
    }

    /// The shader's first device-supported SubShader ignoring `RenderPipeline` and `LOD`
    /// (preferring one whose stages the renderer runs, as [`ShaderLab::renderer_pick`] does),
    /// with `UsePass` resolved. Used for explicit-pass draws when no SubShader matched the
    /// active pipeline or LOD limit (matching the Unity 6000.0.71f1 Editor,
    /// tests/projects/shadersubselection `pipeline.*`/`negLod.*` and tests/projects/graphicsgaps
    /// `select.lod10.drawn`).
    pub fn first_supported_subshader(&mut self, name: &str) -> Option<ShaderLab> {
        let base = Selection::parse(name).0;
        let mut lab = self.get(base)?.clone();
        let supported = || {
            lab.subshaders
                .iter()
                .enumerate()
                .filter(|(_, sub)| !sub.unsupported)
        };
        let picked = supported()
            .find(|(_, sub)| !sub.uses_unsupported_stage())
            .or_else(|| supported().next())
            .map(|(i, _)| i)?;
        let sub = &lab.subshaders[picked];
        lab.has_subshader = true;
        lab.tags = sub.tags.clone();
        lab.passes = sub.passes.clone();
        lab.selected_dropped = sub.dropped.clone();
        self.resolve_use_passes(&mut lab, 0);
        Some(lab)
    }

    /// All source SubShaders, independent of the current pipeline and maximum LOD.
    /// This cold path is used by global shader preparation; ordinary draws keep their selection.
    pub fn warmup_sources(&mut self, name: &str) -> Option<(Vec<ShaderLab>, Option<String>)> {
        let mut lab = self.get(name)?.clone();
        let fallback = lab.fallback.clone();
        let subs = std::mem::take(&mut lab.subshaders);
        let mut sources = Vec::with_capacity(subs.len());
        for sub in subs {
            let mut selected = lab.clone();
            selected.passes = sub.passes;
            selected.selected_dropped = sub.dropped;
            selected.tags = sub.tags;
            selected.has_subshader = true;
            self.resolve_use_passes(&mut selected, 0);
            sources.push(selected);
        }
        Some((sources, fallback))
    }

    /// The shader a name stands for, its SubShader picked under the active pipeline and the
    /// name's [`Selection`].
    fn load(&self, name: &str) -> Option<ShaderLab> {
        self.load_at(name, 0)
    }

    fn load_at(&self, name: &str, depth: u32) -> Option<ShaderLab> {
        let (base, selection) = Selection::parse(name);
        // Unity still answers to the legacy shaders' old names (`Fallback "VertexLit"`).
        // A key no file has (a source changed since the scan) falls back to its plain name.
        let path = self
            .files
            .get(base)
            .or_else(|| generated_base(base).and_then(|plain| self.files.get(plain)))
            .or_else(|| self.files.get(&format!("Legacy Shaders/{base}")))?;
        let renderer = unbound_graphics::current_device().pragma_renderer();
        let mut lab = self.load_raw_parsed(path, renderer)?;
        // Found by its content key: known by that name (what the renderer reports drawing).
        if lab.name != base && generated_base(base) == Some(lab.name.as_str()) {
            lab.name = base.to_string();
        }
        if self.measured_selection() && depth <= 4 {
            self.filter_use_pass_siblings(&mut lab, renderer, depth);
        }
        lab.select_with(&self.pipeline, &selection);
        let device = unbound_graphics::current_device();
        if let Some(substitution) = lab.substitution(&self.pipeline, &selection, device) {
            warn_substitution_once(&substitution.message(&lab.name, Some(&self.pipeline), device));
        }
        Some(lab)
    }

    fn load_raw_parsed(&self, path: &Path, renderer: &'static str) -> Option<ShaderLab> {
        let key = (path.to_path_buf(), renderer);
        if let Some(hit) = self
            .raw_parsed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
        {
            return hit.clone();
        }
        // Read as the scan reads it: bytes that are not UTF-8 (in comments) do not hide it.
        let parsed = if let Some(text) = self.in_memory.get(path) {
            ShaderLab::parse_file_for_rules(text, path, renderer, self.rules)
        } else {
            std::fs::read(path).ok().and_then(|bytes| {
                let text = String::from_utf8_lossy(&bytes);
                ShaderLab::parse_file_for_rules(&text, path, renderer, self.rules)
            })
        };
        self.raw_parsed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key, parsed.clone());
        parsed
    }

    /// Drops runnable `UsePass` entries whose resolved target shares a dropped built-in
    /// `LightMode` or render path with a device-excluded pass in the same SubShader (matches the
    /// Unity 6000.0.71f1 Editor, tests/projects/shadersubselection `excluded.MixedPrepassUsePass`).
    fn filter_use_pass_siblings(&self, lab: &mut ShaderLab, renderer: &str, depth: u32) {
        let mut drop_indices: Vec<(usize, Vec<usize>)> = Vec::new();
        for (sub_idx, sub) in lab.subshaders.iter().enumerate() {
            if sub.dropped.is_empty() || sub.passes.iter().all(|p| p.use_pass.is_none()) {
                continue;
            }
            let mut dropped_here = Vec::new();
            for (pass_idx, pass) in sub.passes.iter().enumerate() {
                let Some((shader, pass_name)) =
                    pass.use_pass.as_deref().and_then(|t| t.rsplit_once('/'))
                else {
                    continue;
                };
                if let Some(resolved) =
                    self.resolve_use_pass_targets(Some(lab), shader, pass_name, depth + 1)
                    && resolved.iter().all(|p| {
                        pass_dropped_by_excluded_siblings(&sub.dropped, pass_light_mode(p))
                    })
                {
                    dropped_here.push(pass_idx);
                }
            }
            if !dropped_here.is_empty() {
                drop_indices.push((sub_idx, dropped_here));
            }
        }
        for (sub_idx, dropped_here) in drop_indices {
            let sub = &mut lab.subshaders[sub_idx];
            let mut kept = Vec::with_capacity(sub.passes.len());
            for (i, pass) in std::mem::take(&mut sub.passes).into_iter().enumerate() {
                if dropped_here.contains(&i) {
                    sub.dropped.push(pass);
                } else {
                    kept.push(pass);
                }
            }
            if kept.len() == 1 && kept[0].grab.is_some() {
                sub.dropped.extend(kept.drain(..));
            }
            sub.passes = kept;
            sub.unsupported = !sub.declared.is_empty() && sub.passes.is_empty();
            sub.unsupported_stages.clear();
            for stage in sub
                .passes
                .iter()
                .flat_map(|pass| pass.unsupported_stages_for(renderer))
            {
                if !sub.unsupported_stages.contains(&stage) {
                    sub.unsupported_stages.push(stage);
                }
            }
        }
    }

    /// Resolves `UsePass "shader/pass_name"` by searching supported SubShaders of `shader` in
    /// order for the first one containing any matching pass (resolving chained `UsePass` entries
    /// within each SubShader before advancing, up to depth 4) and returning all matching passes
    /// from that SubShader in declaration order (matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/shadersubselection `excluded.UsePassDupUser`/`UsePassChainUser`). Shared by
    /// sibling exclusion filtering and rendering `UsePass` expansion.
    fn resolve_use_pass_targets(
        &self,
        current: Option<&ShaderLab>,
        shader: &str,
        pass_name: &str,
        depth: u32,
    ) -> Option<Vec<PassInfo>> {
        if depth > 4 {
            return None;
        }
        let owned;
        let target_lab = if let Some(cur) = current.filter(|c| c.name == shader) {
            cur
        } else {
            owned = self.load_at(shader, depth)?;
            if owned.drops_pass(pass_name) {
                return None;
            }
            &owned
        };
        for sub in target_lab.subshaders.iter().filter(|s| !s.unsupported) {
            let mut matched = Vec::new();
            for pass in &sub.passes {
                if let Some(next) = &pass.use_pass {
                    let Some((next_shader, next_pass)) = next.rsplit_once('/') else {
                        continue;
                    };
                    if let Some(expanded) = self.resolve_use_pass_targets(
                        Some(target_lab),
                        next_shader,
                        next_pass,
                        depth + 1,
                    ) {
                        for p in expanded {
                            if p.name.eq_ignore_ascii_case(pass_name)
                                && (sub.dropped.is_empty()
                                    || !pass_dropped_by_excluded_siblings(
                                        &sub.dropped,
                                        pass_light_mode(&p),
                                    ))
                            {
                                matched.push(p);
                            }
                        }
                    }
                } else if pass.name.eq_ignore_ascii_case(pass_name) {
                    matched.push(pass.clone());
                }
            }
            if !matched.is_empty() {
                return Some(matched);
            }
        }
        None
    }

    /// Every SubShader substitution of the indexed shaders ([`ShaderLab::substitution`]) on
    /// `device`, under the built-in pipeline and each pipeline a SubShader is tagged for: one
    /// warning text each, sorted, and whether the Editor's pick is not measured (what `unbound
    /// doctor` lists).
    pub fn substitutions(&self, device: unbound_graphics::GraphicsDevice) -> Vec<(String, bool)> {
        let mut paths: Vec<&PathBuf> = self.files.values().collect();
        paths.sort();
        paths.dedup();
        let mut found = std::collections::BTreeSet::new();
        for path in paths {
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let Some(lab) =
                ShaderLab::parse_file_for_rules(&text, path, device.pragma_renderer(), self.rules)
            else {
                continue;
            };
            if lab.subshaders.iter().all(|s| !s.uses_unsupported_stage()) {
                continue;
            }
            let mut pipelines = vec![String::new()];
            for sub in &lab.subshaders {
                if let Some(tag) = sub.tags.get("RenderPipeline") {
                    for name in pipeline_tag_names(tag) {
                        if !pipelines.iter().any(|p| p == name) {
                            pipelines.push(name.to_string());
                        }
                    }
                }
            }
            let tagged = pipelines.len() > 1;
            for pipeline in &pipelines {
                if let Some(s) = lab.substitution(pipeline, &Selection::default(), device) {
                    found.insert((
                        s.message(&lab.name, tagged.then_some(pipeline.as_str()), device),
                        s.unmeasured(),
                    ));
                }
            }
        }
        found.into_iter().collect()
    }

    /// The active render pipeline's tag. Returns whether it changed (shaders then select their
    /// SubShaders again).
    pub fn set_pipeline(&mut self, tag: &str) -> bool {
        if self.pipeline == tag {
            return false;
        }
        self.pipeline = tag.to_string();
        self.parsed.clear();
        true
    }

    pub fn pipeline(&self) -> &str {
        &self.pipeline
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Replaces `UsePass` passes by the named passes (`"Shader/PASS"`, pass names compared
    /// case-insensitively as Unity does); one naming a pass the device does not run goes with
    /// it.
    fn resolve_use_passes(&self, lab: &mut ShaderLab, depth: u32) {
        if depth > 4 || lab.passes.iter().all(|p| p.use_pass.is_none()) {
            return;
        }
        let passes = std::mem::take(&mut lab.passes);
        for mut pass in passes {
            let target = pass
                .use_pass
                .as_deref()
                .and_then(|t| t.rsplit_once('/'))
                .map(|(shader, name)| (shader.to_string(), name.to_string()));
            if let Some((shader, pass_name)) = target
                && let Some(mut other) = self.load_at(&shader, depth + 1)
            {
                if other.drops_pass(&pass_name) {
                    continue;
                }
                if self.measured_selection() {
                    if let Some(found_list) =
                        self.resolve_use_pass_targets(Some(&other), &shader, &pass_name, depth + 1)
                    {
                        let use_pass = pass.use_pass.take();
                        for mut found in found_list {
                            if !lab.selected_dropped.is_empty()
                                && pass_dropped_by_excluded_siblings(
                                    &lab.selected_dropped,
                                    pass_light_mode(&found),
                                )
                            {
                                continue;
                            }
                            found.use_pass = use_pass.clone();
                            lab.passes.push(found);
                        }
                        continue;
                    }
                } else {
                    self.resolve_use_passes(&mut other, depth + 1);
                    if let Some(found) = other
                        .passes
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(&pass_name))
                    {
                        // The pass itself, its name included (a UsePass pass keeps the target's name).
                        let use_pass = pass.use_pass.take();
                        pass = found.clone();
                        pass.use_pass = use_pass;
                    }
                }
            }
            lab.passes.push(pass);
        }
    }
}

fn modified(dir: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(dir).and_then(|m| m.modified()).ok()
}

/// Indexes the `.shader` files below `dir` by the name each declares (the first found keeps a
/// name) and by their content key (see [`content_key`]), which a project shader's material
/// names it by.
fn scan_dir(dir: &Path, files: &mut HashMap<String, PathBuf>) {
    scan_files(dir, files, true);
}

fn collect_shader_paths(dir: &Path) -> Vec<PathBuf> {
    use rayon::prelude::*;

    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items: Vec<(std::ffi::OsString, PathBuf, bool)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            let name = entry.file_name();
            let lossy = name.to_string_lossy();
            // Unity ignores hidden folders and `~` folders.
            if lossy.starts_with('.') || lossy.ends_with('~') {
                continue;
            }
            items.push((name, entry.path(), true));
        } else {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "shader") {
                items.push((entry.file_name(), path, false));
            }
        }
    }
    if items.is_empty() {
        return Vec::new();
    }
    // In name order: of files that declare one name, the first by path keeps the plain name
    // (deterministic; which one Unity takes there is not measured).
    items.sort_by(|a, b| a.0.cmp(&b.0));

    let dir_count = items.iter().filter(|(_, _, is_dir)| *is_dir).count();
    if dir_count >= 2 {
        // Rayon `into_par_iter().flat_map()` preserves exact sorted item order.
        items
            .into_par_iter()
            .flat_map(|(_, path, is_dir)| {
                if is_dir {
                    collect_shader_paths(&path)
                } else {
                    vec![path]
                }
            })
            .collect()
    } else {
        let mut out = Vec::new();
        for (_, path, is_dir) in items {
            if is_dir {
                out.extend(collect_shader_paths(&path));
            } else {
                out.push(path);
            }
        }
        out
    }
}

fn scan_files(dir: &Path, files: &mut HashMap<String, PathBuf>, content_keys: bool) {
    use rayon::prelude::*;

    let paths = collect_shader_paths(dir);
    if paths.is_empty() {
        return;
    }
    let read_entry = |path: PathBuf| -> Option<(String, Option<String>, PathBuf)> {
        let bytes = std::fs::read(&path).ok()?;
        let name = match std::str::from_utf8(&bytes) {
            Ok(text) => shader_name(text)?,
            Err(_) => shader_name(&String::from_utf8_lossy(&bytes))?,
        };
        let key = content_keys.then(|| content_key(&name, &bytes));
        Some((name, key, path))
    };
    let parsed: Vec<_> = if paths.len() >= 4 {
        paths.into_par_iter().filter_map(read_entry).collect()
    } else {
        paths.into_iter().filter_map(read_entry).collect()
    };
    for (name, key, path) in parsed {
        if let Some(key) = key {
            files.entry(key).or_insert_with(|| path.clone());
        }
        files.entry(name).or_insert(path);
    }
}

/// The name a project or package shader file is known by to the renderer: its declared name
/// joined with the FNV-1a 64-bit hash of its bytes (the managed side's `Shader.ContentKey`), so
/// files that share a name each draw their own source, as Unity draws each material with its
/// own shader (tests/projects/shadernames).
pub fn content_key(name: &str, bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{name}#{hash:016x}")
}

/// The ShaderLab name of a generated shader's keyed name (`Name#` and 16 hexadecimal digits of
/// its source's hash, as the managed side's GeneratedShaders writes it); None for other names.
pub fn generated_base(name: &str) -> Option<&str> {
    const KEY: usize = 16;
    let at = name.len().checked_sub(KEY + 1)?;
    let (base, key) = name.split_at(at);
    let digits = key.strip_prefix('#')?;
    (!base.is_empty() && digits.len() == KEY && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(base)
}

/// The `Shader "Name"` declaration of a file (case-insensitive).
pub(super) fn shader_name(text: &str) -> Option<String> {
    crate::shader_tags::declared_shader_name(text).map(str::to_string)
}
