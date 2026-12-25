//! SubShader selection, pass-exclusion sibling rules, pipeline-tag matching, and pass queries.

use std::collections::HashMap;

use super::types::{LightMode, PassInfo, ProgramStage, ShaderLab, SubShader, Substitution};

/// How excluding a pass (by `#pragma only_renderers` / `exclude_renderers`) affects the rest of
/// its SubShader, matching the Unity 6000.0.71f1 Editor (tests/projects/shadersubselection
/// `excluded.Mixed*`). Scoped to the combinations measured in that fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PassDropRule {
    /// Untagged (no `LightMode` tag on the pass or enclosing SubShader) or VertexLit (`Vertex`,
    /// `VertexLM`, `VertexLMRGBM`): excluding this pass rejects the entire SubShader
    /// (`MixedUntagged`, `MixedVertex`, `MixedVertexLM`, `MixedVertexLMRGBM`).
    RejectSubShader,
    /// Measured built-in `LightMode`: excluding this pass also drops remaining passes sharing the
    /// same `mode` bit or the same render `path` bit (`ForwardBase`/`ForwardAdd` in `MixedForward`;
    /// same-mode siblings for `ShadowCaster`, `Always`, `Deferred`, `Meta`, `MotionVectors`,
    /// `PrepassBase`, `PrepassFinal` in `MixedShadow*`/`MixedAlways`/`MixedDeferred`/`MixedMeta`/
    /// `MixedMotionVectors`/`MixedPrepass*`).
    DropModeAndPath { mode: u16, path: u8 },
    /// Custom/SRP `LightMode` (including `SRPDefaultUnlit` or empty `""`): excluding this pass
    /// drops only that pass (`MixedSrp`, `MixedSrpDefaultUnlit`).
    DropPassOnly,
}

pub(super) fn pass_light_mode(pass: &PassInfo) -> Option<&str> {
    // Unity inherits a SubShader's `LightMode` tag into untagged passes during exclusion
    // classification (tests/projects/shadersubselection `excluded.MixedSubTagConflict`).
    pass.states
        .tags
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("LightMode"))
        .map(|(_, v)| v.as_str())
}

pub(super) fn pass_drop_rule(pass: &PassInfo) -> PassDropRule {
    pass_drop_rule_for_mode(pass_light_mode(pass))
}

fn pass_drop_rule_for_mode(mode: Option<&str>) -> PassDropRule {
    let Some(mode) = mode else {
        return PassDropRule::RejectSubShader;
    };
    if mode.eq_ignore_ascii_case("Vertex")
        || mode.eq_ignore_ascii_case("VertexLM")
        || mode.eq_ignore_ascii_case("VertexLMRGBM")
    {
        PassDropRule::RejectSubShader
    } else if mode.eq_ignore_ascii_case("ForwardBase") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 0,
            path: 1 << 0,
        }
    } else if mode.eq_ignore_ascii_case("ForwardAdd") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 1,
            path: 1 << 0,
        }
    } else if mode.eq_ignore_ascii_case("ShadowCaster") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 2,
            path: 0,
        }
    } else if mode.eq_ignore_ascii_case("Always") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 3,
            path: 0,
        }
    } else if mode.eq_ignore_ascii_case("Deferred") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 4,
            path: 0,
        }
    } else if mode.eq_ignore_ascii_case("Meta") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 5,
            path: 0,
        }
    } else if mode.eq_ignore_ascii_case("MotionVectors") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 6,
            path: 0,
        }
    } else if mode.eq_ignore_ascii_case("PrepassBase") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 7,
            path: 0,
        }
    } else if mode.eq_ignore_ascii_case("PrepassFinal") {
        PassDropRule::DropModeAndPath {
            mode: 1 << 8,
            path: 0,
        }
    } else {
        PassDropRule::DropPassOnly
    }
}

/// Whether a runnable pass with the given effective `LightMode` tag (`None` if untagged) is
/// dropped as a sibling of any device-excluded pass in `dropped` under Unity 6000.0 rules
/// (shared between `UsePass` resolution in rendering and declaration queries).
pub fn pass_dropped_by_excluded_siblings(dropped: &[PassInfo], light_mode: Option<&str>) -> bool {
    let mut reject_all = false;
    let mut dropped_modes: u16 = 0;
    let mut dropped_paths: u8 = 0;
    for pass in dropped {
        if pass.use_pass.is_some() {
            continue;
        }
        match pass_drop_rule(pass) {
            PassDropRule::RejectSubShader => reject_all = true,
            PassDropRule::DropModeAndPath { mode, path } => {
                dropped_modes |= mode;
                dropped_paths |= path;
            }
            PassDropRule::DropPassOnly => {}
        }
    }
    if reject_all {
        return true;
    }
    if dropped_modes == 0 && dropped_paths == 0 {
        return false;
    }
    match pass_drop_rule_for_mode(light_mode) {
        PassDropRule::DropModeAndPath { mode, path } => {
            (mode & dropped_modes) != 0 || (path & dropped_paths) != 0
        }
        _ => false,
    }
}

