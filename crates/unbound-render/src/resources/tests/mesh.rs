use super::*;

#[test]
fn missing_uv_channels_read_the_nearest_lower_one() {
    // The 6000.0 Editor's reads (UvProbe, OpenGLCore): with uv and uv3, TEXCOORD0..3 are
    // uv, uv, uv3, uv3; with uv3 only, 0, 0, uv3, uv3.
    let at = |c: f32| {
        vec![Vector4 {
            x: c,
            y: c,
            z: 0.0,
            w: 0.0,
        }]
    };
    let mut mesh = owned::Mesh {
        positions: vec![Vector3::default()],
        indices: vec![0],
        ..Default::default()
    };
    mesh.uv[0] = at(0.1);
    mesh.uv[2] = at(0.5);
    let x = |m: &owned::Mesh| {
        let mut bytes = Vec::new();
        let (sec, _, _) = build_mesh_soa(m, &mut bytes);
        let read_uv = |off: u64| -> f32 {
            if off == SECTION_ABSENT {
                0.0
            } else {
                let uv: &[Uv0Vertex] = bytemuck::cast_slice(
                    &bytes[off as usize..off as usize + size_of::<Uv0Vertex>()],
                );
                uv[0].uv0[0]
            }
        };
        [
            read_uv(sec.uv0_offset),
            read_uv(sec.uv1_offset),
            read_uv(sec.uv2_offset),
            read_uv(sec.uv3_offset),
        ]
    };
    assert_eq!(x(&mesh), [0.1, 0.1, 0.5, 0.5]);
    mesh.uv[0].clear();
    assert_eq!(x(&mesh), [0.0, 0.0, 0.5, 0.5]);
}

#[test]
fn quads_become_triangles() {
    let mesh = owned::Mesh {
        positions: vec![Vector3::default(); 4],
        indices: vec![0, 1, 2, 3],
        submeshes: vec![SubMeshPacket {
            index_start: 0,
            index_count: 4,
            topology: 2,
            base_vertex: 0,
        }],
        ..Default::default()
    };
    let mut bytes = Vec::new();
    let (sec, indices, submeshes) = build_mesh_soa(&mesh, &mut bytes);
    assert_eq!(sec.vertices, 4);
    assert!(!sec.has_color());
    assert!(!sec.has_uv0());
    assert!(!sec.has_nt());
    assert_eq!(sec.total_bytes, 4 * size_of::<PositionVertex>() as u64);
    assert_eq!(indices[..6], [0, 1, 2, 0, 2, 3]);
    assert_eq!(submeshes[0].start, 0);
    assert_eq!(submeshes[0].count, 6);
    assert_eq!(submeshes[0].quad_start, 6);
    assert_eq!(submeshes[0].quad_count, 4);
    assert_eq!(indices[6..10], [0, 1, 2, 3]);
    assert_eq!(submeshes[0].topology, Topology::Triangles);
    assert_eq!(size_of::<Vertex>(), 120);
}

#[test]
fn submesh_topologies_are_unitys_mesh_topology() {
    // MeshTopology: Triangles 0, Quads 2, Lines 3, LineStrip 4, Points 5.
    let sub = |topology| SubMeshPacket {
        index_start: 0,
        index_count: 4,
        topology,
        base_vertex: 0,
    };
    let mesh = owned::Mesh {
        positions: vec![Vector3::default(); 4],
        indices: vec![0, 1, 2, 3],
        submeshes: [0, 3, 4, 5].map(sub).to_vec(),
        ..Default::default()
    };
    let mut bytes = Vec::new();
    let (_, indices, submeshes) = build_mesh_soa(&mesh, &mut bytes);
    let topologies: Vec<_> = submeshes.iter().map(|s| s.topology).collect();
    assert_eq!(
        topologies,
        [
            Topology::Triangles,
            Topology::Lines,
            Topology::LineStrip,
            Topology::Points
        ]
    );
    // Only quads rewrite their indices.
    assert_eq!(indices.len(), 16);
}

