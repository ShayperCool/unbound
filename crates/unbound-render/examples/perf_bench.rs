//! Tier 2 release-mode timing, allocation, and memory benchmark binary.
//!
//! Emits a single structured JSON object to stdout for consumption by `tools/perf/run_perf_suite.py`.
//!
//! Run with:
//! `cargo run --release --locked -p unbound-render --example perf_bench`

#[path = "../tests/common/perf_fixtures.rs"]
mod perf_fixtures;

use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use perf_fixtures::{
    build_draw_stream, build_hierarchies, destroy_hierarchies, make_box_planes,
    make_synthetic_uyb3, measure_allocs, populate_cull_world, setup_draw_table_world,
};
use serde::Serialize;
use unbound_assets::texture::{BlockFormat, compress_level};
use unbound_bundle::udocpack::{ChunkCodec, UdocPackBuilder, UdocPackConfig, UdocPackReader};
use unbound_bundle::utex::{self, UtexFormat};
use unbound_render::commands;
use unbound_render::resources::{block_format, can_upload_blocks};
use unbound_render::shaderlab::ShaderLab;
use unbound_shaders::{Program, Settings, ShaderCompiler};
use unbound_world::culling::{self, SrpCullParams};
use unbound_world::draw_table;
use unbound_world::hierarchy::{self, TransformHierarchyHeader};
use unbound_world::render_world::NativeLodParams;

#[derive(Serialize)]
struct TimingMetric {
    p50: f64,
    p95: f64,
    sample_count: usize,
    alloc_count: usize,
    alloc_bytes: usize,
}

#[derive(Serialize)]
struct TextureMetric {
    p50: f64,
    p95: f64,
    sample_count: usize,
    alloc_count: usize,
    alloc_bytes: usize,
    compressed_bytes: usize,
    vram_bytes_1024: usize,
    rgba8_vram_bytes_1024: usize,
    native_block_upload: bool,
}

#[derive(Serialize)]
struct UdocPackMetric {
    p50: f64,
    p95: f64,
    sample_count: usize,
    alloc_count: usize,
    alloc_bytes: usize,
    compressed_bytes: u64,
    uncompressed_bytes: u64,
    peak_live_bytes: usize,
}

#[derive(Serialize)]
struct ShaderMetric {
    p50: f64,
    p95: f64,
    sample_count: usize,
    alloc_count: usize,
    alloc_bytes: usize,
    wgsl_bytes: usize,
}

#[derive(Serialize)]
struct BenchOutput {
    schema_version: u32,
    draw_batch_parse_1k_us: TimingMetric,
    draw_batch_parse_5k_us: TimingMetric,
    draw_prep_and_sort_1k_us: TimingMetric,
    draw_prep_and_sort_5k_us: TimingMetric,
    transform_hierarchy_1k_us: TimingMetric,
    transform_hierarchy_4k_us: TimingMetric,
    culling_frustum_4k_us: TimingMetric,
    utex_astc6x6_encode_256_ms: TextureMetric,
    utex_etc2_encode_256_ms: TextureMetric,
    udoc_pack_and_read_1k_ms: UdocPackMetric,
    shader_parse_and_lower_ms: ShaderMetric,
    peak_rss_mb: f64,
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn percentiles(mut samples: Vec<f64>) -> (f64, f64) {
    assert!(!samples.is_empty());
    samples.sort_by(|a, b| a.total_cmp(b));
    let n = samples.len();
    let p50 = if n % 2 == 1 {
        samples[n / 2]
    } else {
        0.5 * (samples[n / 2 - 1] + samples[n / 2])
    };
    let idx95 = (((n as f64) * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(n - 1);
    let p95 = samples[idx95];
    (round3(p50), round3(p95))
}

fn sample_us(samples: usize, mut f: impl FnMut()) -> (f64, f64) {
    let mut vals = Vec::with_capacity(samples);
    for _ in 0..samples {
        let t0 = Instant::now();
        f();
        vals.push(t0.elapsed().as_secs_f64() * 1e6);
    }
    percentiles(vals)
}

fn sample_ms(samples: usize, mut f: impl FnMut()) -> (f64, f64) {
    let mut vals = Vec::with_capacity(samples);
    for _ in 0..samples {
        let t0 = Instant::now();
        f();
        vals.push(t0.elapsed().as_secs_f64() * 1e3);
    }
    percentiles(vals)
}

fn bench_draw_batch_parse(stream: &[u8], samples: usize) -> TimingMetric {
    for _ in 0..5 {
        let b = commands::parse(stream).expect("parse warmup");
        black_box(b.commands().len());
    }
    let (_, alloc) = measure_allocs(|| {
        let b = commands::parse(stream).expect("parse alloc check");
        black_box(b.commands().len());
    });
    let (p50, p95) = sample_us(samples, || {
        let b = commands::parse(black_box(stream)).expect("parse sample");
        black_box(b.commands().len());
    });
    TimingMetric {
        p50,
        p95,
        sample_count: samples,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
    }
}

fn bench_draw_prep_and_sort(count: usize, samples: usize) -> TimingMetric {
    let (mut rw, slots, params) = setup_draw_table_world(count);
    for _ in 0..5 {
        black_box(unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &slots, &params) });
    }
    let (_, alloc) = measure_allocs(|| {
        black_box(unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &slots, &params) });
    });
    let (p50, p95) = sample_us(samples, || {
        black_box(unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &slots, &params) });
    });
    TimingMetric {
        p50,
        p95,
        sample_count: samples,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
    }
}

