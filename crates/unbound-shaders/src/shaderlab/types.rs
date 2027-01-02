//! ShaderLab data types: render states, passes, programs, SubShaders, and parsed shader AST.

use crate::fixed::{ColorValue, FixedFogMode, FixedFunction, LightingMaterial, TextureStage};
use std::{collections::HashMap, path::PathBuf};

#[cfg(doc)]
use super::ShaderIndex;

/// Release-family ShaderLab selection rules (pass-exclusion, negative-LOD, and canonical tags),
/// selected by the compatibility profile (`unbound_compat::ShaderKeywordRules`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionRules {
    /// Unity 6000.0 measured selection and pass-exclusion rules.
    Unity6000_0,
}

/// A literal or a material property reference.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Word(String),
    Num(f32),
    Prop(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyDefault {
    Float(f32),
    Vector([f32; 4]),
    /// The default texture's name: `white`, `black`, `gray`, `bump`, `red`, ...
    Texture(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stencil {
    pub reference: Option<Value>,
    /// Both faces' (`Comp`, `Pass`, `Fail`, `ZFail`).
    pub comp: Option<Value>,
    pub pass: Option<Value>,
    pub fail: Option<Value>,
    pub zfail: Option<Value>,
    /// One face's own (`CompFront`, ... and `CompBack`, ...): `[comp, pass, fail, zfail]`.
    pub front: [Option<Value>; 4],
    pub back: [Option<Value>; 4],
    pub read_mask: Option<Value>,
    pub write_mask: Option<Value>,
}

/// The render targets a pass can write (ShaderLab's target indices 0 to 7).
pub const MAX_TARGETS: usize = 8;

/// Render states as written; `None` keeps the enclosing (or Unity's default) state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct States {
    /// `Off` or `src dst [, src_alpha dst_alpha]`.
    pub blend: Option<Vec<Value>>,
    pub blend_op: Option<Vec<Value>>,
    pub zwrite: Option<Value>,
    pub ztest: Option<Value>,
    pub cull: Option<Value>,
    pub color_mask: Option<Value>,
    /// `ColorMask mask N` and `Blend N ...`: render target N's own states; the unindexed
    /// `ColorMask` and `Blend` are every target's.
    pub target_color_masks: [Option<Value>; MAX_TARGETS],
    pub target_blends: [Option<Vec<Value>>; MAX_TARGETS],
    pub stencil: Option<Stencil>,
    /// `Offset factor, units`.
    pub offset: Option<[Value; 2]>,
    /// `AlphaToMask On|Off` (or a property).
    pub alpha_to_mask: Option<Value>,
    /// `ZClip True|False` (or a property).
    pub zclip: Option<Value>,
    /// `Conservative True|False` (or a property).
    pub conservative: Option<Value>,
    /// `Fog { Mode ... }`, inherited across `Category`/`SubShader`/`Pass` and used by
    /// fixed-function keyword space and generated fixed-function programs
    /// (`tests/projects/fixedfunctionfog`).
    pub fog_mode: Option<Value>,
    /// `Fog { Color (r,g,b,a) }` or `Fog { Color [_Prop] }`: overrides `unity_FogColor` in
    /// fixed-function fog blending (e.g. `Mobile/Particles/Additive` uses `Fog { Color (0,0,0,0) }`
    /// so additive particles fade to black instead of adding the scene fog color).
    pub fog_color: Option<ColorValue>,
    pub tags: HashMap<String, String>,
    /// Fixed-function setup (used by passes without a program).
    pub fixed: FixedStates,
}

/// The fixed-function commands; SubShader-wide ones are inherited by its passes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FixedStates {
    pub lighting: Option<bool>,
    pub material: Option<LightingMaterial>,
    pub separate_specular: Option<bool>,
    pub color_material: Option<String>,
    pub color: Option<ColorValue>,
    /// `AlphaTest Off` is `Some(None)`.
    pub alpha_test: Option<Option<(String, ColorValue)>>,
    pub bindings: Option<Vec<(String, String)>>,
    /// The pass's `SetTexture` stages.
    pub stages: Vec<TextureStage>,
}

impl States {
    /// `other` on top of `self`.
    pub(super) fn overlay(&self, other: &States) -> States {
        let mut tags = self.tags.clone();
        tags.extend(other.tags.iter().map(|(k, v)| (k.clone(), v.clone())));
        let (a, b) = (&self.fixed, &other.fixed);
        States {
            blend: other.blend.clone().or_else(|| self.blend.clone()),
            blend_op: other.blend_op.clone().or_else(|| self.blend_op.clone()),
            zwrite: other.zwrite.clone().or_else(|| self.zwrite.clone()),
            ztest: other.ztest.clone().or_else(|| self.ztest.clone()),
            cull: other.cull.clone().or_else(|| self.cull.clone()),
            color_mask: other.color_mask.clone().or_else(|| self.color_mask.clone()),
            target_color_masks: std::array::from_fn(|i| {
                other.target_color_masks[i]
                    .clone()
                    .or_else(|| self.target_color_masks[i].clone())
            }),
            target_blends: std::array::from_fn(|i| {
                other.target_blends[i]
                    .clone()
                    .or_else(|| self.target_blends[i].clone())
            }),
            stencil: other.stencil.clone().or_else(|| self.stencil.clone()),
            offset: other.offset.clone().or_else(|| self.offset.clone()),
            alpha_to_mask: other
                .alpha_to_mask
                .clone()
                .or_else(|| self.alpha_to_mask.clone()),
            zclip: other.zclip.clone().or_else(|| self.zclip.clone()),
            conservative: other
                .conservative
                .clone()
                .or_else(|| self.conservative.clone()),
            fog_mode: other.fog_mode.clone().or_else(|| self.fog_mode.clone()),
            fog_color: other.fog_color.clone().or_else(|| self.fog_color.clone()),
            tags,
            fixed: FixedStates {
                lighting: b.lighting.or(a.lighting),
                material: b.material.clone().or_else(|| a.material.clone()),
                separate_specular: b.separate_specular.or(a.separate_specular),
                color_material: b
                    .color_material
                    .clone()
                    .or_else(|| a.color_material.clone()),
                color: b.color.clone().or_else(|| a.color.clone()),
                alpha_test: b.alpha_test.clone().or_else(|| a.alpha_test.clone()),
                bindings: b.bindings.clone().or_else(|| a.bindings.clone()),
                stages: if b.stages.is_empty() {
                    a.stages.clone()
                } else {
                    b.stages.clone()
                },
            },
        }
    }

    /// Parsed fixed-function `Fog { Mode ... }` value (`None` only for an unrecognized token).
    pub fn fixed_fog_mode(&self) -> Option<FixedFogMode> {
        match &self.fog_mode {
            None => Some(FixedFogMode::Global),
            Some(Value::Word(w)) => {
                if w.eq_ignore_ascii_case("Global") {
                    Some(FixedFogMode::Global)
                } else if w.eq_ignore_ascii_case("Off") {
                    Some(FixedFogMode::Off)
                } else if w.eq_ignore_ascii_case("Linear") {
                    Some(FixedFogMode::Linear)
                } else if w.eq_ignore_ascii_case("Exp") {
                    Some(FixedFogMode::Exp)
                } else if w.eq_ignore_ascii_case("Exp2") {
                    Some(FixedFogMode::Exp2)
                } else {
                    None
                }
            }
            Some(_) => None,
        }
    }

    /// True when none of the ShaderLab render states that control opaque fullscreen coverage
    /// (`Blend`, `BlendOp`, `ZTest`, `Cull`, `ColorMask`, target-0 `Blend`/`ColorMask`,
    /// `Stencil`, `AlphaToMask`) reference a material property (`[_Prop]`), so in-place
    /// uniform/texture material updates cannot change whether a pass overwrites every pixel.
    pub fn overwrite_state_is_static(&self) -> bool {
        fn has_prop(v: &Option<Value>) -> bool {
            matches!(v, Some(Value::Prop(_)))
        }
        fn vec_has_prop(vs: &Option<Vec<Value>>) -> bool {
            vs.as_ref()
                .is_some_and(|list| list.iter().any(|v| matches!(v, Value::Prop(_))))
        }
        if vec_has_prop(&self.blend)
            || vec_has_prop(&self.blend_op)
            || has_prop(&self.ztest)
            || has_prop(&self.cull)
            || has_prop(&self.color_mask)
            || has_prop(&self.target_color_masks[0])
            || vec_has_prop(&self.target_blends[0])
            || has_prop(&self.alpha_to_mask)
        {
            return false;
        }
        if let Some(st) = &self.stencil
            && (has_prop(&st.reference)
                || has_prop(&st.comp)
                || has_prop(&st.pass)
                || has_prop(&st.fail)
                || has_prop(&st.zfail)
                || has_prop(&st.read_mask)
                || has_prop(&st.write_mask)
                || st.front.iter().any(has_prop)
                || st.back.iter().any(has_prop))
        {
            return false;
        }
        true
    }

    /// The fixed-function program these states describe.
    pub fn fixed_function(&self) -> FixedFunction {
        let f = &self.fixed;
        FixedFunction {
            lighting: f.lighting.unwrap_or(false),
            material: f.material.clone().unwrap_or_default(),
            separate_specular: f.separate_specular.unwrap_or(false),
            color_material: f.color_material.clone(),
            color: f.color.clone(),
            alpha_test: f.alpha_test.clone().flatten(),
            stages: f.stages.clone(),
            bindings: f.bindings.clone().unwrap_or_default(),
            fog_mode: self.fixed_fog_mode().unwrap_or(FixedFogMode::Global),
            fog_color: self.fog_color.clone(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PassInfo {
    /// `Name "..."` (empty when unnamed).
    pub name: String,
    /// The SubShader's states with the pass's on top.
    pub states: States,
    /// The pass's own tags (`Shader.FindPassTagValue`), without the SubShader's.
    pub own_tags: HashMap<String, String>,
    /// `UsePass "Shader/PASS"`: the pass is that one (resolved by [`ShaderIndex`]).
    pub use_pass: Option<String>,
    /// The pass's program (with the include blocks before it), when it has a CG or HLSL one;
    /// passes without one are fixed-function.
    pub program: Option<PassProgram>,
    /// A `GrabPass`: the texture it grabs into (`_GrabTexture` when it names none, grabbed
    /// for every object; a named one once a frame).
    pub grab: Option<String>,
    /// A `GLSLPROGRAM` pass (not compiled).
    pub glsl: bool,
}

/// A pass's program code.
#[derive(Debug, Clone, PartialEq)]
pub struct PassProgram {
    /// The `CGINCLUDE`/`HLSLINCLUDE` blocks in scope, then the program.
    pub code: String,
    /// `CGPROGRAM` (rather than `HLSLPROGRAM`).
    pub cg: bool,
    /// The `.shader` file it is in (a `UsePass` takes another shader's).
    pub file: PathBuf,
    /// A surface shader's program (Unity generates the pass from it).
    pub surface: bool,
    /// 1-based line number in the `.shader` file where this pass's program block starts
    /// (after any `CGINCLUDE`/`HLSLINCLUDE` prefix lines).
    pub start_line: u32,
    /// Number of lines prepended from `CGINCLUDE`/`HLSLINCLUDE` blocks before the pass body.
    pub include_lines: u32,
}

/// A program stage beside vertex and fragment that Unbound's renderer does not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProgramStage {
    /// `#pragma geometry` (Unity adds `#pragma require geometry`).
    Geometry,
    /// `#pragma hull` (Unity adds `#pragma require tessellation`).
    Hull,
    /// `#pragma domain` (Unity adds `#pragma require tessellation`).
    Domain,
}

impl ProgramStage {
    /// The pragma that declares it.
    pub fn pragma(self) -> &'static str {
        match self {
            Self::Geometry => "geometry",
            Self::Hull => "hull",
            Self::Domain => "domain",
        }
    }

    /// Whether the Editor's device runs the stage (None: not measured).
    pub fn editor_runs(self, device: unbound_graphics::GraphicsDevice) -> Option<bool> {
        match self {
            Self::Geometry => device.editor_runs_geometry_stages(),
            Self::Hull | Self::Domain => device.editor_runs_tessellation_stages(),
        }
    }
}

/// How a pass takes part in built-in forward rendering, by its `LightMode` tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightMode {
    /// No tag, or `Always`.
    Always,
    ForwardBase,
    ForwardAdd,
    /// `Vertex` (legacy vertex lit): drawn when the SubShader has no forward passes.
    Vertex,
    /// Shadow casters, deferred, meta, lightmapped vertex lit, ...: not drawn.
    Other,
}

impl PassInfo {
    /// A generated pass with a stable public index whose program is not implemented yet.
    pub fn unsupported_surface_pass(&self) -> bool {
        self.program.as_ref().is_some_and(|p| p.surface)
            && !matches!(
                self.light_mode(),
                LightMode::ForwardBase | LightMode::ForwardAdd
            )
            && !self.states.tags.get("LightMode").is_some_and(|tag| {
                tag.eq_ignore_ascii_case("ShadowCaster")
                    || tag.eq_ignore_ascii_case("Deferred")
                    || tag.eq_ignore_ascii_case("Meta")
                    || tag.eq_ignore_ascii_case("MotionVectors")
            })
    }

    /// Whether the pass runs on the device its programs call `renderer` (`glcore`, `vulkan`,
    /// `metal`): not when a `#pragma exclude_renderers` of its program (include blocks in scope
    /// too) names it, or an `only_renderers` does not. Unity drops such a pass from its SubShader
    /// (Unity 6000.0.71f1 on OpenGL Core, tests/projects/speedtree9urp: the shader graph's GBuffer
    /// pass, `exclude_renderers gles3 glcore`, is not among the shader's passes). A pass without a
    /// program of its own (fixed-function, `UsePass`, `GrabPass`) and the pragmas of an
    /// `#include_with_pragmas` file (not read) leave it running. Unmeasured, Unbound's reading:
    /// a pragma inside a `/* */` comment counts, and every `only_renderers` line must name the
    /// device.
    pub fn runs_on(&self, renderer: &str) -> bool {
        let Some(program) = &self.program else {
            return true;
        };
        program.code.lines().all(|line| {
            let Some(rest) = crate::strip_directive_hash(line) else {
                return true;
            };
            let Some(rest) = rest.strip_prefix("pragma") else {
                return true;
            };
            if !rest.starts_with(char::is_whitespace) {
                return true;
            }
            let mut words = rest.split_whitespace();
            let kind = words.next();
            let mut names = words.take_while(|w| !w.starts_with("//"));
            match kind {
                Some("exclude_renderers") => !names.any(|w| w == renderer),
                Some("only_renderers") => names.any(|w| w == renderer),
                _ => true,
            }
        })
    }

    /// The geometry and tessellation stages the pass's program declares (`#pragma geometry`,
    /// `#pragma hull`, `#pragma domain`) that Unbound's renderer for `renderer` does not run, in
    /// order of their first pragma. OpenGL Core (`glcore`) and Vulkan (`vulkan`) run all three;
    /// Metal (`metal`) does not.
    pub fn unsupported_stages_for(&self, renderer: &str) -> Vec<ProgramStage> {
        if matches!(renderer, "glcore" | "vulkan") {
            return Vec::new();
        }
        self.unsupported_stages()
    }

    /// The geometry and tessellation stages the pass's program declares (`#pragma geometry`,
    /// `#pragma hull`, `#pragma domain`), in order of their first pragma.
    pub fn unsupported_stages(&self) -> Vec<ProgramStage> {
        let mut stages = Vec::new();
        let Some(program) = &self.program else {
            return stages;
        };
        for line in program.code.lines() {
            let Some(rest) = crate::strip_directive_hash(line) else {
                continue;
            };
            let Some(rest) = rest.strip_prefix("pragma") else {
                continue;
            };
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let stage = match rest.split_whitespace().next() {
                Some("geometry") => ProgramStage::Geometry,
                Some("hull") => ProgramStage::Hull,
                Some("domain") => ProgramStage::Domain,
                _ => continue,
            };
            if !stages.contains(&stage) {
                stages.push(stage);
            }
        }
        stages
    }

    pub fn light_mode(&self) -> LightMode {
        match self.states.tags.get("LightMode") {
            None => {
                let name = self
                    .use_pass
                    .as_deref()
                    .unwrap_or(&self.name)
                    .to_ascii_uppercase();
                if name.ends_with("CASTER") || name.ends_with("META") {
                    LightMode::Other
                } else {
                    LightMode::Always
                }
            }
            Some(mode) => match mode.to_ascii_lowercase().as_str() {
                "always" | "" => LightMode::Always,
                "forwardbase" => LightMode::ForwardBase,
                "forwardadd" => LightMode::ForwardAdd,
                "vertex" => LightMode::Vertex,
                _ => LightMode::Other,
            },
        }
    }
}

/// A parsed SubShader, before one is chosen.
/// A SubShader: its tags and passes.
#[derive(Debug, Clone, Default)]
pub struct SubShader {
    pub tags: HashMap<String, String>,
    /// The passes that run on the device ([`PassInfo::runs_on`]).
    pub passes: Vec<PassInfo>,
    /// `LOD n` (0 when it has none).
    pub lod: u32,
    /// The passes it declares that the device does not run, in order.
    pub dropped: Vec<PassInfo>,
    /// Every pass it declares, the dropped ones included, in order.
    pub declared: Vec<PassInfo>,
    /// Every pass it has is one the device does not run, so it is not chosen: the device's
    /// shader has no such SubShader, while one that lost a pass among others keeps the rest
    /// (Unity 6000.0.71f1 on OpenGL Core, tests/projects/graphicsgaps select.restricted.*).
    pub unsupported: bool,
    /// The geometry and tessellation stages its kept passes declare ([`PassInfo::
    /// unsupported_stages`]), in order: the renderer passes it over when another matching
    /// SubShader runs without them ([`ShaderLab::substitution`] says when that is not the
    /// Editor's pick).
    pub unsupported_stages: Vec<ProgramStage>,
}

impl SubShader {
    pub fn uses_unsupported_stage(&self) -> bool {
        !self.unsupported_stages.is_empty()
    }

    /// Whether the Editor's `device` runs it as far as its geometry and tessellation stages go
    /// (None: not measured); one without them runs.
    pub fn device_runs(&self, device: unbound_graphics::GraphicsDevice) -> Option<bool> {
        self.editor_runs(&|stage| stage.editor_runs(device))
    }

    /// Whether the Editor's device runs it as far as its stages go, given whether the device runs
    /// each stage: false when it does not run one of them, None when that is not measured for
    /// one.
    pub(super) fn editor_runs(
        &self,
        runs_stage: &dyn Fn(ProgramStage) -> Option<bool>,
    ) -> Option<bool> {
        let mut runs = Some(true);
        for &stage in &self.unsupported_stages {
            match runs_stage(stage) {
                Some(false) => return Some(false),
                None => runs = None,
                Some(true) => {}
            }
        }
        runs
    }

    /// The first of its stages the device does not run, else the first not measured, else the
    /// first.
    pub(super) fn deciding_stage(
        &self,
        runs_stage: &dyn Fn(ProgramStage) -> Option<bool>,
    ) -> Option<ProgramStage> {
        let stages = &self.unsupported_stages;
        stages
            .iter()
            .find(|&&s| runs_stage(s) == Some(false))
            .or_else(|| stages.iter().find(|&&s| runs_stage(s).is_none()))
            .or_else(|| stages.first())
            .copied()
    }
}

/// A SubShader pick of the renderer that differs from the Editor's device's, or whose agreement
/// is not measured ([`ShaderLab::substitution`]). A pick of None is the shader's Fallback (no
/// SubShader of its own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Substitution {
    /// The SubShader the renderer draws.
    pub drawn: Option<usize>,
    /// The SubShader the Editor's device draws; where that is not measured, its pick if it draws
    /// [`Substitution::subshader`].
    pub editor: Option<usize>,
    /// Where it is not measured whether the Editor's device draws [`Substitution::subshader`] or
    /// passes over it: its pick if it passes over it.
    pub passed_over: Option<Option<usize>>,
    /// The SubShader whose stage decides the difference, and that stage.
    pub subshader: usize,
    pub stage: ProgramStage,
}

impl Substitution {
    /// Whether the Editor's pick is not measured.
    pub fn unmeasured(&self) -> bool {
        self.passed_over.is_some()
    }

    /// The warning the renderer gives once per shader, under the active `pipeline` (None: the
    /// same under every pipeline, the shader's SubShaders being untagged).
    pub fn message(
        &self,
        shader: &str,
        pipeline: Option<&str>,
        device: unbound_graphics::GraphicsDevice,
    ) -> String {
        let pick = |i: Option<usize>| match i {
            Some(i) => format!("SubShader {i}"),
            None => "its Fallback (the error shader without one)".to_string(),
        };
        let under = match pipeline {
            None => "every render pipeline".to_string(),
            Some("") => "the built-in render pipeline".to_string(),
            Some(pipeline) => format!("render pipeline `{pipeline}`"),
        };
        let stage = self.stage.pragma();
        let editor = match self.passed_over {
            Some(passed_over) => format!(
                "it is not measured whether the Unity Editor on {device} draws SubShader {} or \
                 passes over it and draws {}",
                self.subshader,
                pick(passed_over)
            ),
            None => format!("the Unity Editor on {device} draws {}", pick(self.editor)),
        };
        format!(
            "shader `{shader}` under {under}: SubShader {} has a {stage} stage (`#pragma {stage}`), \
             which Unbound's renderer does not run; Unbound draws {} where {editor}",
            self.subshader,
            pick(self.drawn),
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct ShaderLab {
    pub name: String,
    pub properties: Vec<(String, PropertyDefault)>,
    /// Every pass of the SubShader the active render pipeline uses ([`ShaderLab::select`]; the
    /// built-in one's when parsed); surface shaders: their generated forward pass.
    pub passes: Vec<PassInfo>,
    /// Device-excluded passes of the selected SubShader (used when expanding `UsePass` entries
    /// under Unity 6000.0 sibling-exclusion rules).
    pub(crate) selected_dropped: Vec<PassInfo>,
    /// That SubShader's tags.
    pub tags: HashMap<String, String>,
    /// Whether a SubShader was found for the render pipeline.
    pub has_subshader: bool,
    /// Every SubShader, in order.
    pub subshaders: Vec<SubShader>,
    /// `Fallback "Name"`.
    pub fallback: Option<String>,
    /// `Dependency "Name" = "Shader"` lines (terrain shaders' add pass and base map shaders).
    pub dependencies: Vec<(String, String)>,
    /// Properties whose defaults convert to linear: non-HDR Color, or `[Gamma]`.
    pub colors: std::collections::HashSet<String>,
    /// Float and color properties marked `[Gamma]`.
    pub gamma: std::collections::HashSet<String>,
    /// The `.shader` file.
    pub path: PathBuf,
    /// Whether this shader uses the Unity 6000.0 measured SubShader selection and pass-exclusion
    /// rules ([`SelectionRules`]). Unmeasured release families
    /// retain the earlier unmeasured behavior.
    pub measured_selection: bool,
}

impl ShaderLab {
    pub fn property(&self, name: &str) -> Option<&PropertyDefault> {
        self.properties
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }
}
