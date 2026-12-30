//! Recursive-descent ShaderLab parser (Shader, Properties, Category, SubShader, Pass, states).

use crate::fixed::{ColorValue, LightingMaterial, TextureStage};
use std::{collections::HashMap, path::Path};

use super::lexer::{
    BLOCK_WORD, Block, Token, canonical_tag, command, stencil_setting, strip_blocks, tokenize_text,
};
use super::selection::{PassDropRule, pass_drop_rule};
use super::surface::{
    surface_add_states, surface_deferred_states, surface_meta_states,
    surface_motion_vectors_states, surface_pragma_words, surface_shadow_states, surface_states,
};
use super::types::{
    MAX_TARGETS, PassInfo, PassProgram, PropertyDefault, SelectionRules, ShaderLab, States,
    Stencil, SubShader, Value,
};

impl ShaderLab {
    pub fn parse(source: &str) -> Option<ShaderLab> {
        Self::parse_file(source, Path::new(""))
    }

    /// Parses the shader in `path` (whose programs' includes resolve from its directory) for the
    /// run's graphics device.
    pub fn parse_file(source: &str, path: &Path) -> Option<ShaderLab> {
        Self::parse_file_for(
            source,
            path,
            unbound_graphics::current_device().pragma_renderer(),
        )
    }

    /// [`ShaderLab::parse_file`] for the device whose renderer pragma name is `renderer`.
    pub fn parse_file_for(source: &str, path: &Path, renderer: &str) -> Option<ShaderLab> {
        Self::parse_file_for_rules(source, path, renderer, Some(SelectionRules::Unity6000_0))
    }

    /// [`ShaderLab::parse_file_for`] gated by `rules` ([`SelectionRules`]):
    /// measured families apply the 6000.0 pass-exclusion and negative-LOD rules; `None` keeps the
    /// prior unmeasured behavior.
    pub fn parse_file_for_rules(
        source: &str,
        path: &Path,
        renderer: &str,
        rules: Option<SelectionRules>,
    ) -> Option<ShaderLab> {
        let measured_selection = rules.is_some();
        let (text, blocks) = strip_blocks(source);
        let tokens = tokenize_text(&text);
        let mut p = Parser {
            t: &tokens,
            i: 0,
            blocks: &blocks,
            includes: Vec::new(),
            path,
            renderer,
            measured_selection,
        };
        // `Shader "Name" {` (case-insensitive, as Unity's ShaderLab reads keywords)
        loop {
            match p.next()? {
                Token::Word(w) if w.eq_ignore_ascii_case("Shader") => break,
                _ => continue,
            }
        }
        let Token::Str(name) = p.next()? else {
            return None;
        };
        if p.next()? != Token::Open {
            return None;
        }
        let mut shader = ShaderLab {
            name,
            path: path.to_path_buf(),
            measured_selection,
            ..Default::default()
        };
        p.body(&mut shader, &States::default());
        Some(shader)
    }
}

struct Parser<'a> {
    t: &'a [Token],
    i: usize,
    blocks: &'a [Block],
    /// Include blocks in scope (the shader's, then the SubShader's).
    includes: Vec<usize>,
    path: &'a Path,
    /// The device's name in the programs' renderer pragmas.
    renderer: &'a str,
    /// Whether the Unity 6000.0 measured SubShader pass-exclusion rules apply.
    measured_selection: bool,
}

