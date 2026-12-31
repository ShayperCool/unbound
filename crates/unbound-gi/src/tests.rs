//! The solver against the Unity 6000.0.71f1 Editor's converged realtime lightmaps of
//! tests/projects/realtimegi (Room scene).
use crate::data::{Precomputed, System, read_precomputed};
use crate::probes::ProbeSetSolver;
use crate::solver::{
    Falloff, FalloffTable, Light, LightKind, SpotCone, SystemSolver, default_inner_spot_angle,
    gamma_to_linear,
};
use std::path::Path;
use std::sync::Arc;

/// The packing references are the Linux Editor's, made with its sort.
const LINUX_SORT: unbound_compat::EditorSort = unbound_compat::EditorSort::LibStdCxx;

fn probe() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/realtimegi")
}

fn room_data() -> Precomputed {
    scene_data("Room")
}

/// The precomputed realtime GI of one of the probe's scenes.
fn scene_data(scene: &str) -> Precomputed {
    let file = probe().join(format!("Assets/Scenes/{scene}/LightingData.asset"));
    let bytes = std::fs::read(file).unwrap();
    let serialized = unbound_assets::serialized::SerializedFile::parse(&bytes).unwrap();
    read_precomputed(&serialized.read(112000000).unwrap())
        .unwrap()
        .expect("precomputed realtime GI")
}

/// A reference atlas: width, height, RGBA half floats (alpha 0: not covered).
fn reference(case: &str) -> (usize, Vec<[f32; 4]>) {
    reference_file(&format!("{case}.atlas"))
}

/// A reference atlas or directionality file.
fn reference_file(name: &str) -> (usize, Vec<[f32; 4]>) {
    let bytes = std::fs::read(probe().join(format!("Reference/unity-6000.0.71f1/{name}"))).unwrap();
    let width = i32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
    let half = |h: u16| -> f32 {
        let (sign, exp, frac) = (
            (h >> 15) as u32,
            ((h >> 10) & 0x1F) as i32,
            (h & 0x3FF) as f32,
        );
        let v = match exp {
            0 => frac * 2f32.powi(-24),
            31 => f32::INFINITY,
            e => (1.0 + frac / 1024.0) * 2f32.powi(e - 15),
        };
        if sign == 1 { -v } else { v }
    };
    let texels = bytes[8..]
        .chunks(8)
        .map(|c| std::array::from_fn(|k| half(u16::from_le_bytes([c[2 * k], c[2 * k + 1]]))))
        .collect();
    (width, texels)
}

/// The Editor's LightProbes.GetInterpolatedProbe at the probe positions in case `case` (27
/// coefficients each, red, green, blue), from the probe's values.jsonl.
fn reference_probes(case: &str) -> Vec<Vec<f32>> {
    let text =
        std::fs::read_to_string(probe().join("Reference/unity-6000.0.71f1/values.jsonl")).unwrap();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("\"case\":\"{case}\"")))
        .unwrap();
    let start = line.find("\"probes\":[").unwrap() + "\"probes\":[".len();
    let end = start + line[start..].find("]]").unwrap() + 1;
    line[start..end]
        .split("],")
        .map(|p| {
            p.trim_matches(|c| c == '[' || c == ']')
                .split(',')
                .map(|v| v.parse().unwrap())
                .collect()
        })
        .collect()
}

/// What the Standard shader's meta pass writes as albedo for an opaque, non-metallic,
/// zero-smoothness material of `color` in a linear project: the diffuse part plus half the
/// dielectric specular, back in gamma space (test input; the engine renders the meta pass).
fn standard_meta_albedo(color: [f32; 3]) -> [f32; 3] {
    color.map(|c| {
        let linear = gamma_to_linear(c) * 0.96 + 0.02;
        (1.055 * linear.powf(0.416_666_67) - 0.055).max(0.0)
    })
}

/// Material textures as a meta pass would render them with each renderer's color constant: every
/// texel a renderer's clusters sample holds its (Standard) meta albedo and its linear emission.
fn material_textures(system: &System, colors: &[([f32; 3], [f32; 3])]) -> (Vec<u8>, Vec<f32>) {
    let t = &system.transport;
    let texels = (t.width * t.height) as usize;
    let (mut albedo, mut emission) = (vec![0u8; 4 * texels], vec![0f32; 4 * texels]);
    let m = &system.materials;
    for (g, &(instance, _)) in m.groups.iter().enumerate() {
        let (color, emitted) = colors[m.instance_renderers[instance as usize] as usize];
        let bytes = standard_meta_albedo(color).map(|v| (v * 255.0 + 0.5).floor() as u8);
        for &((x, y), _) in &m.samples[m.group_samples[g] as usize..m.group_samples[g + 1] as usize]
        {
            let at = y as usize * t.width as usize + x as usize;
            albedo[4 * at..4 * at + 3].copy_from_slice(&bytes);
            albedo[4 * at + 3] = 255;
            for k in 0..3 {
                emission[4 * at + k] = gamma_to_linear(emitted[k]);
            }
            emission[4 * at + 3] = 1.0;
        }
    }
    (albedo, emission)
}

#[derive(Clone, Copy)]
struct Room {
    light: [f32; 3],
    intensity: f32,
    bounce: f32,
    indirect_scale: f32,
    /// The panel material's emission color (HDR, in the material's gamma space).
    panel_emission: [f32; 3],
    /// What DynamicGI.SetEmissive gave the panel (linear), if anything.
    panel_set_emissive: Option<[f32; 3]>,
    /// The left wall's color, and the one its albedo texture was last rendered with
    /// (Renderer.UpdateGIMaterials).
    left: [f32; 3],
    left_rendered: [f32; 3],
    /// The flat ambient color (gamma).
    ambient: [f32; 3],
    /// A gradient (Trilight) ambient instead: sky, equator and ground colors (gamma).
    gradient: Option<[[f32; 3]; 3]>,
    /// The cube the probe gives DynamicGI.SetEnvironmentData instead ([`probe_cube`]).
    cube: bool,
    point_light: bool,
    /// The spot light (intensity 3, range 9) at a position, direction and angle.
    spot: Option<([f32; 3], [f32; 3], f32)>,
    /// A directional light (color (1, 0.95, 0.8), intensity 1.2) at Euler angles x and y.
    sun: Option<(f32, f32)>,
    /// DynamicGI.updateThreshold.
    threshold: f32,
}

const BASE: Room = Room {
    light: [-1.0, 3.0, -0.5],
    intensity: 2.0,
    bounce: 1.0,
    indirect_scale: 1.0,
    panel_emission: [2.0, 1.0, 0.2], // (1, 0.5, 0.1) * 2
    panel_set_emissive: None,
    left: [0.8, 0.1, 0.1],
    left_rendered: [0.8, 0.1, 0.1],
    ambient: [0.1, 0.12, 0.2],
    gradient: None,
    cube: false,
    point_light: true,
    spot: None,
    sun: None,
    threshold: 1.0,
};
const MOVED: [f32; 3] = [1.5, 2.5, -1.5];
/// The emissive panel's renderer (scene object file ID).
const PANEL: i64 = 1629154324;

/// The cube tests/projects/realtimegi gives DynamicGI.SetEnvironmentData (its
/// `EnvironmentData`): every face its own colors, brighter along its columns (red) and rows
/// (green).
fn probe_cube() -> Vec<[f32; 3]> {
    let size = crate::environment::RESOLUTION;
    let mut faces = Vec::with_capacity(crate::environment::FACE_VALUES);
    for face in 0..6 {
        for y in 0..size {
            for x in 0..size {
                faces.push([
                    (0.05 + 0.1 * face as f32) * (x + 1) as f32 / 4.0,
                    (0.6 - 0.1 * face as f32) * (y + 1) as f32 / 4.0,
                    0.2 * (1 + face % 2) as f32,
                ]);
            }
        }
    }
    faces
}

/// The environment values of `room`: the cube a script set, its gradient's faces (+X, -X, +Y,
/// -Y, +Z, -Z take the equator, sky and ground colors), or its flat ambient color.
fn environment(room: &Room) -> Vec<[f32; 3]> {
    let faces: Vec<[f32; 3]> = match room.gradient {
        _ if room.cube => probe_cube(),
        Some([sky, equator, ground]) => [equator, equator, sky, ground, equator, equator]
            .iter()
            .flat_map(|c| std::iter::repeat_n(c.map(gamma_to_linear), 64))
            .collect(),
        None => vec![room.ambient.map(gamma_to_linear); crate::environment::FACE_VALUES],
    };
    let mut values = vec![[0.0; 3]; crate::data::ENVIRONMENT_VALUES];
    crate::environment::environment_values(&faces, &mut values).unwrap();
    values
}

/// The scene's spot light position and rotation (x, y, z, w).
const SPOT_AT: [f32; 3] = [1.5, 3.5, -1.0];
const SPOT_ROTATION: [f32; 4] = [0.3630454, -0.2921564, 0.12101513, 0.8764691];

/// A rotation's forward vector (+z rotated by the quaternion x, y, z, w).
fn forward(q: [f32; 4]) -> [f32; 3] {
    let [x, y, z, w] = q;
    [
        2.0 * (x * z + w * y),
        2.0 * (y * z - w * x),
        1.0 - 2.0 * (x * x + y * y),
    ]
}

/// The Room scene's system replayed through the probe's cases in order: the Editor's update
/// solves a segment again only when its inputs changed by `DynamicGI.updateThreshold`, so a
/// converged lightmap depends on the state it converged from.
struct Replay {
    data: Precomputed,
    solver: SystemSolver,
    probes: ProbeSetSolver,
    room: Option<Room>,
    /// The scene's renderers (file IDs) by the names of their objects.
    names: std::collections::HashMap<i64, String>,
}

impl Replay {
    fn new() -> Self {
        Self::scene("Room")
    }

    /// One of the probe's single-system scenes (the same room in each).
    fn scene(scene: &str) -> Self {
        let data = scene_data(scene);
        let solver = SystemSolver::new(Arc::new(data.systems[0].clone())).unwrap();
        let probes = ProbeSetSolver::new(
            Arc::new(data.probe_sets[0].clone()),
            std::slice::from_ref(&solver),
        )
        .unwrap();
        Self {
            data,
            solver,
            probes,
            room: None,
            names: renderer_names(scene),
        }
    }

    /// Sets the inputs of `room` that differ from the last ones.
    fn set(&mut self, room: Room) {
        let old = self.room.take();
        let changed = |f: &dyn Fn(&Room) -> bool| old.as_ref().is_none_or(|o| !f(o));
        let system = &self.data.systems[0];
        // The scene mapping's renderers (the Room scene's renderer file IDs) and their materials.
        if changed(&|o| {
            o.panel_emission == room.panel_emission && o.left_rendered == room.left_rendered
        }) {
            let white = [0.8, 0.8, 0.8];
            let colors: Vec<([f32; 3], [f32; 3])> = self.data.renderers[system.first_renderer..]
                [..system.renderer_count]
                .iter()
                .map(|(object, _)| match self.names[object].as_str() {
                    "Panel" => ([0.2, 0.2, 0.2], room.panel_emission),
                    "Left" => (room.left_rendered, [0.0; 3]),
                    "Right" => ([0.1, 0.8, 0.1], [0.0; 3]),
                    "Floor" | "Ceiling" | "Back" | "Block" => (white, [0.0; 3]),
                    other => panic!("unknown renderer {other}"),
                })
                .collect();
            let (albedo, emission) = material_textures(system, &colors);
            self.solver.set_albedo(&albedo).unwrap();
            self.solver.set_emission(&emission).unwrap();
        }
        if let Some(color) = room.panel_set_emissive
            && changed(&|o| o.panel_set_emissive == room.panel_set_emissive)
        {
            let panel = self.data.renderers[system.first_renderer..][..system.renderer_count]
                .iter()
                .position(|(object, _)| self.names[object] == "Panel")
                .unwrap();
            self.solver.set_renderer_emission(panel, color).unwrap();
        }
        self.solver.set_environment(&environment(&room)).unwrap();
        // The project has no linear light intensity: the gamma colors are scaled, then
        // converted.
        let mut lights = Vec::new();
        if room.point_light {
            lights.push(Light {
                color: [1.0, 0.95, 0.85]
                    .map(|c: f32| gamma_to_linear(c * room.intensity * room.bounce)),
                kind: LightKind::Point {
                    position: room.light,
                    range: 10.0,
                    falloff: FalloffTable::of(Falloff::Legacy, 10.0),
                },
            });
        }
        // The scene's spot light (its inner angle, 21.8, is not what the built-in pipeline's
        // angular falloff uses).
        if let Some((position, direction, angle)) = room.spot {
            lights.push(Light {
                color: [0.6, 0.8, 1.0].map(|c: f32| gamma_to_linear(c * 3.0)),
                kind: LightKind::Spot {
                    position,
                    range: 9.0,
                    falloff: FalloffTable::of(Falloff::Legacy, 9.0),
                    cone: SpotCone::new(direction, angle, default_inner_spot_angle(angle)),
                },
            });
        }
        if let Some((x, y)) = room.sun {
            let (x, y) = (x.to_radians(), y.to_radians());
            let forward = [y.sin() * x.cos(), -x.sin(), y.cos() * x.cos()];
            lights.push(Light {
                color: [1.0, 0.95, 0.8].map(|c: f32| gamma_to_linear(c * 1.2)),
                kind: LightKind::Directional {
                    to_light: forward.map(|v| -v),
                },
            });
        }
        self.solver.set_lights(&lights).unwrap();
        self.solver.set_indirect_scale(room.indirect_scale);
        self.solver.set_update_threshold(room.threshold);
        self.room = Some(room);
    }

    /// Updates until the drawn texels stop changing (as the engine decides convergence).
    fn converge(&mut self) {
        let mut last = self.solver.encoded().to_vec();
        for _ in 0..1000 {
            self.solver.update();
            if self.solver.encoded() == &last[..] {
                return;
            }
            last.copy_from_slice(self.solver.encoded());
        }
        panic!("no convergence in 1000 updates");
    }

    /// Sets `room`, converges and compares with the reference `case`: (values outside the probe
    /// comparator's tolerance, values compared, median relative error).
    fn case(&mut self, room: Room, case: &str) -> (usize, usize, f32) {
        self.set(room);
        self.converge();
        let (width, texels) = reference(case);
        let t = &self.solver.system().transport;
        let (mut fails, mut total, mut relative) = (0, 0, Vec::new());
        for y in 0..t.height as usize {
            for x in 0..t.width as usize {
                let r = texels[y * width + x];
                if r[3] <= 0.0 {
                    continue;
                }
                let got =
                    crate::solver::decode_rgb9e5(self.solver.encoded()[y * t.width as usize + x]);
                for k in 0..3 {
                    let d = (got[k] - r[k]).abs();
                    total += 1;
                    if d > 0.02 + 0.05 * r[k].abs() {
                        fails += 1;
                        eprintln!("  {case} ({x},{y}) channel {k}: {} vs {}", got[k], r[k]);
                    }
                    relative.push(d / r[k].abs().max(1e-3));
                }
            }
        }
        relative.sort_by(f32::total_cmp);
        (fails, total, relative[relative.len() / 2])
    }

    /// The light probes' coefficients compared with the Editor's in `case`: (coefficients off,
    /// the largest difference). A coefficient is off beyond the probe comparator's tolerance plus
    /// 1% of its channel's band-0 coefficient: in the brightest case (room-bounce) some small
    /// higher-band coefficients differ by up to about 0.5% of band 0 (not from the direct light,
    /// which matches).
    fn probes(&self, case: &str) -> (usize, f32) {
        let room = self.room.unwrap();
        let environment = environment(&room);
        let mut sh = vec![[0.0; 27]; self.probes.probe_set().probes.len()];
        self.probes.solve(
            std::slice::from_ref(&self.solver),
            &environment,
            room.indirect_scale,
            &mut sh,
        );
        let (mut fails, mut worst) = (0, 0f32);
        for (ours, theirs) in sh.iter().zip(reference_probes(case)) {
            for (k, (a, b)) in ours.iter().zip(&theirs).enumerate() {
                let d = (a - b).abs();
                worst = worst.max(d);
                fails += (d > 0.02 + 0.05 * b.abs() + 0.01 * theirs[k / 9 * 9].abs()) as usize;
            }
        }
        (fails, worst)
    }

    /// `allowed`: values allowed outside the comparator tolerance; `median_limit`: the largest
    /// median relative error.
    fn check(&mut self, room: Room, case: &str, allowed: usize, median_limit: f32) {
        let (fails, total, median) = self.case(room, case);
        eprintln!(
            "{case}: {fails} of {total} values outside the tolerance, median relative error {median}"
        );
        assert!(total > 4000, "{case}: {total} values");
        assert!(
            fails <= allowed,
            "{case}: {fails} of {total} values outside the tolerance"
        );
        assert!(
            median < median_limit,
            "{case}: median relative error {median}"
        );
        let (fails, worst) = self.probes(case);
        eprintln!("{case} probes: {fails} coefficients off, worst {worst}");
        assert_eq!(fails, 0, "{case}: light probe coefficients");
    }
}

#[test]
fn reads_the_rooms_precomputed_data() {
    let data = room_data();
    assert_eq!(data.atlas_sizes, vec![64]);
    assert_eq!(data.renderers.len(), 7);
    assert_eq!(data.renderer_st.len(), 7);
    assert_eq!(
        data.renderer_st[0],
        [0.15384616, 0.23076925, 0.61538464, 0.4615385]
    );
    let s = &data.systems[0];
    assert_eq!(
        (s.first_renderer, s.renderer_count, s.atlas, s.atlas_offset),
        (0, 7, 0, (0, 0))
    );
    assert_eq!(
        (
            s.input.clusters(),
            s.input.positions.len(),
            s.input.values()
        ),
        (312, 10192, 746)
    );
    assert_eq!((s.transport.width, s.transport.height), (52, 52));
    let texels: usize = s.transport.segments.iter().map(|g| g.texels.len()).sum();
    assert_eq!(texels, 2160);
    assert_eq!(s.transport.bounce.len(), 3100);
    assert_eq!(s.materials.instance_renderers.len(), 7);
    // The axis-aligned faces' normals decode to exact unit axes (bytes 0, 127 and 254), the
    // others keep their stored length.
    let axis = s
        .input
        .normals
        .iter()
        .filter(|n| n.iter().all(|&v| v == 0.0 || v.abs() == 1.0))
        .count();
    assert!(
        axis > s.input.normals.len() / 2,
        "{axis} axis-aligned normals"
    );
    assert!(
        s.input
            .normals
            .iter()
            .flatten()
            .all(|&v| (v - v.round()).abs() > 0.004 || v == v.round())
    );
}

#[test]
fn replays_the_probes_cases() {
    // The probe's Room cases in their order (up to room-pointoff), each converged from the one
    // before.
    let mut r = Replay::new();
    r.check(BASE, "room-base", 0, 0.001);
    let moved = Room {
        light: MOVED,
        ..BASE
    };
    r.check(moved, "room-moved", 0, 0.001);
    // Twice as intense, then with bounce intensity 3 (scaled before the conversion to linear).
    let lit = Room {
        intensity: 4.0,
        ..moved
    };
    r.check(lit, "room-intensity", 0, 0.001);
    r.check(Room { bounce: 3.0, ..lit }, "room-bounce", 0, 0.001);
    // DynamicGI.indirectScale 2, converged from the brighter room-bounce state: the Editor's
    // texels are 2.00 to 2.07 times room-intensity's, as segments stop being solved once their
    // inputs change by less than the update threshold.
    r.check(
        Room {
            indirect_scale: 2.0,
            ..lit
        },
        "room-indirectscale",
        0,
        0.001,
    );
    r.set(lit);
    r.converge();
    // The panel's material emission changed and its texture rendered again.
    let call = Room {
        panel_emission: [0.4, 2.0, 0.4], // (0.2, 1, 0.2) * 2
        ..lit
    };
    r.check(call, "room-emission-call", 0, 0.001);
    // DynamicGI.SetEmissive(panel, (0, 1, 1) * 3): the color is taken to linear as a material
    // color is.
    let set = Room {
        panel_set_emissive: Some([0.0, 3.0, 3.0].map(gamma_to_linear)),
        ..call
    };
    r.check(set, "room-setemissive", 0, 0.001);
    // A material emission change rendered after it does not replace it.
    let then = Room {
        panel_emission: [3.0, 0.0, 3.0],
        ..set
    };
    r.check(then, "room-setemissive-then-call", 0, 0.001);
    // The left wall turned blue: no change until its texture is rendered again
    // (UpdateGIMaterials).
    let blue = Room {
        left: [0.1, 0.1, 0.8],
        ..then
    };
    r.check(blue, "room-albedo-nocall", 0, 0.001);
    let blue = Room {
        left_rendered: blue.left,
        ..blue
    };
    r.check(blue, "room-albedo-call", 0, 0.001);
    // The ambient color changed (DynamicGI.UpdateEnvironment changes nothing more).
    let ambient = Room {
        ambient: [0.6, 0.5, 0.2],
        ..blue
    };
    r.check(ambient, "room-env-nocall", 0, 0.001);
    r.check(ambient, "room-env-call", 0, 0.001);
    // (The probe's skybox cases need the renderer; it returns to the same ambient color.)
    r.check(
        Room {
            point_light: false,
            ..ambient
        },
        "room-pointoff",
        0,
        0.001,
    );
    // The spot light alone, from room-pointoff's state.
    r.check(
        Room {
            point_light: false,
            spot: Some((SPOT_AT, forward(SPOT_ROTATION), 50.0)),
            ..ambient
        },
        "room-spot",
        0,
        0.001,
    );
    // The spot light at the block's side: the right wall behind the block, in its shadow, is
    // lit too (the realtime GI input has no shadows of spot lights).
    let behind = Room {
        point_light: false,
        spot: Some(([-1.5, 1.0, 0.8], [1.0, 0.0, 0.0], 60.0)),
        ..ambient
    };
    r.check(behind, "room-spot-behind", 0, 0.001);
    // A directional light through the open front, shadowed by the precomputed visibility, at
    // two directions between stored ones.
    let sun = Room {
        spot: None,
        sun: Some((40.0, 25.0)),
        ..behind
    };
    r.check(sun, "room-directional", 0, 0.001);
    r.check(
        Room {
            sun: Some((57.0, -33.0)),
            ..sun
        },
        "room-directional-turned",
        0,
        0.001,
    );
    // A new directional light without shadows (Light.shadows None) at the first direction: its
    // realtime GI is shadowed all the same.
    r.check(sun, "room-directional-noshadows", 0, 0.001);
    // The environment alone (the panel's emission set to black): a gradient ambient (its faces
    // flat, so their texel order does not matter here).
    let gradient = Room {
        sun: None,
        panel_set_emissive: Some([0.0; 3]),
        gradient: Some([[0.5, 0.6, 0.9], [0.4, 0.35, 0.3], [0.15, 0.12, 0.1]]),
        ..sun
    };
    r.check(gradient, "room-gradient", 0, 0.001);
    // A cube set by a script, whose faces are not flat: the order of a face's texels matters.
    let cube = Room {
        cube: true,
        ..gradient
    };
    r.check(cube, "room-envdata", 0, 0.001);
    // The ambient color again, as the skybox ambient mode without a skybox reads it.
    let flat = Room {
        ambient: [0.5, 0.6, 0.9],
        gradient: None,
        cube: false,
        ..cube
    };
    r.check(flat, "room-sky-none", 0, 0.001);
}

/// The Room as the probe's light delegate cases load it again (its materials as the cases before
/// left them: the left wall blue, the panel's material emission (3, 0, 3)), its point light of
/// `range` and `falloff` (at `height`, else its own) solved until converged; with `before`, after
/// one update at the light's own range of 10 and place. Returns the values outside the
/// comparator's tolerance and our sum over the Editor's.
fn delegate_room(
    case: &str,
    falloff: Falloff,
    range: f32,
    height: Option<f32>,
    before: bool,
) -> (usize, f64) {
    let room = Room {
        left: [0.1, 0.1, 0.8],
        left_rendered: [0.1, 0.1, 0.8],
        panel_emission: [3.0, 0.0, 3.0],
        ..BASE
    };
    let mut r = Replay::new();
    r.set(room);
    let light = |range: f32, position: [f32; 3]| Light {
        color: [1.0, 0.95, 0.85].map(|c: f32| gamma_to_linear(c * room.intensity * room.bounce)),
        kind: LightKind::Point {
            position,
            range,
            falloff: FalloffTable::of(falloff, range),
        },
    };
    if before {
        r.solver.set_lights(&[light(10.0, room.light)]).unwrap();
        r.solver.update();
    }
    let mut position = room.light;
    if let Some(h) = height {
        position[1] = h;
    }
    r.solver.set_lights(&[light(range, position)]).unwrap();
    r.converge();
    let (width, texels) = reference(case);
    let t = &r.solver.system().transport;
    let (mut fails, mut ours, mut theirs) = (0, 0f64, 0f64);
    for y in 0..t.height as usize {
        for x in 0..t.width as usize {
            let e = texels[y * width + x];
            if e[3] <= 0.0 {
                continue;
            }
            let got = crate::solver::decode_rgb9e5(r.solver.encoded()[y * t.width as usize + x]);
            for k in 0..3 {
                fails += ((got[k] - e[k]).abs() > 0.02 + 0.05 * e[k].abs()) as usize;
                ours += got[k] as f64;
                theirs += e[k] as f64;
            }
        }
    }
    (fails, ours / theirs)
}

