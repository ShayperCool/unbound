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