impl Parser<'_> {
    /// The program block a placeholder word stands for.
    fn block(&self, word: &str) -> Option<usize> {
        word.strip_prefix(BLOCK_WORD)?
            .parse()
            .ok()
            .filter(|&i| i < self.blocks.len())
    }

    /// A pass's program: the include blocks in scope, then the program block.
    fn program(&self, index: usize) -> Option<PassProgram> {
        let block = &self.blocks[index];
        if block.glsl || block.include {
            return None;
        }
        let mut code = String::new();
        let mut include_lines = 0u32;
        for &i in &self.includes {
            if self.blocks[i].cg == block.cg {
                code.push_str(&self.blocks[i].code);
                include_lines =
                    include_lines.saturating_add(self.blocks[i].code.lines().count() as u32);
            }
        }
        code.push_str(&block.code);
        Some(PassProgram {
            code,
            cg: block.cg,
            file: self.path.to_path_buf(),
            surface: false,
            start_line: block.start_line,
            include_lines,
        })
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.t.get(self.i).cloned();
        self.i += 1;
        t
    }

    fn peek(&self) -> Option<&Token> {
        self.t.get(self.i)
    }

    /// Skips a `{ ... }` block whose `{` is next.
    fn skip_block(&mut self) {
        if self.peek() != Some(&Token::Open) {
            return;
        }
        let mut depth = 0;
        while let Some(t) = self.next() {
            match t {
                Token::Open => depth += 1,
                Token::Close => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    fn value(&mut self) -> Option<Value> {
        match self.peek()? {
            Token::Word(w) => {
                let v = Value::Word(w.clone());
                self.i += 1;
                Some(v)
            }
            Token::Num(n) => {
                let v = Value::Num(*n);
                self.i += 1;
                Some(v)
            }
            Token::Prop(p) => {
                let v = Value::Prop(p.clone());
                self.i += 1;
                Some(v)
            }
            _ => None,
        }
    }

    /// A fixed-function color: `(r, g, b, a)`, `[_Prop]` or a number.
    fn color_value(&mut self) -> Option<ColorValue> {
        match self.peek()? {
            Token::Prop(p) => {
                let v = ColorValue::Property(p.clone());
                self.i += 1;
                Some(v)
            }
            Token::Num(n) => {
                let v = ColorValue::Literal([*n; 4]);
                self.i += 1;
                Some(v)
            }
            Token::LParen => {
                self.i += 1;
                let mut v = [0.0f32, 0.0, 0.0, 1.0];
                let mut k = 0;
                while let Some(t) = self.next() {
                    match t {
                        Token::RParen => break,
                        Token::Num(n) if k < 4 => {
                            v[k] = n;
                            k += 1;
                        }
                        _ => {}
                    }
                }
                Some(ColorValue::Literal(v))
            }
            _ => None,
        }
    }

    /// Collects direct-child `CGINCLUDE`/`HLSLINCLUDE` block indices of the current `{ ... }`
    /// scope (starting right after its opening `{`), preserving declaration order.
    ///
    /// Unity ShaderLab hoists `Shader`-, `Category`-, `SubShader`-, and `Pass`-level include
    /// blocks into every matching `CGPROGRAM`/`HLSLPROGRAM` in their scope regardless of whether
    /// the include block appears before or after the `SubShader`, `Pass`, or program block.
    fn collect_scope_includes(&self) -> Vec<usize> {
        let mut found = Vec::new();
        let mut depth = 0usize;
        for token in &self.t[self.i..] {
            match token {
                Token::Open => depth += 1,
                Token::Close => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                Token::Word(w) if depth == 0 => {
                    if let Some(b) = self.block(w)
                        && self.blocks[b].include
                    {
                        found.push(b);
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// The shader's (or a Category's) body up to its closing brace.
    fn body(&mut self, shader: &mut ShaderLab, outer: &States) {
        let mut states = outer.clone();
        let scope = self.includes.len();
        let hoisted = self.collect_scope_includes();
        self.includes.extend(hoisted);
        while let Some(t) = self.next() {
            match t {
                Token::Close => break,
                Token::Open => {
                    self.i -= 1;
                    self.skip_block();
                }
                Token::Word(w) if self.block(&w).is_some_and(|b| self.blocks[b].include) => {
                    // Already hoisted into `self.includes` for this scope.
                }
                Token::Word(w) => match command(&w) {
                    "Properties" => self.properties(shader),
                    "SubShader" => {
                        let sub = self.subshader(&states);
                        shader.subshaders.push(sub);
                        shader.select("");
                    }
                    "Category" => {
                        if self.peek() == Some(&Token::Open) {
                            self.i += 1;
                            self.body(shader, &states);
                        }
                    }
                    "Fallback" => match self.next() {
                        Some(Token::Str(name)) => shader.fallback = Some(name),
                        // `Fallback Off`
                        _ => shader.fallback = None,
                    },
                    // `Dependency "AddPassShader" = "Hidden/..."`
                    "Dependency" => {
                        if let Some(Token::Str(key)) = self.next() {
                            if self.peek() == Some(&Token::Eq) {
                                self.i += 1;
                            }
                            if let Some(Token::Str(value)) = self.next() {
                                shader.dependencies.push((key, value));
                            }
                        }
                    }
                    other => {
                        self.state(other, &mut states);
                    }
                },
                _ => {}
            }
        }
        self.includes.truncate(scope);
    }

    fn properties(&mut self, shader: &mut ShaderLab) {
        if self.next() != Some(Token::Open) {
            return;
        }
        let mut gamma = false;
        let mut hdr = false;
        loop {
            let Some(t) = self.next() else { return };
            match t {
                Token::Close => return,
                // Attributes: `[HideInInspector]`, `[Toggle(X)]` (tokenized as one Prop).
                Token::Prop(attribute) => {
                    gamma |= attribute.eq_ignore_ascii_case("gamma");
                    hdr |= attribute.eq_ignore_ascii_case("hdr");
                    continue;
                }
                Token::Word(name) => {
                    // `(` "Display" `,` Type [`(` a `,` b `)`] `)` `=` default
                    if self.peek() != Some(&Token::LParen) {
                        continue;
                    }
                    self.i += 1;
                    let mut depth = 1;
                    let mut kind = String::new();
                    let mut after_comma = false;
                    while let Some(t) = self.next() {
                        match t {
                            Token::LParen => depth += 1,
                            Token::RParen => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            Token::Comma if depth == 1 => after_comma = true,
                            Token::Word(w) if after_comma && kind.is_empty() => kind = w,
                            _ => {}
                        }
                    }
                    let is_gamma = std::mem::take(&mut gamma);
                    let is_hdr = std::mem::take(&mut hdr);
                    if self.peek() != Some(&Token::Eq) {
                        continue;
                    }
                    self.i += 1;
                    let kind = kind.to_ascii_lowercase();
                    if (kind == "color" && !is_hdr) || is_gamma {
                        shader.colors.insert(name.clone());
                    }
                    if is_gamma {
                        shader.gamma.insert(name.clone());
                    }
                    let default = match self.peek() {
                        Some(Token::Num(n)) => {
                            let n = *n;
                            self.i += 1;
                            Some(PropertyDefault::Float(n))
                        }
                        Some(Token::LParen) => {
                            self.i += 1;
                            let mut v = [0.0f32; 4];
                            let mut k = 0;
                            while let Some(t) = self.next() {
                                match t {
                                    Token::RParen => break,
                                    Token::Num(n) if k < 4 => {
                                        v[k] = n;
                                        k += 1;
                                    }
                                    _ => {}
                                }
                            }
                            Some(PropertyDefault::Vector(v))
                        }
                        Some(Token::Str(s)) => {
                            let s = s.clone();
                            self.i += 1;
                            if self.peek() == Some(&Token::Open) {
                                self.skip_block();
                            }
                            Some(PropertyDefault::Texture(s))
                        }
                        _ => None,
                    };
                    if let Some(mut d) = default {
                        if (kind == "color" || kind == "vector")
                            && let PropertyDefault::Float(f) = d
                        {
                            d = PropertyDefault::Vector([f, f, f, f]);
                        }
                        shader.properties.push((name, d));
                    }
                }
                _ => {}
            }
        }
    }

    fn subshader(&mut self, outer: &States) -> SubShader {
        let mut sub = SubShader {
            tags: HashMap::new(),
            passes: Vec::new(),
            lod: 0,
            dropped: Vec::new(),
            declared: Vec::new(),
            unsupported: false,
            unsupported_stages: Vec::new(),
        };
        if self.next() != Some(Token::Open) {
            return sub;
        }
        let mut states = outer.clone();
        let scope = self.includes.len();
        let hoisted = self.collect_scope_includes();
        self.includes.extend(hoisted);
        let mut passes: Vec<PassInfo> = Vec::new();
        let mut invalid_subshader = false;
        while let Some(t) = self.next() {
            match t {
                Token::Close => break,
                Token::Open => {
                    self.i -= 1;
                    self.skip_block();
                }
                Token::Word(w) if self.block(&w).is_some() => {
                    let b = self.block(&w).unwrap();
                    if self.blocks[b].include {
                        // Already hoisted into `self.includes` for this SubShader scope.
                    } else if let Some(mut program) = self.program(b) {
                        if let Some(surface_words) = surface_pragma_words(&program.code) {
                            let model = surface_words.get(1).map(String::as_str).unwrap_or("");
                            let deferred_lighting =
                                crate::keywords::source_has_deferred_lighting(&program.code, model);
                            let options: Vec<String> = surface_words.into_iter().skip(2).collect();
                            // Preserve generated passes in their public index space, including
                            // passes that this renderer cannot execute yet.
                            program.surface = true;
                            for generated in crate::keywords::surface_passes_for_model(
                                &options,
                                deferred_lighting,
                            ) {
                                let mut pass_states = match generated.light_mode {
                                    "ForwardBase" => surface_states(&program.code),
                                    "ForwardAdd" => {
                                        surface_add_states(&program.code).unwrap_or_default()
                                    }
                                    "Deferred" => surface_deferred_states(),
                                    "ShadowCaster" => surface_shadow_states(),
                                    "Meta" => surface_meta_states(),
                                    "MotionVectors" => surface_motion_vectors_states(),
                                    _ => States::default(),
                                };
                                pass_states
                                    .tags
                                    .insert("LightMode".into(), generated.light_mode.into());
                                let own_tags = pass_states.tags.clone();
                                let merged = states.overlay(&pass_states);
                                passes.push(PassInfo {
                                    name: generated.name.into(),
                                    states: merged,
                                    own_tags,
                                    program: Some(program.clone()),
                                    ..Default::default()
                                });
                            }
                        } else {
                            // A SubShader-level CGPROGRAM/HLSLPROGRAM without `#pragma surface`
                            // is rejected by Unity 6000.0.71f1: mark the SubShader unsupported
                            // rather than synthesizing surface passes.
                            invalid_subshader = true;
                        }
                    }
                }
                Token::Word(w) => match command(&w) {
                    "LOD" => {
                        if let Some(Token::Num(n)) = self.peek() {
                            sub.lod = n.max(0.0) as u32;
                            self.i += 1;
                        }
                    }
                    "Pass" => {
                        let mut pass = self.pass();
                        pass.own_tags = pass.states.tags.clone();
                        pass.states = states.overlay(&pass.states);
                        passes.push(pass);
                    }
                    "UsePass" => {
                        if let Some(Token::Str(target)) = self.peek() {
                            let target = target.clone();
                            self.i += 1;
                            passes.push(PassInfo {
                                use_pass: Some(target),
                                ..Default::default()
                            });
                        }
                    }
                    "GrabPass" => {
                        let start = self.i;
                        self.skip_block();
                        // The texture: a string of the block's own (not a `Name` or a tag).
                        let mut depth = 0;
                        let mut name = None;
                        let block = &self.t[start..self.i];
                        for (k, t) in block.iter().enumerate() {
                            match t {
                                Token::Open => depth += 1,
                                Token::Close => depth -= 1,
                                Token::Str(s)
                                    if depth == 1
                                        && !matches!(block.get(k.wrapping_sub(1)),
                                            Some(Token::Word(w)) if w.eq_ignore_ascii_case("Name")) =>
                                {
                                    name = Some(s.clone());
                                }
                                _ => {}
                            }
                        }
                        passes.push(PassInfo {
                            grab: Some(name.unwrap_or_default()),
                            states: states.clone(),
                            ..Default::default()
                        });
                    }
                    other => self.state(other, &mut states),
                },
                _ => {}
            }
        }
        self.includes.truncate(scope);
        // SubShader-level render states apply in declaration order to passes that follow them;
        // each pass already inherited the state active where it was declared.
        sub.tags = states.tags.clone();
        sub.declared = passes;
        if !self.measured_selection {
            (sub.passes, sub.dropped) = sub
                .declared
                .iter()
                .cloned()
                .partition(|pass| pass.runs_on(self.renderer));
            sub.unsupported = !sub.declared.is_empty() && sub.passes.is_empty();
        } else {
            let mut kept = Vec::new();
            let mut dropped = Vec::new();
            let mut reject_all = false;
            let mut dropped_modes: u16 = 0;
            let mut dropped_paths: u8 = 0;
            for pass in sub.declared.iter().cloned() {
                if pass.runs_on(self.renderer) {
                    kept.push(pass);
                } else {
                    match pass_drop_rule(&pass) {
                        PassDropRule::RejectSubShader => reject_all = true,
                        PassDropRule::DropModeAndPath { mode, path } => {
                            dropped_modes |= mode;
                            dropped_paths |= path;
                        }
                        PassDropRule::DropPassOnly => {}
                    }
                    dropped.push(pass);
                }
            }
            if reject_all {
                dropped.extend(kept.drain(..));
            } else if dropped_modes != 0 || dropped_paths != 0 {
                let mut still_kept = Vec::with_capacity(kept.len());
                for pass in kept {
                    let drop_sibling = match pass_drop_rule(&pass) {
                        PassDropRule::DropModeAndPath { mode, path } => {
                            (mode & dropped_modes) != 0 || (path & dropped_paths) != 0
                        }
                        _ => false,
                    };
                    if drop_sibling {
                        dropped.push(pass);
                    } else {
                        still_kept.push(pass);
                    }
                }
                kept = still_kept;
            }
            if kept.len() == 1 && kept[0].grab.is_some() {
                dropped.extend(kept.drain(..));
            }
            sub.passes = kept;
            sub.dropped = dropped;
            sub.unsupported = !sub.declared.is_empty() && sub.passes.is_empty();
        }
        if invalid_subshader {
            sub.passes.clear();
            sub.unsupported = true;
        }
        for stage in sub
            .passes
            .iter()
            .flat_map(|pass| pass.unsupported_stages_for(self.renderer))
        {
            if !sub.unsupported_stages.contains(&stage) {
                sub.unsupported_stages.push(stage);
            }
        }
        sub
    }

    fn pass(&mut self) -> PassInfo {
        let mut pass = PassInfo::default();
        if self.next() != Some(Token::Open) {
            return pass;
        }
        let scope = self.includes.len();
        let hoisted = self.collect_scope_includes();
        self.includes.extend(hoisted);
        while let Some(t) = self.next() {
            match t {
                Token::Close => break,
                Token::Open => {
                    self.i -= 1;
                    self.skip_block();
                }
                Token::Word(w) if w.eq_ignore_ascii_case("Name") => {
                    if let Some(Token::Str(n)) = self.peek() {
                        pass.name = n.clone();
                        self.i += 1;
                    }
                }
                Token::Word(w) if self.block(&w).is_some() => {
                    let b = self.block(&w).unwrap();
                    if self.blocks[b].include {
                        // Already hoisted into `self.includes` for this Pass scope.
                    } else if self.blocks[b].glsl {
                        pass.glsl = true;
                    } else {
                        pass.program = self.program(b);
                    }
                }
                Token::Word(w) => self.state(&w, &mut pass.states),
                _ => {}
            }
        }
        self.includes.truncate(scope);
        pass
    }

    /// One render state command, its keyword already read. Unknown commands are skipped: their
    /// arguments are words or numbers the caller's loop passes over, and their blocks are skipped.
    fn state(&mut self, keyword: &str, states: &mut States) {
        let keyword = command(keyword);
        let on = |v: Option<Value>| match v {
            Some(Value::Word(w)) => w.eq_ignore_ascii_case("on"),
            Some(Value::Num(n)) => n != 0.0,
            _ => false,
        };
        match keyword {
            "Tags" => {
                if self.next() != Some(Token::Open) {
                    return;
                }
                while let Some(t) = self.next() {
                    match t {
                        Token::Close => break,
                        Token::Str(k) if self.peek() == Some(&Token::Eq) => {
                            self.i += 1;
                            if let Some(Token::Str(v)) = self.next() {
                                states.tags.insert(canonical_tag(k), v);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "Blend" => {
                // An optional render target index comes first: `Blend 1 One Zero`.
                let mut target = None;
                if let Some(&Token::Num(n)) = self.peek()
                    && matches!(
                        self.t.get(self.i + 1),
                        Some(Token::Word(_) | Token::Prop(_))
                    )
                {
                    target = Some(n as usize);
                    self.i += 1;
                }
                let mut values = Vec::new();
                if let Some(first) = self.value() {
                    let off = matches!(&first, Value::Word(w) if w.eq_ignore_ascii_case("off"));
                    values.push(first);
                    if !off {
                        values.extend(self.value());
                        if self.peek() == Some(&Token::Comma) {
                            self.i += 1;
                            values.extend(self.value());
                            values.extend(self.value());
                        }
                    }
                }
                match target {
                    Some(t) if t < MAX_TARGETS => states.target_blends[t] = Some(values),
                    Some(_) => {}
                    None => states.blend = Some(values),
                }
            }
            "BlendOp" => {
                let mut values = Vec::new();
                if let Some(v) = self.value() {
                    values.push(v);
                }
                if self.peek() == Some(&Token::Comma) {
                    self.i += 1;
                    if let Some(v) = self.value() {
                        values.push(v);
                    }
                }
                states.blend_op = Some(values);
            }
            "ZWrite" => states.zwrite = self.value(),
            "AlphaToMask" => states.alpha_to_mask = self.value(),
            "ZClip" => states.zclip = self.value(),
            "Conservative" => states.conservative = self.value(),
            "ZTest" => states.ztest = self.value(),
            "Cull" => states.cull = self.value(),
            "Offset" => {
                let factor = self.value();
                if self.peek() == Some(&Token::Comma) {
                    self.i += 1;
                }
                let units = self.value();
                if let (Some(f), Some(u)) = (factor, units) {
                    states.offset = Some([f, u]);
                }
            }
            "ColorMask" => {
                let mask = self.value();
                // An optional render target index follows: `ColorMask 0 1`, `ColorMask RGB 2`.
                let mut target = None;
                if let Some(&Token::Num(n)) = self.peek() {
                    target = Some(n as usize);
                    self.i += 1;
                }
                match target {
                    Some(t) if t < MAX_TARGETS => states.target_color_masks[t] = mask,
                    Some(_) => {}
                    None => states.color_mask = mask,
                }
            }
            "Stencil" => {
                if self.next() != Some(Token::Open) {
                    return;
                }
                let mut s = Stencil::default();
                while let Some(t) = self.next() {
                    match t {
                        Token::Close => break,
                        Token::Word(w) => {
                            let v = self.value();
                            match stencil_setting(&w) {
                                "Ref" => s.reference = v,
                                "Comp" => s.comp = v,
                                "Pass" => s.pass = v,
                                "Fail" => s.fail = v,
                                "ZFail" => s.zfail = v,
                                "CompFront" => s.front[0] = v,
                                "PassFront" => s.front[1] = v,
                                "FailFront" => s.front[2] = v,
                                "ZFailFront" => s.front[3] = v,
                                "CompBack" => s.back[0] = v,
                                "PassBack" => s.back[1] = v,
                                "FailBack" => s.back[2] = v,
                                "ZFailBack" => s.back[3] = v,
                                "ReadMask" => s.read_mask = v,
                                "WriteMask" => s.write_mask = v,
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                states.stencil = Some(s);
            }
            // Fixed function.
            "Lighting" => states.fixed.lighting = Some(on(self.value())),
            "SeparateSpecular" => states.fixed.separate_specular = Some(on(self.value())),
            "ColorMaterial" => {
                if let Some(Value::Word(w)) = self.value() {
                    states.fixed.color_material = Some(w);
                }
            }
            "Color" => states.fixed.color = self.color_value(),
            "AlphaTest" => match self.value() {
                Some(Value::Word(w)) if w.eq_ignore_ascii_case("off") => {
                    states.fixed.alpha_test = Some(None)
                }
                Some(Value::Word(comparison)) => {
                    let reference = self.color_value().unwrap_or(ColorValue::Literal([0.0; 4]));
                    states.fixed.alpha_test = Some(Some((comparison, reference)));
                }
                _ => {}
            },
            "Material" => {
                if self.next() != Some(Token::Open) {
                    return;
                }
                let mut m = LightingMaterial::default();
                while let Some(t) = self.next() {
                    match t {
                        Token::Close => break,
                        Token::Word(w) => {
                            let v = self.color_value();
                            if w.eq_ignore_ascii_case("Diffuse") {
                                m.diffuse = v;
                            } else if w.eq_ignore_ascii_case("Ambient") {
                                m.ambient = v;
                            } else if w.eq_ignore_ascii_case("Specular") {
                                m.specular = v;
                            } else if w.eq_ignore_ascii_case("Emission") {
                                m.emission = v;
                            } else if w.eq_ignore_ascii_case("Shininess") {
                                m.shininess = v;
                            }
                        }
                        _ => {}
                    }
                }
                states.fixed.material = Some(m);
            }
            "BindChannels" => {
                if self.next() != Some(Token::Open) {
                    return;
                }
                let mut bindings = Vec::new();
                while let Some(t) = self.next() {
                    match t {
                        Token::Close => break,
                        Token::Word(w) if w.eq_ignore_ascii_case("Bind") => {
                            if let Some(Token::Str(source)) = self.next() {
                                if self.peek() == Some(&Token::Comma) {
                                    self.i += 1;
                                }
                                if let Some(Token::Word(target)) = self.next() {
                                    bindings.push((source, target));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                states.fixed.bindings = Some(bindings);
            }
            "SetTexture" => {
                let Some(Token::Prop(texture)) = self.next() else {
                    self.skip_block();
                    return;
                };
                if self.next() != Some(Token::Open) {
                    return;
                }
                let mut stage = TextureStage {
                    texture,
                    combine: String::new(),
                    constant: None,
                };
                let mut in_combine = false;
                while let Some(t) = self.next() {
                    match t {
                        Token::Close => break,
                        Token::Word(w) if w.eq_ignore_ascii_case("combine") => in_combine = true,
                        Token::Word(w) if w.eq_ignore_ascii_case("constantColor") => {
                            in_combine = false;
                            stage.constant = self.color_value();
                        }
                        Token::Word(w) if w.eq_ignore_ascii_case("matrix") => {
                            in_combine = false;
                            self.value();
                        }
                        t if in_combine => {
                            let text = match t {
                                Token::Word(w) => w,
                                Token::Num(n) => n.to_string(),
                                Token::Prop(p) => p,
                                Token::LParen => "(".into(),
                                Token::RParen => ")".into(),
                                Token::Comma => ",".into(),
                                _ => String::new(),
                            };
                            stage.combine.push_str(&text);
                            stage.combine.push(' ');
                        }
                        _ => {}
                    }
                }
                if stage.combine.trim().is_empty() {
                    stage.combine = "texture".into();
                }
                states.fixed.stages.push(stage);
            }
            "Fog" => {
                if self.next() != Some(Token::Open) {
                    return;
                }
                while let Some(t) = self.next() {
                    match t {
                        Token::Close => break,
                        Token::Word(w) if w.eq_ignore_ascii_case("Mode") => {
                            states.fog_mode = self.value()
                        }
                        Token::Word(w) if w.eq_ignore_ascii_case("Color") => {
                            states.fog_color = self.color_value()
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}