#[test]
fn build_mesh_soa_packs_aligned_sections_defaults_and_uv_aliasing() {
    use super::{
        NormalTangentVertex, PositionVertex, SECTION_ABSENT, Uv0Vertex, VertexSections,
        build_mesh_soa,
    };
    use crate::protocol::{SubMeshPacket, Vector3, Vector4, owned};

    let v3 = |x, y, z| Vector3 { x, y, z };
    let v4 = |x, y, z, w| Vector4 { x, y, z, w };

    // Empty mesh produces a zeroed 16-byte minimum buffer with absent optional sections.
    let empty = owned::Mesh {
        positions: Vec::new(),
        normals: Vec::new(),
        tangents: Vec::new(),
        colors: Vec::new(),
        uv: Default::default(),
        indices: Vec::new(),
        submeshes: Vec::new(),
    };
    let mut buf = vec![0xAA; 32];
    let (sec, idx, subs) = build_mesh_soa(&empty, &mut buf);
    assert_eq!(sec, VertexSections::default());
    assert_eq!(buf, vec![0u8; 16]);
    assert!(idx.is_empty());
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].count, 0);

    // Non-power-of-two vertex count (3) checks 16-byte section alignment, compact omission of
    // empty color, and zero-cost hardware aliasing of UV1->UV0 and UV3->UV2.
    let mut uv: [Vec<Vector4>; 8] = Default::default();
    uv[0] = vec![
        v4(0.1, 0.2, 0.3, 0.4),
        v4(0.5, 0.6, 0.7, 0.8),
        v4(0.9, 1.0, 1.1, 1.2),
    ];
    uv[2] = vec![
        v4(2.0, 2.1, 2.2, 2.3),
        v4(2.4, 2.5, 2.6, 2.7),
        v4(2.8, 2.9, 3.0, 3.1),
    ];
    let mesh = owned::Mesh {
        positions: vec![v3(1.0, 2.0, 3.0), v3(4.0, 5.0, 6.0), v3(7.0, 8.0, 9.0)],
        normals: vec![v3(0.0, 1.0, 0.0)], // partial: vertices 1..2 use default [0, 0, -1]
        tangents: Vec::new(),             // empty: all use default [1, 0, 0, 1]
        colors: Vec::new(),               // empty: omitted from vertex buffer (shared white)
        uv,
        indices: vec![0, 1, 2],
        submeshes: vec![SubMeshPacket {
            index_start: 0,
            index_count: 3,
            topology: 0,
            base_vertex: 0,
        }],
    };
    let (sec, idx, subs) = build_mesh_soa(&mesh, &mut buf);
    assert_eq!(sec.vertices, 3);
    assert_eq!(sec.uv0_offset % 16, 0);
    assert_eq!(sec.nt_offset % 16, 0);
    assert_eq!(sec.color_offset, SECTION_ABSENT);
    assert_eq!(sec.uv1_offset, sec.uv0_offset);
    assert_eq!(sec.uv2_offset % 16, 0);
    assert_eq!(sec.uv3_offset, sec.uv2_offset);
    assert_eq!(buf.len() as u64, sec.total_bytes);
    assert_eq!(idx, vec![0, 1, 2]);
    assert_eq!(subs.len(), 1);

    let pos: &[PositionVertex] = bytemuck::cast_slice(&buf[..3 * size_of::<PositionVertex>()]);
    assert_eq!(pos[0].position, [1.0, 2.0, 3.0]);
    assert_eq!(pos[2].position, [7.0, 8.0, 9.0]);

    let uv0_s = sec.uv0_offset as usize;
    let uv0: &[Uv0Vertex] = bytemuck::cast_slice(&buf[uv0_s..uv0_s + 3 * size_of::<Uv0Vertex>()]);
    assert_eq!(uv0[1].uv0, [0.5, 0.6, 0.7, 0.8]);

    let nt_s = sec.nt_offset as usize;
    let nt: &[NormalTangentVertex] =
        bytemuck::cast_slice(&buf[nt_s..nt_s + 3 * size_of::<NormalTangentVertex>()]);
    assert_eq!(nt[0].normal, [0.0, 1.0, 0.0]);
    assert_eq!(nt[1].normal, [0.0, 0.0, -1.0]);
    assert_eq!(nt[2].tangent, [1.0, 0.0, 0.0, 1.0]);

    let uv2_s = sec.uv2_offset as usize;
    let uv2: &[Uv0Vertex] = bytemuck::cast_slice(&buf[uv2_s..uv2_s + 3 * size_of::<Uv0Vertex>()]);
    assert_eq!(uv2[0].uv0, [2.0, 2.1, 2.2, 2.3]);
}

