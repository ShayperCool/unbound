use crate::{
    Path, Pragmas, Program, Result, ShaderCompiler, keywords, precache, preprocess, surface,
    targets,
};

/// The warning for a requirement name Unity does not know ([`targets::Requirements::unknown`]),
/// naming the shader file it was read from.
pub(crate) fn left_out_warning(file: &Path, what: &str) -> String {
    format!("{}: {what}: left out", file.display())
}

impl ShaderCompiler {
    /// The program's pragmas (keyword sets, entry points), read once. A surface shader's are
    /// those of its generated pass.
    pub fn pragmas(&mut self, program: &Program, linear: bool) -> Result<Pragmas> {
        let prog_hash = program.content_hash();
        self.ensure_pragmas(program, prog_hash, linear)?;
        Ok(self.pragmas[&(prog_hash, linear)].clone())
    }

    pub(super) fn ensure_pragmas(
        &mut self,
        program: &Program,
        prog_hash: [u8; 16],
        linear: bool,
    ) -> Result<()> {
        let key = (prog_hash, linear);
        if self.pragmas.contains_key(&key) {
            return Ok(());
        }
        if let Some(index) = &self.live_includes {
            index.program(&program.file, prog_hash);
        }
        if let Some(shared_pragmas) = self.shared.get_pragmas(self.settings_fp, prog_hash, linear) {
            self.warn_left_out(&program.file, &shared_pragmas.requirements.unknown);
            self.pragmas.insert(key, shared_pragmas);
            return Ok(());
        }
        let pre_path = self.cache_dir().map(|dir| {
            let pre_key = precache::pragmas_key(&self.settings, program, linear);
            dir.join(format!("p-{pre_key}.json"))
        });
        if let Some(path) = &pre_path
            && let Some(cached) = precache::read_json::<precache::CachedPragmas>(path)
            && self.cached_deps_valid(&program.file, &cached.deps)
        {
            self.warn_left_out(&program.file, &cached.pragmas.requirements.unknown);
            self.shared
                .insert_pragmas(self.settings_fp, prog_hash, linear, cached.pragmas.clone());
            self.pragmas.insert(key, cached.pragmas);
            return Ok(());
        }
        let mut deps = precache::DepRecorder::default();
        let discovered = self.discover_tracked(program, linear, Some(&mut deps))?;
        let pragmas =
            self.finish_pragmas_tracked(key, program, linear, &discovered, Some(&mut deps))?;
        if let Some(path) = &pre_path {
            precache::write_json(
                path,
                &precache::CachedPragmas {
                    deps: deps.into_deps(),
                    pragmas,
                },
            );
        }
        Ok(())
    }

    pub(super) fn finish_pragmas(
        &mut self,
        key: ([u8; 16], bool),
        program: &Program,
        linear: bool,
        discovered: &[preprocess::Pragma],
    ) -> Result<Pragmas> {
        self.finish_pragmas_tracked(key, program, linear, discovered, None)
    }

    fn finish_pragmas_tracked(
        &mut self,
        key: ([u8; 16], bool),
        program: &Program,
        linear: bool,
        discovered: &[preprocess::Pragma],
        mut deps: Option<&mut precache::DepRecorder>,
    ) -> Result<Pragmas> {
        let mut pragmas = Pragmas::read(discovered);
        if let Some(words) = pragmas.surface.take() {
            let pass = surface::Surface::parse(&words)?.program(program, None);
            pragmas = Pragmas::read(&self.discover_tracked(&pass, linear, deps.as_deref_mut())?);
            pragmas.surface = Some(words);
        }
        self.warn_left_out(&program.file, &pragmas.requirements.unknown);
        self.shared
            .insert_pragmas(self.settings_fp, key.0, key.1, pragmas.clone());
        self.pragmas.insert(key, pragmas.clone());
        Ok(pragmas)
    }

    /// Warns of the requirement names Unity does not know that `file` has not been warned of
    /// yet; returns how many it warned of.
    pub(crate) fn warn_left_out(&mut self, file: &Path, unknown: &[String]) -> usize {
        let mut warned = 0;
        for what in unknown {
            if self.warned.insert((file.to_path_buf(), what.clone())) {
                tracing::warn!("{}", left_out_warning(file, what));
                warned += 1;
            }
        }
        warned
    }

