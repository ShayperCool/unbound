//! A reader for the parts of ShaderLab the renderer needs: a shader's name, its properties'
//! defaults, `Fallback`, and the passes of the SubShader the built-in render pipeline runs: each
//! one's render states (Blend, BlendOp, ZWrite, ZTest, Cull, ColorMask, Offset, Stencil, Tags),
//! its program (CG/HLSL, a surface shader's, or the fixed-function commands). State values may be
//! literals or `[_Property]` references, resolved per material.

pub use crate::fixed::{ColorValue, FixedFogMode, FixedFunction, LightingMaterial, TextureStage};

mod index;
mod lexer;
mod parser;
mod selection;
mod surface;
mod syntax;
mod types;

pub use index::{
    GENERATED_SHADERS, ShaderIndex, content_key, generated_base, generated_shaders_in,
    is_generated_shaders_of,
};
pub(crate) use lexer::{for_each_pragma_line, strip_shaderlab_for_bundle};
pub use selection::{Selection, pass_dropped_by_excluded_siblings, runs_under};
pub use types::{
    FixedStates, LightMode, MAX_TARGETS, PassInfo, PassProgram, ProgramStage, PropertyDefault,
    SelectionRules, ShaderLab, States, Stencil, SubShader, Substitution, Value,
};

#[cfg(test)]
use index::{first_substitution_warning, shader_name};
#[cfg(test)]
use std::path::{Path, PathBuf};

#[cfg(test)]
#[path = "shaderlab_tests.rs"]
mod tests;