fn bench_transform_hierarchy(
    headers: &[*mut TransformHierarchyHeader],
    samples: usize,
) -> TimingMetric {
    let mut sign = 1.0f32;
    let mut step = || unsafe {
        sign = -sign;
        let delta = 0.01 * sign;
        for &h in headers {
            (*(*h).local_pos)[0] += delta;
            hierarchy::mark_subtree_dirty(&mut *h, 0, true);
            hierarchy::propagate_hierarchy(&mut *h, true);
        }
    };
    for _ in 0..5 {
        step();
    }
    let (_, alloc) = measure_allocs(&mut step);
    let (p50, p95) = sample_us(samples, &mut step);
    TimingMetric {
        p50,
        p95,
        sample_count: samples,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
    }
}

fn bench_culling_frustum_4k(
    headers_4k: &[*mut TransformHierarchyHeader],
    samples: usize,
) -> TimingMetric {
    let count = 4_000usize;
    let mut rw = populate_cull_world(headers_4k, count);
    let base_params = SrpCullParams {
        culling_mask: u32::MAX,
        plane_count: 6,
        planes: make_box_planes(0.0, 5.0, 0.0, 38.0, 20.0, 38.0),
        lod: NativeLodParams::default(),
        frame_count: 1,
        mark_visible: 1,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        scene_culling_mask: u64::MAX,
    };
    let mut vis = vec![0u32; count];
    let mut new = vec![0u32; count];
    let mut gpu = vec![0u32; count];
    let mut probe = vec![0u32; count];

    for f in 1..=5 {
        let mut p = base_params;
        p.frame_count = f;
        culling::cull_camera_srp(&mut rw, &p, &mut vis, &mut new, &mut gpu, &mut probe);
    }

    let (_, alloc) = measure_allocs(|| {
        let mut p = base_params;
        p.frame_count = 10;
        black_box(culling::cull_camera_srp(
            &mut rw, &p, &mut vis, &mut new, &mut gpu, &mut probe,
        ));
    });

    let mut frame = 20;
    let (p50, p95) = sample_us(samples, || {
        frame += 1;
        let mut p = base_params;
        p.frame_count = frame;
        black_box(culling::cull_camera_srp(
            &mut rw, &p, &mut vis, &mut new, &mut gpu, &mut probe,
        ));
    });
    TimingMetric {
        p50,
        p95,
        sample_count: samples,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
    }
}

fn bench_utex_encode(
    block_fmt: BlockFormat,
    utex_fmt: UtexFormat,
    feature: wgpu::Features,
    samples: usize,
) -> TextureMetric {
    let w = 256u32;
    let h = 256u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            rgba[idx] = ((x.wrapping_mul(3) ^ y) & 0xff) as u8;
            rgba[idx + 1] = ((y.wrapping_mul(5) + x) & 0xff) as u8;
            rgba[idx + 2] = ((x.wrapping_add(y).wrapping_mul(7)) & 0xff) as u8;
            rgba[idx + 3] = 255;
        }
    }

    // Warmup
    let warmup_blocks = compress_level(block_fmt, &rgba, w, h);
    let _ = utex::encode(utex_fmt, true, w, h, &warmup_blocks).expect("utex encode warmup");

    let (compressed_bytes, alloc) = measure_allocs(|| {
        let blocks = compress_level(block_fmt, &rgba, w, h);
        let container = utex::encode(utex_fmt, true, w, h, &blocks).expect("utex encode");
        let len = container.len();
        black_box(container);
        len
    });

    let (p50, p95) = sample_ms(samples, || {
        let blocks = compress_level(block_fmt, black_box(&rgba), w, h);
        let container = utex::encode(utex_fmt, true, w, h, &blocks).expect("utex encode");
        black_box(container.len());
    });

    let gpu_code = utex_fmt.to_gpu_packet_format(true);
    let wgpu_fmt = block_format(gpu_code).expect("wgpu block format");
    let (bw, bh) = wgpu_fmt.block_dimensions();
    let bpb = wgpu_fmt.block_copy_size(None).expect("block copy size") as usize;
    let vram_bytes_1024 = (1024u32.div_ceil(bw) as usize) * (1024u32.div_ceil(bh) as usize) * bpb;
    let rgba8_vram_bytes_1024 = 1024usize * 1024usize * 4;
    let native_block_upload = can_upload_blocks(gpu_code, 1024, 1024, feature);

    TextureMetric {
        p50,
        p95,
        sample_count: samples,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
        compressed_bytes,
        vram_bytes_1024,
        rgba8_vram_bytes_1024,
        native_block_upload,
    }
}