#[test]
fn a_loaded_room_is_solved_first_with_what_the_next_frame_sets() {
    // The light delegate cases change the point light's range, or move it, in the frame after
    // the Room loads. Solved from that state the Editor's lightmaps are met cleanly; solved once
    // before with the light as it loaded, the update threshold keeps part of that light (the
    // engine's lightmaps while a loaded scene's first frame solved it).
    let cases = [
        (
            "room-delegate-inversesquared",
            Falloff::InverseSquared,
            4.0,
            None,
        ),
        (
            "room-delegate-norange",
            Falloff::InverseSquaredNoRangeAttenuation,
            4.0,
            None,
        ),
        ("room-delegate-linear-range6", Falloff::Linear, 6.0, None),
        (
            "room-delegate-linear-near",
            Falloff::Linear,
            10.0,
            Some(3.6),
        ),
    ];
    for (case, falloff, range, height) in cases {
        let (fails, sum) = delegate_room(case, falloff, range, height, false);
        let (fails_before, sum_before) = delegate_room(case, falloff, range, height, true);
        eprintln!(
            "{case}: {fails} values off, sum {sum}; solved before: {fails_before}, {sum_before}"
        );
        assert!(
            fails == 0 && (1.0 - sum).abs() < 0.001,
            "{case}: {fails} {sum}"
        );
        // Solving with the scene's own light first drifts further from the Editor's converged
        // lightmap than waiting for the first frame's lights.
        let margin = if height.is_some() { 0.0 } else { 0.001 };
        assert!(
            (1.0 - sum_before).abs() > (1.0 - sum).abs() + margin,
            "{case}: {sum_before} {sum}"
        );
    }
    // Measured: the range-6 case 1.7% brighter than the Editor's when solved with the scene's
    // light first.
    let (fails, sum) = delegate_room(
        "room-delegate-linear-range6",
        Falloff::Linear,
        6.0,
        None,
        true,
    );
    assert!(fails >= 1 && sum > 1.01, "{fails} {sum}");
}

#[test]
fn a_threshold_of_zero_reaches_the_fixed_point() {
    // room-indirectscale's history (indirect scale 2 after the brighter bounce state) at
    // DynamicGI.updateThreshold 0 and 1 (tests/projects/realtimegi records both in RoomScaled and
    // RoomDirectional). At 0 the output is exactly twice the scale-1 fixed point, whatever the
    // state before; at the default of 1 parts keep some of the brighter state.
    let lit = Room {
        light: MOVED,
        intensity: 4.0,
        ..BASE
    };
    let run = |threshold: f32, before: Room, scale: f32| {
        let mut r = Replay::new();
        r.set(Room {
            threshold,
            ..before
        });
        r.converge();
        r.set(Room {
            threshold,
            indirect_scale: scale,
            ..lit
        });
        r.converge();
        r.solver.encoded().to_vec()
    };
    let bright = Room { bounce: 3.0, ..lit };
    let fixed = run(0.0, BASE, 1.0);
    // Texels more than 1% brighter than twice the scale-1 fixed point (RGB9E5 rounding lets the
    // updates stop at neighbouring values).
    let brighter = |texels: &[u32]| {
        texels
            .iter()
            .zip(&fixed)
            .filter(|&(&a, &b)| {
                let (a, b) = (
                    crate::solver::decode_rgb9e5(a),
                    crate::solver::decode_rgb9e5(b),
                );
                (0..3).any(|k| a[k] > 2.0 * b[k] * 1.01 + 1e-3)
            })
            .count()
    };
    let zero = brighter(&run(0.0, bright, 2.0));
    let kept = brighter(&run(1.0, bright, 2.0));
    eprintln!("texels kept brighter: {zero} at threshold 0, {kept} at 1");
    assert!(zero <= 10, "{zero} texels brighter at threshold 0");
    assert!(kept > 10 * zero.max(10), "{kept} texels kept brighter");
}

#[test]
fn a_threshold_of_zero_converges_at_a_scale_that_rounds() {
    // Every segment solved in every update, with drawn texels that RGB9E5 rounds after an
    // indirect scale of 1.5 (as RoomScaled's): the output still stops changing.
    let mut r = Replay::new();
    r.set(Room {
        threshold: 0.0,
        indirect_scale: 1.5,
        light: MOVED,
        ..BASE
    });
    r.converge();
}

#[test]
fn the_update_threshold_keeps_parts_that_changed_less() {
    // Converged from a brighter and from a darker state: at the default threshold of 1% the
    // outputs differ (parts whose inputs changed by less keep earlier lighting), at 0 they reach
    // the same fixed point (but for the drawn texels' quantization).
    let mut texels = Vec::new();
    for threshold in [1.0, 0.0] {
        let mut outputs = Vec::new();
        for start in [1.0, 3.0] {
            let mut r = Replay::new();
            r.set(Room {
                bounce: start,
                ..BASE
            });
            r.converge();
            r.set(Room {
                bounce: 2.0,
                threshold,
                ..BASE
            });
            r.converge();
            outputs.push(r.solver.encoded().to_vec());
        }
        texels.push(outputs);
    }
    // Texels more than 1/256 of their largest channel apart (one or two RGB9E5 mantissa steps:
    // the quantization of the drawn texels, which the bounce reads, leaves fixed points that
    // close to each other).
    let apart = |a: &[u32], b: &[u32]| {
        a.iter()
            .zip(b)
            .filter(|&(&a, &b)| {
                let (a, b) = (
                    crate::solver::decode_rgb9e5(a),
                    crate::solver::decode_rgb9e5(b),
                );
                let step = a.iter().chain(&b).fold(0f32, |m, &v| m.max(v)) / 256.0;
                (0..3).any(|k| (a[k] - b[k]).abs() > step + 1e-6)
            })
            .count()
    };
    assert!(apart(&texels[0][0], &texels[0][1]) > 100);
    assert_eq!(apart(&texels[1][0], &texels[1][1]), 0);
    // A threshold above the change of a part's inputs leaves it as it was.
    let mut r = Replay::new();
    r.set(BASE);
    r.converge();
    let before = r.solver.encoded().to_vec();
    r.set(Room {
        intensity: 2.02,
        threshold: 50.0,
        ..BASE
    });
    assert_eq!(r.solver.update(), 0);
    assert_eq!(r.solver.encoded(), &before[..]);
}

#[test]
fn reads_the_rooms_light_probe_transport() {
    let data = room_data();
    assert_eq!(data.probe_sets.len(), 1);
    let set = &data.probe_sets[0];
    assert_eq!(
        set.dependencies,
        vec![
            data.systems[0].input_hash,
            crate::data::ENVIRONMENT_ID,
            crate::data::ABSENT_ID
        ]
    );
    assert_eq!(set.probes.len(), 9);
    for p in &set.probes {
        assert_eq!(p.references.len(), p.weights.len());
        assert!(p.references.len() > 10);
    }
    // A probe set lit by a system the scene does not have fails.
    let mut other = set.clone();
    other.dependencies[0] = [7; 16];
    let solver = SystemSolver::new(Arc::new(data.systems[0].clone())).unwrap();
    assert!(ProbeSetSolver::new(Arc::new(other), std::slice::from_ref(&solver)).is_err());
}

#[test]
fn rgb9e5_round_trip() {
    use crate::solver::{decode_rgb9e5, encode_rgb9e5};
    for rgb in [
        [0.0, 0.0, 0.0],
        [1.0, 0.5, 0.25],
        [123.4, 0.001, 7.0],
        [0.01, 0.0134, 0.0331],
    ] {
        let back = decode_rgb9e5(encode_rgb9e5(rgb));
        let max = rgb[0].max(rgb[1]).max(rgb[2]);
        for k in 0..3 {
            assert!(
                (back[k] - rgb[k]).abs() <= max / 256.0,
                "{rgb:?} -> {back:?}"
            );
        }
    }
    assert_eq!(encode_rgb9e5([f32::NAN, -1.0, 0.0]), 0);
}

#[test]
fn malformed_data_fails_without_panicking() {
    let file = probe().join("Assets/Scenes/Room/LightingData.asset");
    let bytes = std::fs::read(file).unwrap();
    let serialized = unbound_assets::serialized::SerializedFile::parse(&bytes).unwrap();
    let object = serialized.read(112000000).unwrap();
    let bundle_bytes = match object.get("m_EnlightenData") {
        Some(unbound_yaml::Value::Bytes(bytes)) => bytes.clone(),
        Some(unbound_yaml::Value::Scalar(payload)) => (0..payload.len() / 2)
            .map(|k| u8::from_str_radix(&payload[2 * k..2 * k + 2], 16).unwrap())
            .collect(),
        other => panic!("unexpected m_EnlightenData: {other:?}"),
    };
    let bundle = unbound_assets::bundle::Bundle::parse(&bundle_bytes).unwrap();
    for f in &bundle.files {
        let full = &f.data;
        // Every truncation and a changed version are errors, never panics.
        for cut in [0, 8, 24, full.len() / 3, full.len() / 2, full.len() - 1] {
            let part = &full[..cut];
            let _ = crate::data::read_input_samples(part);
            let _ = crate::data::read_transport(part);
            let _ = crate::data::read_cluster_materials(part, 52, 52);
            let _ = crate::data::read_probe_set([0; 16], part);
        }
        if f.path.ends_with(".rpc.ref") {
            assert!(crate::data::read_probe_set([0; 16], full).is_ok());
            // A coefficient order outside the scale table fails.
            let mut other = full.clone();
            other[0x44] = 9;
            assert!(crate::data::read_probe_set([0; 16], &other).is_err());
        }
        if f.path.ends_with(".rsc.ref") {
            // The transport's width cut to 10 leaves texels outside it.
            let mut other = full.clone();
            other[80..82].copy_from_slice(&10u16.to_le_bytes());
            let error = crate::data::read_transport(&other).unwrap_err().to_string();
            assert!(error.contains("outside 10x52"), "{error}");
            // Blocks that cannot be (more block copies than copies, here) leave the lightmap's
            // data as it is and the system without a directionality.
            let whole = crate::data::read_transport(full).unwrap();
            assert!(whole.block_error.is_none());
            assert!(whole.segments.iter().all(|s| !s.block_normals.is_empty()));
            let mut other = full.clone();
            other[102..104].copy_from_slice(&1u16.to_le_bytes());
            let read = crate::data::read_transport(&other).unwrap();
            let error = read.block_error.clone().unwrap();
            assert!(error.contains("block copies"), "{error}");
            assert!(read.segments.iter().all(|s| s.block_normals.is_empty()
                && s.block_directions.is_empty()
                && s.block_copies == 0));
            assert!(read.block_neighbours.is_empty());
            assert_eq!(read.segments.len(), whole.segments.len());
            for (a, b) in read.segments.iter().zip(&whole.segments) {
                assert_eq!((&a.weights, &a.texels), (&b.weights, &b.texels));
            }
            // More blocks than texels cannot be: the block count places the lightmap's data too.
            let mut other = full.clone();
            let texels = u16::from_le_bytes([other[96], other[97]]);
            other[98..100].copy_from_slice(&(texels + 1).to_le_bytes());
            let error = crate::data::read_transport(&other).unwrap_err().to_string();
            assert!(error.contains("blocks for"), "{error}");
            // An odd width leaves the last column's texels outside it.
            let mut other = full.clone();
            other[80..82].copy_from_slice(&51u16.to_le_bytes());
            let error = crate::data::read_transport(&other).unwrap_err().to_string();
            assert!(error.contains("outside 51x52"), "{error}");
            let mut system = room_data().systems[0].clone();
            system.transport = read;
            let mut solver = SystemSolver::new(Arc::new(system)).unwrap();
            let error = solver.set_directional(true).unwrap_err().to_string();
            assert!(error.contains("no directionality"), "{error}");
            assert!(solver.directionality().is_none());
            solver.update();
        }
        if f.path.ends_with(".iws.ref") {
            let mut other = full.clone();
            other[4] = other[4].wrapping_add(1);
            assert!(crate::data::read_input_samples(&other).is_err());
        }
    }
}

/// The Room system's renderer index (within the system) of scene object `object`.
fn renderer_of(data: &Precomputed, object: i64) -> usize {
    data.renderers[..data.systems[0].renderer_count]
        .iter()
        .position(|&(o, _)| o == object)
        .unwrap()
}

/// Clusters whose points all belong to renderer `renderer`.
fn clusters_of(system: &System, renderer: usize) -> Vec<usize> {
    let m = &system.materials;
    (0..system.input.clusters())
        .filter(|&c| {
            let groups = &m.groups[m.cluster_groups[c] as usize..m.cluster_groups[c + 1] as usize];
            !groups.is_empty()
                && groups
                    .iter()
                    .all(|&(i, _)| m.instance_renderers[i as usize] as usize == renderer)
        })
        .collect()
}

#[test]
fn cluster_albedo_follows_the_root_mean_square_model() {
    let data = room_data();
    let system = Arc::new(data.systems[0].clone());
    let t = &system.transport;
    // Texels alternate between black and white: the mean of the squares is 1/2 where a cluster's
    // samples weigh both equally, never the mean of the bytes.
    let texels = (t.width * t.height) as usize;
    let mut albedo = vec![0u8; 4 * texels];
    for (k, texel) in albedo.chunks_exact_mut(4).enumerate() {
        let v = if (k + k / t.width as usize) % 2 == 0 {
            255
        } else {
            0
        };
        texel.copy_from_slice(&[v, v, v, 255]);
    }
    let mut solver = SystemSolver::new(system.clone()).unwrap();
    solver.set_albedo(&albedo).unwrap();
    let m = &system.materials;
    for c in 0..system.input.clusters() {
        let (mut sum, mut points) = (0.0f64, 0u32);
        for g in m.cluster_groups[c] as usize..m.cluster_groups[c + 1] as usize {
            points += m.groups[g].1 as u32;
            for &((x, y), w) in
                &m.samples[m.group_samples[g] as usize..m.group_samples[g + 1] as usize]
            {
                let v = albedo[4 * (y as usize * t.width as usize + x as usize)] as f64 / 255.0;
                sum += w as f64 * v * v;
            }
        }
        let byte = ((sum / points.max(1) as f64).sqrt() * 255.0 + 0.5).floor() / 255.0;
        let got = solver.cluster_materials().0[c][0] as f64;
        assert!(
            (got - byte * byte).abs() < 1e-6,
            "cluster {c}: {got} vs {}",
            byte * byte
        );
    }
    // Mixed clusters exist: the rule is not a plain copy of one texel.
    assert!(
        solver
            .cluster_materials()
            .0
            .iter()
            .any(|a| a[0] > 0.2 && a[0] < 0.8),
        "no cluster mixes black and white texels"
    );
}

#[test]
fn set_emissive_keeps_a_renderers_color_over_later_textures() {
    let data = room_data();
    let system = Arc::new(data.systems[0].clone());
    let panel = renderer_of(&data, PANEL);
    let floor = renderer_of(&data, 152063223);
    let texels = (system.transport.width * system.transport.height) as usize;
    let uniform = |rgb: [f32; 3]| {
        (0..texels)
            .flat_map(|_| [rgb[0], rgb[1], rgb[2], 1.0])
            .collect::<Vec<f32>>()
    };
    let mut solver = SystemSolver::new(system.clone()).unwrap();
    solver.set_emission(&uniform([0.5, 0.25, 0.125])).unwrap();
    let panel_clusters = clusters_of(&system, panel);
    let floor_clusters = clusters_of(&system, floor);
    assert!(!panel_clusters.is_empty() && !floor_clusters.is_empty());
    for &c in &panel_clusters {
        assert_eq!(solver.cluster_materials().1[c], [0.5, 0.25, 0.125]);
    }
    solver
        .set_renderer_emission(panel, [0.0, 3.0, 3.0])
        .unwrap();
    // A material change after it (the texture rendered again) keeps the renderer's own color
    // (measured for the renderer itself); other renderers take the new texture (Unbound's
    // model: the probe changes the panel alone).
    solver.set_emission(&uniform([1.0, 0.0, 1.0])).unwrap();
    for &c in &panel_clusters {
        assert_eq!(solver.cluster_materials().1[c], [0.0, 3.0, 3.0]);
    }
    for &c in &floor_clusters {
        assert_eq!(solver.cluster_materials().1[c], [1.0, 0.0, 1.0]);
    }
    // Emission is kept as a half float.
    solver.set_emission(&uniform([0.1, 1e9, -1.0])).unwrap();
    let e = solver.cluster_materials().1[floor_clusters[0]];
    assert_eq!(e, [half::f16::from_f32(0.1).to_f32(), 65504.0, 0.0]);
    solver.set_emission(&uniform([f32::NAN, 1.0, 1.0])).unwrap();
    assert_eq!(
        solver.cluster_materials().1[floor_clusters[0]],
        [0.0, 1.0, 1.0]
    );
    assert!(solver.set_renderer_emission(99, [0.0; 3]).is_err());
}

#[test]
fn material_textures_of_another_size_fail() {
    let data = room_data();
    let mut solver = SystemSolver::new(Arc::new(data.systems[0].clone())).unwrap();
    assert!(solver.set_albedo(&[0u8; 16]).is_err());
    assert!(solver.set_emission(&[0f32; 16]).is_err());
}

/// Unity's built-in Cube: positions, lightmap UVs (UV2) and triangles.
const CUBE_POSITIONS: [[f32; 3]; 24] = [
    [0.5, -0.5, 0.5],
    [-0.5, -0.5, 0.5],
    [0.5, 0.5, 0.5],
    [-0.5, 0.5, 0.5],
    [0.5, 0.5, -0.5],
    [-0.5, 0.5, -0.5],
    [0.5, -0.5, -0.5],
    [-0.5, -0.5, -0.5],
    [0.5, 0.5, 0.5],
    [-0.5, 0.5, 0.5],
    [0.5, 0.5, -0.5],
    [-0.5, 0.5, -0.5],
    [0.5, -0.5, -0.5],
    [0.5, -0.5, 0.5],
    [-0.5, -0.5, 0.5],
    [-0.5, -0.5, -0.5],
    [-0.5, -0.5, 0.5],
    [-0.5, 0.5, 0.5],
    [-0.5, 0.5, -0.5],
    [-0.5, -0.5, -0.5],
    [0.5, -0.5, -0.5],
    [0.5, 0.5, -0.5],
    [0.5, 0.5, 0.5],
    [0.5, -0.5, 0.5],
];
const CUBE_UV2: [[f32; 2]; 24] = [
    [0.6909865, 0.3471644],
    [0.9966581, 0.3471644],
    [0.6909865, 0.65283585],
    [0.9966581, 0.65283585],
    [0.3097273, 0.34716424],
    [0.0040557664, 0.34716424],
    [0.34716424, 0.65283585],
    [0.65283585, 0.65283585],
    [0.3097273, 0.65283585],
    [0.0040557664, 0.65283585],
    [0.34716424, 0.34716424],
    [0.65283585, 0.34716424],
    [0.34716424, 0.0040557664],
    [0.34716424, 0.3097273],
    [0.65283585, 0.3097273],
    [0.65283585, 0.0040557664],
    [0.6902728, 0.3097273],
    [0.99594426, 0.3097273],
    [0.99594426, 0.0040557664],
    [0.6902728, 0.0040557664],
    [0.3097273, 0.0040557664],
    [0.0040557664, 0.0040557664],
    [0.0040557664, 0.3097273],
    [0.3097273, 0.3097273],
];
const CUBE_TRIANGLES: [[u32; 3]; 12] = [
    [0, 2, 3],
    [0, 3, 1],
    [8, 4, 5],
    [8, 5, 9],
    [10, 6, 7],
    [10, 7, 11],
    [12, 13, 14],
    [12, 14, 15],
    [16, 17, 18],
    [16, 18, 19],
    [20, 21, 22],
    [20, 22, 23],
];

fn cube_uvs(scale: [f32; 3], pixel_size: f32) -> crate::realtime_uv::Output {
    let positions: Vec<[f32; 3]> = CUBE_POSITIONS
        .iter()
        .map(|p| [p[0] * scale[0], p[1] * scale[1], p[2] * scale[2]])
        .collect();
    crate::realtime_uv::realtime_uvs(&crate::realtime_uv::Input {
        positions: &positions,
        uvs: &CUBE_UV2,
        triangles: &CUBE_TRIANGLES,
        pixel_size,
        min_chart_texels: 4,
        charts: crate::realtime_uv::Charts::Preserved,
    })
    .unwrap()
}

#[test]
fn realtime_uvs_match_the_precomputed_layout() {
    let data = room_data();
    let system = &data.systems[0];
    let mut sizes = Vec::new();
    let names = renderer_names("Room");
    for (k, &(object, _)) in data.renderers.iter().enumerate() {
        let scale = ROOM_SHAPES
            .iter()
            .find(|r| r.0 == names[&object])
            .unwrap()
            .1;
        // Realtime resolution 2 texels per unit.
        let out = cube_uvs(scale, 0.5);
        crate::realtime_uv::check_layout(system, data.renderer_st[k], &out).unwrap();
        sizes.push((object, out.width, out.height));
        // Every chart's vertices lie half a texel inside its rectangle (its texel centres
        // inside the chart).
        assert_eq!(out.charts.len(), 6);
        for (c, tri) in CUBE_TRIANGLES.chunks(2).enumerate() {
            let rect = out.charts[c].rect;
            for &v in tri.iter().flatten() {
                let uv = out.uvs[v as usize];
                let p = [uv[0] * out.width as f32, uv[1] * out.height as f32];
                for k in 0..2 {
                    let (lo, hi) = (rect[k] as f32 + 0.5, (rect[k] + rect[k + 2]) as f32 - 0.5);
                    assert!(
                        (p[k] - lo).abs() < 1e-3 || (p[k] - hi).abs() < 1e-3,
                        "chart {c}: {p:?} in {rect:?}"
                    );
                }
            }
        }
    }
    // The floor's 6 m faces take 14x14 texels, its thin faces the minimum 4x4.
    assert!(sizes.contains(&(152063223, 18, 28)));
    assert!(sizes.contains(&(973394265, 8, 12)));
    assert!(sizes.contains(&(308039783, 16, 24)));
    // A control: at twice the resolution the floor no longer fits its precomputed layout.
    let k = data
        .renderers
        .iter()
        .position(|r| r.0 == 152063223)
        .unwrap();
    let error = crate::realtime_uv::check_layout(
        system,
        data.renderer_st[k],
        &cube_uvs([6.0, 0.2, 6.0], 0.25),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("realtime lightmap UVs of"), "{error}");
}