/// How a SubShader is picked besides the render pipeline: a maximum LOD (`Shader.maximumLOD`,
/// `Shader.globalMaximumLOD`) or a replacement tag. The managed side names such a selection by
/// suffixes of the shader's name: `Name|lod=200`, `Name|tag=RenderType=Opaque`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub max_lod: Option<i32>,
    pub tag: Option<(String, String)>,
    /// The Vertex Lit rendering path's pick (`Name|vertexlit`): the first SubShader with a pass
    /// it draws (`Vertex` or untagged), else the fallback's.
    pub vertex_lit: bool,
}

impl Selection {
    /// Splits `Name|lod=N|tag=K=V` into the shader's name and the selection. The suffixes are
    /// read from the end, and what is none of them belongs to the name: a shader's own name may
    /// hold the separator (a Visual Effect Graph output's does, `…/Output Particle|Unlit Quad`).
    /// So a part that is no suffix (`A|junk|lod=5`, `A|tag=K`, a trailing `A|`) ends the
    /// reading and stays in the name with what precedes it, and a tag's value cannot hold the
    /// separator (`A|tag=K=a|b` is a name: no tag the pipelines replace by has one).
    pub fn parse(name: &str) -> (&str, Selection) {
        let mut base = name;
        let mut selection = Selection::default();
        while let Some((head, part)) = base.rsplit_once('|') {
            if let Some(lod) = part.strip_prefix("lod=") {
                // Of two, the last one written counts.
                selection.max_lod.get_or_insert(
                    lod.parse::<i64>()
                        .unwrap_or(0)
                        .clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                );
            } else if let Some(tag) = part.strip_prefix("tag=")
                && let Some((key, value)) = tag.split_once('=')
            {
                selection
                    .tag
                    .get_or_insert_with(|| (key.to_string(), value.to_string()));
            } else if part == "vertexlit" {
                selection.vertex_lit = true;
            } else {
                break;
            }
            base = head;
        }
        (base, selection)
    }

    /// The suffix a fallback shader is looked up with: the same maximum LOD (a replacement does
    /// not fall back).
    pub fn fallback_suffix(&self) -> Option<String> {
        if self.tag.is_some() {
            return None;
        }
        let mut suffix = match self.max_lod {
            Some(lod) => format!("|lod={lod}"),
            None => String::new(),
        };
        if self.vertex_lit {
            suffix.push_str("|vertexlit");
        }
        Some(suffix)
    }
}

impl ShaderLab {
    /// Picks the SubShader a render pipeline runs: the first that runs under the pipeline's tag
    /// (`Shader.globalRenderPipeline`, [`runs_under`]); the built-in pipeline (empty tag) runs
    /// only untagged ones.
    pub fn select(&mut self, pipeline: &str) {
        self.select_with(pipeline, &Selection::default());
    }

    /// [`ShaderLab::select`] under a maximum LOD (SubShaders above it are skipped) or for a
    /// replacement tag (the first SubShader whose tag has the value; none: no SubShader).
    pub fn select_with(&mut self, pipeline: &str, selection: &Selection) {
        // The screen-space shadow collector's SubShaders, one per filter (`ShadowmapFilter`), are
        // all available, as passes in order: the engine picks hard or soft by pass.
        if self.shadow_collector() {
            self.has_subshader = true;
            self.tags = self.subshaders[0].tags.clone();
            self.passes = self
                .subshaders
                .iter()
                .flat_map(|sub| sub.passes.clone())
                .collect();
            self.selected_dropped.clear();
            return;
        }
        match self.renderer_pick(pipeline, selection) {
            Some(i) => {
                let sub = &self.subshaders[i];
                self.has_subshader = true;
                self.tags = sub.tags.clone();
                self.passes = sub.passes.clone();
                self.selected_dropped = sub.dropped.clone();
            }
            None => {
                self.has_subshader = false;
                self.tags = HashMap::new();
                self.passes = Vec::new();
                self.selected_dropped.clear();
            }
        }
    }