fn bench_udoc_pack_and_read_1k(samples: usize) -> UdocPackMetric {
    let entry_count = 1_000usize;
    let entry_len = 1_536usize;
    let entries: Vec<(String, Vec<u8>)> = (0..entry_count)
        .map(|i| {
            (
                format!("assets/prefabs/group_{:02}/item_{i:04}.prefab.udoc", i % 16),
                make_synthetic_uyb3(i, entry_len),
            )
        })
        .collect();

    let run_once = || {
        let mut cfg = UdocPackConfig::default();
        cfg.asset_codec = ChunkCodec::Lz4;
        cfg.scene_codec = ChunkCodec::Lz4;
        cfg.asset_chunk_target_bytes = 64 * 1024;
        let mut builder = UdocPackBuilder::new(cfg);
        for (path, payload) in &entries {
            builder.add_entry(path, payload.clone()).unwrap();
        }
        let (archive, stats) = builder.finish_bytes().unwrap();
        let reader = UdocPackReader::from_bytes(archive).unwrap();
        reader.set_cache_limits(4, 256 * 1024);
        let mut checksum = 0usize;
        for (path, _) in entries.iter().step_by(5) {
            let doc = reader.read_entry(path).unwrap().unwrap();
            checksum = checksum.wrapping_add(doc.len());
        }
        black_box(checksum);
        stats
    };

    // Warmup
    let _ = run_once();

    let (stats, alloc) = measure_allocs(run_once);
    let (p50, p95) = sample_ms(samples, || {
        black_box(run_once().total_archive_bytes);
    });

    UdocPackMetric {
        p50,
        p95,
        sample_count: samples,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
        compressed_bytes: stats.total_archive_bytes,
        uncompressed_bytes: stats.total_uncompressed_bytes,
        peak_live_bytes: alloc.peak_live_bytes,
    }
}

const REPRESENTATIVE_SHADER: &str = r#"
Shader "Unbound/Bench/ForwardLit"
{
    Properties
    {
        _BaseColor ("Base Color", Color) = (1, 1, 1, 1)
        _BaseMap ("Albedo", 2D) = "white" {}
        _Metallic ("Metallic", Range(0, 1)) = 0.2
        _Smoothness ("Smoothness", Range(0, 1)) = 0.65
    }
    SubShader
    {
        Tags { "RenderType"="Opaque" "Queue"="Geometry" }
        Pass
        {
            Name "ForwardLit"
            Tags { "LightMode"="UniversalForward" }
            Cull Back
            ZWrite On
            ZTest LEqual
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ _FOG_LINEAR

            cbuffer UnityPerMaterial
            {
                float4 _BaseColor;
                float _Metallic;
                float _Smoothness;
            };

            cbuffer UnityPerDraw
            {
                float4x4 unity_ObjectToWorld;
                float4x4 unity_MatrixVP;
                float4 _WorldSpaceCameraPos;
                float4 _MainLightPosition;
                float4 _MainLightColor;
            };

            Texture2D _BaseMap;
            SamplerState sampler_BaseMap;

            struct Attributes
            {
                float4 positionOS : POSITION;
                float3 normalOS   : NORMAL;
                float2 uv         : TEXCOORD0;
            };

            struct Varyings
            {
                float4 positionCS : SV_POSITION;
                float3 worldPos   : TEXCOORD0;
                float3 normalWS   : TEXCOORD1;
                float2 uv         : TEXCOORD2;
            };

            Varyings vert(Attributes IN)
            {
                Varyings OUT;
                float4 wp = mul(unity_ObjectToWorld, float4(IN.positionOS.xyz, 1.0));
                OUT.worldPos = wp.xyz;
                OUT.positionCS = mul(unity_MatrixVP, wp);
                OUT.normalWS = normalize(mul((float3x3)unity_ObjectToWorld, IN.normalOS));
                OUT.uv = IN.uv;
                return OUT;
            }

            float4 frag(Varyings IN) : SV_Target
            {
                float4 tex = _BaseMap.Sample(sampler_BaseMap, IN.uv) * _BaseColor;
                float3 N = normalize(IN.normalWS);
                float3 L = normalize(_MainLightPosition.xyz);
                float3 V = normalize(_WorldSpaceCameraPos.xyz - IN.worldPos);
                float3 H = normalize(L + V);
                float ndotl = saturate(dot(N, L));
                float ndoth = saturate(dot(N, H));
                float specPow = exp2(10.0 * _Smoothness + 1.0);
                float spec = pow(ndoth, specPow) * lerp(0.04, 1.0, _Metallic);
                float3 lit = tex.rgb * (_MainLightColor.rgb * ndotl + float3(0.18, 0.2, 0.24)) + spec * _MainLightColor.rgb;
                return float4(lit, tex.a);
            }
            ENDHLSL
        }
    }
}
"#;