#[test]
fn realtime_uvs_of_irregular_meshes() {
    use crate::realtime_uv::{Input, realtime_uvs};
    // A 4 x 1 m quad whose UVs span 2 x 1: one chart, scaled to its area (2.83 m by 1.41 m in
    // UV proportions), its sides snapped to whole blocks separately.
    let positions = [
        [0.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [4.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
    ];
    let uvs = [[0.0, 0.0], [0.5, 0.0], [0.5, 0.25], [0.0, 0.25]];
    let triangles = [[0, 1, 2], [0, 2, 3]];
    let out = realtime_uvs(&Input {
        positions: &positions,
        uvs: &uvs,
        triangles: &triangles,
        pixel_size: 0.5,
        min_chart_texels: 4,
        charts: crate::realtime_uv::Charts::Preserved,
    })
    .unwrap();
    // At 2 texels per metre (1 block): 2.83 + 0.5 -> 4 blocks, 1.41 + 0.5 -> 2 blocks.
    assert_eq!((out.width, out.height), (8, 4));
    // A chart of no world area is a point: one block; an unused vertex stays at 0.
    let positions = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [5.0, 5.0, 5.0],
    ];
    let uvs = [[0.0, 0.0], [0.5, 0.0], [1.0, 0.0], [0.3, 0.3]];
    let out = realtime_uvs(&Input {
        positions: &positions,
        uvs: &uvs,
        triangles: &[[0, 1, 2]],
        pixel_size: 0.5,
        min_chart_texels: 4,
        charts: crate::realtime_uv::Charts::Preserved,
    })
    .unwrap();
    assert_eq!((out.width, out.height), (2, 2));
    assert_eq!(out.uvs[3], [0.0, 0.0]);
    // Vertices with one position and UV join their triangles into one chart.
    let positions = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0],
    ];
    let uvs = [
        [0.0, 0.0],
        [1.0, 0.0],
        [1.0, 1.0],
        [1.0, 1.0],
        [0.0, 1.0],
        [0.0, 0.0],
    ];
    let out = realtime_uvs(&Input {
        positions: &positions,
        uvs: &uvs,
        triangles: &[[0, 1, 2], [3, 4, 5]],
        pixel_size: 0.1,
        min_chart_texels: 4,
        charts: crate::realtime_uv::Charts::Preserved,
    })
    .unwrap();
    assert_eq!(out.charts.len(), 1);
    // Malformed input fails without panicking.
    assert!(
        realtime_uvs(&Input {
            positions: &positions,
            uvs: &uvs,
            triangles: &[[0, 1, 9]],
            pixel_size: 0.1,
            min_chart_texels: 4,
            charts: crate::realtime_uv::Charts::Preserved
        })
        .is_err()
    );
    assert!(
        realtime_uvs(&Input {
            positions: &positions,
            uvs: &uvs[..2],
            triangles: &[[0, 1, 2]],
            pixel_size: 0.1,
            min_chart_texels: 4,
            charts: crate::realtime_uv::Charts::Preserved
        })
        .is_err()
    );
    let nan = [[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
    assert!(
        realtime_uvs(&Input {
            positions: &nan,
            uvs: &uvs[..3],
            triangles: &[[0, 1, 2]],
            pixel_size: 0.1,
            min_chart_texels: 4,
            charts: crate::realtime_uv::Charts::Preserved
        })
        .is_err()
    );
    assert!(
        realtime_uvs(&Input {
            positions: &positions,
            uvs: &uvs,
            triangles: &[[0, 1, 2]],
            pixel_size: 0.0,
            min_chart_texels: 4,
            charts: crate::realtime_uv::Charts::Preserved
        })
        .is_err()
    );
    // A sliver of UV area on a large face would need a chart larger than the largest UV space:
    // it fails before any mask is made.
    let sliver = [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [0.0, 0.0, 100.0]];
    let thin = [[0.0, 0.0], [1.0, 0.0], [0.0, 1e-6]];
    let error = realtime_uvs(&Input {
        positions: &sliver,
        uvs: &thin,
        triangles: &[[0, 1, 2]],
        pixel_size: 0.5,
        min_chart_texels: 4,
        charts: crate::realtime_uv::Charts::Preserved,
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("more than 512"), "{error}");
}

/// Unity's built-in Plane: 10 x 10 m on XZ in 10 x 10 cells, UVs 0..1 (no UV2).
fn plane() -> (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[u32; 3]>) {
    let (mut positions, mut uvs, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    for z in 0..=10 {
        for x in 0..=10 {
            let (u, v) = (x as f32 / 10.0, z as f32 / 10.0);
            positions.push([5.0 - 10.0 * u, 0.0, 5.0 - 10.0 * v]);
            uvs.push([u, v]);
        }
    }
    for z in 0..10u32 {
        for x in 0..10u32 {
            let i = z * 11 + x;
            triangles.push([i, i + 11, i + 12]);
            triangles.push([i, i + 12, i + 1]);
        }
    }
    (positions, uvs, triangles)
}

#[test]
fn realtime_uvs_of_another_scene_match_its_layout() {
    // tests/projects/lightingassets Realtime: a plane and three boxes of other sizes, realtime
    // resolution 2.
    let file = probe().join("../lightingassets/Assets/Scenes/Realtime/LightingData.asset");
    let bytes = std::fs::read(file).unwrap();
    let serialized = unbound_assets::serialized::SerializedFile::parse(&bytes).unwrap();
    let data = read_precomputed(&serialized.read(112000000).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(data.systems.len(), 1);
    let system = &data.systems[0];
    assert_eq!((system.transport.width, system.transport.height), (36, 42));
    let (positions, uvs, triangles) = plane();
    for (k, &(object, _)) in data.renderers.iter().enumerate() {
        let out = match object {
            333140154 => crate::realtime_uv::realtime_uvs(&crate::realtime_uv::Input {
                positions: &positions,
                uvs: &uvs,
                triangles: &triangles,
                pixel_size: 0.5,
                min_chart_texels: 4,
                charts: crate::realtime_uv::Charts::Preserved,
            })
            .unwrap(),
            859734017 => cube_uvs([0.2, 3.0, 6.0], 0.5),
            992040430 => cube_uvs([6.0, 3.0, 0.2], 0.5),
            1785088137 => cube_uvs([0.6, 1.2, 0.6], 0.5),
            other => panic!("unknown renderer {other}"),
        };
        crate::realtime_uv::check_layout(system, data.renderer_st[k], &out)
            .unwrap_or_else(|e| panic!("renderer {object}: {e:#}"));
    }
    // The solver runs on it too.
    let mut solver = SystemSolver::new(Arc::new(system.clone())).unwrap();
    solver
        .set_environment(&[[0.1; 3]; crate::data::ENVIRONMENT_VALUES])
        .unwrap();
    // The first update solves every segment; the updates then stop solving.
    assert_eq!(solver.update(), system.transport.segments.len());
    assert!((0..100).any(|_| solver.update() == 0));
    assert!(solver.encoded().iter().any(|&t| t != 0));
}

/// Per scene renderer object file id, its GameObject's name (from the scene's text YAML).
fn renderer_names(scene: &str) -> std::collections::HashMap<i64, String> {
    let text =
        std::fs::read_to_string(probe().join(format!("Assets/Scenes/{scene}.unity"))).unwrap();
    let mut owners = std::collections::HashMap::new();
    let mut names = std::collections::HashMap::new();
    for doc in text.split("--- !u!").skip(1) {
        let header = doc.lines().next().unwrap();
        let (class, id) = header.split_once(" &").unwrap();
        let id: i64 = id.split_whitespace().next().unwrap().parse().unwrap();
        let field = |key: &str| {
            doc.lines()
                .find_map(|l| l.trim().strip_prefix(key))
                .map(str::trim)
        };
        match class {
            "1" => {
                names.insert(id, field("m_Name:").unwrap().to_string());
            }
            "23" => {
                let owner = field("m_GameObject: {fileID:").unwrap();
                owners.insert(
                    id,
                    owner.trim_end_matches('}').trim().parse::<i64>().unwrap(),
                );
            }
            _ => {}
        }
    }
    owners
        .into_iter()
        .map(|(renderer, go)| (renderer, names[&go].clone()))
        .collect()
}

#[test]
fn a_scene_of_two_systems_converges_as_the_editors() {
    // RoomSystems: the Room with the left and right walls and the panel in a second system
    // (System Tag 1), each system's transport referencing the other's values.
    let data = scene_data("RoomSystems");
    assert_eq!(data.systems.len(), 2);
    for (k, s) in data.systems.iter().enumerate() {
        let other = data.systems[1 - k].input_hash;
        assert!(
            s.transport.dependencies.contains(&other),
            "system {k} does not reference the other"
        );
    }
    let scene: Vec<Arc<System>> = data.systems.iter().cloned().map(Arc::new).collect();
    let (fails, total) = roomsystems_base(&data, &scene);
    assert!(total > 4000, "{total} values");
    assert_eq!(fails, 0, "{fails} values outside the tolerance");
}

/// The systems of RoomSystems lit as in `roomsystems-base` and converged, against the Editor's:
/// (values outside the probe comparator's tolerance, values compared).
fn roomsystems_base(data: &Precomputed, scene: &[Arc<System>]) -> (usize, usize) {
    let names = renderer_names("RoomSystems");
    let mut solvers: Vec<SystemSolver> = scene
        .iter()
        .map(|s| SystemSolver::new_in_scene(s.clone(), scene).unwrap())
        .collect();
    let white = [0.8, 0.8, 0.8];
    for (solver, system) in solvers.iter_mut().zip(scene) {
        let colors: Vec<([f32; 3], [f32; 3])> = data.renderers[system.first_renderer..]
            [..system.renderer_count]
            .iter()
            .map(|(object, _)| match names[object].as_str() {
                "Panel" => ([0.2, 0.2, 0.2], BASE.panel_emission),
                "Left" => (BASE.left, [0.0; 3]),
                "Right" => ([0.1, 0.8, 0.1], [0.0; 3]),
                _ => (white, [0.0; 3]),
            })
            .collect();
        let (albedo, emission) = material_textures(system, &colors);
        solver.set_albedo(&albedo).unwrap();
        solver.set_emission(&emission).unwrap();
        solver.set_environment(&environment(&BASE)).unwrap();
        solver
            .set_lights(&[Light {
                color: [1.0, 0.95, 0.85].map(|c: f32| gamma_to_linear(c * 2.0)),
                kind: LightKind::Point {
                    position: BASE.light,
                    range: 10.0,
                    falloff: FalloffTable::of(Falloff::Legacy, 10.0),
                },
            }])
            .unwrap();
    }
    let mut last: Vec<Vec<u32>> = solvers.iter().map(|s| s.encoded().to_vec()).collect();
    let mut converged = false;
    for _ in 0..1000 {
        for k in 0..solvers.len() {
            crate::solver::update_in(&mut solvers, k);
        }
        let now: Vec<Vec<u32>> = solvers.iter().map(|s| s.encoded().to_vec()).collect();
        if now == last {
            converged = true;
            break;
        }
        last = now;
    }
    assert!(converged);
    let (width, texels) = reference("roomsystems-base");
    let (mut fails, mut total) = (0, 0);
    for (solver, system) in solvers.iter().zip(scene) {
        let t = &system.transport;
        let (ox, oy) = (
            system.atlas_offset.0 as usize,
            system.atlas_offset.1 as usize,
        );
        for y in 0..t.height as usize {
            for x in 0..t.width as usize {
                let r = texels[(oy + y) * width + ox + x];
                if r[3] <= 0.0 {
                    continue;
                }
                let got = crate::solver::decode_rgb9e5(solver.encoded()[y * t.width as usize + x]);
                for k in 0..3 {
                    total += 1;
                    if (got[k] - r[k]).abs() > 0.02 + 0.05 * r[k].abs() {
                        fails += 1;
                    }
                }
            }
        }
    }
    eprintln!("roomsystems-base: {fails} of {total} values outside the tolerance");
    (fails, total)
}

#[test]
fn own_systems_of_a_scene_reference_each_other() {
    // RoomSystems made by Unbound's precompute (the Editor's layout of its two systems): each
    // system's rays meet the other's surfaces and its transport references the other's values,
    // and the light probes read both.
    use crate::precompute::{clusters, probes as own_probes, scene::Scene, transport, visibility};
    let data = scene_data("RoomSystems");
    let own: Vec<Vec<OwnInstance>> = (0..2)
        .map(|s| room_instances_in(&data, "RoomSystems", s))
        .collect();
    let instances: Vec<Vec<clusters::Instance>> = own
        .iter()
        .map(|system| {
            system
                .iter()
                .map(|i| clusters::Instance {
                    positions: &i.positions,
                    normals: &i.normals,
                    texels: &i.texels,
                    triangles: &CUBE_TRIANGLES,
                    cluster_size: 1.0,
                    modelling_tolerance: 0.01,
                })
                .collect()
        })
        .collect();
    let surroundings = clusters::surfaces(instances.iter().flatten());
    let clusterings: Vec<clusters::Clustering> = (0..2)
        .map(|s| {
            let t = &data.systems[s].transport;
            clusters::cluster_in(&instances[s], t.width, t.height, Some(&surroundings)).unwrap()
        })
        .collect();
    let scene = Scene::new(
        clusterings.iter().collect(),
        data.systems.iter().map(|s| s.input_hash).collect(),
    )
    .unwrap();
    let mut systems = Vec::new();
    for s in 0..2 {
        let mut system = data.systems[s].clone();
        let (w, h) = (system.transport.width, system.transport.height);
        system.transport = transport::transport(
            &instances[s],
            &scene,
            s,
            w,
            h,
            &system.chart_mask,
            transport::DEFAULT_SETTINGS,
        )
        .unwrap();
        system.visibility = Ok(visibility::visibility(&clusterings[s].input, &scene).unwrap());
        assert_eq!(
            system.transport.dependencies,
            vec![
                crate::data::ENVIRONMENT_ID,
                data.systems[s].input_hash,
                data.systems[1 - s].input_hash
            ]
        );
        // References to the other system's values (dependency 2).
        let other = system
            .transport
            .segments
            .iter()
            .flat_map(|g| &g.references)
            .filter(|r| r.0 == 2)
            .count();
        assert!(
            other > 0,
            "system {s} references none of the other's values"
        );
        system.input = clusterings[s].input.clone();
        system.materials = clusterings[s].materials.clone();
        systems.push(Arc::new(system));
    }
    // The directional lights' visibility of the Editor's own points through both systems'
    // surfaces against the Editor's stored values (through a system's own surfaces alone 82%
    // and 69% are).
    for s in 0..2 {
        let editor = &data.systems[s];
        let ours = visibility::visibility(&editor.input, &scene).unwrap();
        let (same, near, total) = visibility_agreement(
            &ours,
            editor.visibility.as_ref().unwrap(),
            editor.input.clusters(),
        );
        eprintln!("system {s} visibility: {same} of {total} the Editor's, {near} within one step");
        // Measured: 99.2% and 99.0%.
        assert!(same * 1000 >= total * 985, "system {s}: {same} of {total}");
    }
    let set = own_probes::probe_set(
        &ROOM_PROBES,
        &scene,
        data.probe_sets[0].hash,
        own_probes::DEFAULT_PROBE_RAYS,
        own_probes::PROBE_BUDGET,
    )
    .unwrap();
    assert_eq!(set.dependencies.len(), 3);
    // Per probe the share of its light (band 0) each source gives, against the Editor's (the
    // sources by their ids: the Editor lists them in another order).
    let shares = |set: &crate::data::ProbeSet, p: usize| -> Vec<([u8; 16], f32)> {
        let mut out: Vec<([u8; 16], f32)> = set.dependencies.iter().map(|&id| (id, 0.0)).collect();
        for (r, w) in set.probes[p].references.iter().zip(&set.probes[p].weights) {
            out[r.0 as usize].1 += w[0];
        }
        out
    };
    let mut worst = 0f32;
    for p in 0..ROOM_PROBES.len() {
        let theirs = shares(&data.probe_sets[0], p);
        for (id, share) in shares(&set, p) {
            assert!(share > 0.0, "probe {p} reads nothing of {id:?}");
            let editor = theirs.iter().find(|t| t.0 == id).unwrap().1;
            worst = worst.max((share - editor).abs());
        }
    }
    eprintln!("probe sources: shares within {worst} of the Editor's");
    // Measured: within 0.003.
    assert!(worst < 0.005, "{worst}");
    let solvers: Vec<SystemSolver> = systems
        .iter()
        .map(|s| SystemSolver::new_in_scene(s.clone(), &systems).unwrap())
        .collect();
    ProbeSetSolver::new(Arc::new(set), &solvers).unwrap();
    let (fails, total) = roomsystems_base(&data, &systems);
    // Measured: 33 of 5070 (the Editor's own data: none; the Room's base case with Unbound's
    // precompute: 75).
    assert!(
        total > 4000 && fails * 100 <= 33 * 115,
        "{fails} of {total}"
    );
}

#[test]
fn references_to_systems_outside_the_scene_fail() {
    // RoomSystems' first system alone: its transport, and the probe set, read the second.
    let file = probe().join("Assets/Scenes/RoomSystems/LightingData.asset");
    let bytes = std::fs::read(file).unwrap();
    let serialized = unbound_assets::serialized::SerializedFile::parse(&bytes).unwrap();
    let data = read_precomputed(&serialized.read(112000000).unwrap())
        .unwrap()
        .unwrap();
    let scene: Vec<Arc<System>> = data.systems.iter().cloned().map(Arc::new).collect();
    let alone = std::slice::from_ref(&scene[0]);
    let error = SystemSolver::new_in_scene(scene[0].clone(), alone)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("another scene"), "{error}");
    let error = SystemSolver::new(scene[0].clone())
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("another scene"), "{error}");
    // With both systems the probe set resolves; with one, it fails.
    let solvers: Vec<SystemSolver> = scene
        .iter()
        .map(|s| SystemSolver::new_in_scene(s.clone(), &scene).unwrap())
        .collect();
    let set = Arc::new(data.probe_sets[0].clone());
    assert!(ProbeSetSolver::new(set.clone(), &solvers).is_ok());
    let error = ProbeSetSolver::new(set, &solvers[..1])
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("another scene"), "{error}");
    // A reference past the other system's values fails.
    let mut short = (*scene[1]).clone();
    short.input.tree_children.clear();
    short.input.tree_weights.clear();
    short.input.cluster_points.truncate(2);
    let shortened = vec![scene[0].clone(), Arc::new(short)];
    let error = SystemSolver::new_in_scene(scene[0].clone(), &shortened)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("a transport reference to value"), "{error}");
}

#[test]
fn a_directional_scene_solves_the_editors_directionality() {
    // RoomDirectional: the Room with directional realtime lightmaps, through the probe's cases.
    let mut r = Replay::scene("RoomDirectional");
    r.solver.set_directional(true).unwrap();
    let moved = Room {
        light: MOVED,
        ..BASE
    };
    let bright = Room {
        bounce: 3.0,
        ..moved
    };
    let scaled = Room {
        indirect_scale: 2.0,
        ..moved
    };
    let cases = [
        (None, BASE, "roomdirectional-base"),
        (None, moved, "roomdirectional-moved"),
        (Some(bright), scaled, "roomdirectional-indirectscale"),
        (
            Some(bright),
            Room {
                threshold: 0.0,
                ..scaled
            },
            "roomdirectional-threshold0",
        ),
        // Hardly any light (no light on, the panel black, a dark ambient color): the directions
        // of the texels that receive less than 0.001 shorten.
        (
            None,
            Room {
                point_light: false,
                panel_set_emissive: Some([0.0; 3]),
                ambient: [0.02, 0.025, 0.03],
                ..moved
            },
            "roomdirectional-dim",
        ),
    ];
    for (before, room, case) in cases {
        if let Some(before) = before {
            r.set(before);
            r.converge();
        }
        r.check(room, case, 0, 0.001);
        let (width, texels) = reference_file(&format!("{case}.dir"));
        let t = &r.solver.system().transport;
        let ours = r.solver.directionality().unwrap();
        let (mut total, mut off, mut worst, mut sum) = (0, 0, 0f32, 0f32);
        for y in 0..t.height as usize {
            for x in 0..t.width as usize {
                let e = texels[y * width + x];
                if e[3] <= 0.0 {
                    continue;
                }
                let got = ours[y * t.width as usize + x];
                for k in 0..4 {
                    let d = (got[k] as f32 - e[k] * 255.0).abs();
                    total += 1;
                    sum += d;
                    worst = worst.max(d);
                    if d > 2.5 {
                        off += 1;
                        eprintln!(
                            "  {case} ({x},{y}) channel {k}: {} vs {}",
                            got[k],
                            e[k] * 255.0
                        );
                    }
                }
            }
        }
        let mean = sum / total as f32;
        eprintln!(
            "{case}.dir: {off} of {total} values more than 2/255 off, worst {worst}, mean {mean}"
        );
        // Every covered texel's four channels within 2/255 of the Editor's, < 0.1/255 on average.
        assert!(total > 6000, "{case}: {total} values");
        assert_eq!(off, 0, "{case}: {off} directionality values off");
        assert!(
            worst < 2.5 && mean < 0.1,
            "{case}: worst {worst}, mean {mean}"
        );
    }
    // The other scenes' lightmaps have the same data: a system is directional when asked to be.
    let mut room = Replay::new();
    assert!(room.solver.directionality().is_none());
    room.solver.set_directional(true).unwrap();
    room.set(BASE);
    room.converge();
    assert!(
        room.solver
            .directionality()
            .unwrap()
            .iter()
            .any(|t| t[3] != 0)
    );
    room.solver.set_directional(false).unwrap();
    assert!(room.solver.directionality().is_none());
}

/// The span of a chart panel's plane that its lightmap UVs map to 0..1, in metres.
const PANEL_UV_SPAN: f32 = 8.0;

/// A flat panel of tests/projects/realtimegi's RoomCharts scene (RealtimeGISetup.Panel): the
/// solid cells (`#`) of a grid over `xs` x `ys` (metres; `rows` from the top one down), which
/// share their corners and so make one chart, and loose plates (x, y, width, height), each a
/// chart of its own. Lightmap UVs are the positions over `PANEL_UV_SPAN`.
fn panel(
    xs: &[f32],
    ys: &[f32],
    rows: &[&str],
    plates: &[[f32; 4]],
) -> (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[u32; 3]>) {
    let (mut positions, mut uvs, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    let mut corner_of = std::collections::HashMap::new();
    let vertex = |positions: &mut Vec<[f32; 3]>, uvs: &mut Vec<[f32; 2]>, x: f32, y: f32| {
        positions.push([x, y, 0.0]);
        uvs.push([x / PANEL_UV_SPAN, y / PANEL_UV_SPAN]);
        positions.len() as u32 - 1
    };
    for (r, row) in rows.iter().rev().enumerate() {
        for (c, cell) in row.chars().enumerate() {
            if cell != '#' {
                continue;
            }
            let corners = [(c, r), (c + 1, r), (c + 1, r + 1), (c, r + 1)].map(|key| {
                *corner_of
                    .entry(key)
                    .or_insert_with(|| vertex(&mut positions, &mut uvs, xs[key.0], ys[key.1]))
            });
            triangles.push([corners[0], corners[2], corners[1]]);
            triangles.push([corners[0], corners[3], corners[2]]);
        }
    }
    for &[x, y, w, h] in plates {
        let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
            .map(|(px, py)| vertex(&mut positions, &mut uvs, px, py));
        triangles.push([corners[0], corners[2], corners[1]]);
        triangles.push([corners[0], corners[3], corners[2]]);
    }
    (positions, uvs, triangles)
}

/// The RoomCharts scene's panels by renderer name: grid columns, rows, cells, plates and, for a
/// mesh with a third UV channel, that channel's scale of the lightmap UVs.
#[allow(clippy::type_complexity)]
const PANELS: [(&str, &[f32], &[f32], &[&str], &[[f32; 4]], Option<[f32; 2]>); 5] = [
    // A ring whose hole takes two plates exactly.
    (
        "Ring",
        &[0.0, 0.3, 4.7, 5.0],
        &[0.0, 0.3, 3.1, 3.4],
        &["###", "#.#", "###"],
        &[[0.6, 1.1, 1.2, 1.2], [3.2, 1.1, 1.2, 1.2]],
        None,
    ),
    // The same ring with a third plate, which no hole holds once two are in.
    (
        "RingGrown",
        &[0.0, 0.3, 4.7, 5.0],
        &[0.0, 0.3, 3.1, 3.4],
        &["###", "#.#", "###"],
        &[
            [0.6, 1.1, 1.2, 1.2],
            [1.9, 1.1, 1.2, 1.2],
            [3.2, 1.1, 1.2, 1.2],
        ],
        None,
    ),
    // Two holes, the larger one first from the bottom left.
    (
        "Holes",
        &[0.0, 0.3, 2.65, 2.95, 5.3, 5.6],
        &[0.0, 0.3, 3.2, 4.1, 4.4],
        &["#####", "#.###", "#.#.#", "#####"],
        &[[0.9, 1.0, 1.2, 1.2], [3.5, 1.0, 1.2, 1.2]],
        None,
    ),
    // An arch: its pocket opens downwards.
    (
        "Arch",
        &[0.0, 0.3, 3.1, 3.4],
        &[0.0, 2.1, 2.4],
        &["###", "#.#"],
        &[[1.1, 0.4, 1.2, 1.2]],
        None,
    ),
    // A 2 x 1 m plate whose third UV channel is a square.
    (
        "Channels",
        &[0.0, 2.0],
        &[0.0, 1.0],
        &["#"],
        &[],
        Some([0.5, 1.0]),
    ),
];

/// The realtime lightmap UVs of a panel of the RoomCharts scene, from its third UV channel when
/// it has one.
fn panel_uvs(name: &str) -> crate::realtime_uv::Output {
    panel_uvs_from(name, true)
}

/// The same from the mesh's third UV channel (if any) or from its lightmap UVs alone.
fn panel_uvs_from(name: &str, third_channel: bool) -> crate::realtime_uv::Output {
    let &(_, xs, ys, rows, plates, scale) = PANELS.iter().find(|p| p.0 == name).unwrap();
    let (positions, mut uvs, triangles) = panel(xs, ys, rows, plates);
    if let Some(scale) = scale.filter(|_| third_channel) {
        for uv in &mut uvs {
            *uv = [uv[0] * scale[0], uv[1] * scale[1]];
        }
    }
    crate::realtime_uv::realtime_uvs(&crate::realtime_uv::Input {
        positions: &positions,
        uvs: &uvs,
        triangles: &triangles,
        pixel_size: 0.5,
        min_chart_texels: 4,
        charts: crate::realtime_uv::Charts::Preserved,
    })
    .unwrap()
}

/// Checks every renderer of a scene of the Room and panels: its realtime lightmap UVs lie in the
/// precomputed layout; a panel's charts use exactly the texels of the precomputed chart mask
/// (a hole that took no chart stays empty) and lie on charts numbered in their order. Returns
/// how many panels were checked.
fn check_panel_layouts(
    scene: &str,
    panel: &dyn Fn(&str) -> Option<crate::realtime_uv::Output>,
) -> usize {
    let data = scene_data(scene);
    assert_eq!(data.systems.len(), 1);
    let system = &data.systems[0];
    let names = renderer_names(scene);
    let mut panels = 0;
    for (k, &(object, _)) in data.renderers.iter().enumerate() {
        let name = names[&object].as_str();
        let made = panel(name);
        let is_panel = made.is_some();
        let out = match name {
            "Floor" | "Ceiling" => cube_uvs([6.0, 0.2, 6.0], 0.5),
            "Back" => cube_uvs([6.0, 4.0, 0.2], 0.5),
            "Left" | "Right" => cube_uvs([0.2, 4.0, 6.0], 0.5),
            "Block" => cube_uvs([1.2, 1.5, 1.2], 0.5),
            "Panel" => cube_uvs([1.0, 1.2, 0.1], 0.5),
            _ => made.unwrap_or_else(|| panic!("no panel {name}")),
        };
        let st = data.renderer_st[k];
        crate::realtime_uv::check_layout(system, st, &out)
            .unwrap_or_else(|e| panic!("{name}: {e:#}"));
        if !is_panel {
            continue;
        }
        panels += 1;
        // In these scenes' panels, the blocks no chart uses are no chart's in the precomputed
        // mask either: a hole that took no chart stays empty. (Not a rule of the check: the
        // system's packing puts other instances' charts into such blocks, as in the ceiling's.)
        let sw = system.transport.width;
        let origin =
            [st[2] * sw as f32, st[3] * system.transport.height as f32].map(|v| v.round() as u32);
        for y in 0..out.height {
            for x in 0..out.width {
                let used = out.charts.iter().any(|chart| {
                    let [left, bottom, width, height] = chart.rect;
                    x >= left
                        && x < left + width
                        && y >= bottom
                        && y < bottom + height
                        && chart.blocks[((y - bottom) / 2 * (width / 2) + (x - left) / 2) as usize]
                });
                let found = system.chart_mask[((origin[1] + y) * sw + origin[0] + x) as usize];
                assert_eq!(
                    used,
                    found != crate::data::NO_CHART,
                    "{name}: texel ({x}, {y})"
                );
            }
        }
        // The precompute numbers a renderer's charts in their order: each chart lies on its own
        // one (two equal plates in each other's places would pass the check too).
        let ids: Vec<u32> = out
            .charts
            .iter()
            .map(|chart| {
                let at = chart.blocks.iter().position(|&used| used).unwrap() as u32;
                let across = chart.rect[2] / 2;
                let (x, y) = (
                    chart.rect[0] + at % across * 2,
                    chart.rect[1] + at / across * 2,
                );
                system.chart_mask[((origin[1] + y) * sw + origin[0] + x) as usize]
            })
            .collect();
        assert!(
            ids.windows(2).all(|pair| pair[0] < pair[1]),
            "{name}: {ids:?}"
        );
    }
    panels
}

#[test]
fn charts_fill_holes_as_the_precompute_packs_them() {
    // RoomCharts: the Room with four panels whose charts leave holes and a plate with a third
    // UV channel.
    let panels = check_panel_layouts("RoomCharts", &|name: &str| {
        PANELS.iter().any(|p| p.0 == name).then(|| panel_uvs(name))
    });
    let data = scene_data("RoomCharts");
    let system = &data.systems[0];
    let names = renderer_names("RoomCharts");
    assert_eq!(panels, PANELS.len());
    let rects = |name: &str| {
        let out = panel_uvs(name);
        let rects: Vec<[u32; 4]> = out.charts.iter().map(|c| c.rect).collect();
        (out.width, out.height, rects)
    };
    // The ring's two plates lie in its hole, side by side.
    assert_eq!(
        rects("Ring"),
        (12, 8, vec![[0, 0, 12, 8], [2, 2, 4, 4], [6, 2, 4, 4]])
    );
    // With a third plate the hole cannot take them all: the UV space grows, and in the larger
    // one all three lie on top of the ring, where the skylines put them; the hole stays empty.
    assert_eq!(
        rects("RingGrown"),
        (
            12,
            12,
            vec![[0, 0, 12, 8], [0, 8, 4, 4], [4, 8, 4, 4], [8, 8, 4, 4]]
        )
    );
    // The first plate takes the hole of its own size, although the larger one comes first from
    // the bottom left; the second takes the larger hole's lowest, leftmost place.
    assert_eq!(
        rects("Holes"),
        (14, 10, vec![[0, 0, 14, 10], [8, 2, 4, 4], [2, 2, 4, 4]])
    );
    // A pocket open to the UV space's lower edge takes a plate as a hole does.
    assert_eq!(rects("Arch"), (8, 6, vec![[0, 0, 8, 6], [2, 0, 4, 4]]));
    // The plate with a third UV channel is laid out from it: a square of the plate's area (two
    // blocks a side), where its lightmap UVs would give three blocks by two.
    assert_eq!(rects("Channels"), (4, 4, vec![[0, 0, 4, 4]]));
    let k = data
        .renderers
        .iter()
        .position(|r| names[&r.0] == "Channels")
        .unwrap();
    let other = panel_uvs_from("Channels", false);
    assert_eq!((other.width, other.height), (6, 4));
    let error = crate::realtime_uv::check_layout(system, data.renderer_st[k], &other)
        .unwrap_err()
        .to_string();
    assert!(error.contains("realtime lightmap UVs of 6x4"), "{error}");
    // The ring's own blocks leave its hole out.
    let ring = &panel_uvs("Ring").charts[0];
    assert_eq!(ring.blocks.iter().filter(|&&used| !used).count(), 4 * 2);
    // A control: a plate elsewhere in the same UV space does not pass the check.
    let k = data
        .renderers
        .iter()
        .position(|r| names[&r.0] == "Ring")
        .unwrap();
    let mut moved = panel_uvs("Ring");
    moved.charts[2].rect = [2, 2, 4, 4];
    let error = crate::realtime_uv::check_layout(system, data.renderer_st[k], &moved)
        .unwrap_err()
        .to_string();
    assert!(error.contains("two charts over one"), "{error}");
    moved.charts[2].rect = [0, 0, 4, 4];
    let error = crate::realtime_uv::check_layout(system, data.renderer_st[k], &moved)
        .unwrap_err()
        .to_string();
    assert!(error.contains("did not lay out for it"), "{error}");
    // A rectangle past every bound (a damaged cache entry) is an error, not a wrapped sum.
    moved.charts[2].rect = [u32::MAX - 1, 0, 4, 4];
    let error = crate::realtime_uv::check_layout(system, data.renderer_st[k], &moved)
        .unwrap_err()
        .to_string();
    assert!(error.contains("in UVs of 12x8 texels"), "{error}");
}

/// The built-in cube's normals, by face.
const CUBE_NORMALS: [[f32; 3]; 24] = {
    let (x, y, z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let (nx, ny, nz) = ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]);
    [
        z, z, z, z, y, y, nz, nz, y, y, nz, nz, ny, ny, ny, ny, nx, nx, nx, nx, x, x, x, x,
    ]
};

