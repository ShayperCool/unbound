//! Runtime shader compiler internals (`shaderc` / glslang + `naga`), wired from `compiler.rs`.

mod diagnostics;
mod fxc_decls;
mod fxc_globals;
mod fxc_semantics;
mod glslang;
mod graphics;
mod pragmas;
mod preprocess;
mod shared_cache;

#[cfg(test)]
mod tests;

pub(crate) use fxc_decls::is_ident_byte;
pub(crate) use fxc_globals::{function_bodies, identifier_uses};
pub use shared_cache::SharedShaderCache;
pub(crate) use shared_cache::{StageSpvKey, settings_fingerprint};

#[cfg(test)]
pub(crate) use fxc_decls::{
    drop_duplicate_overloads, drop_empty_declarations, fxc_compatible, half_literals,
    plain_returns, strip_uniform_const_with_tokens,
};
#[cfg(test)]
pub(crate) use fxc_globals::{constructor_statements, writable_globals};
#[cfg(test)]
pub(crate) use fxc_semantics::{
    flat_bool_varyings, rename_type_semantics, rename_varying_target_semantics,
};
#[cfg(test)]
pub(crate) use glslang::{needs_shaderc_preprocess, uav_registers};
#[cfg(test)]
pub(crate) use pragmas::left_out_warning;
#[cfg(test)]
pub(crate) use preprocess::{
    FRAMEBUFFER_FETCH_AVAILABLE, MESH_INSTANCE_MACROS, join_relative_checked,
};