fn bench_shader_parse_and_lower(samples: usize) -> ShaderMetric {
    let mut compiler = ShaderCompiler::new(Settings::default()).expect("start shader compiler");

    let mut run_once = || {
        compiler.clear_caches();
        let parsed = ShaderLab::parse(REPRESENTATIVE_SHADER).expect("parse ShaderLab");
        let pass = &parsed.subshaders[0].passes[0];
        let src = pass
            .program
            .as_ref()
            .expect("expected HLSL code pass")
            .code
            .clone();
        let prog = Program {
            file: PathBuf::from("ForwardLit.shader"),
            source: src,
            cg: false,
            light_mode: Some("UniversalForward".to_string()),
        };
        let compiled = compiler
            .compile(&prog, &[], true)
            .expect("compile representative shader to WGSL");
        compiled.vertex.len() + compiled.fragment.len()
    };

    // Warmup
    let _ = run_once();

    let (wgsl_bytes, alloc) = measure_allocs(&mut run_once);
    let (p50, p95) = sample_ms(samples, || {
        black_box(run_once());
    });

    ShaderMetric {
        p50,
        p95,
        sample_count: samples,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
        wgsl_bytes,
    }
}

fn peak_rss_mb() -> f64 {
    #[cfg(unix)]
    {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        if rc != 0 {
            return 0.0;
        }
        #[cfg(target_os = "macos")]
        let mb = (usage.ru_maxrss as f64) / (1024.0 * 1024.0);
        #[cfg(not(target_os = "macos"))]
        let mb = (usage.ru_maxrss as f64) / 1024.0;
        round3(mb)
    }
    #[cfg(not(unix))]
    {
        0.0
    }
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    // Full runs need at least 20 samples for nearest-rank p95 to exclude the maximum.
    let fast_samples = if quick { 11 } else { 25 };
    let heavy_samples = if quick { 3 } else { fast_samples };

    let stream_1k = build_draw_stream(1_000);
    let stream_5k = build_draw_stream(5_000);
    let draw_batch_parse_1k_us = bench_draw_batch_parse(&stream_1k, fast_samples);
    let draw_batch_parse_5k_us = bench_draw_batch_parse(&stream_5k, fast_samples);

    let draw_prep_and_sort_1k_us = bench_draw_prep_and_sort(1_000, fast_samples);
    let draw_prep_and_sort_5k_us = bench_draw_prep_and_sort(5_000, fast_samples);

    let headers_1k = build_hierarchies(1_000);
    let headers_4k = build_hierarchies(4_000);
    let transform_hierarchy_1k_us = bench_transform_hierarchy(&headers_1k, fast_samples);
    let transform_hierarchy_4k_us = bench_transform_hierarchy(&headers_4k, fast_samples);
    let culling_frustum_4k_us = bench_culling_frustum_4k(&headers_4k, fast_samples);

    destroy_hierarchies(headers_1k.into_iter().chain(headers_4k));

    let utex_astc6x6_encode_256_ms = bench_utex_encode(
        BlockFormat::Astc6x6,
        UtexFormat::Astc6x6,
        wgpu::Features::TEXTURE_COMPRESSION_ASTC,
        heavy_samples,
    );
    let utex_etc2_encode_256_ms = bench_utex_encode(
        BlockFormat::Etc2Rgba8,
        UtexFormat::Etc2Rgba8,
        wgpu::Features::TEXTURE_COMPRESSION_ETC2,
        heavy_samples,
    );

    let udoc_pack_and_read_1k_ms = bench_udoc_pack_and_read_1k(heavy_samples);
    let shader_parse_and_lower_ms = bench_shader_parse_and_lower(heavy_samples);

    let output = BenchOutput {
        schema_version: 2,
        draw_batch_parse_1k_us,
        draw_batch_parse_5k_us,
        draw_prep_and_sort_1k_us,
        draw_prep_and_sort_5k_us,
        transform_hierarchy_1k_us,
        transform_hierarchy_4k_us,
        culling_frustum_4k_us,
        utex_astc6x6_encode_256_ms,
        utex_etc2_encode_256_ms,
        udoc_pack_and_read_1k_ms,
        shader_parse_and_lower_ms,
        peak_rss_mb: peak_rss_mb(),
    };

    println!(
        "{}",
        serde_json::to_string_pretty(&output).expect("serialize benchmark JSON")
    );
}
