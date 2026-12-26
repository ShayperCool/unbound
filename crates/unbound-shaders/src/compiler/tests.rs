use std::path::PathBuf;
use std::sync::Arc;

use super::glslang::uav_registers;
use crate::{Program, Settings, ShaderCompiler};

#[test]
fn uav_registers_handles_multibyte_utf8_before_register_without_panicking() {
    // Non-breaking space (U+00A0, 2 bytes) immediately before identifier and register.
    let nbsp_src = "RWTexture2D<float4>\u{00A0}OutTex : register(u0);\n";
    let regs = uav_registers(nbsp_src);
    assert_eq!(regs.get("OutTex"), Some(&0));

    // Cyrillic text right before `: register(u1)` (no ASCII identifier) must not slice mid-char.
    let cyrillic_only = "RWTexture2D<float4> Привет : register(u1);\n";
    let regs = uav_registers(cyrillic_only);
    assert!(!regs.contains_key("Привет"));
    assert!(regs.is_empty());

    // Cyrillic text immediately preceding an ASCII identifier suffix.
    let cyrillic_prefix = "RWTexture2D<float4> Привет_uav2 : register(u2);\n";
    let regs = uav_registers(cyrillic_prefix);
    assert_eq!(regs.get("_uav2"), Some(&2));

    // 4-byte emoji before identifier and register.
    let emoji_src = "RWStructuredBuffer<uint> 🔥Buf3 : register(u3);\n";
    let regs = uav_registers(emoji_src);
    assert_eq!(regs.get("Buf3"), Some(&3));
}

#[test]
fn compile_cache_hit_avoids_program_cloning_and_stays_fast() {
    let mut settings = Settings::default();
    settings.cache_dir = None;
    let mut compiler = ShaderCompiler::new(settings).expect("compiler");
    // Pad source to ~64 KiB to resemble a real URP/Standard shader pass.
    let mut source = String::with_capacity(64 * 1024);
    source.push_str(
        "#pragma vertex vert\n\
         #pragma fragment frag\n",
    );
    for i in 0..1000 {
        source.push_str(&format!(
            "// padding comment line {i:04} to enlarge shader source payload\n"
        ));
    }
    source.push_str(
        "float4 vert(float3 pos : POSITION) : SV_POSITION { return float4(pos, 1.0); }\n\
         float4 frag() : SV_Target { return float4(1.0, 0.5, 0.25, 1.0); }\n",
    );
    let program = Program {
        file: PathBuf::from("Assets/BenchCacheHit.shader"),
        source,
        cg: false,
        light_mode: None,
    };
    let first = compiler
        .compile(&program, &[], true)
        .expect("first compile");
    let start = std::time::Instant::now();
    const ITERS: usize = 200;
    for _ in 0..ITERS {
        let hit = compiler.compile(&program, &[], true).expect("cache hit");
        assert!(Arc::ptr_eq(&first, &hit));
    }
    let elapsed = start.elapsed();
    // Verify 200 cache hits on a ~64 KiB shader finish rapidly and never trigger extra compiles.
    assert_eq!(compiler.memory.len(), 1);
    assert_eq!(compiler.pragmas.len(), 1);
    assert!(
        elapsed.as_secs() < 2,
        "200 compile cache hits took unexpectedly long: {elapsed:?}"
    );
}

