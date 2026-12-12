use super::*;

#[test]
fn an_open_quote_ends_with_its_line() {
    // An apostrophe in the text of a skipped #error must not take the #endif with it,
    // nor one in active text the next line's directive.
    let out = run(
        "#if 0\n#error this isn't supported\n#endif\nint a;\n#define B 2\nint b = B; // can't\nint c = 'x';\n",
        &[],
    )
    .unwrap();
    assert_eq!(words(&out.text), "int a; int b = 2; int c = 120;");
    let out = run("#warning don't\n#define C 3\nint c = C;\n", &[]).unwrap();
    assert_eq!(words(&out.text), "int c = 3;");
}

#[test]
fn instancing_buffers_keep_layout_and_unknown_types_separate() {
    let out = run(
        concat!(
            "#define UNITY_INSTANCING_BUFFER_START(N)\n#define UNITY_INSTANCING_BUFFER_END(N)\n",
            "#define UNITY_DEFINE_INSTANCED_PROP(T,N) T N;\n",
            "UNITY_INSTANCING_BUFFER_START(A)\n",
            "UNITY_DEFINE_INSTANCED_PROP(float4, _Tint)\n",
            "UNITY_DEFINE_INSTANCED_PROP(float, _Weight)\n",
            "UNITY_DEFINE_INSTANCED_PROP(float4x4, _Warp)\n",
            "UNITY_INSTANCING_BUFFER_END(A)\n",
            "UNITY_INSTANCING_BUFFER_START(B)\n",
            "UNITY_DEFINE_INSTANCED_PROP(Custom, _Data)\n",
            "UNITY_INSTANCING_BUFFER_END(B)\n"
        ),
        &[],
    )
    .unwrap();
    assert_eq!(out.instanced_buffer_sizes["A"], Some(96));
    assert_eq!(out.instanced_buffer_sizes["B"], None);
}

#[test]
fn instanced_properties_follow_active_macro_calls_in_includes() {
    let resolve = |_: Option<&Path>, _: &str| {
        Some((PathBuf::from("props.hlsl"),
        "#define UNITY_DEFINE_INSTANCED_PROP(T, N) T N;\n#define NAME _Tint\nUNITY_DEFINE_INSTANCED_PROP(float4, NAME)\n#if 0\nUNITY_DEFINE_INSTANCED_PROP(float, _Inactive)\n#endif\n".into()))
    };
    let out = Preprocessor::new(&resolve)
        .run("#include \"props.hlsl\"\n", None)
        .unwrap();
    assert_eq!(out.instanced_properties, HashSet::from(["_Tint".into()]));
    assert!(out.text.contains("float4 _Tint;"));
}

