//! ShaderLab structural syntax validation (`ShaderLab::syntax_errors`).

use super::lexer::{
    BLOCK_WORD, Block, PROGRAM_CLOSE, PROGRAM_OPEN, Token, command, find_word, tokenize_text,
};
use super::surface::surface_pragma_words;
use super::types::ShaderLab;

impl ShaderLab {
    /// Validates ShaderLab structure and returns `(1-based line, message)` syntax errors
    /// (such as missing `Shader` header, unclosed blocks/braces, or unknown directives inside
    /// `Shader`/`Category`/`SubShader`/`Pass` blocks).
    pub fn syntax_errors(source: &str) -> Vec<(u32, String)> {
        let source = source.trim_start_matches('\u{feff}');
        let mut tokens: Vec<(Token, u32)> = Vec::new();
        let mut blocks: Vec<Block> = Vec::new();
        let mut in_program: Option<(&'static str, u32)> = None;
        let mut in_block_comment = false;
        let mut last_line = 1u32;

        for (idx, raw_line) in source.lines().enumerate() {
            let line_no = (idx + 1) as u32;
            last_line = line_no;
            let mut rest = raw_line;
            let mut opened_on_this_line = false;
            loop {
                if let Some((_kw, _start)) = in_program {
                    if let Some((at, close_kw)) = find_word(rest, &PROGRAM_CLOSE, false) {
                        let before = &rest[..at];
                        if !before.trim().is_empty()
                            && let Some(block) = blocks.last_mut()
                        {
                            block.code.push_str(before);
                            block.code.push('\n');
                        }
                        in_program = None;
                        opened_on_this_line = false;
                        rest = &rest[at + close_kw.len()..];
                        continue;
                    }
                    if let Some(block) = blocks.last_mut()
                        && (!opened_on_this_line || !rest.trim().is_empty())
                    {
                        block.code.push_str(rest);
                        block.code.push('\n');
                    }
                    break;
                }
                // Strip comments outside program blocks and split on program openings.
                let mut code_buf = String::new();
                let mut opened: Option<(&'static str, usize)> = None;
                let bytes = rest.as_bytes();
                let mut i = 0;
                let mut in_str = false;
                while i < bytes.len() {
                    if in_block_comment {
                        if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                            in_block_comment = false;
                            code_buf.push(' ');
                            i += 2;
                        } else {
                            i += 1;
                        }
                        continue;
                    }
                    let b = bytes[i];
                    if in_str {
                        let ch = rest[i..].chars().next().unwrap();
                        code_buf.push(ch);
                        if b == b'"' {
                            in_str = false;
                        }
                        i += ch.len_utf8();
                        continue;
                    }
                    if b == b'"' {
                        in_str = true;
                        code_buf.push('"');
                        i += 1;
                        continue;
                    }
                    if i + 1 < bytes.len() && b == b'/' && bytes[i + 1] == b'/' {
                        break;
                    }
                    if i + 1 < bytes.len() && b == b'/' && bytes[i + 1] == b'*' {
                        in_block_comment = true;
                        i += 2;
                        continue;
                    }
                    // Check if a program opening keyword starts right here as a whole word.
                    let prev_ident =
                        i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                    if !prev_ident {
                        if let Some(&kw) = PROGRAM_OPEN.iter().find(|&&kw| {
                            rest[i..].starts_with(kw)
                                && !rest
                                    .as_bytes()
                                    .get(i + kw.len())
                                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                        }) {
                            opened = Some((kw, i + kw.len()));
                            break;
                        }
                    }
                    let ch = rest[i..].chars().next().unwrap();
                    code_buf.push(ch);
                    i += ch.len_utf8();
                }
                for tok in tokenize_text(&code_buf) {
                    tokens.push((tok, line_no));
                }
                if let Some((kw, next_idx)) = opened {
                    let block_idx = blocks.len();
                    blocks.push(Block {
                        include: kw.ends_with("INCLUDE"),
                        cg: kw.starts_with("CG"),
                        glsl: kw.starts_with("GLSL"),
                        start_line: line_no + 1,
                        code: String::new(),
                    });
                    tokens.push((Token::Word(format!("{BLOCK_WORD}{block_idx}")), line_no));
                    in_program = Some((kw, line_no));
                    opened_on_this_line = true;
                    rest = &rest[next_idx..];
                    continue;
                }
                break;
            }
        }

        if let Some((kw, start_line)) = in_program {
            return vec![(start_line, format!("Parse error: unclosed {kw} block"))];
        }

        struct SyntaxChecker<'a> {
            t: &'a [(Token, u32)],
            blocks: &'a [Block],
            includes: Vec<usize>,
            i: usize,
            errors: Vec<(u32, String)>,
            last_line: u32,
        }

        impl<'a> SyntaxChecker<'a> {
            fn peek(&self) -> Option<&'a (Token, u32)> {
                self.t.get(self.i)
            }
            fn next(&mut self) -> Option<&'a (Token, u32)> {
                let x = self.t.get(self.i);
                if x.is_some() {
                    self.i += 1;
                }
                x
            }
            fn skip_balanced_braces(&mut self) -> bool {
                match self.next() {
                    Some((Token::Open, open_line)) => {
                        let open_line = *open_line;
                        let mut depth = 1usize;
                        while let Some((tok, _)) = self.next() {
                            match tok {
                                Token::Open => depth += 1,
                                Token::Close => {
                                    depth -= 1;
                                    if depth == 0 {
                                        return true;
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.errors
                            .push((open_line, "Parse error: unclosed '{' block".into()));
                        false
                    }
                    Some((_, line)) => {
                        self.errors
                            .push((*line, "Parse error: syntax error, expected '{'".into()));
                        false
                    }
                    None => {
                        self.errors.push((
                            self.last_line,
                            "Parse error: syntax error, expected '{'".into(),
                        ));
                        false
                    }
                }
            }
            fn skip_value(&mut self) -> Option<&'a Token> {
                match self.peek() {
                    Some((
                        tok @ (Token::Word(_) | Token::Num(_) | Token::Prop(_) | Token::Str(_)),
                        _,
                    )) => {
                        self.i += 1;
                        Some(tok)
                    }
                    _ => None,
                }
            }
            fn skip_paren_group(&mut self) -> bool {
                let Some((Token::LParen, open_line)) = self.next() else {
                    return false;
                };
                let open_line = *open_line;
                let mut depth = 1usize;
                while let Some((tok, _)) = self.next() {
                    match tok {
                        Token::LParen => depth += 1,
                        Token::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                return true;
                            }
                        }
                        _ => {}
                    }
                }
                self.errors
                    .push((open_line, "Parse error: unclosed '('".into()));
                false
            }
            fn skip_inline_args(&mut self, canonical: &str) {
                match canonical {
                    "Color" => {
                        if matches!(self.peek(), Some((Token::LParen, _))) {
                            self.skip_paren_group();
                        } else {
                            self.skip_value();
                        }
                    }
                    "Blend" => {
                        if matches!(self.peek(), Some((Token::Num(_), _)))
                            && matches!(
                                self.t.get(self.i + 1),
                                Some((Token::Word(_) | Token::Prop(_), _))
                            )
                        {
                            self.i += 1;
                        }
                        let off = matches!(
                            self.skip_value(),
                            Some(Token::Word(w)) if w.eq_ignore_ascii_case("off")
                        );
                        if !off {
                            self.skip_value();
                            if matches!(self.peek(), Some((Token::Comma, _))) {
                                self.i += 1;
                                self.skip_value();
                                self.skip_value();
                            }
                        }
                    }
                    "BlendOp" => {
                        if matches!(self.peek(), Some((Token::Num(_), _)))
                            && matches!(
                                self.t.get(self.i + 1),
                                Some((Token::Word(_) | Token::Prop(_), _))
                            )
                        {
                            self.i += 1;
                        }
                        self.skip_value();
                        if matches!(self.peek(), Some((Token::Comma, _))) {
                            self.i += 1;
                            self.skip_value();
                        }
                    }
                    "Offset" => {
                        self.skip_value();
                        if matches!(self.peek(), Some((Token::Comma, _))) {
                            self.i += 1;
                        }
                        self.skip_value();
                    }
                    "ColorMask" => {
                        self.skip_value();
                        if matches!(self.peek(), Some((Token::Num(_), _))) {
                            self.i += 1;
                        }
                    }
                    "AlphaTest" => {
                        let off = matches!(
                            self.skip_value(),
                            Some(Token::Word(w)) if w.eq_ignore_ascii_case("off")
                        );
                        if !off && matches!(self.peek(), Some((Token::Num(_) | Token::Prop(_), _)))
                        {
                            self.i += 1;
                        }
                    }
                    "Dependency" => {
                        self.skip_value();
                        if matches!(self.peek(), Some((Token::Eq, _))) {
                            self.i += 1;
                        }
                        self.skip_value();
                    }
                    "CustomEditorForRenderPipeline" => {
                        self.skip_value();
                        self.skip_value();
                    }
                    _ => {
                        self.skip_value();
                    }
                }
            }
            fn check_block(&mut self, scope: u8) {
                // scope: 0 = Shader/Category, 1 = SubShader, 2 = Pass
                let Some((Token::Open, open_line)) = self.next() else {
                    let line = self.peek().map_or(self.last_line, |(_, l)| *l);
                    self.errors
                        .push((line, "Parse error: syntax error, expected '{'".into()));
                    return;
                };
                let open_line = *open_line;
                let include_scope = self.includes.len();
                {
                    let mut depth = 0usize;
                    for (tok, _) in &self.t[self.i..] {
                        match tok {
                            Token::Open => depth += 1,
                            Token::Close => {
                                if depth == 0 {
                                    break;
                                }
                                depth -= 1;
                            }
                            Token::Word(w) if depth == 0 && w.starts_with(BLOCK_WORD) => {
                                if let Some(idx) = w
                                    .strip_prefix(BLOCK_WORD)
                                    .and_then(|n| n.parse::<usize>().ok())
                                    && let Some(block) = self.blocks.get(idx)
                                    && block.include
                                {
                                    self.includes.push(idx);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                while let Some((tok, line)) = self.next() {
                    let line = *line;
                    match tok {
                        Token::Close => {
                            self.includes.truncate(include_scope);
                            return;
                        }
                        Token::Word(w) if w.starts_with(BLOCK_WORD) => {
                            if let Some(idx) = w
                                .strip_prefix(BLOCK_WORD)
                                .and_then(|n| n.parse::<usize>().ok())
                                && let Some(block) = self.blocks.get(idx)
                            {
                                if block.include {
                                    // Already hoisted into `self.includes` for this block scope.
                                } else if scope == 1 && !block.glsl {
                                    let mut combined = String::new();
                                    for &inc in &self.includes {
                                        if self.blocks[inc].cg == block.cg {
                                            combined.push_str(&self.blocks[inc].code);
                                            combined.push('\n');
                                        }
                                    }
                                    combined.push_str(&block.code);
                                    if surface_pragma_words(&combined).is_none() {
                                        self.errors.push((
                                            line,
                                            "Parse error: SubShader program block requires #pragma surface"
                                                .into(),
                                        ));
                                        self.includes.truncate(include_scope);
                                        return;
                                    }
                                }
                            }
                        }
                        Token::Word(w) => {
                            let canonical = command(w);
                            if canonical.eq_ignore_ascii_case("Properties") && scope == 0 {
                                if !self.skip_balanced_braces() {
                                    return;
                                }
                            } else if canonical.eq_ignore_ascii_case("SubShader") && scope == 0 {
                                self.check_block(1);
                                if !self.errors.is_empty() {
                                    return;
                                }
                            } else if canonical.eq_ignore_ascii_case("Category") && scope == 0 {
                                self.check_block(0);
                                if !self.errors.is_empty() {
                                    return;
                                }
                            } else if canonical.eq_ignore_ascii_case("Pass") && scope == 1 {
                                self.check_block(2);
                                if !self.errors.is_empty() {
                                    return;
                                }
                            } else if canonical.eq_ignore_ascii_case("GrabPass") && scope == 1 {
                                if !self.skip_balanced_braces() {
                                    return;
                                }
                            } else if canonical.eq_ignore_ascii_case("UsePass") && scope == 1 {
                                if matches!(self.peek(), Some((Token::Str(_), _))) {
                                    self.i += 1;
                                }
                            } else if canonical.eq_ignore_ascii_case("Fallback") && scope == 0 {
                                self.skip_inline_args("Fallback");
                            } else if canonical.eq_ignore_ascii_case("Dependency") && scope == 0 {
                                self.skip_inline_args("Dependency");
                            } else if (canonical.eq_ignore_ascii_case("CustomEditor")
                                || canonical.eq_ignore_ascii_case("CustomEditorForRenderPipeline"))
                                && scope == 0
                            {
                                self.skip_inline_args(canonical);
                            } else if canonical.eq_ignore_ascii_case("PackageRequirements") {
                                if !self.skip_balanced_braces() {
                                    return;
                                }
                            } else if canonical.eq_ignore_ascii_case("Tags")
                                || canonical.eq_ignore_ascii_case("Stencil")
                                || canonical.eq_ignore_ascii_case("Material")
                                || canonical.eq_ignore_ascii_case("BindChannels")
                                || canonical.eq_ignore_ascii_case("Fog")
                            {
                                if !self.skip_balanced_braces() {
                                    return;
                                }
                            } else if canonical.eq_ignore_ascii_case("SetTexture") {
                                while let Some((t, _)) = self.peek() {
                                    if matches!(t, Token::Open | Token::Close) {
                                        break;
                                    }
                                    self.i += 1;
                                }
                                if !self.skip_balanced_braces() {
                                    return;
                                }
                            } else if is_shaderlab_inline_command(canonical) {
                                self.skip_inline_args(canonical);
                                if !self.errors.is_empty() {
                                    return;
                                }
                            } else {
                                self.errors.push((
                                    line,
                                    format!("Parse error: syntax error, unexpected {w}"),
                                ));
                                return;
                            }
                        }
                        other => {
                            self.errors.push((
                                line,
                                format!("Parse error: syntax error, unexpected {other:?}"),
                            ));
                            return;
                        }
                    }
                }
                self.includes.truncate(include_scope);
                self.errors
                    .push((open_line, "Parse error: unclosed '{' block".into()));
            }
        }

        let mut checker = SyntaxChecker {
            t: &tokens,
            blocks: &blocks,
            includes: Vec::new(),
            i: 0,
            errors: Vec::new(),
            last_line,
        };
        match checker.next() {
            Some((Token::Word(w), _)) if w.eq_ignore_ascii_case("Shader") => {}
            Some((_, line)) => {
                return vec![(*line, "Parse error: syntax error, expected 'Shader'".into())];
            }
            None => {
                return vec![(1, "Parse error: empty shader source".into())];
            }
        }
        match checker.next() {
            Some((Token::Str(_), _)) => {}
            Some((_, line)) => {
                return vec![(*line, "Parse error: expected shader name string".into())];
            }
            None => {
                return vec![(last_line, "Parse error: expected shader name string".into())];
            }
        }
        checker.check_block(0);
        checker.errors
    }
}

fn is_shaderlab_inline_command(word: &str) -> bool {
    matches!(
        word,
        "Blend"
            | "BlendOp"
            | "ZWrite"
            | "ZTest"
            | "Cull"
            | "Offset"
            | "ColorMask"
            | "Lighting"
            | "SeparateSpecular"
            | "ColorMaterial"
            | "Color"
            | "AlphaTest"
            | "Name"
            | "LOD"
            | "ZClip"
            | "AlphaToMask"
            | "Conservative"
    )
}
