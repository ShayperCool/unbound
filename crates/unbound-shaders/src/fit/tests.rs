use super::*;

#[test]
fn extract_wgsl_entry_name_handles_renames_stacked_attributes_and_comments() {
    let wgsl = r#"
// @vertex fn fake_in_comment() {}
/* /* nested @fragment fn fake_nested() {} */ */
@group(0) @binding(0) var<uniform> globals: vec4<f32>;

fn helper_fn(x: f32) -> f32 {
    // @fragment fn inside_body() {}
    return x;
}

@vertex
fn array_(/* comment */ @builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(0.0);
}

@early_depth_test(less_equal)
@fragment
fn frag_main() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}

@compute @workgroup_size(8u, 8u, 1u)
fn CSMain_1() {}
"#;
    assert_eq!(
        extract_wgsl_entry_name(wgsl, naga::ShaderStage::Vertex).as_deref(),
        Some("array_")
    );
    assert_eq!(
        extract_wgsl_entry_name(wgsl, naga::ShaderStage::Fragment).as_deref(),
        Some("frag_main")
    );
    assert_eq!(
        extract_wgsl_entry_name(wgsl, naga::ShaderStage::Compute).as_deref(),
        Some("CSMain_1")
    );
}