    /// The screen-space shadow collector: every SubShader is one filter (`ShadowmapFilter`).
    fn shadow_collector(&self) -> bool {
        !self.subshaders.is_empty()
            && self
                .subshaders
                .iter()
                .all(|sub| sub.tags.contains_key("ShadowmapFilter"))
    }

    /// Whether a SubShader is one the selection may pick, whatever its stages.
    fn matches(&self, sub: &SubShader, pipeline: &str, selection: &Selection) -> bool {
        let runs = runs_under(sub.tags.get("RenderPipeline").map(String::as_str), pipeline);
        let vertex_lit = !selection.vertex_lit
            || sub
                .passes
                .iter()
                .any(|p| matches!(p.light_mode(), LightMode::Vertex | LightMode::Always));
        runs && vertex_lit
            && !sub.unsupported
            && selection.max_lod.is_none_or(|max| {
                if self.measured_selection {
                    (sub.lod as i64) <= (max as i64)
                } else {
                    sub.lod <= max.max(0) as u32
                }
            })
            && selection
                .tag
                .as_ref()
                .is_none_or(|(key, value)| sub.tags.get(key).is_some_and(|v| v == value))
    }

    /// The SubShader the renderer draws: the first matching one whose passes use only the stages
    /// it runs (vertex/fragment), else the first matching one (its working passes still draw and
    /// its geometry/tessellation passes fail loudly when compiled, rather than silently taking
    /// the Fallback).
    fn renderer_pick(&self, pipeline: &str, selection: &Selection) -> Option<usize> {
        let matching = || {
            self.subshaders
                .iter()
                .enumerate()
                .filter(|(_, sub)| self.matches(sub, pipeline, selection))
        };
        matching()
            .find(|(_, sub)| !sub.uses_unsupported_stage())
            .or_else(|| matching().next())
            .map(|(i, _)| i)
    }

    /// Where the renderer's SubShader ([`ShaderLab::select_with`]) is not the one the Editor's
    /// `device` draws, or where that is not measured: the Editor draws the first matching
    /// SubShader its device runs (Unity adds `#pragma require geometry` for a geometry stage and
    /// `tessellation` for hull/domain ones and runs a program only where the device supports what
    /// it requires; with none, the Fallback), while the renderer passes over SubShaders with
    /// stages it does not run. Where it is not measured whether the device runs a SubShader's
    /// stage, both of the Editor's possible picks are given (it draws that SubShader, or passes
    /// over it), even where one is the renderer's. None where both pick the same, measured.
    pub fn substitution(
        &self,
        pipeline: &str,
        selection: &Selection,
        device: unbound_graphics::GraphicsDevice,
    ) -> Option<Substitution> {
        self.substitution_with(pipeline, selection, &|stage| stage.editor_runs(device))
    }

    /// [`ShaderLab::substitution`] on a device that runs each stage as `runs_stage` says.
    pub(super) fn substitution_with(
        &self,
        pipeline: &str,
        selection: &Selection,
        runs_stage: &dyn Fn(ProgramStage) -> Option<bool>,
    ) -> Option<Substitution> {
        if self.shadow_collector() {
            return None;
        }
        let drawn = self.renderer_pick(pipeline, selection);
        // The Editor's pick where it draws each SubShader whose stages it is not measured to run
        // (`runs`), and where it passes over each.
        let pick = |runs: &dyn Fn(Option<bool>) -> bool| {
            self.subshaders
                .iter()
                .enumerate()
                .find(|(_, sub)| {
                    self.matches(sub, pipeline, selection) && runs(sub.editor_runs(runs_stage))
                })
                .map(|(i, _)| i)
        };
        let drawing = pick(&|runs| runs != Some(false));
        let passing = pick(&|runs| runs == Some(true));
        if drawing != passing {
            // `drawing` is a SubShader whose stages are not all measured.
            let i = drawing?;
            return Some(Substitution {
                drawn,
                editor: drawing,
                passed_over: Some(passing),
                subshader: i,
                stage: self.subshaders[i].deciding_stage(runs_stage)?,
            });
        }
        if drawing == drawn {
            return None;
        }
        // The SubShader with the stage: the Editor's when the renderer passes over it, else the
        // renderer's, which the Editor passes over.
        let i = match (drawing, drawn) {
            (Some(e), Some(d)) => e.min(d),
            (Some(e), None) => e,
            (None, d) => d?,
        };
        Some(Substitution {
            drawn,
            editor: drawing,
            passed_over: None,
            subshader: i,
            stage: self.subshaders[i].deciding_stage(runs_stage)?,
        })
    }