/// The limits of Optimize Realtime UVs as a new renderer has them.
const DEFAULT_LIMITS: crate::auto_charts::Params = crate::auto_charts::Params {
    max_distance: 0.5,
    max_angle: 89.0,
    ignore_normals: false,
};

/// The realtime lightmap UVs of a mesh instance with Preserve UVs off: its positions and
/// normals with `scale` applied.
fn automatic_uvs(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    triangles: &[[u32; 3]],
    matrix: crate::instance::Matrix,
    params: crate::auto_charts::Params,
) -> anyhow::Result<crate::realtime_uv::Output> {
    let (positions, normals) = crate::instance::apply(&matrix, positions, normals).unwrap();
    crate::realtime_uv::realtime_uvs(&crate::realtime_uv::Input {
        positions: &positions,
        uvs,
        triangles,
        pixel_size: 0.5,
        min_chart_texels: 4,
        charts: crate::realtime_uv::Charts::Automatic {
            normals: &normals,
            params,
        },
    })
}

type AutoMesh = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[u32; 3]>);

/// A mesh of flat faces as the probe's `RealtimeGISetup.Solid` makes it: each face a polygon
/// with vertices and a normal of its own, looking away from `inside`, cut into a fan of
/// triangles (wound against its normal with `inverted`); its lightmap UVs lay the faces side
/// by side, each stretched over a square cell.
fn solid(inside: [f32; 3], inverted: bool, faces: &[Vec<[f32; 3]>]) -> AutoMesh {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let unit = |a: [f32; 3]| {
        let length = dot(a, a).sqrt();
        a.map(|x| x / length)
    };
    let (mut positions, mut normals, mut uvs, mut triangles) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (f, face) in faces.iter().enumerate() {
        let mut face = face.clone();
        let mut normal = unit(cross(sub(face[1], face[0]), sub(face[2], face[0])));
        if dot(normal, sub(face[0], inside)) < 0.0 {
            face.reverse();
            normal = normal.map(|x| -x);
        }
        let across = unit(sub(face[1], face[0]));
        let up = cross(normal, across);
        let flat: Vec<[f32; 2]> = face
            .iter()
            .map(|&c| [dot(sub(c, face[0]), across), dot(sub(c, face[0]), up)])
            .collect();
        let (mut min, mut max) = (flat[0], flat[0]);
        for point in &flat {
            for k in 0..2 {
                min[k] = min[k].min(point[k]);
                max[k] = max[k].max(point[k]);
            }
        }
        let first = positions.len() as u32;
        for (i, &corner) in face.iter().enumerate() {
            positions.push(corner);
            normals.push(normal);
            let cell = [0, 1].map(|k| (flat[i][k] - min[k]) / (max[k] - min[k]) * 0.9 + 0.05);
            uvs.push([
                (f as f32 + cell[0]) / faces.len() as f32,
                cell[1] / faces.len() as f32,
            ]);
        }
        for i in 1..face.len() as u32 - 1 {
            triangles.push(if inverted {
                [first, first + i + 1, first + i]
            } else {
                [first, first + i, first + i + 1]
            });
        }
    }
    (positions, normals, uvs, triangles)
}

/// A prism (`RealtimeGISetup.Prism`): a polygon in XY pushed along z, two caps and a side per
/// edge.
fn prism(section: &[[f32; 2]], depth: f32) -> Vec<Vec<[f32; 3]>> {
    let count = section.len();
    let front: Vec<[f32; 3]> = section.iter().map(|p| [p[0], p[1], 0.0]).collect();
    let back: Vec<[f32; 3]> = section.iter().rev().map(|p| [p[0], p[1], depth]).collect();
    let mut faces = vec![front, back];
    for i in 0..count {
        let (a, b) = (section[i], section[(i + 1) % count]);
        faces.push(vec![
            [a[0], a[1], 0.0],
            [a[0], a[1], depth],
            [b[0], b[1], depth],
            [b[0], b[1], 0.0],
        ]);
    }
    faces
}