#[test]
fn lower_signed_unsigned_types_rewrites_hlsl_forms_and_preserves_controls() {
    use super::fxc_decls::lower_signed_unsigned_types;

    let input = r#"// unsigned int in line comment must stay untouched
/* signed int and unsigned in block comment must stay untouched */
#pragma something unsigned int
struct Item {
    unsigned int idx;
    unsigned int2 pair;
    unsigned int4x4 mat;
    unsigned flags;
    signed int delta;
    signed int4 offset;
    uint unsigned_flag;
    uint my_unsigned;
    int signed_val;
};
const unsigned int LIMIT = 16;
unsigned const int ALT_LIMIT = 8;
unsigned static const int STATIC_LIMIT = 4;
unsigned static int STATIC_COUNT = 2;
int const unsigned CONST_REV = 9;
signed const int BIAS = -2;
signed volatile int VOL_BIAS = -3;
int unsigned reversed_order = 3;
int signed = 42;
int signed named_signed = -5;
unsigned sample = 0;
unsigned int helper(unsigned int a, inout unsigned int b, unsigned c) {
    unsigned int i = (unsigned int)a + (unsigned)c;
    unsigned
#line 42
    int multiline_idx = i;
    signed int s = (signed int)b;
    const char* lit = "unsigned int signed int";
    b = i + multiline_idx + uint(s) + obj.unsigned + NS::unsigned;
    return unsigned_flag + my_unsigned;
}
"#;
    let out = lower_signed_unsigned_types(input);
    assert!(out.contains("// unsigned int in line comment must stay untouched"));
    assert!(out.contains("/* signed int and unsigned in block comment must stay untouched */"));
    assert!(out.contains("#pragma something unsigned int"));
    assert!(out.contains("uint idx;"));
    assert!(out.contains("uint2 pair;"));
    assert!(out.contains("uint4x4 mat;"));
    assert!(out.contains("uint flags;"));
    assert!(out.contains("int delta;"));
    assert!(out.contains("int4 offset;"));
    assert!(out.contains("uint unsigned_flag;"));
    assert!(out.contains("uint my_unsigned;"));
    assert!(out.contains("int signed_val;"));
    assert!(out.contains("const uint LIMIT = 16;"));
    assert!(out.contains("const uint ALT_LIMIT = 8;"));
    assert!(out.contains("static const uint STATIC_LIMIT = 4;"));
    assert!(out.contains("static uint STATIC_COUNT = 2;"));
    assert!(out.contains("uint const CONST_REV = 9;"));
    assert!(out.contains("const int BIAS = -2;"));
    assert!(out.contains("volatile int VOL_BIAS = -3;"));
    assert!(out.contains("uint reversed_order = 3;"));
    assert!(out.contains("int signed = 42;"));
    assert!(out.contains("int named_signed = -5;"));
    assert!(out.contains("uint sample = 0;"));
    assert!(out.contains("uint helper(uint a, inout uint b, uint c)"));
    assert!(out.contains("uint i = (uint)a + (uint)c;"));
    assert!(out.contains("\n#line 42\n    uint multiline_idx = i;"), "{out}");
    assert!(out.contains("int s = (int)b;"));
    assert!(out.contains("\"unsigned int signed int\""));
    assert!(out.contains("obj.unsigned + NS::unsigned"));
    assert!(out.contains("return unsigned_flag + my_unsigned;"));
    assert_eq!(
        input.lines().count(),
        out.lines().count(),
        "line count must be preserved across multi-line type specifiers and #line directives"
    );
}

#[test]
fn graphics_shader_with_utf8_bom_includes_and_unsigned_int_compiles_cleanly() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-shaders-gfx-bom-unsigned-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Both the main shader program and its recursively included headers start with UTF-8 BOM.
    std::fs::write(
        dir.join("Inner.hlsl"),
        "\u{feff}#define INNER_SCALE 2u\nunsigned int inner_add(unsigned int x) { return x + INNER_SCALE; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("Helper.cginc"),
        "\u{feff}#include \"Inner.hlsl\"\nstruct HelperData { unsigned int idx; };\nunsigned int helper_calc(unsigned int a, signed int b) {\n    const unsigned int n = 3u;\n    uint unsigned_flag = 1u;\n    // unsigned int comment\n    return inner_add(a) + n + (unsigned int)b + unsigned_flag;\n}\n",
    )
    .unwrap();

    let shader_path = dir.join("BomUnsigned.shader");
    let source = concat!(
        "\u{feff}#include \"Helper.cginc\"\n",
        "#pragma vertex vert\n",
        "#pragma fragment frag\n",
        "struct v2f { float4 pos : SV_POSITION; float4 col : COLOR0; };\n",
        "v2f vert(float3 pos : POSITION, uint vid : SV_VertexID) {\n",
        "    v2f o;\n",
        "    o.pos = float4(pos, 1.0);\n",
        "    unsigned int v = helper_calc((unsigned int)vid, (signed int)1);\n",
        "    o.col = float4(float(v) * 0.01, 0.5, 0.25, 1.0);\n",
        "    return o;\n",
        "}\n",
        "float4 frag(v2f i) : SV_Target { return i.col; }\n",
    );

    let mut settings = Settings::default();
    settings.cache_dir = None;
    settings.includes.project = dir.clone();
    let mut compiler = ShaderCompiler::new(settings).unwrap();
    let program = Program {
        file: shader_path,
        source: source.to_string(),
        cg: false,
        light_mode: None,
    };
    let compiled = compiler
        .compile(&program, &[], true)
        .expect("graphics shader with BOM + BOM includes + unsigned int must compile");
    assert!(!compiled.vertex.is_empty());
    assert!(!compiled.fragment.is_empty());

    // Direct glslang entry with a leading UTF-8 BOM and no `#define`/comments must also succeed.
    let raw_bom_hlsl = "\u{feff}#pragma target 3.0\nfloat4 main_fs() : SV_Target { unsigned int k = 1u; return float4(float(k), 0, 0, 1); }\n";
    let spv = compiler
        .glslang(
            raw_bom_hlsl,
            shaderc::ShaderKind::Fragment,
            "main_fs",
            std::path::Path::new("DirectBom.hlsl"),
        )
        .expect("direct glslang compile with leading UTF-8 BOM must succeed");
    assert!(!spv.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