#[test]
fn pack_particle_mesh_soa_matches_build_mesh_soa_per_stream_and_dirty_scratch() {
    use super::{NormalTangentVertex, PositionVertex, Uv0Vertex, build_extra, build_mesh_soa};
    use crate::protocol::{SubMeshPacket, Vector3, Vector4, owned};

    const INV_255: f32 = 1.0 / 255.0;
    let positions = [[1.0_f32, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]];
    let normals = [[0.0_f32, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    let tangents = [
        [1.0_f32, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, -1.0],
        [0.0, 0.0, 1.0, 1.0],
    ];
    let colors_u8 = [[255u8, 128, 64, 255], [0, 255, 0, 128], [10, 20, 30, 40]];
    let uv0 = [
        [0.1_f32, 0.2, 0.3, 0.4],
        [0.5, 0.6, 0.7, 0.8],
        [0.9, 1.0, 1.1, 1.2],
    ];
    let uv2 = [
        [2.0_f32, 2.1, 2.2, 2.3],
        [3.0, 3.1, 3.2, 3.3],
        [4.0, 4.1, 4.2, 4.3],
    ];
    let uv5 = [
        [5.0_f32, 5.1, 5.2, 5.3],
        [6.0, 6.1, 6.2, 6.3],
        [7.0, 7.1, 7.2, 7.3],
    ];
    let indices = [0i32, 1, 2];

    for &(with_normals, with_tangents, with_colors, with_uv2, with_uv5) in &[
        (true, true, true, false, false),
        (true, false, true, false, false),
        (false, false, false, false, false),
        (true, true, true, true, true),
    ] {
        let mut uv_owned: [Vec<Vector4>; 8] = Default::default();
        uv_owned[0] = uv0
            .iter()
            .map(|u| Vector4 {
                x: u[0],
                y: u[1],
                z: u[2],
                w: u[3],
            })
            .collect();
        if with_uv2 {
            uv_owned[2] = uv2
                .iter()
                .map(|u| Vector4 {
                    x: u[0],
                    y: u[1],
                    z: u[2],
                    w: u[3],
                })
                .collect();
        }
        if with_uv5 {
            uv_owned[5] = uv5
                .iter()
                .map(|u| Vector4 {
                    x: u[0],
                    y: u[1],
                    z: u[2],
                    w: u[3],
                })
                .collect();
        }
        let mesh = owned::Mesh {
            positions: positions
                .iter()
                .map(|p| Vector3 {
                    x: p[0],
                    y: p[1],
                    z: p[2],
                })
                .collect(),
            normals: if with_normals {
                normals
                    .iter()
                    .map(|n| Vector3 {
                        x: n[0],
                        y: n[1],
                        z: n[2],
                    })
                    .collect()
            } else {
                Vec::new()
            },
            tangents: if with_tangents {
                tangents
                    .iter()
                    .map(|t| Vector4 {
                        x: t[0],
                        y: t[1],
                        z: t[2],
                        w: t[3],
                    })
                    .collect()
            } else {
                Vec::new()
            },
            colors: if with_colors {
                colors_u8
                    .iter()
                    .map(|c| Vector4 {
                        x: c[0] as f32 * INV_255,
                        y: c[1] as f32 * INV_255,
                        z: c[2] as f32 * INV_255,
                        w: c[3] as f32 * INV_255,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            uv: uv_owned,
            indices: indices.iter().map(|&i| i as u32).collect(),
            submeshes: vec![SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        };

        // Verify dirty reused scratch buffer produces exact same bytes as fresh buffer.
        let mut dirty_buf = vec![0xAAu8; 4096];
        let (sec_ref, idx_ref, _) = build_mesh_soa(&mesh, &mut dirty_buf);
        let extra_ref = build_extra(&mesh);

        let empty: &[[f32; 4]] = &[];
        let uvs: [&[[f32; 4]]; 8] = [
            &uv0,
            empty,
            if with_uv2 { &uv2 } else { empty },
            empty,
            empty,
            if with_uv5 { &uv5 } else { empty },
            empty,
            empty,
        ];
        let mut prepacked = owned::pack_particle_mesh_soa(
            &positions,
            if with_normals { &normals } else { &[] },
            if with_tangents { &tangents } else { &[] },
            if with_colors { &colors_u8 } else { &[] },
            uvs,
            &indices,
            indices.len(),
        );
        let ps = prepacked.sections;
        assert_eq!(ps.vertices, sec_ref.vertices);
        assert_eq!(ps.has_nt(), with_normals || with_tangents);
        // Position, UV0, Color, UV1, UV2, UV3 slices match build_mesh_soa byte-for-byte.
        let pos_bytes = 3 * size_of::<PositionVertex>();
        assert_eq!(
            &prepacked.vertex_bytes[..pos_bytes],
            &dirty_buf[..pos_bytes]
        );
        let uv_bytes = 3 * size_of::<Uv0Vertex>();
        assert_eq!(
            &prepacked.vertex_bytes[ps.uv0_offset as usize..ps.uv0_offset as usize + uv_bytes],
            &dirty_buf[sec_ref.uv0_offset as usize..sec_ref.uv0_offset as usize + uv_bytes]
        );
        if ps.has_nt() {
            let nt_bytes = 3 * size_of::<NormalTangentVertex>();
            assert_eq!(
                &prepacked.vertex_bytes[ps.nt_offset as usize..ps.nt_offset as usize + nt_bytes],
                &dirty_buf[sec_ref.nt_offset as usize..sec_ref.nt_offset as usize + nt_bytes]
            );
        } else {
            assert!(ps.total_bytes < super::VertexSections::all(ps.vertices).total_bytes);
            if with_colors {
                assert!(ps.total_bytes < sec_ref.total_bytes);
            }
        }
        assert!(ps.color_unorm8);
        let col_u8 =
            &prepacked.vertex_bytes[ps.color_offset as usize..ps.color_offset as usize + 3 * 4];
        let expected_u8: Vec<u8> = if with_colors {
            colors_u8.iter().flatten().copied().collect()
        } else {
            vec![255u8; 3 * 4]
        };
        assert_eq!(col_u8, &expected_u8[..]);
        for (p_off, r_off) in [
            (ps.uv1_offset, sec_ref.uv1_offset),
            (ps.uv2_offset, sec_ref.uv2_offset),
            (ps.uv3_offset, sec_ref.uv3_offset),
        ] {
            assert_eq!(
                &prepacked.vertex_bytes[p_off as usize..p_off as usize + uv_bytes],
                &dirty_buf[r_off as usize..r_off as usize + uv_bytes]
            );
        }
        assert!(prepacked.index_is_u16);
        assert_eq!(
            prepacked.indices_u16,
            idx_ref.iter().map(|&i| i as u16).collect::<Vec<_>>()
        );
        assert!(!prepacked.all_positions_zero);
        match (&prepacked.extra_vertices, &extra_ref) {
            (None, None) => {}
            (Some(a), Some(b)) => assert_eq!(
                bytemuck::cast_slice::<_, u8>(a),
                bytemuck::cast_slice::<_, u8>(b)
            ),
            _ => panic!("extra_vertices presence mismatch"),
        }
        // Poison and recycle pooled buffers so subsequent iterations exercise dirty-pool reuse.
        prepacked.vertex_bytes.fill(0x55);
        prepacked.indices_u16.fill(0xBEEF);
        owned::recycle_prepacked_mesh(prepacked);
    }
}

#[test]
fn buffer_alloc_size_exact_on_initial_upload_and_pow2_on_growth() {
    assert_eq!(buffer_alloc_size(0, false), 16);
    assert_eq!(buffer_alloc_size(17, false), 20);
    // Non-power-of-two static mesh buffer (~4.48 MiB) must not double to 8 MiB on first upload.
    let static_mesh_bytes = 4_700_000;
    assert_eq!(buffer_alloc_size(static_mesh_bytes, false), 4_700_000);
    // Growing an existing dynamic buffer still amortizes reallocations via next_power_of_two.
    assert_eq!(
        buffer_alloc_size(static_mesh_bytes, true),
        (static_mesh_bytes as u64).next_power_of_two()
    );
}

#[test]
fn compact_vertex_sections_omit_absent_optional_streams_and_alias_uvs() {
    let n = 1000u32;
    // Position-only mesh: 12 B/vert (90% smaller than 120 B/vert).
    let pos_only = VertexSections::for_channels(n, false, false, false, false, false, false);
    assert_eq!(pos_only.total_bytes, 12_000);
    assert!(!pos_only.has_uv0() && !pos_only.has_nt() && !pos_only.has_color());
    assert_eq!(pos_only.uv1_offset, SECTION_ABSENT);

    // Standard 3D mesh (pos + uv0 + normal/tangent, no color, no uv1..3): 56 B/vert.
    let std_3d = VertexSections::for_channels(n, true, true, false, false, false, false);
    assert_eq!(std_3d.total_bytes, 56_000);
    assert!(!std_3d.has_color());
    assert_eq!(std_3d.uv1_offset, std_3d.uv0_offset);
    assert_eq!(std_3d.uv2_offset, std_3d.uv0_offset);
    assert_eq!(std_3d.uv3_offset, std_3d.uv0_offset);

    // Lightmapped 3D mesh (+ uv1): 72 B/vert; uv2 and uv3 alias uv1.
    let lm_3d = VertexSections::for_channels(n, true, true, false, true, false, false);
    assert_eq!(lm_3d.total_bytes, 72_000);
    assert!(lm_3d.has_own_uv1());
    assert!(!lm_3d.has_own_uv2());
    assert_eq!(lm_3d.uv2_offset, lm_3d.uv1_offset);
    assert_eq!(lm_3d.uv3_offset, lm_3d.uv1_offset);

    // Full 7-section layout: 120 B/vert.
    let full = VertexSections::all(n);
    assert_eq!(full.total_bytes, 120_000);
    assert!(full.is_full());
    assert!(VertexSections::all(0).is_full());
    assert!(!VertexSections::default().is_full());
}

#[test]
fn classify_fullscreen_mesh_handles_procedural_ndc_unit_quad_and_negatives() {
    let sub = |count: u32, topology: Topology| {
        vec![SubMesh {
            start: 0,
            count,
            quad_start: 0,
            quad_count: 0,
            base_vertex: 0,
            topology,
        }]
    };
    let v3 = |x, y, z| Vector3 { x, y, z };

    // 1. URP Blitter.DrawTriangle procedural 3-vertex all-zero stand-in mesh.
    let proc_tri = vec![v3(0.0, 0.0, 0.0); 3];
    assert_eq!(
        classify_fullscreen_mesh(&proc_tri, &[0, 1, 2], &sub(3, Topology::Triangles), true),
        FullscreenMeshCoverage::ProceduralTriangle3
    );
    // 4-vertex procedural quad (DrawQuad / atlas sub-rect blits) MUST NOT be trusted.
    let proc_quad = vec![v3(0.0, 0.0, 0.0); 4];
    assert_eq!(
        classify_fullscreen_mesh(
            &proc_quad,
            &[0, 1, 2, 0, 2, 3],
            &sub(6, Topology::Triangles),
            true
        ),
        FullscreenMeshCoverage::None
    );

    // 2. Oversized NDC fullscreen triangle `(-1,-1), (3,-1), (-1,3)`.
    let ndc_tri = vec![v3(-1.0, -1.0, 0.0), v3(3.0, -1.0, 0.0), v3(-1.0, 3.0, 0.0)];
    assert_eq!(
        classify_fullscreen_mesh(&ndc_tri, &[0, 1, 2], &sub(3, Topology::Triangles), false),
        FullscreenMeshCoverage::ClipNdc {
            z_min: 0.0,
            z_max: 0.0
        }
    );

    // 3. Standard NDC fullscreen quad `[-1, 1]^2` (both CCW and CW windings).
    let ndc_quad = vec![
        v3(-1.0, -1.0, 0.5),
        v3(1.0, -1.0, 0.5),
        v3(1.0, 1.0, 0.5),
        v3(-1.0, 1.0, 0.5),
    ];
    assert_eq!(
        classify_fullscreen_mesh(
            &ndc_quad,
            &[0, 1, 2, 0, 2, 3],
            &sub(6, Topology::Triangles),
            false
        ),
        FullscreenMeshCoverage::ClipNdc {
            z_min: 0.5,
            z_max: 0.5
        }
    );
    assert_eq!(
        classify_fullscreen_mesh(
            &ndc_quad,
            &[0, 2, 1, 0, 3, 2],
            &sub(6, Topology::Triangles),
            false
        ),
        FullscreenMeshCoverage::ClipNdc {
            z_min: 0.5,
            z_max: 0.5
        }
    );

    // 4. Graphics.Blit unit quad `[0, 1]^2` at `z = 0.1`.
    let unit_quad = vec![
        v3(0.0, 0.0, 0.1),
        v3(1.0, 0.0, 0.1),
        v3(1.0, 1.0, 0.1),
        v3(0.0, 1.0, 0.1),
    ];
    assert_eq!(
        classify_fullscreen_mesh(
            &unit_quad,
            &[0, 1, 2, 0, 2, 3],
            &sub(6, Topology::Triangles),
            false
        ),
        FullscreenMeshCoverage::UnitQuad01 {
            z_min: 0.1,
            z_max: 0.1
        }
    );

    // 5. Negative controls: partial quad, bowtie quad, half triangle, NaN, out-of-range Z for NDC.
    let partial_quad = vec![
        v3(-1.0, -1.0, 0.0),
        v3(0.5, -1.0, 0.0),
        v3(0.5, 1.0, 0.0),
        v3(-1.0, 1.0, 0.0),
    ];
    assert_eq!(
        classify_fullscreen_mesh(
            &partial_quad,
            &[0, 1, 2, 0, 2, 3],
            &sub(6, Topology::Triangles),
            false
        ),
        FullscreenMeshCoverage::None
    );
    // Bowtie (crossed quad): triangles do not form a convex quad covering the center.
    let bowtie = vec![
        v3(-1.0, -1.0, 0.0),
        v3(1.0, 1.0, 0.0),
        v3(1.0, -1.0, 0.0),
        v3(-1.0, 1.0, 0.0),
    ];
    assert_eq!(
        classify_fullscreen_mesh(
            &bowtie,
            &[0, 2, 1, 0, 1, 3],
            &sub(6, Topology::Triangles),
            false
        ),
        FullscreenMeshCoverage::ClipNdc {
            z_min: 0.0,
            z_max: 0.0
        } // note: (0,2,1) & (0,1,3) is actually valid diagonal 0-1
    );
    // True bowtie with crossed triangles sharing only one vertex (0,0):
    let true_bowtie = vec![
        v3(-1.0, -1.0, 0.0),
        v3(1.0, -1.0, 0.0),
        v3(0.0, 0.0, 0.0),
        v3(-1.0, 1.0, 0.0),
        v3(1.0, 1.0, 0.0),
    ];
    assert_eq!(
        classify_fullscreen_mesh(
            &true_bowtie,
            &[0, 1, 2, 3, 4, 2],
            &sub(6, Topology::Triangles),
            false
        ),
        FullscreenMeshCoverage::None
    );
    let nan_quad = vec![
        v3(-1.0, -1.0, f32::NAN),
        v3(1.0, -1.0, 0.0),
        v3(1.0, 1.0, 0.0),
        v3(-1.0, 1.0, 0.0),
    ];
    assert_eq!(
        classify_fullscreen_mesh(
            &nan_quad,
            &[0, 1, 2, 0, 2, 3],
            &sub(6, Topology::Triangles),
            false
        ),
        FullscreenMeshCoverage::None
    );
    let far_z_ndc = vec![
        v3(-1.0, -1.0, 2.0),
        v3(1.0, -1.0, 2.0),
        v3(1.0, 1.0, 2.0),
        v3(-1.0, 1.0, 2.0),
    ];
    assert_eq!(
        classify_fullscreen_mesh(
            &far_z_ndc,
            &[0, 1, 2, 0, 2, 3],
            &sub(6, Topology::Triangles),
            false
        ),
        FullscreenMeshCoverage::UnitQuad01 {
            z_min: 2.0,
            z_max: 2.0
        }
    );
}