    /// The first pass any SubShader declares by this name (compared case-insensitively), one the
    /// device does not run included.
    pub fn declared_pass(&self, name: &str) -> Option<&PassInfo> {
        self.subshaders
            .iter()
            .flat_map(|s| s.declared.iter())
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// The first pass by this name (compared case-insensitively) in a device-supported SubShader,
    /// matching Unity's `UsePass` lookup (searches supported SubShaders in order for the first one
    /// containing the named pass).
    pub fn supported_pass(&self, name: &str) -> Option<&PassInfo> {
        self.subshaders
            .iter()
            .filter(|s| !s.unsupported)
            .flat_map(|s| s.passes.iter())
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Whether a pass by this name (compared case-insensitively) is one the device does not run
    /// and no SubShader runs one by the name.
    pub fn drops_pass(&self, name: &str) -> bool {
        let named = |p: &PassInfo| p.name.eq_ignore_ascii_case(name);
        self.subshaders.iter().any(|s| s.dropped.iter().any(named))
            && !self.subshaders.iter().any(|s| s.passes.iter().any(named))
    }

    /// The pass a renderer list draws for a `LightMode` tag: the first whose tag it is (an
    /// untagged pass is `SRPDefaultUnlit`).
    pub fn tagged_pass(&self, light_mode: &str) -> Option<usize> {
        self.passes.iter().position(|p| {
            if p.unsupported_surface_pass() {
                return false;
            }
            if p.grab.is_some() {
                return false;
            }
            match p.states.tags.get("LightMode") {
                Some(tag) => tag == light_mode,
                None => light_mode == "SRPDefaultUnlit",
            }
        })
    }

    /// The passes drawn in built-in forward rendering, in order: `Always` and `ForwardBase`
    /// passes (`Vertex` ones when there are no forward passes). `ForwardAdd` passes draw per
    /// additional pixel light, which Unbound does not have.
    pub fn forward_passes(&self) -> Vec<usize> {
        let forward = self.passes.iter().any(|p| {
            matches!(
                p.light_mode(),
                LightMode::ForwardBase | LightMode::ForwardAdd
            )
        });
        self.passes
            .iter()
            .enumerate()
            .filter(|(_, p)| match p.light_mode() {
                LightMode::Always | LightMode::ForwardBase => true,
                LightMode::Vertex => !forward,
                _ => false,
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// The render pipelines' own shader tags (URP's and HDRP's `renderPipelineShaderTag`). The
/// Editor keeps one spelling per tag name whatever the case, the first it reads; with URP
/// installed its tag is read before a project's shaders (measured), HDRP's or URP's without the
/// package is not measured.
const PIPELINE_TAGS: [&str; 2] = ["UniversalPipeline", "HDRenderPipeline"];

/// The pipelines a `RenderPipeline` tag names: its comma-separated parts, a render pipeline's
/// own tag in another case reading as its spelling ([`PIPELINE_TAGS`]).
pub(super) fn pipeline_tag_names(tag: &str) -> impl Iterator<Item = &str> {
    tag.split(',').filter(|p| !p.is_empty()).map(|part| {
        PIPELINE_TAGS
            .iter()
            .find(|t| t.eq_ignore_ascii_case(part))
            .copied()
            .unwrap_or(part)
    })
}

/// Whether a SubShader with this `RenderPipeline` tag runs under the pipeline tag: one without
/// the tag, or whose tag lists no name, runs under any; otherwise a comma-separated name of the
/// tag must equal a comma-separated name of the pipeline tag as written (no trimming, in case),
/// a render pipeline's own tag in another case reading as its spelling ([`PIPELINE_TAGS`]).
/// Matches the Unity 6000.0.71f1 Editor, tests/projects/graphicsgaps `select.*` (the managed
/// queries' `ShaderDeclarations.RunsUnder` is the same rule).
pub fn runs_under(tag: Option<&str>, pipeline: &str) -> bool {
    let Some(tag) = tag else { return true };
    let mut named = false;
    for name in pipeline_tag_names(tag) {
        named = true;
        if pipeline
            .split(',')
            .any(|active| !active.is_empty() && active == name)
        {
            return true;
        }
    }
    !named
}