fn run(source: &str, files: &[(&str, &str)]) -> Result<Output> {
    let files: HashMap<String, String> = files
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    let resolve = move |_: Option<&Path>, name: &str| {
        files.get(name).map(|t| (PathBuf::from(name), t.clone()))
    };
    Preprocessor::new(&resolve).run(source, None)
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn character_literals_are_their_codes() {
    // URP's mipmap debug legend (DebugMipmapStreaming.hlsl, under DEBUG_DISPLAY): an array
    // of character literals, a space among them.
    let out = run(
        concat!(
            "static const uint s[][4] = { {2, 'N',' ','.'} };\n",
            "uint e[] = { '\\n', '\\'', '\\\\', '\\x41', '\\101', '\\0', '\\1012' };\n",
            "#define W(a) a\nint w = W('A')W(b);\nint x = W(b)W('A');\n",
            "#if 'A' == 65 && '\\n' == 10\nint yes;\n#endif\n",
            "string t = \"it's\";\n",
        ),
        &[],
    )
    .unwrap();
    assert_eq!(
        words(&out.text),
        "static const uint s[ ] [4] = { {2, 78,32,46} } ; uint e[ ] = { 10, 39, 92, 65, 65, 0, '\\1012' } ; int w = 65 b; int x = b 65; int yes; string t = \"it's\";"
    );
}

#[test]
fn provided_macros_outlast_the_programs_definitions() {
    let resolve = |_: Option<&Path>, _: &str| None;
    let mut pp = Preprocessor::new(&resolve);
    pp.provide("LOAD(idx, v) _In##idx.Load(v)").unwrap();
    let out = pp
        .run(
            "#define LOAD(idx, v) hlslcc_fbinput_##idx\n#define OTHER 1\nLOAD(2, p)\n#undef LOAD\nLOAD(3, q) OTHER\n",
            None,
        )
        .unwrap();
    assert_eq!(words(&out.text), "_In2.Load(p) _In3.Load(q) 1");
}

#[test]
fn short_calls_split_their_expanded_arguments() {
    // URP's DOTS lightmap sampling: an object-like macro's commas become arguments.
    let out = run(
        concat!(
            "#define SAMPLE_ARRAY(t, s, uv, i) t.Sample(s, float3(uv, i))\n",
            "#define SAMPLE_LIGHTMAP SAMPLE_ARRAY\n",
            "#define EXTRA uv, slice\n",
            "SAMPLE_LIGHTMAP(tex, smp, EXTRA)\n"
        ),
        &[],
    )
    .unwrap();
    let compact: String = out.text.split_whitespace().collect();
    assert_eq!(compact, "tex.Sample(smp,float3(uv,slice))");
    // A call that still lacks arguments, or has too many, is an error.
    let short = run("#define F(a, b, c) a b c\n#define TWO x, y\nF(TWO)\n", &[]);
    assert!(short.is_err());
    let long = run("#define F(a, b) a b\nF(x, y, z)\n", &[]);
    assert!(long.is_err());
    // Calls that fit are taken as they are (a comma in an expansion stays one argument).
    let out = run(
        "#define F(a, b) [a] [b]\n#define TWO x, y\nF(TWO, z)\n",
        &[],
    )
    .unwrap();
    assert_eq!(words(&out.text), "[x, y] [z]");
}

#[test]
fn defined_from_a_macro_body() {
    let resolve = |_: Option<&Path>, _: &str| None;
    let pp = Preprocessor::new(&resolve);
    let out = pp
        .run(
            "#define A 1\n#define HAS_A (defined(A) && !defined(B))\n#if HAS_A\nyes\n#else\nno\n#endif\n",
            None,
        )
        .unwrap();
    assert!(
        out.text.contains("yes") && !out.text.contains("no"),
        "{}",
        out.text
    );
}

#[test]
fn undefined_names_are_zero_and_conditions_nest() {
    let out = run(
        "#define API_R16 !(SHADER_API_VULKAN || SHADER_API_GLES)\n#if (API_R16)\nyes\n#else\nno\n#endif\n\
         #ifdef MISSING\n#if broken (\n#endif\nhidden\n#elif 1\nshown\n#endif",
        &[],
    )
    .unwrap();
    assert_eq!(words(&out.text), "yes shown");
}

#[test]
fn function_macros_expand_like_c() {
    let out = run(
        "#define CAT(a, b) a ## b\n#define STR(x) #x\n#define F(x) x + 1\n#define G F\n#define REC REC + 1\n\
         #define V(fmt, ...) call(fmt, __VA_ARGS__)\n\
         CAT(tex, 2D) STR(a \"b\") G(2) REC V(1, 2, 3)\nF\n(4)",
        &[],
    )
    .unwrap();
    assert_eq!(
        words(&out.text),
        "tex2D \"a \\\"b\\\"\" 2 + 1 REC + 1 call(1, 2,3) 4 + 1"
    );
    // The call spanning two lines keeps the line count (every line ends with a newline).
    assert_eq!(out.text.matches('\n').count(), 9);
}

/// Unity's preprocessor expands an argument before pasting it (measured, 6000.0.71f1);
/// an argument that names no macro pastes as written.
#[test]
fn pasted_arguments_expand_first() {
    let out = run(
        "#define ALIAS Real
#define CAT(a) a##Suffix
#define CATR(a) Prefix##a
         #define WRAP CAT(ALIAS)
#define ACCESS(arr, var) arr##Array[0].var
         #define BUILTINS unity_Builtins1
#define I_M ACCESS(BUILTINS, unity_WorldToObjectArray)
         CAT(ALIAS) CATR(ALIAS) WRAP CAT(Plain) I_M CAT()",
        &[],
    )
    .unwrap();
    assert_eq!(
        words(&out.text),
        "RealSuffix PrefixReal RealSuffix PlainSuffix unity_Builtins1Array[0] .unity_WorldToObjectArray Suffix"
    );
}

#[test]
fn includes_pragmas_and_once() {
    let out = run(
        "#include \"a.cginc\"\n#include \"a.cginc\"\n#pragma vertex vert\nUSE",
        &[(
            "a.cginc",
            "#pragma once\n#pragma fragment ignored\n#define USE used\n",
        )],
    )
    .unwrap();
    assert_eq!(words(&out.text), "used");
    assert_eq!(
        out.pragmas,
        vec![Pragma {
            words: vec!["vertex".into(), "vert".into()]
        }]
    );
    assert!(run("#include \"missing.cginc\"", &[]).is_err());
    assert!(run("#error stop", &[]).is_err());
}

/// `#include_with_pragmas` adds the file's pragmas to the program's (URP's 2D shaders take
/// their light texture keywords from ShapeLightShared.hlsl this way); `#include` does not.
#[test]
fn include_with_pragmas_takes_the_files_pragmas() {
    let file = ("lights.hlsl", "#pragma multi_compile USE_A __\n");
    let out = run("#include_with_pragmas \"lights.hlsl\"\n", &[file]).unwrap();
    assert_eq!(
        out.pragmas,
        vec![Pragma {
            words: vec!["multi_compile".into(), "USE_A".into(), "__".into()]
        }]
    );
    assert!(
        run("#include \"lights.hlsl\"\n", &[file])
            .unwrap()
            .pragmas
            .is_empty()
    );
}

#[test]
fn a_byte_order_mark_is_not_text() {
    let out = run("\u{feff}#define A 1\nA \u{feff}B", &[]).unwrap();
    assert_eq!(words(&out.text), "1 B");
}

#[test]
fn comments_and_continuations_keep_line_numbers() {
    let out = run("a /* one\ntwo */ b\n#define X \\\n  x\nX // c\nlast", &[]).unwrap();
    let lines: Vec<&str> = out.text.lines().collect();
    assert_eq!(lines.len(), 6);
    assert_eq!(words(lines[4]), "x");
    assert_eq!(lines[5], "last");
}

#[test]
fn pragmas_only_matches_full_preprocessing() {
    let files: HashMap<String, String> = [
        (
            "defs.hlsl".to_string(),
            "#pragma once\n#define ENABLE_B 1\n#pragma multi_compile IGNORED\nfloat helper(float x) { return x * 2.0; }\n"
                .to_string(),
        ),
        (
            "shared.hlsl".to_string(),
            "#if ENABLE_B\n#pragma multi_compile _ FEATURE_B\n#endif\n#if 0\n#define\n#endif\n"
                .to_string(),
        ),
    ]
    .into_iter()
    .collect();
    let source = concat!(
        "#include \"defs.hlsl\"\n",
        "#include \"defs.hlsl\"\n",
        "#include_with_pragmas \"shared.hlsl\"\n",
        "#pragma vertex vert\n",
        "#if ENABLE_B\n",
        "#pragma fragment frag\n",
        "#else\n",
        "#pragma fragment other\n",
        "#endif\n",
        "float4 vert() { return 0; }\n",
    );
    let resolve =
        |_: Option<&Path>, name: &str| files.get(name).map(|t| (PathBuf::from(name), t.clone()));
    let full = Preprocessor::new(&resolve).run(source, None).unwrap();
    let mut pp = Preprocessor::new(&resolve);
    pp.pragmas_only();
    let fast = pp.run(source, None).unwrap();
    assert_eq!(fast.pragmas, full.pragmas);
    assert_eq!(fast.top_pragmas, full.top_pragmas);
}

#[test]
fn malformed_define_in_inactive_branch_does_not_fail() {
    let out = run("#if 0\n#define\n#define BROKEN(a\n#endif\nint ok;\n", &[]).unwrap();
    assert_eq!(words(&out.text), "int ok;");
    assert!(run("#if 1\n#define\n#endif\n", &[]).is_err());
}

#[test]
fn crlf_and_bom_continuations_preserve_lines() {
    let out = run(
        "\u{feff}a /* one\r\ntwo */ b\r\n#define X \\\r\n  x\r\nX // c\r\nlast",
        &[],
    )
    .unwrap();
    let lines: Vec<&str> = out.text.lines().collect();
    assert_eq!(lines.len(), 6);
    assert_eq!(words(lines[4]), "x");
    assert_eq!(lines[5], "last");
}
