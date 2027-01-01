// Runtime shader compiler (`shaderc` / glslang + `naga`), included from `lib.rs` under `feature = "compile"`.

#[path = "compiler/mod.rs"]
mod compiler;

pub use compiler::SharedShaderCache;

mod live_includes;
pub use live_includes::LiveIncludes;

pub struct ShaderCompiler {
    settings: Settings,
    settings_fp: [u8; 16],
    compiler: shaderc::Compiler,
    /// Compiled variants keyed by 128-bit BLAKE3 hash of
    /// `(program.content_hash(), selected_keywords, linear, sorted_uav_formats)`.
    memory: HashMap<[u8; 16], Arc<Compiled>>,
    /// Discovered pass pragmas keyed by `(program.content_hash(), linear)`.
    pragmas: HashMap<([u8; 16], bool), Pragmas>,
    /// Preprocessed `#pragma` lines keyed by `program.content_hash()`.
    pragma_lines: HashMap<[u8; 16], (Vec<preprocess::Pragma>, precache::Deps)>,
    compute_pragmas: HashMap<compute::ComputeProgram, (compute::ComputePragmas, precache::Deps)>,
    compute_keywords: HashMap<compute::ComputeProgram, (Vec<keywords::Declared>, precache::Deps)>,
    compute_workgroup_sizes:
        HashMap<(compute::ComputeProgram, String, Vec<String>), ([u32; 3], precache::Deps)>,
    compute_memory: HashMap<
        (
            compute::ComputeProgram,
            String,
            Vec<String>,
            Vec<(String, String)>,
        ),
        Arc<compute::CompiledKernel>,
    >,
    file_hashes: precache::FileHashCache,
    live_includes: Option<LiveIncludes>,
    shared: SharedShaderCache,
    /// Number of HLSL preprocessing runs performed by this compiler instance.
    preprocess_runs: std::sync::atomic::AtomicUsize,
    /// The shader files and requirement names warned of ([`ShaderCompiler::pragmas`]): each
    /// once per file, however many of its passes and variants read them.
    warned: HashSet<(PathBuf, String)>,
    /// The cache directory is claimed for this process ([`unbound_source_identity::claim`]).
    claimed: bool,
}

impl ShaderCompiler {
    /// A compiler; its cache entries go to the directory of this compiler's format and
    /// identity below `settings.cache_dir` ([`unbound_source_identity::keyed_dir`]).
    pub fn new(settings: Settings) -> Result<ShaderCompiler> {
        Self::with_shared_cache(settings, SharedShaderCache::new())
    }

    /// Like [`Self::new`], sharing parsed `#include` files, discovered pragmas, stage SPIR-V
    /// binaries, and content-addressed compiled variants with other worker compilers via `shared`.
    pub fn with_shared_cache(
        mut settings: Settings,
        shared: SharedShaderCache,
    ) -> Result<ShaderCompiler> {
        let settings_fp = compiler::settings_fingerprint(&settings);
        settings.cache_dir = settings
            .cache_dir
            .map(|dir| unbound_source_identity::keyed_dir(&dir, FORMAT_VERSION, COMPILER));
        Ok(ShaderCompiler {
            settings,
            settings_fp,
            compiler: shaderc::Compiler::new().context("starting glslang (shaderc)")?,
            memory: HashMap::new(),
            pragmas: HashMap::new(),
            pragma_lines: HashMap::new(),
            compute_pragmas: HashMap::new(),
            compute_keywords: HashMap::new(),
            compute_workgroup_sizes: HashMap::new(),
            compute_memory: HashMap::new(),
            file_hashes: precache::FileHashCache::default(),
            live_includes: None,
            shared,
            preprocess_runs: std::sync::atomic::AtomicUsize::new(0),
            warned: HashSet::new(),
            claimed: false,
        })
    }

    /// Attach an owner's reverse include index before the first compile.
    pub fn with_live_includes(mut self, includes: LiveIncludes) -> Self {
        self.live_includes = Some(includes);
        self
    }

    fn cached_deps_valid(&mut self, file: &Path, deps: &precache::Deps) -> bool {
        let _recording = self.live_includes.as_ref().map(LiveIncludes::recording);
        if !self.file_hashes.deps_valid(deps) {
            return false;
        }
        if let Some(index) = &self.live_includes {
            index.record(file, deps);
        }
        true
    }

    /// Returns the shared cache backing this compiler.
    pub fn shared_cache(&self) -> &SharedShaderCache {
        &self.shared
    }

    /// Number of HLSL preprocessing runs performed by this compiler instance.
    pub fn preprocess_runs(&self) -> usize {
        self.preprocess_runs
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Number of `shaderc` (glslang) stage compilations performed on stage-cache misses.
    pub fn glslang_runs(&self) -> usize {
        self.shared.glslang_runs()
    }

    /// Number of `naga` fit passes performed on content-cache misses.
    pub fn fit_runs(&self) -> usize {
        self.shared.fit_runs()
    }

    /// Clears all in-memory compiled program, pragma, include, and file-hash caches so modified
    /// `.shader`, `.cginc`, `.hlsl`, or `.compute` files recompile cleanly on next use.
    pub fn clear_caches(&mut self) {
        self.memory.clear();
        self.pragmas.clear();
        self.pragma_lines.clear();
        self.compute_pragmas.clear();
        self.compute_keywords.clear();
        self.compute_workgroup_sizes.clear();
        self.compute_memory.clear();
        self.file_hashes.clear();
        self.shared.clear();
        self.warned.clear();
    }

    /// The directory of this compiler's cache entries, claimed for the process on first use
    /// (marked used and held, its stale siblings pruned: [`unbound_source_identity::claim`]).
    pub(crate) fn cache_dir(&mut self) -> Option<PathBuf> {
        let dir = self.settings.cache_dir.clone()?;
        if !self.claimed {
            self.claimed = true;
            if let Err(e) = unbound_source_identity::claim(&dir) {
                tracing::debug!("claiming the shader cache {}: {e}", dir.display());
            }
        }
        Some(dir)
    }
}

use compiler::{function_bodies, identifier_uses, is_ident_byte};

#[cfg(test)]
use compiler::{
    FRAMEBUFFER_FETCH_AVAILABLE, MESH_INSTANCE_MACROS, constructor_statements,
    drop_duplicate_overloads, drop_empty_declarations, flat_bool_varyings, fxc_compatible,
    half_literals, join_relative_checked, left_out_warning, needs_shaderc_preprocess,
    plain_returns, rename_type_semantics, rename_varying_target_semantics,
    strip_uniform_const_with_tokens, uav_registers, writable_globals,
};

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