    /// A program's `#pragma` lines after preprocessing (active branches, `#include_with_pragmas`
    /// files), for its keyword declarations ([`keywords`]). Cached in memory and, when
    /// `settings.cache_dir` is set, on disk with full `#include` dependency validation; a missing
    /// include or preprocessing error is never cached.
    pub fn pragma_lines(&mut self, program: &Program) -> Result<Vec<preprocess::Pragma>> {
        self.pragma_lines_with_deps(program).map(|(p, _)| p)
    }

    /// Like [`ShaderCompiler::pragma_lines`], also returning the resolved `#include` dependency
    /// closure and absent higher-priority candidates for callers that build higher-level caches.
    pub fn pragma_lines_with_deps(
        &mut self,
        program: &Program,
    ) -> Result<(Vec<preprocess::Pragma>, precache::Deps)> {
        let prog_hash = program.content_hash();
        if let Some(hit) = self.pragma_lines.get(&prog_hash) {
            return Ok(hit.clone());
        }
        let pre_path = self.cache_dir().map(|dir| {
            let pre_key = precache::pragma_lines_key(&self.settings, program);
            dir.join(format!("pl-{pre_key}.json"))
        });
        if let Some(path) = &pre_path
            && let Some(cached) = precache::read_json::<precache::CachedPragmaLines>(path)
            && self.cached_deps_valid(&program.file, &cached.deps)
        {
            let entry = (cached.pragmas, cached.deps);
            self.pragma_lines.insert(prog_hash, entry.clone());
            return Ok(entry);
        }
        let mut deps = precache::DepRecorder::default();
        let pragmas = self.discover_tracked(program, true, Some(&mut deps))?;
        let deps = deps.into_deps();
        if let Some(path) = &pre_path {
            precache::write_json(
                path,
                &precache::CachedPragmaLines {
                    deps: deps.clone(),
                    pragmas: pragmas.clone(),
                },
            );
        }
        let entry = (pragmas, deps);
        self.pragma_lines.insert(prog_hash, entry.clone());
        Ok(entry)
    }

    /// Whether a surface shader's lighting model supports Deferred shading (built-in lighting
    /// models or a `Lighting<Model>_Deferred` function in the preprocessed program), along with
    /// the include dependencies read to decide it.
    pub fn surface_has_deferred_lighting_with_deps(
        &self,
        program: &Program,
        model: &str,
    ) -> Result<(bool, precache::Deps)> {
        if keywords::is_builtin_deferred_lighting_model(model) {
            return Ok((true, precache::Deps::default()));
        }
        let mut deps = precache::DepRecorder::default();
        let variant = targets::Requirements::default().variant(&[], self.settings.device);
        let defines = self.defines(program, &[], &[], &variant, true, "SHADER_STAGE_VERTEX");
        let out = self.preprocess_with_options_tracked(
            program,
            &defines,
            &[],
            true,
            false,
            false,
            Some(&mut deps),
        )?;
        let found = keywords::source_has_deferred_lighting(&out.text, model);
        Ok((found, deps.into_deps()))
    }

    /// A program's active `#pragma` lines under its own `#pragma target`: read with the default
    /// target, then again with the target they name. An `#error` in code that tests
    /// `SHADER_TARGET` before the pragma (URP's FSR include under `#pragma target 4.5`) does
    /// not stop the reading; compiling the variant still fails on an active one.
    fn discover_tracked(
        &self,
        program: &Program,
        linear: bool,
        deps: Option<&mut precache::DepRecorder>,
    ) -> Result<Vec<preprocess::Pragma>> {
        self.discover_output_tracked(program, linear, deps)
            .map(|out| out.pragmas)
    }

    pub(super) fn discover_output(
        &self,
        program: &Program,
        linear: bool,
    ) -> Result<preprocess::Output> {
        self.discover_output_tracked(program, linear, None)
    }

    fn discover_output_tracked(
        &self,
        program: &Program,
        linear: bool,
        mut deps: Option<&mut precache::DepRecorder>,
    ) -> Result<preprocess::Output> {
        let mut read = |requirements: &targets::Requirements| {
            let variant = requirements.variant(&[], self.settings.device);
            let defines = self.defines(program, &[], &[], &variant, linear, "SHADER_STAGE_VERTEX");
            self.preprocess_with_options_tracked(
                program,
                &defines,
                &[],
                true,
                false,
                true,
                deps.as_deref_mut(),
            )
        };
        let unread = targets::Requirements::default();
        let out = read(&unread)?;
        let requirements = Pragmas::read(&out.pragmas).requirements;
        if requirements.variant(&[], self.settings.device)
            == unread.variant(&[], self.settings.device)
        {
            return Ok(out);
        }
        read(&requirements)
    }
}