/// An open roof (`RealtimeGISetup.Roof`): two rectangles falling away from a ridge on the z
/// axis by `degrees`.
fn roof(degrees: f32, width: f32, length: f32) -> Vec<Vec<[f32; 3]>> {
    let radians = degrees * (std::f32::consts::PI / 180.0);
    let side = [radians.cos() * width, -radians.sin() * width, 0.0];
    let other = [-side[0], side[1], 0.0];
    let along = [0.0, 0.0, length];
    let add = |a: [f32; 3], b: [f32; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    vec![
        vec![[0.0; 3], along, add(side, along), side],
        vec![[0.0; 3], other, add(other, along), along],
    ]
}

const WEDGE: [[f32; 2]; 3] = [[0.0, 0.0], [1.2, 0.0], [0.0, 0.9]];
const STEP: [[f32; 2]; 6] = [
    [0.0, 0.0],
    [1.0, 0.0],
    [1.0, 0.3],
    [0.4, 0.3],
    [0.4, 0.7],
    [0.0, 0.7],
];

/// A mesh of the RoomAuto scene, as `RealtimeGISetup.CreateRoom` makes it.
fn auto_mesh(name: &str) -> AutoMesh {
    match name {
        "Wedge" => solid([0.4, 0.3, 0.4], false, &prism(&WEDGE, 0.8)),
        "WedgeInverted" => solid([0.4, 0.3, 0.4], true, &prism(&WEDGE, 0.8)),
        "Step" => solid([0.2, 0.15, 0.45], false, &prism(&STEP, 0.9)),
        "RoofFlat" => solid([0.0, -1.0, 0.65], false, &roof(10.0, 0.7, 1.3)),
        "RoofSteep" => solid([0.0, -1.0, 0.65], false, &roof(50.0, 0.7, 1.3)),
        "RoofAngleWide" => solid([0.0, -1.0, 0.65], false, &roof(20.0, 0.7, 1.3)),
        "RoofAngleTight" => solid([0.0, -1.0, 0.65], false, &roof(20.0, 0.6, 1.3)),
        _ => panic!("no mesh {name}"),
    }
}

/// The RoomAuto scene's renderers by name: a mesh (or the built-in cube), a scale, and Max
/// Distance and Max Angle.
const AUTO_SHAPES: [(&str, Option<&str>, [f32; 3], f32, f32); 18] = [
    ("Floor", None, [6.0, 0.2, 6.0], 0.5, 89.0),
    ("Ceiling", None, [6.0, 0.2, 6.0], 0.5, 89.0),
    ("Back", None, [6.0, 4.0, 0.2], 0.5, 89.0),
    ("Left", None, [0.2, 4.0, 6.0], 0.5, 89.0),
    ("Right", None, [0.2, 4.0, 6.0], 0.5, 89.0),
    ("Block", None, [1.2, 1.5, 1.2], 0.5, 89.0),
    ("Panel", None, [1.0, 1.2, 0.1], 0.5, 89.0),
    ("Bar", None, [2.0, 0.05, 0.3], 0.5, 89.0),
    ("Wedge", Some("Wedge"), [1.0, 1.0, 1.0], 0.5, 89.0),
    ("WedgeTall", Some("Wedge"), [1.0, 1.4, 0.75], 0.5, 89.0),
    (
        "WedgeInverted",
        Some("WedgeInverted"),
        [1.0, 1.0, 1.0],
        0.5,
        89.0,
    ),
    ("Step", Some("Step"), [1.0, 1.0, 1.0], 0.5, 89.0),
    ("RoofFlat", Some("RoofFlat"), [1.0, 1.0, 1.0], 0.5, 89.0),
    ("RoofSteep", Some("RoofSteep"), [1.0, 1.0, 1.0], 0.5, 89.0),
    // The limits decide: the roof's sides are 40 degrees apart and 20 from the plane through
    // both; the step's treads, as its risers, are 0.4 apart and have corners 0.2 from the
    // plane through both.
    (
        "RoofAngleWide",
        Some("RoofAngleWide"),
        [1.0, 1.0, 1.0],
        0.5,
        30.0,
    ),
    (
        "RoofAngleTight",
        Some("RoofAngleTight"),
        [1.0, 1.0, 1.0],
        0.5,
        15.0,
    ),
    ("StepMid", Some("Step"), [1.0, 1.0, 1.2], 0.3, 89.0),
    ("StepNear", Some("Step"), [1.0, 1.0, 0.8], 0.15, 89.0),
];

/// The instance matrix of a renderer that is not turned: its scale.
fn scaled(scale: [f32; 3]) -> crate::instance::Matrix {
    [scale[0], 0.0, 0.0, 0.0, scale[1], 0.0, 0.0, 0.0, scale[2]]
}

fn auto_shape_uvs(name: &str) -> crate::realtime_uv::Output {
    let &(_, asset, scale, max_distance, max_angle) =
        AUTO_SHAPES.iter().find(|s| s.0 == name).unwrap();
    let scale = scaled(scale);
    let params = crate::auto_charts::Params {
        max_distance,
        max_angle,
        ..DEFAULT_LIMITS
    };
    match asset {
        None => automatic_uvs(
            &CUBE_POSITIONS,
            &CUBE_NORMALS,
            &CUBE_UV2,
            &CUBE_TRIANGLES,
            scale,
            params,
        ),
        Some(asset) => {
            let (positions, normals, uvs, triangles) = auto_mesh(asset);
            automatic_uvs(&positions, &normals, &uvs, &triangles, scale, params)
        }
    }
    .unwrap_or_else(|e| panic!("{name}: {e:#}"))
}

/// Checks each renderer of a scene with automatic charts that `uvs_of` makes: its charts cover
/// the texels of the precomputed chart mask, chart by chart in the precompute's order, and
/// there are `expected` of them where that is given. Returns how many were checked.
fn check_automatic_layouts(
    scene: &str,
    uvs_of: &dyn Fn(&str) -> Option<crate::realtime_uv::Output>,
    expected: &dyn Fn(&str) -> Option<usize>,
) -> usize {
    let data = scene_data(scene);
    let names = renderer_names(scene);
    let mut checked = 0;
    for (k, &(object, _)) in data.renderers.iter().enumerate() {
        let name = names[&object].as_str();
        let system = data
            .systems
            .iter()
            .find(|s| (s.first_renderer..s.first_renderer + s.renderer_count).contains(&k))
            .unwrap();
        let Some(out) = uvs_of(name) else {
            continue;
        };
        let st = data.renderer_st[k];
        crate::realtime_uv::check_layout(system, st, &out)
            .unwrap_or_else(|e| panic!("{name}: {e:#}"));
        let sw = system.transport.width;
        let origin =
            [st[2] * sw as f32, st[3] * system.transport.height as f32].map(|v| v.round() as u32);
        let ids: Vec<u32> = out
            .charts
            .iter()
            .map(|chart| {
                let at = chart.blocks.iter().position(|&used| used).unwrap() as u32;
                let across = chart.rect[2] / 2;
                let (x, y) = (
                    chart.rect[0] + at % across * 2,
                    chart.rect[1] + at / across * 2,
                );
                system.chart_mask[((origin[1] + y) * sw + origin[0] + x) as usize]
            })
            .collect();
        assert!(
            ids.windows(2).all(|pair| pair[0] < pair[1]),
            "{name}: {ids:?}"
        );
        if let Some(expected) = expected(name) {
            assert_eq!(out.charts.len(), expected, "{name}");
        }
        checked += 1;
    }
    checked
}

#[test]
fn automatic_charts_lie_where_the_precompute_put_them() {
    // RoomAuto: the Room and other shapes, every renderer with Preserve UVs off. (The scene's
    // grid of shared vertices and the built-in quad and plane are single flat charts; the
    // probe's gate draws them.)
    let uvs_of = |name: &str| {
        if !AUTO_SHAPES.iter().any(|s| s.0 == name) {
            assert!(["Grid", "Quad", "Plane"].contains(&name), "{name}");
            return None;
        }
        Some(auto_shape_uvs(name))
    };
    // How many charts the shapes that show a rule have: a slab's last end face folded into a
    // large face's chart; roofs of 20, 40 and 100 degrees between their sides, and the one of
    // 40 within a Max Angle of 30 and of 15; the step with its treads and its risers joined,
    // and with a Max Distance of 0.3 and of 0.15 a chart a face (at 0.3 their corners are
    // within the limit of a plane through both, 0.2 away, and their bounds, 0.4 apart and
    // grown by 0.18 each, do not meet).
    let expected = |name: &str| match name {
        "Floor" | "Wedge" | "Step" => Some(5),
        "RoofFlat" | "RoofAngleWide" => Some(1),
        "RoofSteep" | "RoofAngleTight" => Some(2),
        "StepMid" | "StepNear" => Some(8),
        _ => None,
    };
    assert_eq!(
        check_automatic_layouts("RoomAuto", &uvs_of, &expected),
        AUTO_SHAPES.len()
    );
}

/// A quad of its own four vertices (`RealtimeGISetup.AddQuad`): corners in order, one normal,
/// its lightmap UVs the rectangle `cell` (x, y, width, height).
fn add_quad(mesh: &mut AutoMesh, corners: [[f32; 3]; 4], normal: [f32; 3], cell: [f32; 4]) {
    let first = mesh.0.len() as u32;
    mesh.0.extend(corners);
    mesh.1.extend([normal; 4]);
    let (x0, y0, x1, y1) = (cell[0], cell[1], cell[0] + cell[2], cell[1] + cell[3]);
    mesh.2.extend([[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
    mesh.3
        .extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
}

/// A mesh of the RoomTurned scene, as `RealtimeGISetup.CreateRoom` makes it.
fn turned_mesh(name: &str) -> AutoMesh {
    let empty = || (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    match name {
        "WedgeTurned" => solid([0.4, 0.3, 0.4], false, &prism(&WEDGE, 0.8)),
        "RoofDistance" => solid([0.0, -1.0, 0.65], false, &roof(20.0, 0.7, 1.3)),
        "StepNoDistance" => solid([0.2, 0.15, 0.45], false, &prism(&STEP, 0.9)),
        "StepNoAngle" => solid([0.2, 0.15, 0.45], false, &prism(&STEP, 0.8)),
        "FoldKept" | "FoldIgnored" => {
            // A floor and a wall that share their edge's positions and UVs, not its normals,
            // unfolded side by side in UV, and a loose quad.
            let mut mesh = empty();
            let (o, z) = ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
            add_quad(
                &mut mesh,
                [o, z, [1.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
                [0.0, 1.0, 0.0],
                [0.5, 0.1, 0.4, 0.4],
            );
            mesh.2[0..4].copy_from_slice(&[[0.5, 0.1], [0.5, 0.5], [0.9, 0.5], [0.9, 0.1]]);
            add_quad(
                &mut mesh,
                [[0.0, 1.0, 0.0], [0.0, 1.0, 1.0], z, o],
                [1.0, 0.0, 0.0],
                [0.1, 0.1, 0.4, 0.4],
            );
            mesh.2[4..8].copy_from_slice(&[[0.1, 0.1], [0.1, 0.5], [0.5, 0.5], [0.5, 0.1]]);
            add_quad(
                &mut mesh,
                [
                    [2.0, 0.0, 0.0],
                    [2.0, 0.0, 0.5],
                    [2.5, 0.0, 0.5],
                    [2.5, 0.0, 0.0],
                ],
                [0.0, 1.0, 0.0],
                [0.1, 0.6, 0.3, 0.3],
            );
            mesh
        }
        "BoxSliver" | "BoxPoint" => {
            // A box of 0.6 m and a triangle of no area of its own 1.3 m away.
            let mut mesh = empty();
            let mut cells = 0;
            for axis in 0..3 {
                for side in [-1.0f32, 1.0] {
                    let mut normal = [0.0; 3];
                    normal[axis] = side;
                    let (mut u, mut w) = ([0.0f32; 3], [0.0f32; 3]);
                    u[(axis + 1) % 3] = 0.3;
                    w[(axis + 2) % 3] = 0.3;
                    let c = normal.map(|x| x * 0.3);
                    let at = |su: f32, sw: f32| [0, 1, 2].map(|k| c[k] + su * u[k] + sw * w[k]);
                    let corners = if side > 0.0 {
                        [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)]
                    } else {
                        [at(-1.0, -1.0), at(-1.0, 1.0), at(1.0, 1.0), at(1.0, -1.0)]
                    };
                    let cell = [
                        0.05 + 0.15 * (cells % 6) as f32,
                        0.05 + 0.5 * (cells / 6) as f32,
                        0.12,
                        0.4,
                    ];
                    cells += 1;
                    add_quad(&mut mesh, corners, normal, cell);
                }
            }
            let first = mesh.0.len() as u32;
            let at = [1.3, 0.0, 0.0];
            mesh.0.extend(if name == "BoxSliver" {
                [at, [1.3, 0.2, 0.0], [1.3, 0.4, 0.0]]
            } else {
                [at; 3]
            });
            mesh.1.extend([[0.0, 0.0, 1.0]; 3]);
            mesh.2.extend([[0.95, 0.9], [0.95, 0.92], [0.95, 0.94]]);
            mesh.3.push([first, first + 1, first + 2]);
            mesh
        }
        "Many" => {
            // 11 x 10 loose quads of 0.1 m, 0.25 m apart, facing -z.
            let mut mesh = empty();
            for row in 0..10 {
                for column in 0..11 {
                    let (x, y) = (0.25 * column as f32, 0.25 * row as f32);
                    add_quad(
                        &mut mesh,
                        [
                            [x, y, 0.0],
                            [x, y + 0.1, 0.0],
                            [x + 0.1, y + 0.1, 0.0],
                            [x + 0.1, y, 0.0],
                        ],
                        [0.0, 0.0, -1.0],
                        [
                            (column as f32 + 0.1) / 11.0,
                            (row as f32 + 0.1) / 10.0,
                            0.8 / 11.0,
                            0.8 / 10.0,
                        ],
                    );
                }
            }
            mesh
        }
        _ => panic!("no mesh {name}"),
    }
}

/// The RoomTurned scene's renderers by name besides the Room's: a mesh (or the built-in cube),
/// the instance matrix (`RealtimeGI.WorldScale`, as bits), and Max Distance.
fn turned_shape(name: &str) -> Option<(Option<&str>, [u32; 9], f32)> {
    let diagonal = |x: u32, y: u32, z: u32| [x, 0, 0, 0, y, 0, 0, 0, z];
    Some(match name {
        // Turned 30 degrees about Y: the rotation is taken out exactly.
        "SlabTurned" => (None, diagonal(0x3fa66666, 0x3e4ccccd, 0x3f666666), 0.5),
        "WedgeTurned" => (
            Some(name),
            diagonal(0x3f000000, 0x3ecccccd, 0x3ee66666),
            0.5,
        ),
        // Turned (20, 40, 10), and turned 10 about X under a parent turned 45 about Y.
        "BoxTurned" => (
            None,
            [
                0x3f333333, 0x32400000, 0xb3000000, 0, 0x3f000000, 0x31c00000, 0xb3000000,
                0xb1800000, 0x3f19999a,
            ],
            0.5,
        ),
        "Child" => (
            None,
            [
                0x3f400000, 0x32000000, 0, 0xb2000000, 0x3ee66667, 0x31800000, 0, 0, 0x3f19999a,
            ],
            0.5,
        ),
        // A cube of 0.35 turned 25 degrees about Y, and one not turned: one geometry.
        "SharedTurned" | "SharedFlat" => (None, diagonal(0x3eb33333, 0x3eb33333, 0x3eb33333), 0.5),
        "RoofDistance" | "Many" => (Some(name), ONE, 0.1),
        "FoldKept" | "FoldIgnored" | "BoxSliver" | "BoxPoint" => (Some(name), ONE, 0.5),
        // Limits of zero (Max Distance 0, and Max Angle 0) keep the mesh's charts.
        "StepNoDistance" | "StepNoAngle" => (Some(name), ONE, 0.0),
        _ => return None,
    })
}

/// The instance matrix of a renderer neither turned nor scaled, as bits.
const ONE: [u32; 9] = [0x3f800000, 0, 0, 0, 0x3f800000, 0, 0, 0, 0x3f800000];

/// A renderer of RoomTurned: its realtime lightmap UVs (the precompute's geometry of it, to the
/// last bit, from the instance matrix).
fn turned_uvs(name: &str) -> Option<crate::realtime_uv::Output> {
    let params = DEFAULT_LIMITS;
    let (asset, matrix, max_distance) = match turned_shape(name) {
        Some(shape) => shape,
        None => {
            let &(_, asset, scale, _, _) = AUTO_SHAPES.iter().find(|s| s.0 == name)?;
            assert!(asset.is_none(), "{name}");
            (None, scaled(scale).map(f32::to_bits), 0.5)
        }
    };
    let params = crate::auto_charts::Params {
        max_distance,
        ignore_normals: name == "FoldIgnored",
        ..params
    };
    let matrix = matrix.map(f32::from_bits);
    if max_distance == 0.0 {
        // With a limit of zero the precompute keeps the mesh's charts.
        let (positions, _, uvs, triangles) = turned_mesh(asset.unwrap());
        return Some(
            crate::realtime_uv::realtime_uvs(&crate::realtime_uv::Input {
                positions: &positions,
                uvs: &uvs,
                triangles: &triangles,
                pixel_size: 0.5,
                min_chart_texels: 4,
                charts: crate::realtime_uv::Charts::Preserved,
            })
            .unwrap_or_else(|e| panic!("{name}: {e:#}")),
        );
    }
    Some(
        match asset {
            None => automatic_uvs(
                &CUBE_POSITIONS,
                &CUBE_NORMALS,
                &CUBE_UV2,
                &CUBE_TRIANGLES,
                matrix,
                params,
            ),
            Some(asset) => {
                let (positions, normals, uvs, triangles) = turned_mesh(asset);
                automatic_uvs(&positions, &normals, &uvs, &triangles, matrix, params)
            }
        }
        .unwrap_or_else(|e| panic!("{name}: {e:#}")),
    )
}

#[test]
fn automatic_charts_of_turned_renderers_lie_where_the_precompute_put_them() {
    // RoomTurned: the Room and shapes that are turned (the precompute's geometry of them, to
    // the last bit, from the instance matrix), or whose limits or parts decide their charts.
    let uvs_of = turned_uvs;
    // A box turned about all three axes, and one under a turned parent, have two pairs of
    // faces at a right angle but for the rounding of the rotation's removal joined; Ignore
    // Normals makes the fold's floor and wall one part; a Max Distance of 0.1 keeps a roof's
    // sides apart (their eaves are 0.12 from the plane through both); with one of 0 the step
    // keeps its own charts, a face each; a part without area is a chart of its own; 110 parts are 110 charts.
    let expected = |name: &str| match name {
        "SlabTurned" | "SharedTurned" | "SharedFlat" => Some(6),
        "BoxTurned" | "Child" => Some(4),
        "WedgeTurned" => Some(5),
        "RoofDistance" => Some(2),
        "FoldKept" => Some(3),
        "FoldIgnored" => Some(2),
        "StepNoDistance" | "StepNoAngle" => Some(8),
        "BoxSliver" | "BoxPoint" => Some(7),
        "Many" => Some(110),
        _ => None,
    };
    let checked = check_automatic_layouts("RoomTurned", &uvs_of, &expected);
    assert_eq!(checked, 7 + 14);
}

#[test]
fn matrices_a_unit_in_the_last_place_apart_lay_charts_out_alike() {
    // A cube scaled 2.1, and one scaled 0.3 under a parent of 7: matrices a unit in the last
    // place apart, which the managed side takes to share one geometry (alike to thousandths;
    // not measured for such a pair). The layouts made from either agree (managed
    // `RealtimeGI.LayoutsAgree`, within 1e-5 of the UV space), so both are made.
    let (near, far) = (2.1f32, 0.3f32 * 7.0);
    assert_ne!(near, far);
    let uvs = |s: f32| {
        automatic_uvs(
            &CUBE_POSITIONS,
            &CUBE_NORMALS,
            &CUBE_UV2,
            &CUBE_TRIANGLES,
            scaled([s; 3]),
            DEFAULT_LIMITS,
        )
        .unwrap()
    };
    let (a, b) = (uvs(near), uvs(far));
    assert_eq!((a.width, a.height), (b.width, b.height));
    for (p, q) in a.uvs.iter().zip(&b.uvs) {
        assert!(
            (p[0] - q[0]).abs() <= 1e-5 && (p[1] - q[1]).abs() <= 1e-5,
            "{p:?} {q:?}"
        );
    }
}

/// The RoomHoles scene's panels: two holes of one size side by side, and the same stacked,
/// each with one plate either holds.
#[allow(clippy::type_complexity)]
const HOLE_PANELS: [(&str, &[f32], &[f32], &[&str], &[[f32; 4]]); 2] = [
    (
        "TwinHoles",
        &[0.0, 0.3, 2.65, 2.95, 5.3, 5.6],
        &[0.0, 0.3, 2.8, 3.1],
        &["#####", "#.#.#", "#####"],
        &[[0.9, 0.4, 1.2, 1.2]],
    ),
    (
        "TwinHolesStacked",
        &[0.0, 0.3, 2.8, 3.1],
        &[0.0, 0.3, 2.65, 2.95, 5.3, 5.6],
        &["###", "#.#", "###", "#.#", "###"],
        &[[0.9, 0.4, 1.2, 1.2]],
    ),
];

fn hole_panel_uvs(name: &str) -> Option<crate::realtime_uv::Output> {
    let &(_, xs, ys, rows, plates) = HOLE_PANELS.iter().find(|p| p.0 == name)?;
    let (positions, uvs, triangles) = panel(xs, ys, rows, plates);
    Some(
        crate::realtime_uv::realtime_uvs(&crate::realtime_uv::Input {
            positions: &positions,
            uvs: &uvs,
            triangles: &triangles,
            pixel_size: 0.5,
            min_chart_texels: 4,
            charts: crate::realtime_uv::Charts::Preserved,
        })
        .unwrap(),
    )
}

#[test]
fn of_two_holes_of_one_size_a_chart_takes_the_one_the_precompute_does() {
    assert_eq!(
        check_panel_layouts("RoomHoles", &hole_panel_uvs),
        HOLE_PANELS.len()
    );
    let rects = |name: &str| {
        let out = hole_panel_uvs(name).unwrap();
        let rects: Vec<[u32; 4]> = out.charts.iter().map(|c| c.rect).collect();
        (out.width, out.height, rects)
    };
    // Side by side the plate takes the right hole, stacked the upper one.
    assert_eq!(
        rects("TwinHoles"),
        (14, 8, vec![[0, 0, 14, 8], [8, 2, 4, 4]])
    );
    assert_eq!(
        rects("TwinHolesStacked"),
        (8, 14, vec![[0, 0, 8, 14], [2, 8, 4, 4]])
    );
}

/// The Room's renderers by name: scale and position (`RealtimeGISetup`).
const ROOM_SHAPES: [(&str, [f32; 3], [f32; 3]); 7] = [
    ("Floor", [6.0, 0.2, 6.0], [0.0, -0.1, 0.0]),
    ("Block", [1.2, 1.5, 1.2], [0.8, 0.75, 0.8]),
    ("Left", [0.2, 4.0, 6.0], [-3.1, 2.0, 0.0]),
    ("Right", [0.2, 4.0, 6.0], [3.1, 2.0, 0.0]),
    ("Back", [6.0, 4.0, 0.2], [0.0, 2.0, 3.1]),
    ("Ceiling", [6.0, 0.2, 6.0], [0.0, 4.1, 0.0]),
    ("Panel", [1.0, 1.2, 0.1], [-1.2, 0.6, 1.6]),
];

/// A renderer of the Room system as Unbound's precompute takes it: world positions and normals
/// and its realtime lightmap UVs in the system's texels (Unbound's realtime UVs placed where the
/// scene mapping puts the renderer).
struct OwnInstance {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    texels: Vec<[f32; 2]>,
}

/// The renderers of a scene made of the Room's (`scene`'s names for them).
fn room_instances_of(data: &Precomputed, scene: &str) -> Vec<OwnInstance> {
    room_instances_in(data, scene, 0)
}

/// The renderers of system `index` of a scene made of the Room's.
fn room_instances_in(data: &Precomputed, scene: &str, index: usize) -> Vec<OwnInstance> {
    let system = &data.systems[index];
    let names = renderer_names(scene);
    let (w, h) = (
        system.transport.width as f32,
        system.transport.height as f32,
    );
    (0..system.renderer_count)
        .map(|k| {
            let name = &names[&data.renderers[system.first_renderer + k].0];
            let &(_, scale, at) = ROOM_SHAPES.iter().find(|r| r.0 == name).unwrap();
            let st = data.renderer_st[system.first_renderer + k];
            OwnInstance {
                positions: CUBE_POSITIONS
                    .iter()
                    .map(|p| std::array::from_fn(|i| p[i] * scale[i] + at[i]))
                    .collect(),
                normals: CUBE_NORMALS.to_vec(),
                texels: cube_uvs(scale, 0.5)
                    .uvs
                    .iter()
                    .map(|uv| [(uv[0] * st[0] + st[2]) * w, (uv[1] * st[1] + st[3]) * h])
                    .collect(),
            }
        })
        .collect()
}

fn room_instances(data: &Precomputed) -> Vec<OwnInstance> {
    room_instances_of(data, "Room")
}

/// Per plane of the Room's faces (normal rounded to an axis, offset in decimetres) with more than
/// 50 points: the points of `input` on it and their mean direct light from an unshadowed point
/// light at `light` (the built-in pipeline's falloff over a range of 10).
fn light_per_face(
    input: &crate::data::InputSamples,
    light: [f32; 3],
) -> std::collections::BTreeMap<([i32; 3], i32), (usize, f64)> {
    let mut out: std::collections::BTreeMap<([i32; 3], i32), (usize, f64)> = Default::default();
    for (p, n) in input.positions.iter().zip(&input.normals) {
        let axis = n.map(|v| v.round() as i32);
        let offset = (0..3).map(|k| p[k] * axis[k] as f32).sum::<f32>() * 10.0;
        let to: [f32; 3] = std::array::from_fn(|k| light[k] - p[k]);
        let distance = to.iter().map(|v| v * v).sum::<f32>().sqrt();
        let facing = ((0..3).map(|k| to[k] * n[k]).sum::<f32>() / distance).max(0.0);
        let x = distance / 10.0;
        let e = out.entry((axis, offset.round() as i32)).or_default();
        e.0 += 1;
        e.1 += (facing / (1.0 + 25.0 * x * x)) as f64;
    }
    out.retain(|_, v| v.0 > 50);
    out
}

/// The world placement of each renderer (scene file ID) of a scene without parents: position,
/// rotation (x, y, z, w) and scale.
fn renderer_transforms(
    scene: &str,
) -> std::collections::HashMap<i64, ([f32; 3], [f32; 4], [f32; 3])> {
    let text =
        std::fs::read_to_string(probe().join(format!("Assets/Scenes/{scene}.unity"))).unwrap();
    let (mut owners, mut transforms) = (
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
    );
    let numbers = |line: &str| -> Vec<f32> {
        line.split(|c| c == '{' || c == '}' || c == ',')
            .filter_map(|part| part.split(':').nth(1).and_then(|v| v.trim().parse().ok()))
            .collect()
    };
    for doc in text.split("--- !u!").skip(1) {
        let class = doc.split(' ').next().unwrap();
        let field = |key: &str| {
            doc.lines()
                .find_map(|l| l.trim().strip_prefix(key))
                .map(str::trim)
        };
        let id_of = |key: &str| {
            field(key)
                .unwrap()
                .trim_start_matches("{fileID:")
                .trim_end_matches('}')
                .trim()
                .parse::<i64>()
                .unwrap()
        };
        match class {
            "23" => {
                let id: i64 = doc
                    .split(" &")
                    .nth(1)
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                owners.insert(id, id_of("m_GameObject:"));
            }
            "4" => {
                assert_eq!(id_of("m_Father:"), 0, "{scene}: a transform with a parent");
                let v = |key: &str| numbers(field(key).unwrap());
                let (p, q, k) = (
                    v("m_LocalPosition:"),
                    v("m_LocalRotation:"),
                    v("m_LocalScale:"),
                );
                transforms.insert(
                    id_of("m_GameObject:"),
                    (
                        [p[0], p[1], p[2]],
                        [q[0], q[1], q[2], q[3]],
                        [k[0], k[1], k[2]],
                    ),
                );
            }
            _ => {}
        }
    }
    owners
        .into_iter()
        .map(|(r, go)| (r, transforms[&go]))
        .collect()
}

/// `p` turned by the rotation `q` (x, y, z, w).
fn rotated(q: [f32; 4], p: [f32; 3]) -> [f32; 3] {
    let [x, y, z, w] = q;
    let t = [
        2.0 * (y * p[2] - z * p[1]),
        2.0 * (z * p[0] - x * p[2]),
        2.0 * (x * p[1] - y * p[0]),
    ];
    [
        p[0] + w * t[0] + (y * t[2] - z * t[1]),
        p[1] + w * t[1] + (z * t[0] - x * t[2]),
        p[2] + w * t[2] + (x * t[1] - y * t[0]),
    ]
}

/// What Unbound's clusters of a system and the Editor's share, over the Editor's clusters of
/// the renderers Unbound clusters (`own[k]`, `None` for a renderer left out).
struct ClusterComparison {
    clusters: (usize, usize),
    points: (usize, usize),
    /// Per face plane: points and mean light per point, Unbound's and the Editor's.
    faces: Vec<(([i32; 3], i32), (usize, f64), (usize, f64))>,
    /// Editor clusters with 90% of their points in one of Unbound's, of those compared.
    within: (usize, usize),
    /// Of those, how many have the same renderer, and how many read their bounce from a texel
    /// of the Editor's cluster's points.
    same_renderer: usize,
    same_bounce: usize,
}

fn compare_clusters(
    data: &Precomputed,
    own: &[Option<(OwnInstance, Vec<[u32; 3]>)>],
) -> ClusterComparison {
    use crate::precompute::clusters::{Instance, cluster};
    let editor = &data.systems[0];
    let instances: Vec<Instance> = own
        .iter()
        .flatten()
        .map(|(i, triangles)| Instance {
            positions: &i.positions,
            normals: &i.normals,
            texels: &i.texels,
            triangles,
            cluster_size: 1.0,
            // The probe's Lightmap Parameters' Modelling Tolerance.
            modelling_tolerance: 0.01,
        })
        .collect();
    // Our instance index per system renderer, and back.
    let ours_of: Vec<Option<usize>> = own
        .iter()
        .scan(0, |n, o| {
            Some(o.as_ref().map(|_| {
                *n += 1;
                *n - 1
            }))
        })
        .collect();
    let (w, h) = (editor.transport.width, editor.transport.height);
    let ours = cluster(&instances, w, h).unwrap();
    // A cluster's renderer: its largest material group's.
    let renderer = |m: &crate::data::ClusterMaterials, c: usize| {
        let g = (m.cluster_groups[c] as usize..m.cluster_groups[c + 1] as usize)
            .max_by_key(|&g| m.groups[g].1)
            .unwrap();
        m.instance_renderers[m.groups[g].0 as usize] as usize
    };
    let compared: Vec<usize> = (0..editor.input.clusters())
        .filter(|&c| ours_of[renderer(&editor.materials, c)].is_some())
        .collect();
    let editor_points = crate::data::InputSamples {
        positions: compared
            .iter()
            .flat_map(|&c| {
                editor.input.positions[editor.input.cluster_points[c] as usize
                    ..editor.input.cluster_points[c + 1] as usize]
                    .iter()
                    .copied()
            })
            .collect(),
        normals: compared
            .iter()
            .flat_map(|&c| {
                editor.input.normals[editor.input.cluster_points[c] as usize
                    ..editor.input.cluster_points[c + 1] as usize]
                    .iter()
                    .copied()
            })
            .collect(),
        cluster_points: vec![0],
        tree_children: vec![],
        tree_weights: vec![],
    };
    let light = BASE.light;
    let (a, b) = (
        light_per_face(&ours.input, light),
        light_per_face(&editor_points, light),
    );
    let faces = a
        .iter()
        .filter_map(|(k, &x)| b.get(k).map(|&y| (*k, x, y)))
        .collect();
    let triangles: Vec<(usize, [[f32; 3]; 3])> = (0..ours.triangle_cluster.len())
        .map(|t| {
            (
                ours.triangle_cluster[t] as usize,
                ours.bvh.triangle(t as u32),
            )
        })
        .collect();
    let (mut within, mut same_renderer, mut same_bounce) = (0, 0, 0);
    for &c in &compared {
        let range =
            editor.input.cluster_points[c] as usize..editor.input.cluster_points[c + 1] as usize;
        let mut count: std::collections::HashMap<usize, usize> = Default::default();
        for p in range.clone() {
            if let Some(o) = cluster_containing(&triangles, editor.input.positions[p]) {
                *count.entry(o).or_default() += 1;
            }
        }
        let Some((&o, &most)) = count.iter().max_by_key(|x| (*x.1, std::cmp::Reverse(*x.0))) else {
            continue;
        };
        if most * 10 < range.len() * 9 {
            continue;
        }
        within += 1;
        let theirs = renderer(&editor.materials, c);
        same_renderer += (ours_of[theirs] == Some(renderer(&ours.materials, o))) as usize;
        // The texel the runtime reads for our cluster's bounce lies on the Editor's cluster: it
        // is one of the texels of its points.
        let ours_first = ours.bounce[ours.bounce_samples[o] as usize].0;
        let t = &editor.transport;
        same_bounce += t.bounce[t.bounce_samples[c] as usize..t.bounce_samples[c + 1] as usize]
            .iter()
            .any(|s| s.0 == ours_first) as usize;
    }
    ClusterComparison {
        clusters: (ours.input.clusters(), compared.len()),
        points: (ours.input.positions.len(), editor_points.positions.len()),
        faces,
        within: (within, compared.len()),
        same_renderer,
        same_bounce,
    }
}

/// The checks both scenes' comparisons pass, and what they print: `points`, the share by which
/// the number of points may differ; `face_points`, the share by which a large face's point count
/// may differ; `light`, the share by which a large face's mean light may.
fn check_cluster_comparison(
    label: &str,
    c: &ClusterComparison,
    points: f32,
    face_points: f32,
    light: f64,
) {
    eprintln!(
        "{label}: clusters {} (Editor {}), points {} (Editor {}); {} of {} Editor clusters with 90% of their points in one of Unbound's, {} of them of the same renderer, {} reading their bounce from a texel of the Editor's cluster",
        c.clusters.0,
        c.clusters.1,
        c.points.0,
        c.points.1,
        c.within.0,
        c.within.1,
        c.same_renderer,
        c.same_bounce
    );
    for &(face, (count, sum), (theirs, their_sum)) in &c.faces {
        let (mine, their_mean) = (sum / count as f64, their_sum / theirs as f64);
        eprintln!(
            "  {face:?}: {count} points (Editor {theirs}), light per point {mine:.4} (Editor {their_mean:.4})"
        );
    }
    // About the Editor's number of points and of clusters.
    assert!(
        (c.points.0 as f32 / c.points.1 as f32 - 1.0).abs() < points,
        "{label}"
    );
    assert!(
        (c.clusters.0 as f32 / c.clusters.1 as f32 - 1.0).abs() < 0.1,
        "{label}"
    );
    let large_light = light;
    for &(face, (count, sum), (theirs, their_sum)) in &c.faces {
        let (mine, their_mean) = (sum / count as f64, their_sum / theirs as f64);
        // The large faces within a tenth of the Editor's points and `light` of its mean direct
        // light. The small ones are the edge faces of slabs, where the two precomputes join
        // small parts to other planes (the Editor's groups of four points of two faces have a
        // normal between them), and sloped faces of few points: their mean light within 6%.
        let light = if theirs > 500 {
            assert!(
                (count as f32 / theirs as f32 - 1.0).abs() < face_points,
                "{label} {face:?}"
            );
            large_light
        } else {
            0.06
        };
        assert!(
            (mine - their_mean).abs() <= light * their_mean.max(1e-3),
            "{label} {face:?}"
        );
    }
    // A matched cluster is of the Editor's cluster's renderer, and nearly always reads its
    // bounce from a texel of the Editor's cluster's points (the texel of most points differs
    // between two sets of points; 187 of 194 in the Room, 211 of 225 in RoomAuto).
    assert_eq!(c.same_renderer, c.within.0, "{label}");
    assert!(c.same_bounce * 10 >= c.within.0 * 9, "{label}");
}

#[test]
fn own_clusters_of_the_room_compare_with_the_editors() {
    let data = room_data();
    let own: Vec<Option<(OwnInstance, Vec<[u32; 3]>)>> = room_instances(&data)
        .into_iter()
        .map(|i| Some((i, CUBE_TRIANGLES.to_vec())))
        .collect();
    let c = compare_clusters(&data, &own);
    // Measured: 0.4% more points, the largest difference of a large face's light 1.4%.
    check_cluster_comparison("Room", &c, 0.02, 0.1, 0.02);
    // 226 of 312 Editor clusters match (small coplanar edge strips join their edge-sharing
    // coplanar large neighbour, matching the Editor's Back/Floor layout).
    assert!(c.within.0 * 10 >= c.within.1 * 7);
    // No point lies where the block and the panel stand on the floor (the Editor's
    // precompute leaves those parts out).
    let own = room_instances(&data);
    let instances: Vec<crate::precompute::clusters::Instance> = own
        .iter()
        .map(|i| crate::precompute::clusters::Instance {
            positions: &i.positions,
            normals: &i.normals,
            texels: &i.texels,
            triangles: &CUBE_TRIANGLES,
            cluster_size: 1.0,
            modelling_tolerance: 0.01,
        })
        .collect();
    let ours = crate::precompute::clusters::cluster(&instances, 52, 52).unwrap();
    for p in &ours.input.positions {
        let under = |lo: [f32; 2], hi: [f32; 2]| {
            p[1].abs() < 1e-4
                && p[0] > lo[0] + 0.01
                && p[0] < hi[0] - 0.01
                && p[2] > lo[1] + 0.01
                && p[2] < hi[1] - 0.01
        };
        assert!(
            !under([0.2, 0.2], [1.4, 1.4]) && !under([-1.7, 1.55], [-0.7, 1.65]),
            "{p:?}"
        );
    }
}

#[test]
fn own_clusters_of_sloped_shapes_compare_with_the_editors() {
    // RoomAuto: the room and wedges, steps and roofs of sloped faces, each placed by its
    // scene transform (the grid, quad and plane, made otherwise, are left out, with the
    // Editor's clusters on them).
    let data = scene_data("RoomAuto");
    let system = &data.systems[0];
    let names = renderer_names("RoomAuto");
    let transforms = renderer_transforms("RoomAuto");
    let (w, h) = (
        system.transport.width as f32,
        system.transport.height as f32,
    );
    let own: Vec<Option<(OwnInstance, Vec<[u32; 3]>)>> = (0..system.renderer_count)
        .map(|k| {
            let object = data.renderers[system.first_renderer + k].0;
            let name = names[&object].as_str();
            let &(_, asset, ..) = AUTO_SHAPES.iter().find(|s| s.0 == name)?;
            let (positions, normals, triangles) = match asset {
                None => (
                    CUBE_POSITIONS.to_vec(),
                    CUBE_NORMALS.to_vec(),
                    CUBE_TRIANGLES.to_vec(),
                ),
                Some(asset) => {
                    let (p, n, _, t) = auto_mesh(asset);
                    (p, n, t)
                }
            };
            let (at, q, scale) = transforms[&object];
            let uvs = auto_shape_uvs(name);
            let st = data.renderer_st[system.first_renderer + k];
            Some((
                OwnInstance {
                    positions: positions
                        .iter()
                        .map(|p| {
                            let r = rotated(q, std::array::from_fn(|i| p[i] * scale[i]));
                            std::array::from_fn(|i| r[i] + at[i])
                        })
                        .collect(),
                    normals: normals
                        .iter()
                        .map(|n| {
                            let v = rotated(q, std::array::from_fn(|i| n[i] / scale[i]));
                            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                            v.map(|x| x / l)
                        })
                        .collect(),
                    texels: uvs
                        .uvs
                        .iter()
                        .map(|uv| [(uv[0] * st[0] + st[2]) * w, (uv[1] * st[1] + st[3]) * h])
                        .collect(),
                },
                triangles,
            ))
        })
        .collect();
    assert!(own.iter().filter(|o| o.is_some()).count() >= 18);
    let c = compare_clusters(&data, &own);
    // Measured: 4.5% fewer points overall, 256 of 355 Editor clusters matching. The omitted
    // Quad and Grid sit 5 cm in front of the Back wall (z = 2.95) in the Editor's RoomAuto
    // precompute (reducing its Back points to 687 vs 772 unoccluded), so per-face point count
    // allows 13% here while Room stays at 10%.
    check_cluster_comparison("RoomAuto", &c, 0.06, 0.13, 0.04);
    assert!(c.within.0 * 10 >= c.within.1 * 7);
}

/// The cluster of `triangles` whose triangle holds `p` (within 2 mm of its plane).
fn cluster_containing(triangles: &[(usize, [[f32; 3]; 3])], p: [f32; 3]) -> Option<usize> {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut best: Option<(f32, usize)> = None;
    for &(c, t) in triangles {
        // Parts Unbound leaves out are no cluster.
        if c == crate::precompute::clusters::NO_CLUSTER as usize {
            continue;
        }
        let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        let len = dot(n, n).sqrt();
        if len == 0.0 {
            continue;
        }
        let d = (dot(sub(p, t[0]), n) / len).abs();
        let inside =
            (0..3).all(|k| dot(cross(sub(t[(k + 1) % 3], t[k]), sub(p, t[k])), n) >= -2e-3 * len);
        if d <= 2e-3 && inside && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    best.map(|b| b.1)
}

/// The system of a scene made of the Room's renderers with Unbound's own clusters, transport and
/// visibility in place of the Editor's (its layout and chart mask stay the Editor's).
fn own_room_system(data: &Precomputed, scene: &str) -> System {
    own_room_precompute(data, scene, None).0
}

/// The Room system of `scene` made by Unbound's precompute (clusters, transport, visibility),
/// and with `probes` the transport of light probes at those positions over the same clusters.
fn own_room_precompute(
    data: &Precomputed,
    scene: &str,
    probes: Option<&[[f32; 3]]>,
) -> (System, Option<crate::data::ProbeSet>) {
    use crate::precompute::{clusters, probes as own_probes, transport};
    let own = room_instances_of(data, scene);
    let instances: Vec<clusters::Instance> = own
        .iter()
        .map(|i| clusters::Instance {
            positions: &i.positions,
            normals: &i.normals,
            texels: &i.texels,
            triangles: &CUBE_TRIANGLES,
            cluster_size: 1.0,
            modelling_tolerance: 0.01,
        })
        .collect();
    let mut system = data.systems[0].clone();
    let (w, h) = (system.transport.width, system.transport.height);
    let clustering = clusters::cluster(&instances, w, h).unwrap();
    let scene =
        crate::precompute::scene::Scene::new(vec![&clustering], vec![system.input_hash]).unwrap();
    system.transport = transport::transport(
        &instances,
        &scene,
        0,
        w,
        h,
        &system.chart_mask,
        transport::DEFAULT_SETTINGS,
    )
    .unwrap();
    system.visibility =
        Ok(crate::precompute::visibility::visibility(&clustering.input, &scene).unwrap());
    let set = probes.map(|positions| {
        own_probes::probe_set(
            positions,
            &scene,
            data.probe_sets[0].hash,
            own_probes::DEFAULT_PROBE_RAYS,
            own_probes::PROBE_BUDGET,
        )
        .unwrap()
    });
    drop(scene);
    system.input = clustering.input;
    system.materials = clustering.materials;
    (system, set)
}

#[test]
fn own_transport_lights_the_room_as_the_editors_precompute() {
    let data = room_data();
    let (own, set) = own_room_precompute(&data, "Room", Some(&ROOM_PROBES));
    let editor = &data.systems[0];
    // As many texels as the Editor's transport.
    let texels = |s: &System| {
        s.transport
            .segments
            .iter()
            .map(|g| g.texels.len())
            .sum::<usize>()
    };
    assert_eq!(texels(&own), texels(editor));
    // The environment's share of each texel's light, against the Editor's.
    let environment = |s: &System| {
        let mut out = std::collections::HashMap::new();
        for g in &s.transport.segments {
            let n = g.references.len();
            for (k, &texel) in g.texels.iter().enumerate() {
                let share: f32 = (0..n)
                    .filter(|&r| {
                        s.transport.dependencies[g.references[r].0 as usize]
                            == crate::data::ENVIRONMENT_ID
                    })
                    .map(|r| {
                        g.reference_weights[r] as f32
                            * g.weights[k * n + r] as f32
                            * g.weight_scale()
                    })
                    .sum();
                out.insert(texel, share);
            }
        }
        out
    };
    let (a, b) = (environment(&own), environment(editor));
    let mut differences: Vec<f32> = b.iter().map(|(t, e)| (a[t] - e).abs()).collect();
    differences.sort_by(f32::total_cmp);
    let (median, far) = (
        differences[differences.len() / 2],
        differences.iter().filter(|&&d| d > 0.05).count(),
    );
    eprintln!(
        "environment share: median difference {median}, {far} of {} texels more than 0.05 apart",
        differences.len()
    );
    // The direction the environment's light arrives from (each reference's direction by its
    // weight) against the Editor's, where at least a fifth of a texel's light is the
    // environment's: a face or a face's rows or columns the wrong way round turn it.
    let directions = |s: &System| {
        let mut out = std::collections::HashMap::new();
        for g in &s.transport.segments {
            let n = g.references.len();
            for (k, &texel) in g.texels.iter().enumerate() {
                let mut sum = [0f32; 3];
                for r in 0..n {
                    let (dep, index) = g.references[r];
                    if s.transport.dependencies[dep as usize] != crate::data::ENVIRONMENT_ID {
                        continue;
                    }
                    let w = g.reference_weights[r] as f32 * g.weights[k * n + r] as f32;
                    let d = crate::precompute::transport::environment_direction(index);
                    (0..3).for_each(|i| sum[i] += w * d[i]);
                }
                out.insert(texel, sum);
            }
        }
        out
    };
    let (da, db) = (directions(&own), directions(editor));
    let mut angles: Vec<f32> = b
        .iter()
        .filter(|&(t, &e)| e > 0.2 && a[t] > 0.2)
        .map(|(t, _)| {
            let (x, y) = (da[t], db[t]);
            let dot = (0..3).map(|i| x[i] * y[i]).sum::<f32>();
            let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            (dot / (len(x) * len(y)))
                .clamp(-1.0, 1.0)
                .acos()
                .to_degrees()
        })
        .collect();
    angles.sort_by(f32::total_cmp);
    let (median_angle, p90) = (angles[angles.len() / 2], angles[angles.len() * 9 / 10]);
    eprintln!(
        "environment direction: {} texels, median {median_angle} degrees, 90% within {p90}",
        angles.len()
    );
    assert!(angles.len() > 1000 && median_angle < 3.0 && p90 < 10.0);
    // Measured: 113 of 2160 texels (5.2%, down from 182 with adaptive ray-origin pushoff,
    // validity and connected-component filtering, and same-chart extrapolation).
    assert!(
        median < 0.005 && far * 100 <= differences.len() * 6,
        "{median} {far}"
    );
    let mut r = Replay::new();
    r.solver = SystemSolver::new(Arc::new(own)).unwrap();
    r.data.systems[0] = r.solver.system().clone();
    // And Unbound's own light probe transport.
    r.probes =
        ProbeSetSolver::new(Arc::new(set.unwrap()), std::slice::from_ref(&r.solver)).unwrap();
    // The probe's Room cases in their order, converged from each other as in the Editor.
    let moved = Room {
        light: MOVED,
        ..BASE
    };
    let lit = Room {
        intensity: 4.0,
        ..moved
    };
    let call = Room {
        panel_emission: [0.4, 2.0, 0.4],
        ..lit
    };
    let set = Room {
        panel_set_emissive: Some([0.0, 3.0, 3.0].map(gamma_to_linear)),
        ..call
    };
    let then = Room {
        panel_emission: [3.0, 0.0, 3.0],
        ..set
    };
    let blue = Room {
        left: [0.1, 0.1, 0.8],
        ..then
    };
    let blue_called = Room {
        left_rendered: blue.left,
        ..blue
    };
    let ambient = Room {
        ambient: [0.6, 0.5, 0.2],
        ..blue_called
    };
    let spot = Room {
        point_light: false,
        spot: Some((SPOT_AT, forward(SPOT_ROTATION), 50.0)),
        ..ambient
    };
    let behind = Room {
        point_light: false,
        spot: Some(([-1.5, 1.0, 0.8], [1.0, 0.0, 0.0], 60.0)),
        ..ambient
    };
    let sun = Room {
        spot: None,
        sun: Some((40.0, 25.0)),
        ..behind
    };
    let gradient = Room {
        sun: None,
        panel_set_emissive: Some([0.0; 3]),
        gradient: Some([[0.5, 0.6, 0.9], [0.4, 0.35, 0.3], [0.15, 0.12, 0.1]]),
        ..sun
    };
    let cube = Room {
        cube: true,
        ..gradient
    };
    let flat = Room {
        ambient: [0.5, 0.6, 0.9],
        gradient: None,
        cube: false,
        ..cube
    };
    // With the values outside the probe comparator's tolerance (of 5070) measured with Unbound's
    // clusters, transport and visibility, the light probe coefficients off (of 243) with its
    // probe transport, and the median relative error in ten-thousandths. (Without any budget of
    // references the cases from `room-pointoff` on have about the same medians, 0.9 to 1.6%,
    // and the environment-only ones from `room-gradient` on are 0.6 to 0.7% low at the median,
    // with this tree or one of positions alone: the transport's, cause open; the earlier budget
    // over a tree of positions alone happened to offset it. In an earlier local experiment,
    // before the present cluster tree and budget of references, with the Editor's own cluster
    // geometry, which its precompute keeps outside the project, and this transport, the first
    // four were 12, 14, 29 and 81 values: docs/REALTIME_GI.md, Unbound's precompute.)
    let cases = [
        (BASE, "room-base", 69, 14, 54),
        (moved, "room-moved", 109, 22, 67),
        (lit, "room-intensity", 224, 49, 59),
        (Room { bounce: 3.0, ..lit }, "room-bounce", 345, 82, 55),
        (
            Room {
                indirect_scale: 2.0,
                ..lit
            },
            "room-indirectscale",
            292,
            60,
            57,
        ),
        (call, "room-emission-call", 234, 50, 67),
        (set, "room-setemissive", 323, 66, 62),
        (then, "room-setemissive-then-call", 323, 66, 62),
        (blue_called, "room-albedo-call", 330, 63, 71),
        (ambient, "room-env-call", 354, 64, 61),
        (
            Room {
                point_light: false,
                ..ambient
            },
            "room-pointoff",
            407,
            37,
            86,
        ),
        (spot, "room-spot", 369, 36, 74),
        (behind, "room-spot-behind", 363, 36, 81),
        (sun, "room-directional", 457, 34, 61),
        (
            Room {
                sun: Some((57.0, -33.0)),
                ..sun
            },
            "room-directional-turned",
            504,
            34,
            71,
        ),
        (sun, "room-directional-noshadows", 461, 33, 69),
        (gradient, "room-gradient", 84, 0, 152),
        (cube, "room-envdata", 131, 0, 85),
        (flat, "room-sky-none", 129, 0, 100),
    ];
    for (room, case, measured, probes, measured_median) in cases {
        if case == "room-emission-call" {
            r.set(lit);
            r.converge();
        }
        let (fails, total, median) = r.case(room, case);
        eprintln!(
            "{case}: {fails} of {total} values outside the tolerance, median relative error {median}"
        );
        // The light probes' coefficients (243 of the nine probes) beyond the probe comparator's
        // tolerance plus 1% of their band 0 (as the replay of the Editor's own data counts them).
        let (off, worst) = r.probes(case);
        eprintln!("{case} probes: {off} coefficients off, worst {worst}");
        assert!(
            off * 100 <= probes * 115,
            "{case}: {off} probe coefficients off"
        );
        assert!(
            fails * 100 <= measured * 115,
            "{case}: {fails} values outside the tolerance"
        );
        // The median in ten-thousandths, within 15% and a twentieth of a percent of it.
        assert!(
            median * 1e4 <= measured_median as f32 * 1.15 + 5.0,
            "{case}: median relative error {median}"
        );
    }
}

/// Per probe, the environment values a probe set references.
fn environment_references(set: &crate::data::ProbeSet) -> Vec<std::collections::BTreeSet<u32>> {
    set.probes
        .iter()
        .map(|p| {
            p.references
                .iter()
                .filter(|r| set.dependencies[r.0 as usize] == crate::data::ENVIRONMENT_ID)
                .map(|r| r.1)
                .collect()
        })
        .collect()
}

/// Per texel of a transport, the sum of its weights (the share of its rays that meet a value).
fn texel_weight_sums(s: &System) -> Vec<f32> {
    let mut sums = Vec::new();
    for g in &s.transport.segments {
        let n = g.references.len();
        for k in 0..g.texels.len() {
            sums.push(
                (0..n)
                    .map(|r| {
                        g.reference_weights[r] as f32
                            * g.weights[k * n + r] as f32
                            * g.weight_scale()
                    })
                    .sum(),
            );
        }
    }
    sums.sort_by(f32::total_cmp);
    sums
}

#[test]
fn own_references_keep_the_light_and_the_editors_environment_values() {
    // Unbound's light probes of the Room at the budget of 64 references: the environment values
    // each references against the Editor's, and the light the references keep (all of it, as
    // the Editor's: within 0.005 of each probe's band 0 of 1, its texels' weights summing to 1).
    let data = room_data();
    let (own, set) = own_room_precompute(&data, "Room", Some(&ROOM_PROBES));
    let set = set.unwrap();
    let editor = &data.probe_sets[0];
    let (ours, theirs) = (environment_references(&set), environment_references(editor));
    let same = ours.iter().zip(&theirs).filter(|(a, b)| a == b).count();
    let apart: usize = ours
        .iter()
        .zip(&theirs)
        .map(|(a, b)| a.symmetric_difference(b).count())
        .sum();
    eprintln!("environment references: {same} of 9 probes the Editor's, {apart} values apart");
    // Measured: 5 of 9 the same, the other four 28 values apart.
    assert!(same >= 5 && apart * 100 <= 28 * 115, "{same} {apart}");
    for (p, (ours, theirs)) in set.probes.iter().zip(&editor.probes).enumerate() {
        let band0 = |p: &crate::data::Probe| p.weights.iter().map(|w| w[0]).sum::<f32>();
        assert!(ours.references.len() <= 64);
        assert!(
            (band0(ours) - 1.0).abs() < 1e-3,
            "probe {p}: {}",
            band0(ours)
        );
        assert!(
            (band0(theirs) - 1.0).abs() < 5e-3,
            "probe {p}: {}",
            band0(theirs)
        );
    }
    for (s, min_p10) in [(&own, 0.995), (&data.systems[0], 0.99)] {
        let sums = texel_weight_sums(s);
        let (p10, median) = (sums[sums.len() / 10], sums[sums.len() / 2]);
        assert!(
            p10 > min_p10 && (median - 1.0).abs() < 1e-3,
            "{p10} {median}"
        );
    }
}

#[test]
fn own_transport_gives_the_directionality_of_the_editors() {
    // RoomDirectional with Unbound's clusters and transport: the directionality the transport's
    // per-reference directions give, against the Editor's.
    let data = scene_data("RoomDirectional");
    let own = own_room_system(&data, "RoomDirectional");
    let mut r = Replay::scene("RoomDirectional");
    r.solver = SystemSolver::new(Arc::new(own)).unwrap();
    r.data.systems[0] = r.solver.system().clone();
    r.solver.set_directional(true).unwrap();
    let moved = Room {
        light: MOVED,
        ..BASE
    };
    for (room, case) in [
        (BASE, "roomdirectional-base"),
        (moved, "roomdirectional-moved"),
    ] {
        let (fails, total, median) = r.case(room, case);
        let (width, texels) = reference_file(&format!("{case}.dir"));
        let t = &r.solver.system().transport;
        let ours = r.solver.directionality().unwrap();
        let (mut count, mut off, mut sum) = (0, 0, 0f32);
        let mut channel = [0f32; 4];
        let mut signed = [0f32; 4];
        for y in 0..t.height as usize {
            for x in 0..t.width as usize {
                let e = texels[y * width + x];
                if e[3] <= 0.0 {
                    continue;
                }
                for k in 0..4 {
                    let d = (ours[y * t.width as usize + x][k] as f32 - e[k] * 255.0).abs();
                    channel[k] += d;
                    signed[k] += ours[y * t.width as usize + x][k] as f32 - e[k] * 255.0;
                    count += 1;
                    sum += d;
                    off += (d > 2.5) as usize;
                }
            }
        }
        let mean = sum / count as f32;
        eprintln!(
            "{case}: lightmap {fails} of {total} outside, median {median}; directionality {off} of {count} more than 2.5/255 off, mean {mean}, per channel {:?} signed {:?}",
            channel.map(|c| c / (count / 4) as f32),
            signed.map(|c| c / (count / 4) as f32)
        );
        // Measured: 62 and 122 lightmap values outside the tolerance; the directionality 4.8/255
        // off on average (0.2/255 from the Editor's transport), a third of its values more than
        // 2.5/255 (docs/REALTIME_GI.md).
        assert!(
            fails * 100 <= [62, 122][(case != "roomdirectional-base") as usize] * 115,
            "{case}"
        );
        assert!(count > 6000 && mean < 5.5, "{case}: {mean}");
    }
}

#[test]
fn own_visibility_of_the_editors_points_matches_its_precompute() {
    // The visibility Unbound computes for the Editor's own clusters of the Room (its points)
    // against the values the Editor stored: the same 27 rings, and per direction and cluster
    // the same 2-bit share of points that see the sky but for points near a step (the stored
    // points are rounded to 8 bits in their cluster's bounds).
    use crate::precompute::clusters;
    let data = room_data();
    let editor = &data.systems[0];
    let stored = editor.visibility.as_ref().unwrap();
    assert_eq!(stored.rings(), &crate::visibility::ring_layout(27)[..]);
    let own = room_instances(&data);
    let instances: Vec<clusters::Instance> = own
        .iter()
        .map(|i| clusters::Instance {
            positions: &i.positions,
            normals: &i.normals,
            texels: &i.texels,
            triangles: &CUBE_TRIANGLES,
            cluster_size: 1.0,
            modelling_tolerance: 0.01,
        })
        .collect();
    let surfaces = clusters::cluster(&instances, 52, 52).unwrap();
    let scene = crate::precompute::scene::Scene::new(vec![&surfaces], vec![[7; 16]]).unwrap();
    let ours = crate::precompute::visibility::visibility(&editor.input, &scene).unwrap();
    assert_eq!(ours.rings(), stored.rings());
    let (same, near, total) = visibility_agreement(&ours, stored, editor.input.clusters());
    eprintln!("visibility: {same} of {total} values the Editor's, {near} within one step");
    // Measured: 99.5% the same, every one within one step.
    assert!(
        same * 1000 >= total * 990 && near == total,
        "{same} {near} {total}"
    );
}

/// How many of the visibility values of `n` clusters are `stored`'s, how many within one step,
/// and how many there are.
fn visibility_agreement(
    ours: &crate::visibility::Visibility,
    stored: &crate::visibility::Visibility,
    n: usize,
) -> (usize, usize, usize) {
    assert_eq!(ours.rings(), stored.rings());
    let directions: u32 = stored.rings().iter().map(|r| r.1).sum();
    let (mut same, mut near, mut total) = (0, 0, 0);
    for d in 0..directions as usize {
        let (a, b) = (ours.values(d, n).unwrap(), stored.values(d, n).unwrap());
        for (x, y) in a.iter().zip(&b) {
            same += (x == y) as usize;
            near += (x.abs_diff(*y) <= 1) as usize;
            total += 1;
        }
    }
    (same, near, total)
}

/// The Room's light probes (its light probe group, in its order).
const ROOM_PROBES: [[f32; 3]; 9] = [
    [-2.0, 0.5, -2.0],
    [-2.0, 0.5, 2.0],
    [-2.0, 3.5, -2.0],
    [-2.0, 3.5, 2.0],
    [2.0, 0.5, -2.0],
    [2.0, 0.5, 2.0],
    [2.0, 3.5, -2.0],
    [2.0, 3.5, 2.0],
    [0.0, 2.0, 0.0],
];

/// Per renderer of a probe scene (in its mapping order): Unbound's realtime lightmap UVs where
/// these tests make them, else (the built-in quad and plane and the grid of RoomAuto, single flat
/// charts) a rectangle of the precomputed size whose blocks are all used.
fn scene_outputs(scene: &str, data: &Precomputed) -> Vec<crate::realtime_uv::Output> {
    let names = renderer_names(scene);
    (0..data.renderers.len())
        .map(|k| {
            let name = names[&data.renderers[k].0].as_str();
            let made = match scene {
                "RoomAuto" => AUTO_SHAPES
                    .iter()
                    .any(|s| s.0 == name)
                    .then(|| auto_shape_uvs(name)),
                "RoomTurned" => turned_uvs(name),
                "RoomCharts" if PANELS.iter().any(|p| p.0 == name) => Some(panel_uvs(name)),
                "RoomHoles" if HOLE_PANELS.iter().any(|p| p.0 == name) => hole_panel_uvs(name),
                _ => None,
            };
            let room = match name {
                "Floor" | "Ceiling" => Some([6.0, 0.2, 6.0]),
                "Back" => Some([6.0, 4.0, 0.2]),
                "Left" | "Right" => Some([0.2, 4.0, 6.0]),
                "Block" => Some([1.2, 1.5, 1.2]),
                "Panel" => Some([1.0, 1.2, 0.1]),
                _ => None,
            };
            made.or_else(|| room.map(|scale| cube_uvs(scale, 0.5)))
                .unwrap_or_else(|| {
                    let system = data
                        .systems
                        .iter()
                        .find(|s| {
                            (s.first_renderer..s.first_renderer + s.renderer_count).contains(&k)
                        })
                        .unwrap();
                    let st = data.renderer_st[k];
                    let (w, h) = (
                        (st[0] * system.transport.width as f32).round() as u32,
                        (st[1] * system.transport.height as f32).round() as u32,
                    );
                    crate::realtime_uv::Output {
                        width: w,
                        height: h,
                        uvs: Vec::new(),
                        charts: vec![crate::realtime_uv::PlacedChart {
                            rect: [0, 0, w, h],
                            blocks: vec![true; (w / 2 * (h / 2)) as usize],
                        }],
                    }
                })
        })
        .collect()
}

/// The probe's scenes whose systems Unbound lays out.
const LAYOUT_SCENES: [&str; 9] = [
    "Room",
    "RoomScaled",
    "RoomDirectional",
    "RoomSystems",
    "RoomCharts",
    "RoomAuto",
    "RoomTurned",
    "RoomHoles",
    "RoomBakedEnvironment",
];

#[test]
fn systems_and_atlases_are_laid_out_as_the_precomputes() {
    // Each system of the Editor's packed from its renderers (in its order) as Unbound packs
    // them: the system's size, where each renderer lies in it, the chart mask, and the atlases.
    use crate::precompute::systems::{chart_mask, pack_atlases, pack_system};
    for scene in LAYOUT_SCENES {
        let data = scene_data(scene);
        let outputs = scene_outputs(scene, &data);
        let mut sizes = Vec::new();
        for (s, system) in data.systems.iter().enumerate() {
            let range = system.first_renderer..system.first_renderer + system.renderer_count;
            let mine: Vec<&crate::realtime_uv::Output> = outputs[range.clone()].iter().collect();
            let layout = pack_system(&mine, LINUX_SORT).unwrap();
            let (sw, sh) = (system.transport.width, system.transport.height);
            assert_eq!(
                (layout.width, layout.height),
                (sw, sh),
                "{scene} system {s}"
            );
            for (i, k) in range.enumerate() {
                let st = layout.scale_offset(i, mine[i]);
                let editor = data.renderer_st[k];
                assert!(
                    (0..4).all(|c| (st[c] - editor[c]).abs() < 1e-6),
                    "{scene} system {s} renderer {k}: {st:?} where the Editor has {editor:?}"
                );
            }
            // RoomAuto (21 renderers) needs the order the sort leaves equal shapes in.
            assert!(
                chart_mask(&layout, &mine) == system.chart_mask,
                "{scene} system {s}: the chart mask"
            );
            sizes.push([sw, sh]);
        }
        let atlases = pack_atlases(&sizes).unwrap();
        assert_eq!(atlases.sizes, data.atlas_sizes, "{scene}");
        let editor: Vec<(usize, [u32; 2])> = data
            .systems
            .iter()
            .map(|s| (s.atlas, [s.atlas_offset.0, s.atlas_offset.1]))
            .collect();
        assert_eq!(atlases.placements, editor, "{scene}");
    }
}

/// Each renderer's (scene file ID) local-to-world matrix (3 rows of 4), through its parents.
fn renderer_matrices(scene: &str) -> std::collections::HashMap<i64, [[f32; 4]; 3]> {
    let text =
        std::fs::read_to_string(probe().join(format!("Assets/Scenes/{scene}.unity"))).unwrap();
    let numbers = |line: &str| -> Vec<f32> {
        line.split(|c| c == '{' || c == '}' || c == ',')
            .filter_map(|part| part.split(':').nth(1).and_then(|v| v.trim().parse().ok()))
            .collect()
    };
    let (mut owners, mut transforms) = (
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
    );
    let mut by_object = std::collections::HashMap::new();
    for doc in text.split("--- !u!").skip(1) {
        let class = doc.split(' ').next().unwrap();
        let own: i64 = doc
            .split(" &")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let field = |key: &str| {
            doc.lines()
                .find_map(|l| l.trim().strip_prefix(key))
                .map(str::trim)
        };
        let id_of = |key: &str| {
            field(key)
                .unwrap()
                .trim_start_matches("{fileID:")
                .trim_end_matches('}')
                .trim()
                .parse::<i64>()
                .unwrap()
        };
        match class {
            "23" => {
                owners.insert(own, id_of("m_GameObject:"));
            }
            "4" => {
                let v = |key: &str| numbers(field(key).unwrap());
                let (p, q, k) = (
                    v("m_LocalPosition:"),
                    v("m_LocalRotation:"),
                    v("m_LocalScale:"),
                );
                transforms.insert(
                    own,
                    (
                        id_of("m_Father:"),
                        [p[0], p[1], p[2]],
                        [q[0], q[1], q[2], q[3]],
                        [k[0], k[1], k[2]],
                    ),
                );
                by_object.insert(id_of("m_GameObject:"), own);
            }
            _ => {}
        }
    }
    let local = |t: &(i64, [f32; 3], [f32; 4], [f32; 3])| -> [[f32; 4]; 3] {
        let columns =
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e: [f32; 3]| rotated(t.2, e));
        std::array::from_fn(|r| {
            [
                columns[0][r] * t.3[0],
                columns[1][r] * t.3[1],
                columns[2][r] * t.3[2],
                t.1[r],
            ]
        })
    };
    let product = |a: [[f32; 4]; 3], b: [[f32; 4]; 3]| -> [[f32; 4]; 3] {
        std::array::from_fn(|r| {
            std::array::from_fn(|c| {
                (0..3).map(|k| a[r][k] * b[k][c]).sum::<f32>() + if c == 3 { a[r][3] } else { 0.0 }
            })
        })
    };
    owners
        .into_iter()
        .map(|(renderer, object)| {
            let mut id = by_object[&object];
            let mut m = local(&transforms[&id]);
            while transforms[&id].0 != 0 {
                id = transforms[&id].0;
                m = product(local(&transforms[&id]), m);
            }
            (renderer, m)
        })
        .collect()
}

/// The positions of a renderer's mesh in a probe scene (a unit cube for the built-in quad and
/// plane and RoomAuto's grid: no scene of the probe is split where they are).
fn local_positions(scene: &str, name: &str) -> Vec<[f32; 3]> {
    if scene == "RoomTurned" {
        if let Some((Some(asset), _, _)) = turned_shape(name) {
            return turned_mesh(asset).0;
        }
    }
    if let Some(&(_, Some(asset), ..)) = AUTO_SHAPES.iter().find(|s| s.0 == name) {
        return auto_mesh(asset).0;
    }
    if let Some(&(_, xs, ys, rows, plates, _)) = PANELS.iter().find(|p| p.0 == name) {
        return panel(xs, ys, rows, plates).0;
    }
    if let Some(&(_, xs, ys, rows, plates)) = HOLE_PANELS.iter().find(|p| p.0 == name) {
        return panel(xs, ys, rows, plates).0;
    }
    CUBE_POSITIONS.to_vec()
}

/// Each renderer's (scene file ID) Lightmap Parameters reference, as the scene has it.
fn renderer_parameters(scene: &str) -> std::collections::HashMap<i64, String> {
    let text =
        std::fs::read_to_string(probe().join(format!("Assets/Scenes/{scene}.unity"))).unwrap();
    text.split("--- !u!")
        .skip(1)
        .filter(|doc| doc.starts_with("23 "))
        .map(|doc| {
            let id = doc
                .split(" &")
                .nth(1)
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap();
            let parameters = doc
                .lines()
                .find_map(|l| l.trim().strip_prefix("m_LightmapParameters:"))
                .unwrap()
                .trim()
                .to_string();
            (id.parse().unwrap(), parameters)
        })
        .collect()
}

fn sorted_names<'a>(names: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut v: Vec<&str> = names.collect();
    v.sort();
    v
}

/// The renderers of a probe scene (in its mapping order) as systems are grouped: the bounds of
/// their meshes through their matrices (as Renderer.bounds) and their UV spaces.
fn scene_members(
    scene: &str,
    data: &Precomputed,
    outputs: &[crate::realtime_uv::Output],
) -> Vec<crate::precompute::systems::Member> {
    use crate::precompute::systems::Member;
    let names = renderer_names(scene);
    let matrices = renderer_matrices(scene);
    (0..data.renderers.len())
        .map(|k| {
            let name = names[&data.renderers[k].0].as_str();
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for p in local_positions(scene, name) {
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
            // The mesh's bounds through the renderer's matrix, as Renderer.bounds.
            let m = matrices[&data.renderers[k].0];
            let (mut wlo, mut whi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for corner in 0..8 {
                let p = [0, 1, 2].map(|a| if corner >> a & 1 == 0 { lo[a] } else { hi[a] });
                for r in 0..3 {
                    let w = m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3];
                    wlo[r] = wlo[r].min(w);
                    whi[r] = whi[r].max(w);
                }
            }
            Member::new(wlo, whi, &outputs[k])
        })
        .collect()
}

#[test]
fn renderers_split_into_systems_as_the_precomputes() {
    // RoomSystems: the walls and the panel with Lightmap Parameters of their own (System Tag
    // 1) are a system of their own. RoomTurned: its renderers take more texels than a system
    // holds and split in two by their places, as the Editor's. The others are one system each.
    use crate::precompute::systems::{pack_system, scene_systems};
    for scene in LAYOUT_SCENES {
        let data = scene_data(scene);
        let outputs = scene_outputs(scene, &data);
        let names = renderer_names(scene);
        let parameters = renderer_parameters(scene);
        let members = scene_members(scene, &data, &outputs);
        let keys: Vec<&String> = data.renderers.iter().map(|r| &parameters[&r.0]).collect();
        let systems = scene_systems(&members, &keys, |group| {
            let mine: Vec<&crate::realtime_uv::Output> =
                group.iter().map(|&i| &outputs[i]).collect();
            pack_system(&mine, LINUX_SORT).is_ok()
        });
        let mut ours: Vec<Vec<&str>> = systems
            .iter()
            .map(|s| sorted_names(s.iter().map(|&k| names[&data.renderers[k].0].as_str())))
            .collect();
        let mut editor: Vec<Vec<&str>> = data
            .systems
            .iter()
            .map(|s| {
                sorted_names(
                    (s.first_renderer..s.first_renderer + s.renderer_count)
                        .map(|k| names[&data.renderers[k].0].as_str()),
                )
            })
            .collect();
        ours.sort();
        editor.sort();
        assert_eq!(ours, editor, "{scene}");
        assert_eq!(
            ours.len(),
            match scene {
                "RoomSystems" | "RoomTurned" => 2,
                _ => 1,
            },
            "{scene}"
        );
    }
}

/// A scene's renderers (scene file IDs) in the order the scene file lists them.
fn renderer_order(scene: &str) -> Vec<i64> {
    let text =
        std::fs::read_to_string(probe().join(format!("Assets/Scenes/{scene}.unity"))).unwrap();
    text.split("--- !u!")
        .skip(1)
        .filter(|doc| doc.starts_with("23 "))
        .map(|doc| {
            let id = doc.split(" &").nth(1).unwrap();
            id.split_whitespace().next().unwrap().parse().unwrap()
        })
        .collect()
}

#[test]
fn systems_in_unbounds_order() {
    // The systems as Unbound makes them, its renderers in the scene file's order (the Editor's
    // order comes from content hashes Unbound does not make): the same renderers per system as
    // the Editor's, each in a UV space of its own size, while a system's size may differ where
    // shapes of equal blocks come in another order.
    use crate::precompute::systems::{Member, chart_mask, pack_system, scene_systems};
    for scene in LAYOUT_SCENES {
        let data = scene_data(scene);
        let outputs = scene_outputs(scene, &data);
        let index: std::collections::HashMap<i64, usize> = data
            .renderers
            .iter()
            .enumerate()
            .map(|(k, r)| (r.0, k))
            .collect();
        // (Renderers outside realtime GI, the probe-lit sphere, are not in the mapping.)
        let order: Vec<usize> = renderer_order(scene)
            .iter()
            .filter_map(|id| index.get(id).copied())
            .collect();
        assert_eq!(order.len(), data.renderers.len(), "{scene}");
        let parameters = renderer_parameters(scene);
        let all = scene_members(scene, &data, &outputs);
        let members: Vec<Member> = order.iter().map(|&k| all[k]).collect();
        let keys: Vec<&String> = order
            .iter()
            .map(|&k| &parameters[&data.renderers[k].0])
            .collect();
        let fits = |group: &[usize]| {
            let mine: Vec<&crate::realtime_uv::Output> =
                group.iter().map(|&i| &outputs[order[i]]).collect();
            pack_system(&mine, LINUX_SORT).is_ok()
        };
        for system in scene_systems(&members, &keys, fits) {
            let mine: Vec<&crate::realtime_uv::Output> =
                system.iter().map(|&i| &outputs[order[i]]).collect();
            let layout = pack_system(&mine, LINUX_SORT).unwrap();
            let mask = chart_mask(&layout, &mine);
            let blocks: usize = mine
                .iter()
                .flat_map(|o| &o.charts)
                .map(|c| c.blocks.iter().filter(|&&b| b).count())
                .sum();
            assert_eq!(
                mask.iter().filter(|&&c| c != crate::data::NO_CHART).count(),
                blocks * 4,
                "{scene}: charts overlap"
            );
            // The Editor's system of these renderers, and its size.
            let ids: Vec<i64> = system.iter().map(|&i| data.renderers[order[i]].0).collect();
            let editor = data
                .systems
                .iter()
                .find(|e| {
                    let range = e.first_renderer..e.first_renderer + e.renderer_count;
                    e.renderer_count == ids.len()
                        && range
                            .into_iter()
                            .all(|k| ids.contains(&data.renderers[k].0))
                })
                .unwrap();
            let size = (editor.transport.width, editor.transport.height);
            // Measured: in their scene order the shapes of RoomAuto and RoomHoles pack larger.
            let expected = match (scene, size) {
                ("RoomAuto", _) => (68, 70),
                ("RoomHoles", _) => (52, 64),
                _ => size,
            };
            assert_eq!(
                (layout.width, layout.height),
                expected,
                "{scene}: Editor {size:?}"
            );
        }
    }
}

/// The texels of `case`'s reference against a converged solver of Unbound's own precompute of a
/// probe scene (`baked`, renderers named by the Editor's file IDs), renderer by renderer through
/// each one's place in either layout and its charts' blocks (`outputs`, by file ID): (values
/// outside the probe comparator's tolerance, values compared, median relative error).
fn compare_baked(
    baked: &Precomputed,
    encoded: &[&[u32]],
    editor: &Precomputed,
    outputs: &std::collections::HashMap<i64, crate::realtime_uv::Output>,
    case: &str,
) -> (usize, usize, f32) {
    let (width, texels) = reference(case);
    let place = |data: &Precomputed, id: i64| {
        let k = data.renderers.iter().position(|r| r.0 == id).unwrap();
        let s = data
            .systems
            .iter()
            .position(|s| (s.first_renderer..s.first_renderer + s.renderer_count).contains(&k))
            .unwrap();
        let system = &data.systems[s];
        let st = data.renderer_st[k];
        let (w, h) = (
            system.transport.width as f32,
            system.transport.height as f32,
        );
        (
            s,
            [(st[2] * w).round() as usize, (st[3] * h).round() as usize],
            [
                system.atlas_offset.0 as usize,
                system.atlas_offset.1 as usize,
            ],
        )
    };
    let (mut fails, mut total, mut relative) = (0, 0, Vec::new());
    for &(id, _) in &baked.renderers {
        let (s, ours, _) = place(baked, id);
        let (_, theirs, atlas) = place(editor, id);
        let sw = baked.systems[s].transport.width as usize;
        for chart in &outputs[&id].charts {
            let [left, bottom, cw, _] = chart.rect.map(|v| v as usize);
            for (b, _) in chart.blocks.iter().enumerate().filter(|(_, used)| **used) {
                let (bx, by) = (left + b % (cw / 2) * 2, bottom + b / (cw / 2) * 2);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (x, y) = (bx + dx, by + dy);
                    let r = texels[(atlas[1] + theirs[1] + y) * width + atlas[0] + theirs[0] + x];
                    if r[3] <= 0.0 {
                        continue;
                    }
                    let got =
                        crate::solver::decode_rgb9e5(encoded[s][(ours[1] + y) * sw + ours[0] + x]);
                    for k in 0..3 {
                        let d = (got[k] - r[k]).abs();
                        total += 1;
                        fails += (d > 0.02 + 0.05 * r[k].abs()) as usize;
                        relative.push(d / r[k].abs().max(1e-3));
                    }
                }
            }
        }
    }
    relative.sort_by(f32::total_cmp);
    (fails, total, relative[relative.len() / 2])
}

#[test]
fn the_room_baked_from_its_renderers_lights_as_the_editors() {
    // The Room made from its renderers alone by Unbound's precompute (the systems, their layout,
    // clusters, transport and probes), its renderers in the scene file's order, lit as
    // `room-base`: as the Room with Unbound's precompute over the Editor's layout.
    use crate::precompute::bake::{BakeRenderer, bake};
    let editor = room_data();
    let names = renderer_names("Room");
    let ids: Vec<i64> = renderer_order("Room")
        .into_iter()
        .filter(|id| editor.renderers.iter().any(|r| r.0 == *id))
        .collect();
    let meshes: Vec<(Vec<[f32; 3]>, crate::realtime_uv::Output)> = ids
        .iter()
        .map(|id| {
            let &(_, scale, at) = ROOM_SHAPES.iter().find(|r| r.0 == names[id]).unwrap();
            (
                CUBE_POSITIONS
                    .iter()
                    .map(|p| std::array::from_fn(|i| p[i] * scale[i] + at[i]))
                    .collect(),
                cube_uvs(scale, 0.5),
            )
        })
        .collect();
    let renderers: Vec<BakeRenderer> = ids
        .iter()
        .zip(&meshes)
        .map(|(&id, (positions, uvs))| {
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for p in positions {
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
            BakeRenderer {
                id: (id, 0),
                positions,
                normals: &CUBE_NORMALS,
                triangles: &CUBE_TRIANGLES,
                uvs,
                bounds: (lo, hi),
                cluster_size: 1.0,
                modelling_tolerance: 0.01,
                group: 0,
                settings: crate::precompute::transport::DEFAULT_SETTINGS,
            }
        })
        .collect();
    let baked = bake(&renderers, &ROOM_PROBES).unwrap();
    assert!(baked.refused.is_empty());
    // The encoding the cache keeps gives it back to the byte.
    let bytes = baked.encode();
    let back = crate::precompute::bake::Baked::decode(&bytes).unwrap();
    assert_eq!(back.encode(), bytes);
    assert!(crate::precompute::bake::Baked::decode(&bytes[..bytes.len() - 1]).is_err());
    let baked = baked.data;
    let back = back.data;
    assert_eq!(baked.systems.len(), 1);
    assert_eq!(baked.atlas_sizes, vec![64]);
    let system = &baked.systems[0];
    assert_eq!((system.transport.width, system.transport.height), (52, 52));
    let mut r = Replay::new();
    r.solver = SystemSolver::new(Arc::new(back.systems[0].clone())).unwrap();
    r.probes = ProbeSetSolver::new(
        Arc::new(back.probe_sets[0].clone()),
        std::slice::from_ref(&r.solver),
    )
    .unwrap();
    r.data = back.clone();
    r.set(BASE);
    r.converge();
    let outputs: std::collections::HashMap<i64, crate::realtime_uv::Output> = ids
        .iter()
        .zip(&meshes)
        .map(|(&id, (_, uvs))| (id, uvs.clone()))
        .collect();
    let (fails, total, median) =
        compare_baked(&back, &[r.solver.encoded()], &editor, &outputs, "room-base");
    eprintln!("room-base baked: {fails} of {total} outside the tolerance, median {median}");
    let (off, worst) = r.probes("room-base");
    eprintln!("room-base baked probes: {off} coefficients off, worst {worst}");
    // Measured: 15 (with the Editor's layout 14).
    assert!(off * 100 <= 15 * 115, "{off} probe coefficients off");
    assert!(total > 4000 && median < 0.01);
    // Measured: 69 (over the Editor's layout 69).
    assert!(fails * 100 <= 69 * 115, "{fails}");
}

/// A mesh asset of the probe as `RealtimeGISetup.Custom` writes it (positions, normals, uv0 and
/// uv1 interleaved in one stream of 40 bytes a vertex; 16-bit indices): its positions, normals,
/// lightmap UVs (uv1) and triangles.
fn probe_mesh(asset: &str) -> AutoMesh {
    let text = std::fs::read_to_string(probe().join(format!("Assets/Scenes/{asset}.asset")))
        .unwrap_or_else(|e| panic!("{asset}: {e}"));
    let field = |name: &str| {
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with(name))
            .unwrap_or_else(|| panic!("{asset}: no {name}"));
        line.split_once(':').unwrap().1.trim().to_string()
    };
    let bytes = |hex: &str| -> Vec<u8> {
        (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    };
    assert_eq!(field("m_IndexFormat:"), "0", "{asset}");
    let count: usize = field("m_VertexCount:").parse().unwrap();
    let data = bytes(&field("_typelessdata:"));
    assert_eq!(data.len(), count * 40, "{asset}");
    let float = |at: usize| f32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    let indices: Vec<u32> = bytes(&field("m_IndexBuffer:"))
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]) as u32)
        .collect();
    let positions = (0..count)
        .map(|v| [0, 1, 2].map(|k| float(40 * v + 4 * k)))
        .collect();
    let normals = (0..count)
        .map(|v| [0, 1, 2].map(|k| float(40 * v + 12 + 4 * k)))
        .collect();
    let uvs = (0..count)
        .map(|v| [0, 1].map(|k| float(40 * v + 32 + 4 * k)))
        .collect();
    let triangles = indices
        .chunks_exact(3)
        .map(|t| [t[0], t[1], t[2]])
        .collect();
    (positions, normals, uvs, triangles)
}

/// A renderer as `check_fitting_layouts` takes it: its mesh, instance matrix, limits and world
/// units per texel.
type FittingShape = (
    AutoMesh,
    crate::instance::Matrix,
    crate::auto_charts::Params,
    f32,
);

/// Checks each renderer of `scene` that `shape` names (its mesh, instance matrix and limits)
/// against the scene's precomputed chart mask, its realtime lightmap UVs taken among the ways
/// the precompute's rounding allows (`realtime_uv::fitting_uvs`); answers the number of charts
/// of each renderer checked, by name.
fn check_fitting_layouts(
    scene: &str,
    shape: &dyn Fn(&str) -> Option<FittingShape>,
) -> std::collections::BTreeMap<String, usize> {
    let data = scene_data(scene);
    let names = renderer_names(scene);
    let mut checked = std::collections::BTreeMap::new();
    for (k, &(object, _)) in data.renderers.iter().enumerate() {
        let name = names[&object].as_str();
        let Some(((positions, normals, uvs, triangles), matrix, params, pixel_size)) = shape(name)
        else {
            continue;
        };
        let system = data
            .systems
            .iter()
            .find(|s| (s.first_renderer..s.first_renderer + s.renderer_count).contains(&k))
            .unwrap();
        let (positions, normals) = crate::instance::apply(&matrix, &positions, &normals).unwrap();
        let out = crate::realtime_uv::fitting_uvs(
            &crate::realtime_uv::Input {
                positions: &positions,
                uvs: &uvs,
                triangles: &triangles,
                pixel_size,
                min_chart_texels: 4,
                charts: crate::realtime_uv::Charts::Automatic {
                    normals: &normals,
                    params,
                },
            },
            system,
            k - system.first_renderer,
            data.renderer_st[k],
        )
        .unwrap_or_else(|e| panic!("{scene} {name}: {e:#}"));
        assert_eq!(
            out.ways, 1,
            "{scene} {name}: the system's data does not settle its layout"
        );
        checked.insert(name.to_string(), out.output.charts.len());
    }
    checked
}

/// The Room's own renderers (cubes) of a scene made as RoomAuto's room is.
fn room_cube(name: &str) -> Option<FittingShape> {
    let &(_, asset, scale, _, _) = AUTO_SHAPES.iter().take(7).find(|s| s.0 == name)?;
    assert!(asset.is_none());
    let cube = (
        CUBE_POSITIONS.to_vec(),
        CUBE_NORMALS.to_vec(),
        CUBE_UV2.to_vec(),
        CUBE_TRIANGLES.to_vec(),
    );
    Some((cube, scaled(scale), DEFAULT_LIMITS, 0.5))
}

#[test]
fn charts_of_curved_and_bent_parts_lie_where_the_precompute_put_them() {
    // RoomCurved: strips of a quarter circle and bent strips, each one part left on its own,
    // whose chart is its projection or its own lightmap UVs as their overlap and mapping error
    // decide. (Unity's sphere, cylinder and capsule are drawn by the probe's gate.)
    let shape = |name: &str| {
        if let Some(cube) = room_cube(name) {
            return Some(cube);
        }
        match name {
            "Arc" | "ArcStretched" | "ArcFolded" | "Bent" | "BentStretched" => Some((
                probe_mesh(&format!("RoomCurved{name}")),
                ONE.map(f32::from_bits),
                DEFAULT_LIMITS,
                0.5,
            )),
            // Scale In Lightmap 4 and 0.25: laid out at the scene's realtime resolution as
            // they are at 1.
            "ScaleUp" | "ScaleDown" => {
                let size = if name == "ScaleUp" {
                    [0.6; 3]
                } else {
                    [2.4, 0.1, 1.6]
                };
                let cube = (
                    CUBE_POSITIONS.to_vec(),
                    CUBE_NORMALS.to_vec(),
                    CUBE_UV2.to_vec(),
                    CUBE_TRIANGLES.to_vec(),
                );
                Some((cube, scaled(size), DEFAULT_LIMITS, 0.5))
            }
            "Ball" | "Drum" | "Pill" => None,
            _ => panic!("{name}"),
        }
    };
    let checked = check_fitting_layouts("RoomCurved", &shape);
    eprintln!("{checked:?}");
    assert_eq!(checked.len(), 7 + 7);
}

#[test]
fn charts_that_rounding_decides_lie_where_the_precompute_put_them() {
    // RoomRounding: shapes whose charts the precompute's rounding decides, made each way it
    // allows and taken as the precomputed chart mask and clusters have them.
    let shape = |name: &str| {
        if let Some(cube) = room_cube(name) {
            return Some(cube);
        }
        let limits = |max_angle| crate::auto_charts::Params {
            max_angle,
            ..DEFAULT_LIMITS
        };
        match name {
            "Slab45" | "BoxOffOrigin" | "TiltedQuad" => Some((
                probe_mesh(&format!("RoomRounding{name}")),
                ONE.map(f32::from_bits),
                DEFAULT_LIMITS,
                0.5,
            )),
            "RoofAtLimit" => Some((
                probe_mesh("RoomRoundingRoofAtLimit"),
                ONE.map(f32::from_bits),
                limits(20.0),
                0.5,
            )),
            _ => panic!("{name}"),
        }
    };
    let checked = check_fitting_layouts("RoomRounding", &shape);
    eprintln!("{checked:?}");
    assert_eq!(checked.len(), 7 + 4);
}

/// A root GameObject's rotation (x, y, z, w) and scale as a probe scene stores them.
fn scene_transform(scene: &str, name: &str) -> ([f32; 4], [f32; 3]) {
    let text =
        std::fs::read_to_string(probe().join(format!("Assets/Scenes/{scene}.unity"))).unwrap();
    let docs: Vec<&str> = text.split("\n--- ").collect();
    let object = docs
        .iter()
        .find(|d| d.starts_with("!u!1 &") && d.contains(&format!("m_Name: {name}\n")))
        .unwrap_or_else(|| panic!("{scene}: no {name}"));
    let id = object[6..].split_whitespace().next().unwrap();
    let transform = docs
        .iter()
        .find(|d| d.starts_with("!u!4 &") && d.contains(&format!("m_GameObject: {{fileID: {id}}}")))
        .unwrap();
    let values = |key: &str| -> Vec<f32> {
        let line = transform
            .lines()
            .find(|l| l.trim_start().starts_with(key))
            .unwrap();
        let inner = &line[line.find('{').unwrap() + 1..line.rfind('}').unwrap()];
        inner
            .split(',')
            .map(|kv| kv.split(':').nth(1).unwrap().trim().parse().unwrap())
            .collect()
    };
    let (q, s) = (values("m_LocalRotation:"), values("m_LocalScale:"));
    ([q[0], q[1], q[2], q[3]], [s[0], s[1], s[2]])
}

fn rotation_scaled(q: [f32; 4], s: [f32; 3]) -> crate::instance::Matrix {
    let [x, y, z, w] = q;
    [
        s[0] * ((z * -2.0 * z + y * -2.0 * y) + 1.0),
        s[0] * ((z * 2.0 * w + y * 2.0 * x) + 0.0),
        s[0] * ((z * 2.0 * x + y * -2.0 * w) + 0.0),
        s[1] * ((x * 2.0 * y + z * -2.0 * w) + 0.0),
        s[1] * ((x * -2.0 * x + z * -2.0 * z) + 1.0),
        s[1] * ((x * 2.0 * w + z * 2.0 * y) + 0.0),
        s[2] * ((y * 2.0 * w + x * 2.0 * z) + 0.0),
        s[2] * ((y * 2.0 * z + x * -2.0 * w) + 0.0),
        s[2] * ((y * -2.0 * y + x * -2.0 * x) + 1.0),
    ]
}

fn matrix_product(
    a: crate::instance::Matrix,
    b: crate::instance::Matrix,
) -> crate::instance::Matrix {
    let mut o = [0.0f32; 9];
    for c in 0..3 {
        for r in 0..3 {
            o[3 * c + r] = (b[3 * c + 1] * a[3 + r] + b[3 * c + 2] * a[6 + r]) + b[3 * c] * a[r];
        }
    }
    o
}

/// The instance matrix the managed side gives a root renderer (`RealtimeGI.WorldScale`): its
/// rotation's inverse times its rotation and scale, in the same single-precision order.
fn root_instance_matrix(q: [f32; 4], s: [f32; 3]) -> crate::instance::Matrix {
    let (a, b) = (
        rotation_scaled([-q[0], -q[1], -q[2], q[3]], [1.0; 3]),
        rotation_scaled(q, s),
    );
    matrix_product(a, b)
}

#[test]
fn small_parts_the_systems_data_cannot_settle_take_the_first_way_that_fits() {
    // RoomSmall: a cube of 0.45 turned 25 degrees about Y (117 ways fit its chart mask; its
    // faces lie in clusters that sample them alike), a 6 cm cube turned about three axes (56
    // ways, no cluster samples it) and a 5 cm wedge (one way). The data settles none of the
    // cubes: the first way that fits is taken, the arithmetic here's own (the Editor's GI cache
    // has it for the 0.45 cube and the wedge; for the 6 cm cube it has another of the 56).
    let data = scene_data("RoomSmall");
    let names = renderer_names("RoomSmall");
    let mut ways = std::collections::BTreeMap::new();
    for (k, &(object, _)) in data.renderers.iter().enumerate() {
        let name = names[&object].as_str();
        let (positions, normals, uvs, triangles) = match name {
            "CubeTurned" | "CubeTiny" => (
                CUBE_POSITIONS.to_vec(),
                CUBE_NORMALS.to_vec(),
                CUBE_UV2.to_vec(),
                CUBE_TRIANGLES.to_vec(),
            ),
            "WedgeTiny" => probe_mesh("RoomSmallWedgeTiny"),
            _ => continue,
        };
        let (q, s) = scene_transform("RoomSmall", name);
        let matrix = root_instance_matrix(q, s);
        let (positions, normals) = crate::instance::apply(&matrix, &positions, &normals).unwrap();
        let input = crate::realtime_uv::Input {
            positions: &positions,
            uvs: &uvs,
            triangles: &triangles,
            pixel_size: 0.5,
            min_chart_texels: 4,
            charts: crate::realtime_uv::Charts::Automatic {
                normals: &normals,
                params: DEFAULT_LIMITS,
            },
        };
        let system = data
            .systems
            .iter()
            .find(|s| (s.first_renderer..s.first_renderer + s.renderer_count).contains(&k))
            .unwrap();
        let fit = crate::realtime_uv::fitting_uvs(
            &input,
            system,
            k - system.first_renderer,
            data.renderer_st[k],
        )
        .unwrap_or_else(|e| panic!("{name}: {e:#}"));
        // The first way that fits is the arithmetic's own.
        assert_eq!(
            fit.output,
            crate::realtime_uv::realtime_uvs(&input).unwrap(),
            "{name}"
        );
        ways.insert(name.to_string(), fit.ways);
    }
    assert_eq!(ways["WedgeTiny"], 1);
    assert!(ways["CubeTurned"] > 1 && ways["CubeTiny"] > 1, "{ways:?}");
}

#[test]
fn packed_transport_weights_unpack_squared_nibbles_and_reject_invalid_shifts() {
    // Room's LightingData.asset ships packed 4-bit squared weights alongside the 8-bit form.
    let room = scene_data("Room");
    assert!(
        room.systems[0]
            .transport
            .segments
            .iter()
            .all(|g| g.packed_weights)
    );
    assert_eq!(
        room.systems[0].transport.segments[0].weight_scale(),
        1.0 / (65535.0 * 225.0)
    );

    // Build a minimal valid transport container with one segment of 1 texel, 0 blocks, `refs`
    // references and `shift`.
    let make = |refs: u16, shift: u16, weight_bytes: &[u8]| -> Vec<u8> {
        let mut main = vec![0u8; 0x20 + 0x20 + 16 + 16 + 4];
        let put32 = |buf: &mut [u8], at: usize, v: u32| {
            buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
        };
        let put16 = |buf: &mut [u8], at: usize, v: u16| {
            buf[at..at + 2].copy_from_slice(&v.to_le_bytes());
        };
        put32(&mut main, 0, 0x4753_4547); // TRANSPORT_MAGIC
        put32(&mut main, 8, 1); // segments
        put32(&mut main, 12, 1); // dependencies
        put16(&mut main, 16, 4); // width
        put16(&mut main, 18, 4); // height
        let h = 0x20;
        let base_rel = main.len() - h;
        put16(&mut main, h, 1); // texels
        put16(&mut main, h + 2, 0); // blocks
        put16(&mut main, h + 4, 0); // copies
        put16(&mut main, h + 6, 0); // block_copies
        put16(&mut main, h + 8, refs);
        put16(&mut main, h + 10, shift);
        put16(&mut main, h + 12, 1); // deps
        put32(&mut main, h + 16, base_rel as u32);
        // Reference weights (2 * refs), aligned to 4
        for _ in 0..refs {
            main.extend_from_slice(&65535u16.to_le_bytes());
        }
        while main.len() % 4 != 0 {
            main.push(0);
        }
        // Reference indices (4 * refs)
        for k in 0..refs as u32 {
            main.extend_from_slice(&k.to_le_bytes());
        }
        // Per-dependency count (2 bytes) + 2 bytes padding -> align 16
        main.extend_from_slice(&refs.to_le_bytes());
        main.extend_from_slice(&0u16.to_le_bytes());
        while main.len() % 16 != 0 {
            main.push(0);
        }
        main.extend_from_slice(weight_bytes);
        while main.len() % 4 != 0 {
            main.push(0);
        }
        // 1 texel at (1, 2)
        main.extend_from_slice(&1u16.to_le_bytes());
        main.extend_from_slice(&2u16.to_le_bytes());

        // Minimal bounce block with 0 clusters and 0 samples.
        let mut bounce = vec![0u8; 0x20];
        put32(&mut bounce, 0, 0x4452_4547); // BOUNCE_MAGIC

        // Wrap in file header (8 + 48 bytes) + sequential (u16 kind, u16 pad, u32 len) blocks.
        let mut file = vec![0u8; 8 + 48];
        put32(&mut file, 0, 0xAD10_5174); // FILE_MAGIC
        put32(&mut file, 4, 37); // TRANSPORT_VERSION
        let push_block = |file: &mut Vec<u8>, kind: u16, payload: &[u8]| {
            file.extend_from_slice(&kind.to_le_bytes());
            file.extend_from_slice(&0u16.to_le_bytes());
            file.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            file.extend_from_slice(payload);
        };
        push_block(&mut file, 1, &main); // TRANSPORT_BLOCK
        push_block(&mut file, 27, &bounce); // BOUNCE_BLOCK
        file
    };

    // shift == 1 unpacks low nibble then high nibble as squared weights (0..=225).
    let t = crate::data::read_transport(&make(2, 1, &[0xF3])).unwrap();
    assert!(t.segments[0].packed_weights);
    assert_eq!(t.segments[0].weights, vec![9, 225]);
    assert_eq!(t.segments[0].weight_scale(), 1.0 / (65535.0 * 225.0));

    // shift == 1 with odd reference count fails cleanly.
    assert!(crate::data::read_transport(&make(1, 1, &[0x0F])).is_err());

    // Unsupported shift == 2 fails cleanly.
    assert!(crate::data::read_transport(&make(2, 2, &[0x00])).is_err());
}

#[test]
fn directional_visibility_scales_all_points_of_a_cluster_uniformly() {
    // One cluster with two points of opposite normals: point 0 faces away from the directional
    // light (-x), point 1 faces toward it (+x). With ~50% precomputed visibility (128/255),
    // uniform per-cluster visibility lights point 1 at half intensity, whereas keeping only the
    // first `visible_points` (= 1) point would pick only point 0 and produce zero light.
    let hash = [1u8; 16];
    let vis = crate::visibility::Visibility::from_values(
        vec![(0, 1), (1, 1)],
        1,
        1,
        &[vec![128u8], vec![128u8]],
    )
    .unwrap();
    let system = Arc::new(System {
        hash,
        input_hash: hash,
        first_renderer: 0,
        renderer_count: 1,
        input: crate::data::InputSamples {
            positions: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            normals: vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            cluster_points: vec![0, 2],
            tree_children: Vec::new(),
            tree_weights: Vec::new(),
        },
        transport: crate::data::Transport {
            width: 2,
            height: 2,
            dependencies: vec![crate::data::ENVIRONMENT_ID, hash],
            segments: vec![crate::data::Segment {
                references: vec![(1, 0)],
                reference_weights: vec![65535],
                weights: vec![255],
                packed_weights: false,
                texels: vec![(0, 0)],
                copies: Vec::new(),
                block_normals: Vec::new(),
                block_directions: Vec::new(),
                block_copies: 0,
            }],
            block_neighbours: Vec::new(),
            block_error: None,
            bounce_samples: vec![0, 0],
            bounce: Vec::new(),
        },
        materials: crate::data::ClusterMaterials {
            instance_renderers: vec![0],
            cluster_groups: vec![0, 1],
            groups: vec![(0, 2)],
            group_samples: vec![0, 1],
            samples: vec![((0, 0), 2)],
        },
        visibility: Ok(vis),
        chart_mask: Vec::new(),
        atlas: 0,
        atlas_offset: (0, 0),
    });
    let mut solver = SystemSolver::new(system).unwrap();
    solver.set_albedo(&[255u8; 2 * 2 * 4]).unwrap();
    solver.set_emission(&[0.0f32; 2 * 2 * 4]).unwrap();
    solver
        .set_lights(&[Light {
            color: [2.0, 2.0, 2.0],
            kind: LightKind::Directional {
                // Toward-light vector is +x (matching point 1's normal, opposite point 0's).
                to_light: [1.0, 0.0, 0.0],
            },
        }])
        .unwrap();
    solver.update();
    let got = crate::solver::decode_rgb9e5(solver.encoded()[0]);
    // Cluster average: (0 + 1) / 2 = 0.5, scaled by color 2.0 and visibility 128/255 (~0.502).
    let expected = 0.5 * 2.0 * (128.0 / 255.0);
    assert!(
        (got[0] - expected).abs() < 0.01,
        "expected ~{expected}, got {got:?}"
    );
}

#[test]
fn room_edge_automatic_charts_match_the_editors_precompute() {
    let data = scene_data("RoomEdge");
    let names = renderer_names("RoomEdge");
    let system = &data.systems[0];
    let child_matrix = |parent_name: &str, child_name: &str| {
        let (pq, ps) = scene_transform("RoomEdge", parent_name);
        let (cq, cs) = scene_transform("RoomEdge", child_name);
        let [x, y, z, w] = cq;
        let scaled = rotation_scaled(cq, cs);
        let (sx, sy, sz) = (
            if ps[0].is_sign_negative() { -1.0 } else { 1.0 },
            if ps[1].is_sign_negative() { -1.0 } else { 1.0 },
            if ps[2].is_sign_negative() { -1.0 } else { 1.0 },
        );
        let (xa, ya, za) = (
            if sy * sz < 0.0 { -x } else { x },
            if sz * sx < 0.0 { -y } else { y },
            if sy * sx < 0.0 { -z } else { z },
        );
        let nx = -(((ya * pq[2] - za * pq[1]) - xa * pq[3]) - w * pq[0]);
        let ny = -(((za * pq[0] - xa * pq[2]) - ya * pq[3]) - w * pq[1]);
        let nz = -(((xa * pq[1] - za * pq[3]) - w * pq[2]) - ya * pq[0]);
        let nw = ((w * pq[3] - xa * pq[0]) - za * pq[2]) - ya * pq[1];
        let scaled = matrix_product(rotation_scaled(pq, ps), scaled);
        matrix_product(rotation_scaled([-nx, -ny, -nz, nw], [1.0; 3]), scaled)
    };
    let cube = || {
        (
            CUBE_POSITIONS.to_vec(),
            CUBE_NORMALS.to_vec(),
            CUBE_UV2.to_vec(),
            CUBE_TRIANGLES.to_vec(),
        )
    };
    let limits = |max_angle: f32| crate::auto_charts::Params {
        max_angle,
        ..DEFAULT_LIMITS
    };
    let mut checked = 0usize;
    for (k, &(object, _)) in data.renderers.iter().enumerate() {
        let name = names[&object].as_str();
        let (mesh, matrix, params) = match name {
            "MirrorX" => {
                let (q, s) = scene_transform("RoomEdge", name);
                (cube(), root_instance_matrix(q, s), DEFAULT_LIMITS)
            }
            "MirrorWedge" => {
                let (q, s) = scene_transform("RoomEdge", name);
                (
                    probe_mesh("RoomEdgeMirrorWedge"),
                    root_instance_matrix(q, s),
                    DEFAULT_LIMITS,
                )
            }
            "MirrorChild" | "MirrorDouble" => {
                (cube(), child_matrix("MirrorParent", name), DEFAULT_LIMITS)
            }
            "Roof90" => (
                probe_mesh("RoomEdgeRoof90"),
                ONE.map(f32::from_bits),
                limits(90.0),
            ),
            "Roof120" => (
                probe_mesh("RoomEdgeRoof120"),
                ONE.map(f32::from_bits),
                limits(120.0),
            ),
            "Box90" => {
                let (q, s) = scene_transform("RoomEdge", name);
                (cube(), root_instance_matrix(q, s), limits(90.0))
            }
            "Box120" => {
                let (q, s) = scene_transform("RoomEdge", name);
                (cube(), root_instance_matrix(q, s), limits(120.0))
            }
            "Roof200" => (
                probe_mesh("RoomEdgeRoof200"),
                ONE.map(f32::from_bits),
                limits(200.0),
            ),
            "Roof270" => (
                probe_mesh("RoomEdgeRoof270"),
                ONE.map(f32::from_bits),
                limits(270.0),
            ),
            "Roof360" => (
                probe_mesh("RoomEdgeRoof360"),
                ONE.map(f32::from_bits),
                limits(360.0),
            ),
            "Box200" => {
                let (q, s) = scene_transform("RoomEdge", name);
                (cube(), root_instance_matrix(q, s), limits(200.0))
            }
            "Box270" => {
                let (q, s) = scene_transform("RoomEdge", name);
                (cube(), root_instance_matrix(q, s), limits(270.0))
            }
            "Box360" => {
                let (q, s) = scene_transform("RoomEdge", name);
                (cube(), root_instance_matrix(q, s), limits(360.0))
            }
            "ScaleZeroX" => {
                let (q, s) = scene_transform("RoomEdge", name);
                (cube(), root_instance_matrix(q, s), DEFAULT_LIMITS)
            }
            "ChildZeroParent" => (cube(), child_matrix("ZeroParent", name), DEFAULT_LIMITS),
            "CancelledBox" => (
                probe_mesh("RoomEdgeCancelledBox"),
                ONE.map(f32::from_bits),
                crate::auto_charts::Params {
                    ignore_normals: true,
                    ..DEFAULT_LIMITS
                },
            ),
            "DoubleSidedQuad" => (
                probe_mesh("RoomEdgeDoubleSidedQuad"),
                ONE.map(f32::from_bits),
                crate::auto_charts::Params {
                    ignore_normals: true,
                    ..DEFAULT_LIMITS
                },
            ),
            _ => continue,
        };
        let (positions, normals) = crate::instance::apply(&matrix, &mesh.0, &mesh.1).unwrap();
        let input = crate::realtime_uv::Input {
            positions: &positions,
            uvs: &mesh.2,
            triangles: &mesh.3,
            pixel_size: 0.5,
            min_chart_texels: 4,
            charts: crate::realtime_uv::Charts::Automatic {
                normals: &normals,
                params,
            },
        };
        let res = crate::realtime_uv::fitting_uvs(&input, system, k, data.renderer_st[k]);
        res.unwrap_or_else(|e| panic!("{name}: {e:#}"));
        checked += 1;
    }
    assert_eq!(checked, 18);
    // RoofNaN skips automatic charts (Max Angle NaN) and uses Preserved UVs.
    let roof_nan_k = data
        .renderers
        .iter()
        .position(|&(obj, _)| names[&obj] == "RoofNaN")
        .unwrap();
    let roof_nan = probe_mesh("RoomEdgeRoofNaN");
    crate::realtime_uv::fitting_uvs(
        &crate::realtime_uv::Input {
            positions: &roof_nan.0,
            uvs: &roof_nan.2,
            triangles: &roof_nan.3,
            pixel_size: 0.5,
            min_chart_texels: 4,
            charts: crate::realtime_uv::Charts::Preserved,
        },
        system,
        roof_nan_k,
        data.renderer_st[roof_nan_k],
    )
    .unwrap();
    // Scale In Lightmap 0 (both Preserve UVs off and on), meshes without normals, and
    // renderers whose triangles all collapse to zero area are excluded from realtime systems.
    let included: std::collections::HashSet<&str> = data
        .renderers
        .iter()
        .map(|&(obj, _)| names[&obj].as_str())
        .collect();
    for excluded in [
        "ScaleZeroAuto",
        "ScaleZeroPreserved",
        "NoNormals",
        "ScaleZeroXY",
        "ScaleAllZero",
    ] {
        assert!(
            !included.contains(excluded),
            "{excluded} should be excluded from RoomEdge systems"
        );
    }
}

#[test]
fn written_realtime_lighting_data_reloads_and_lights_identically() {
    use crate::precompute::bake::{BakeRenderer, bake};
    use unbound_assets::lighting_data::{
        Baked, Environment, LIGHTING_DATA_PATH_ID, LightProbes, ProbeSet as AssetProbeSet,
        Realtime, RealtimeAtlas, RealtimeRenderer, RealtimeSystem,
    };
    use unbound_assets::serialized::SerializedFile;

    let editor = room_data();
    let names = renderer_names("Room");
    let ids: Vec<i64> = renderer_order("Room")
        .into_iter()
        .filter(|id| editor.renderers.iter().any(|r| r.0 == *id))
        .collect();
    let meshes: Vec<(Vec<[f32; 3]>, crate::realtime_uv::Output)> = ids
        .iter()
        .map(|id| {
            let &(_, scale, at) = ROOM_SHAPES.iter().find(|r| r.0 == names[id]).unwrap();
            (
                CUBE_POSITIONS
                    .iter()
                    .map(|p| std::array::from_fn(|i| p[i] * scale[i] + at[i]))
                    .collect(),
                cube_uvs(scale, 0.5),
            )
        })
        .collect();
    let renderers: Vec<BakeRenderer> = ids
        .iter()
        .zip(&meshes)
        .map(|(&id, (positions, uvs))| {
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for p in positions {
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
            BakeRenderer {
                id: (id, 0),
                positions,
                normals: &CUBE_NORMALS,
                triangles: &CUBE_TRIANGLES,
                uvs,
                bounds: (lo, hi),
                cluster_size: 1.0,
                modelling_tolerance: 0.01,
                group: 0,
                settings: crate::precompute::transport::DEFAULT_SETTINGS,
            }
        })
        .collect();
    let baked = bake(&renderers, &ROOM_PROBES).unwrap().data;
    let bundle_bytes = baked.write_bundle("6000.0.71f1").unwrap();
    let s = &baked.systems[0];
    let atlas_size = baked.atlas_sizes[s.atlas] as f32;
    let (w, h) = (s.transport.width as f32, s.transport.height as f32);
    let rt_renderers: Vec<RealtimeRenderer> = (0..baked.renderers.len())
        .map(|k| {
            let st = baked.renderer_st[k];
            RealtimeRenderer {
                object_id: baked.renderers[k].0,
                prefab_id: baked.renderers[k].1,
                system_id: 0,
                st_in_system: st,
                dynamic_lightmap_index: s.atlas as i32,
                dynamic_scale_offset: [
                    st[0] * w / atlas_size,
                    st[1] * h / atlas_size,
                    (st[2] * w + s.atlas_offset.0 as f32) / atlas_size,
                    (st[3] * h + s.atlas_offset.1 as f32) / atlas_size,
                ],
                instance_hash: [k as u8; 16],
                geometry_hash: [k as u8 + 16; 16],
            }
        })
        .collect();
    let asset_bytes = unbound_assets::lighting_data::baked(
        &Environment {
            unity_version: "6000.0.71f1".into(),
            scene_guid: [0x12; 16],
            lightmaps_mode: 0,
            ambient_probe: [0.0; 27],
            reflection_guid: None,
        },
        &Baked {
            light_probes: Some(LightProbes {
                positions: ROOM_PROBES.to_vec(),
                sets: vec![AssetProbeSet {
                    offset: 0,
                    size: ROOM_PROBES.len() as i32,
                    hash: baked.probe_sets[0].hash,
                }],
                coefficients: Vec::new(),
                occlusion: Vec::new(),
                tetrahedra: Vec::new(),
                hull_rays: Vec::new(),
            }),
            realtime: Some(Realtime {
                systems: vec![RealtimeSystem {
                    renderer_index: s.first_renderer as i32,
                    renderer_size: s.renderer_count as i32,
                    atlas_index: s.atlas as i32,
                    atlas_offset_x: s.atlas_offset.0 as i32,
                    atlas_offset_y: s.atlas_offset.1 as i32,
                    input_hash: s.input_hash,
                    radiosity_hash: s.hash,
                }],
                atlases: vec![RealtimeAtlas {
                    atlas_size: baked.atlas_sizes[0] as i32,
                    atlas_hash: [0x34; 16],
                    first_system_id: 0,
                }],
                renderers: rt_renderers,
                probe_sets: vec![baked.probe_sets[0].hash],
                enlighten_data: bundle_bytes,
            }),
            ..Baked::default()
        },
    )
    .unwrap();

    // Reload directly from the serialized LightingData.asset bytes.
    let file = SerializedFile::parse(&asset_bytes).unwrap();
    let ld_value = file.read(LIGHTING_DATA_PATH_ID).unwrap();
    let reloaded = crate::data::read_precomputed(&ld_value).unwrap().unwrap();
    assert_eq!(reloaded.systems.len(), 1);
    assert_eq!(reloaded.atlas_sizes, baked.atlas_sizes);
    assert_eq!(reloaded.renderers, baked.renderers);
    assert_eq!(reloaded.renderer_st, baked.renderer_st);
    assert_eq!(reloaded.probe_sets.len(), 1);
    assert_eq!(reloaded.probe_sets[0].hash, baked.probe_sets[0].hash);
    assert_eq!(reloaded.systems[0].chart_mask, baked.systems[0].chart_mask);
    assert!(reloaded.systems[0].visibility.is_ok());

    // Solve both in-memory baked and reloaded data on BASE and confirm they match closely.
    let solve = |pre: &Precomputed| {
        let mut r = Replay::new();
        r.solver = SystemSolver::new(Arc::new(pre.systems[0].clone())).unwrap();
        r.probes = ProbeSetSolver::new(
            Arc::new(pre.probe_sets[0].clone()),
            std::slice::from_ref(&r.solver),
        )
        .unwrap();
        r.data = pre.clone();
        r.set(BASE);
        r.converge();
        let mut out = vec![[0.0f32; 27]; pre.probe_sets[0].probes.len()];
        let env = vec![[0.0f32; 3]; crate::data::ENVIRONMENT_VALUES];
        r.probes.solve(
            std::slice::from_ref(&r.solver),
            &env,
            BASE.indirect_scale,
            &mut out,
        );
        (r.solver.encoded().to_vec(), out)
    };
    let (enc_mem, probes_mem) = solve(&baked);
    let (enc_disk, probes_disk) = solve(&reloaded);
    assert_eq!(enc_mem.len(), enc_disk.len());
    let mut max_texel_diff = 0.0f32;
    for (&a, &b) in enc_mem.iter().zip(&enc_disk) {
        let (da, db) = (
            crate::solver::decode_rgb9e5(a),
            crate::solver::decode_rgb9e5(b),
        );
        for c in 0..3 {
            max_texel_diff = max_texel_diff.max((da[c] - db[c]).abs());
        }
    }
    // In-memory bake holds per-point float positions/normals; `.iws.ref` quantizes positions
    // to 8 bits per cluster box and shares one 8-bit normal per quad of four points.
    assert!(
        max_texel_diff < 0.025,
        "reloaded lightmap differs from in-memory bake by {max_texel_diff}"
    );
    let mut max_probe_diff = 0.0f32;
    for (pa, pb) in probes_mem.iter().zip(&probes_disk) {
        for k in 0..27 {
            max_probe_diff = max_probe_diff.max((pa[k] - pb[k]).abs());
        }
    }
    assert!(
        max_probe_diff < 0.01,
        "reloaded light probes differ from in-memory bake by {max_probe_diff}"
    );
    // A second round-trip of already-quantized data must preserve lightmaps bit-for-bit
    // and keep re-quantized probe SH weights within one quantization step.
    let bundle2 = reloaded.write_bundle("6000.0.71f1").unwrap();
    let mut ld_value2 = ld_value.clone();
    if let unbound_yaml::Value::Map(ref mut map) = ld_value2 {
        *map.get_mut("m_EnlightenData").unwrap() =
            unbound_yaml::Value::Scalar(bundle2.iter().map(|b| format!("{b:02x}")).collect());
    }
    let reloaded2 = crate::data::read_precomputed(&ld_value2).unwrap().unwrap();
    let (enc_disk2, probes_disk2) = solve(&reloaded2);
    assert_eq!(enc_disk, enc_disk2);
    let mut max_probe_diff2 = 0.0f32;
    for (pa, pb) in probes_disk.iter().zip(&probes_disk2) {
        for k in 0..27 {
            max_probe_diff2 = max_probe_diff2.max((pa[k] - pb[k]).abs());
        }
    }
    assert!(
        max_probe_diff2 < 1e-3,
        "second round-trip light probes differ by {max_probe_diff2}"
    );
    // Also check LightingData reader accepts the realtime-only LightProbes (empty baked SH).
    let parsed_ld = unbound_assets::lighting::try_read_lighting_data(&file, LIGHTING_DATA_PATH_ID)
        .unwrap()
        .unwrap();
    assert_eq!(parsed_ld.renderers.len(), editor.renderers.len());
    assert!(
        parsed_ld
            .renderers
            .iter()
            .all(|r| r.lightmap_index == 65535 && r.lightmap_index_dynamic == 0)
    );
    let lp = parsed_ld.probes.unwrap();
    assert_eq!(lp.positions.len(), ROOM_PROBES.len());
    assert!(lp.coefficients.is_empty());

    // Control: write_transport with packed_weights = true and an odd reference count falls back
    // to uncompressed 8-bit weights rescaled from 0..=225 to 0..=255 so luminance is preserved.
    let odd_packed = crate::data::Transport {
        width: 4,
        height: 4,
        dependencies: vec![crate::data::ENVIRONMENT_ID],
        segments: vec![crate::data::Segment {
            references: vec![(0, 0), (0, 1), (0, 2)],
            reference_weights: vec![65535, 32768, 16384],
            weights: vec![225, 100, 0],
            packed_weights: true,
            texels: vec![(0, 0)],
            copies: Vec::new(),
            block_normals: vec![[0.0, 1.0, 0.0]],
            block_directions: vec![0, 0, 0],
            block_copies: 0,
        }],
        block_neighbours: vec![0; 4],
        block_error: None,
        bounce_samples: vec![0],
        bounce: Vec::new(),
    };
    let odd_bytes = crate::data::write_transport(&odd_packed).unwrap();
    let odd_read = crate::data::read_transport(&odd_bytes).unwrap();
    assert!(!odd_read.segments[0].packed_weights);
    assert_eq!(odd_read.segments[0].weights, vec![255, 113, 0]);
}
