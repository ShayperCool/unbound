//! The precomputed realtime GI data of a scene's LightingData asset: the scene mapping (systems,
//! their atlases and renderers) and, per system, the input samples, the transport and the
//! cluster material samples, read from the payload bundle the Editor stores in the asset (see
//! docs/REALTIME_GI.md). The transport reads the packed (`.sse`) layout when present, falling
//! back to the reference (`.ref`) layout.
use anyhow::{Context, Result, bail, ensure};
use unbound_assets::bundle::{Bundle, BundleFile};
use unbound_yaml::Value;

/// Header magic of the per-system files.
const FILE_MAGIC: u32 = 0xAD10_5174;
/// File format versions this reader knows (input samples, transport, cluster materials).
const INPUT_VERSION: i32 = 17;
const TRANSPORT_VERSION: i32 = 37;
const MATERIAL_VERSION: i32 = 12;
const PROBE_VERSION: i32 = 40;
/// The probe set file's header after the version: its own fields (probe count, coefficient
/// order, bounds) before the blocks.
const PROBE_HEADER: usize = 0xC0;
/// Block types inside the files.
const INPUT_MAIN_BLOCK: u16 = 4;
const TRANSPORT_BLOCK: u16 = 1;
const BOUNCE_BLOCK: u16 = 27;
const MATERIAL_BLOCK: u16 = 6;
const PROBE_BLOCK: u16 = 5;
/// A block normal's bytes b are b * this - 1.
const BLOCK_NORMAL_SCALE: f32 = 2.0 / 255.0;
/// Magics of the sections inside the blocks.
const INPUT_MAGIC: u32 = 0x5749_4547;
const TREE_MAGIC: u32 = 0x4744_4547;
const TRANSPORT_MAGIC: u32 = 0x4753_4547;
const BOUNCE_MAGIC: u32 = 0x4452_4547;
const PROBE_MAGIC: u32 = 0x4853_4547;
/// Where the probe set header lists, per output coefficient, which of [`PROBE_BAND_SCALES`]
/// scales it (from the file's start).
const PROBE_ORDER_AT: usize = 8 + 0x3C;
/// The factors a probe's summed coefficients are scaled by, selected per coefficient by the
/// header's order: the result is Unity's SphericalHarmonicsL2 coefficient (matches the Unity
/// 6000.0.71f1 Editor's LightProbes.GetInterpolatedProbe at the probes, tests/projects/realtimegi).
const PROBE_BAND_SCALES: [f32; 9] = [1.0, 2.0, 2.0, 2.0, 0.3125, 3.75, 3.75, 3.75, 0.9375];
/// A probe's coefficient bytes are signed around this, each coefficient's 16-bit scale times this
/// factor (2^-23 / (1 - 2^-16)).
const PROBE_BYTE_ZERO: f32 = 127.0;
const PROBE_SCALE: f32 = 1.192_111_1e-7;
/// The probe's header value marking a probe without references.
const PROBE_EMPTY: u16 = 0xFFFF;
/// Spherical harmonics coefficients per channel (L2).
pub const SH_COEFFICIENTS: usize = 9;
/// The environment's dependency id in a transport.
pub const ENVIRONMENT_ID: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xFE, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0];
/// The dependency id of an input that is never present (its references add nothing).
pub const ABSENT_ID: [u8; 16] = [0xFF; 16];
/// The environment's values: six faces of 8x8, 4x4, 2x2 and 1x1.
pub const ENVIRONMENT_VALUES: usize = 6 * (64 + 16 + 4 + 1);

/// Little-endian reads with bounds checks.
struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn slice(&self, at: usize, len: usize) -> Result<&'a [u8]> {
        self.bytes
            .get(at..at.checked_add(len).context("offset overflow")?)
            .with_context(|| format!("{len} bytes at {at} past the end ({})", self.bytes.len()))
    }
    fn u16(&self, at: usize) -> Result<u16> {
        Ok(u16::from_le_bytes(self.slice(at, 2)?.try_into().unwrap()))
    }
    fn u32(&self, at: usize) -> Result<u32> {
        Ok(u32::from_le_bytes(self.slice(at, 4)?.try_into().unwrap()))
    }
    fn i32(&self, at: usize) -> Result<i32> {
        Ok(self.u32(at)? as i32)
    }
    fn usize(&self, at: usize) -> Result<usize> {
        let v = self.i32(at)?;
        usize::try_from(v).with_context(|| format!("negative count {v} at {at}"))
    }
    fn f32(&self, at: usize) -> Result<f32> {
        Ok(f32::from_bits(self.u32(at)?))
    }
}

fn align(x: usize, a: usize) -> usize {
    x.div_ceil(a) * a
}

/// The blocks of a per-system file after its header: `(type, data)`.
fn file_blocks(bytes: &[u8], version: i32, header: usize) -> Result<Vec<(u16, &[u8])>> {
    let r = Reader { bytes };
    ensure!(r.u32(0)? == FILE_MAGIC, "not precomputed realtime GI data");
    let found = r.i32(4)?;
    ensure!(
        found == version,
        "precomputed realtime GI data version {found}, not {version}"
    );
    let mut at = 8 + header;
    let mut out = Vec::new();
    while at + 8 <= bytes.len() {
        let kind = r.u16(at)?;
        let len = r.usize(at + 4)?;
        out.push((kind, r.slice(at + 8, len)?));
        at += 8 + len;
    }
    Ok(out)
}

fn block<'a>(blocks: &[(u16, &'a [u8])], kind: u16) -> Result<&'a [u8]> {
    blocks
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, b)| *b)
        .with_context(|| format!("no block {kind}"))
}

/// A system's input samples: points (position and normal) grouped in clusters, and the cluster
/// tree whose parents follow the leaves in the input values.
#[derive(Debug, Clone)]
pub struct InputSamples {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Per cluster, its first point; one more entry ends the last cluster.
    pub cluster_points: Vec<u32>,
    /// Per parent, its number of children; children are the next values in order.
    pub tree_children: Vec<u8>,
    /// Per child, its 8-bit weight.
    pub tree_weights: Vec<u8>,
}

impl InputSamples {
    pub fn clusters(&self) -> usize {
        self.cluster_points.len() - 1
    }
    /// Leaves, then parents, then one unused value.
    pub fn values(&self) -> usize {
        self.clusters() + self.tree_children.len() + 1
    }
}

pub fn read_input_samples(bytes: &[u8]) -> Result<InputSamples> {
    let blocks = file_blocks(bytes, INPUT_VERSION, 16)?;
    let main = block(&blocks, INPUT_MAIN_BLOCK)?;
    let r = Reader { bytes: main };
    ensure!(r.u32(0x20)? == INPUT_MAGIC, "malformed input samples");
    let clusters = r.usize(0x28)?;
    ensure!(clusters <= main.len(), "malformed input samples");
    let quads_at = r.usize(0x30)?;
    let boxes_at = r.usize(0x34)?;
    let tree_at = r.usize(0x40)?;
    ensure!(r.u32(tree_at)? == TREE_MAGIC, "malformed cluster tree");
    ensure!(
        r.usize(tree_at + 8)? == clusters,
        "cluster tree of another size"
    );
    let parents = r.usize(tree_at + 12)?;
    let quad_counts = r.slice(tree_at + 0x10, clusters)?;
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut cluster_points = Vec::with_capacity(clusters + 1);
    let mut quad = quads_at;
    for (c, &count) in quad_counts.iter().enumerate() {
        cluster_points.push(positions.len() as u32);
        let at = boxes_at + 32 * c;
        let lo = [r.f32(at)?, r.f32(at + 4)?, r.f32(at + 8)?];
        let hi = [r.f32(at + 16)?, r.f32(at + 20)?, r.f32(at + 24)?];
        for _ in 0..count {
            let q = r.slice(quad, 16)?;
            // Four points quantized to 8 bits in the cluster's box, one normal for the four:
            // each component a byte b for b / 127 - 1 (not renormalized), so that 0, 127 and 254
            // are exactly -1, 0 and 1.
            let normal = [q[3], q[7], q[11]].map(|b| b as f32 * (1.0 / 127.0) - 1.0);
            for p in 0..4 {
                let xyz = &q[4 * p..4 * p + 3];
                positions.push(std::array::from_fn(|k| {
                    lo[k] + xyz[k] as f32 * ((hi[k] - lo[k]) * (1.0 / 255.0))
                }));
                normals.push(normal);
            }
            quad += 16;
        }
    }
    cluster_points.push(positions.len() as u32);
    let counts_at = tree_at + 0x10 + clusters;
    let tree_children = r.slice(counts_at, parents)?.to_vec();
    // Children are the next values in order: each parent's must come before the parent.
    let mut children = 0usize;
    for (p, &count) in tree_children.iter().enumerate() {
        children += count as usize;
        ensure!(
            children <= clusters + p,
            "a cluster tree parent before its children"
        );
    }
    let tree_weights = r.slice(counts_at + parents, children)?.to_vec();
    Ok(InputSamples {
        positions,
        normals,
        cluster_points,
        tree_children,
        tree_weights,
    })
}

/// One output segment of the transport: its texels take a weighted sum of referenced input
/// values (per reference a 16-bit weight, per texel and reference an 8-bit weight). Its first
/// texels are one per block of 2x2 texels the segment owns (block `(x / 2, y / 2)`), for the
/// directionality, which is solved per block ([`Segment::block_normals`]).
#[derive(Debug, Clone)]
pub struct Segment {
    /// Per reference: the dependency (index into [`Transport::dependencies`]) and value index.
    pub references: Vec<(u16, u32)>,
    pub reference_weights: Vec<u16>,
    /// `texels * references` weights, texel-major: 0..=255 for 8-bit weights, or 0..=225
    /// (squared 4-bit nibbles) when [`Self::packed_weights`] is set.
    pub weights: Vec<u8>,
    /// Whether the weights came from 4-bit squared nibbles (scaled by 1 / (65535 * 225) instead
    /// of 1 / (65535 * 255)).
    pub packed_weights: bool,
    pub texels: Vec<(u16, u16)>,
    /// Texels copied from others after the segment: `(destination, source)`.
    pub copies: Vec<((u16, u16), (u16, u16))>,
    /// Per owned block (the segment's first texels, in order) its surface normal.
    pub block_normals: Vec<[f32; 3]>,
    /// `blocks * references` indices into [`crate::directionality::DIRECTIONS`], block-major:
    /// the direction a block receives each reference's light from.
    pub block_directions: Vec<u8>,
    /// How many of the first [`Segment::copies`] also copy their texels' blocks.
    pub block_copies: usize,
}

impl Segment {
    /// The factor a segment's reference weight times texel weight is multiplied by:
    /// `1 / (65535 * 225)` for squared 4-bit weights (`rsc.sse`), `1 / (65535 * 255)` for 8-bit
    /// weights (`rsc.ref`).
    pub fn weight_scale(&self) -> f32 {
        if self.packed_weights {
            1.0 / (65535.0 * 225.0)
        } else {
            1.0 / (65535.0 * 255.0)
        }
    }
}

/// A system's transport: the output texels' segments, the dependencies they reference (the
/// environment, this or other systems) and the bounce resampling.
#[derive(Debug, Clone)]
pub struct Transport {
    pub width: u32,
    pub height: u32,
    pub dependencies: Vec<[u8; 16]>,
    pub segments: Vec<Segment>,
    /// Per block of 2x2 texels (`(width / 2) * (height / 2)`, row-major), which of its eight
    /// neighbours belong to its chart ([`crate::directionality`]'s `NEIGHBOUR_*` bits): the
    /// directionality is interpolated between blocks of one chart only.
    pub block_neighbours: Vec<u8>,
    /// Why the blocks' data could not be read: the system then has no directionality (no
    /// segment has blocks; its lightmap is unaffected).
    pub block_error: Option<String>,
    /// Per cluster, its first bounce sample; one more entry ends the last.
    pub bounce_samples: Vec<u32>,
    /// Bounce samples: output texel and weight.
    pub bounce: Vec<((u16, u16), f32)>,
}

pub fn read_transport(bytes: &[u8]) -> Result<Transport> {
    let blocks = file_blocks(bytes, TRANSPORT_VERSION, 48)?;
    let main = block(&blocks, TRANSPORT_BLOCK)?;
    let r = Reader { bytes: main };
    ensure!(r.u32(0)? == TRANSPORT_MAGIC, "malformed transport");
    let segments_count = r.usize(8)?;
    let dependency_count = r.usize(12)?;
    // Counts are checked against the data before anything is sized by them.
    ensure!(
        0x20 + 0x20 * segments_count + 16 * dependency_count <= main.len(),
        "malformed transport"
    );
    let width = r.u16(16)? as u32;
    let height = r.u16(18)? as u32;
    let mut segments = Vec::with_capacity(segments_count);
    // The first reason the blocks' data (the directionality's) could not be read.
    let mut block_error: Option<String> = None;
    for s in 0..segments_count {
        let h = 0x20 + 0x20 * s;
        let texels = r.u16(h)? as usize;
        let blocks = r.u16(h + 2)? as usize;
        let copies = r.u16(h + 4)? as usize;
        let block_copies = r.u16(h + 6)? as usize;
        let refs = r.u16(h + 8)? as usize;
        let shift = r.u16(h + 10)?;
        let deps = r.u16(h + 12)? as usize;
        ensure!(
            shift == 0 || shift == 1,
            "packed transport weights (shift {shift}) are not supported"
        );
        ensure!(
            deps == dependency_count,
            "segment with {deps} dependencies, not {dependency_count}"
        );
        let base = h + r.usize(h + 16)?;
        let reference_weights = (0..refs)
            .map(|k| r.u16(base + 2 * k))
            .collect::<Result<Vec<_>>>()?;
        let indices_at = align(base + 2 * refs, 4);
        let counts_at = indices_at + 4 * refs;
        let mut references = Vec::with_capacity(refs);
        let mut k = 0;
        for d in 0..deps {
            for _ in 0..r.u16(counts_at + 2 * d)? {
                ensure!(k < refs, "segment references past its count");
                references.push((d as u16, r.u32(indices_at + 4 * k)?));
                k += 1;
            }
        }
        ensure!(k == refs, "segment dependency counts do not add up");
        // Per block and reference a direction precedes the per-texel weights: the block count
        // places the lightmap's own data, and the blocks are the first of the segment's texels.
        ensure!(
            blocks <= texels,
            "a segment of {blocks} blocks for {texels} texels"
        );
        let directions_at = align(counts_at + 4 * deps, 16);
        let weights_at = directions_at + blocks * refs;
        let packed_weights = shift == 1;
        let (weights, weights_bytes) = if packed_weights {
            ensure!(
                refs % 2 == 0,
                "packed transport segment with odd reference count {refs}"
            );
            let bytes = (texels * refs) >> 1;
            let raw = r.slice(weights_at, bytes)?;
            let mut unpacked = Vec::with_capacity(texels * refs);
            for &b in raw {
                let lo = b & 0x0F;
                let hi = b >> 4;
                unpacked.push(lo * lo);
                unpacked.push(hi * hi);
            }
            (unpacked, bytes)
        } else {
            let bytes = texels * refs;
            (r.slice(weights_at, bytes)?.to_vec(), bytes)
        };
        let xs_at = align(weights_at + weights_bytes, 4);
        let ys_at = xs_at + 2 * texels;
        let inside = |x: u16, y: u16| (x as u32) < width && (y as u32) < height;
        let texel_list = (0..texels)
            .map(|t| {
                let texel = (r.u16(xs_at + 2 * t)?, r.u16(ys_at + 2 * t)?);
                ensure!(
                    inside(texel.0, texel.1),
                    "a transport texel outside {width}x{height}"
                );
                Ok(texel)
            })
            .collect::<Result<Vec<_>>>()?;
        let copies_at = ys_at + 2 * texels;
        let copy_list = (0..copies)
            .map(|c| {
                let at = |row: usize| r.u16(copies_at + 2 * (row * copies + c));
                let copy = ((at(0)?, at(1)?), (at(2)?, at(3)?));
                ensure!(
                    inside(copy.0.0, copy.0.1) && inside(copy.1.0, copy.1.1),
                    "a transport copy outside {width}x{height}"
                );
                Ok(copy)
            })
            .collect::<Result<Vec<_>>>()?;
        // The blocks' data: read on its own, so that a system whose blocks cannot be read
        // keeps its lightmap.
        let block_data = || -> Result<(Vec<[f32; 3]>, Vec<u8>)> {
            ensure!(
                block_copies <= copies,
                "a segment of {block_copies} block copies for {copies} copies"
            );
            // A texel that stands for its block lies in the grid of whole blocks.
            let in_grid =
                |(x, y): (u16, u16)| (x as u32 / 2) < width / 2 && (y as u32 / 2) < height / 2;
            ensure!(
                texel_list[..blocks].iter().all(|&t| in_grid(t))
                    && copy_list[..block_copies]
                        .iter()
                        .all(|&(to, from)| in_grid(to) && in_grid(from)),
                "a block outside the whole blocks of {width}x{height}"
            );
            // Four bytes per block after the copies: its normal's components as b * 2 / 255 - 1.
            let normals = r
                .slice(copies_at + 8 * copies, 4 * blocks)?
                .chunks_exact(4)
                .map(|b| std::array::from_fn(|k| b[k] as f32 * BLOCK_NORMAL_SCALE - 1.0))
                .collect();
            Ok((normals, r.slice(directions_at, blocks * refs)?.to_vec()))
        };
        let (block_normals, block_directions) = match block_data() {
            Ok(data) if block_error.is_none() => data,
            Ok(_) => Default::default(),
            Err(e) => {
                block_error = Some(format!("{e:#}"));
                Default::default()
            }
        };
        segments.push(Segment {
            references,
            reference_weights,
            weights,
            packed_weights,
            texels: texel_list,
            copies: copy_list,
            block_normals,
            block_directions,
            block_copies,
        });
    }
    let dependencies_at = 0x20 + 0x20 * segments_count;
    let dependencies = (0..dependency_count)
        .map(|d| Ok(r.slice(dependencies_at + 16 * d, 16)?.try_into().unwrap()))
        .collect::<Result<Vec<[u8; 16]>>>()?;
    // After the dependencies and a 32-bit value for each (padded to a multiple of four values):
    // a byte per block of 2x2 texels.
    let neighbours_at = dependencies_at + 16 * dependency_count + 4 * align(dependency_count, 4);
    let block_neighbours = match r.slice(neighbours_at, (width / 2 * (height / 2)) as usize) {
        Ok(neighbours) if block_error.is_none() => neighbours.to_vec(),
        Ok(_) => Vec::new(),
        Err(e) => {
            block_error = Some(format!("{e:#}"));
            Vec::new()
        }
    };
    if block_error.is_some() {
        // No directionality: no segment has blocks.
        for segment in &mut segments {
            segment.block_normals.clear();
            segment.block_directions.clear();
            segment.block_copies = 0;
        }
    }

    let bounce = block(&blocks, BOUNCE_BLOCK)?;
    let b = Reader { bytes: bounce };
    ensure!(b.u32(0)? == BOUNCE_MAGIC, "malformed bounce resampling");
    let clusters = b.usize(8)?;
    let total = b.usize(16)?;
    ensure!(
        align(0x20 + 2 * clusters, 16) + 8 * total <= bounce.len(),
        "malformed bounce resampling"
    );
    let mut bounce_samples = Vec::with_capacity(clusters + 1);
    let mut sum = 0u32;
    for c in 0..clusters {
        bounce_samples.push(sum);
        sum += b.u16(0x20 + 2 * c)? as u32;
    }
    bounce_samples.push(sum);
    ensure!(sum as usize == total, "bounce sample counts do not add up");
    // The samples start 16-byte aligned after the counts.
    let at = align(0x20 + 2 * clusters, 16);
    let bounce = (0..total)
        .map(|k| {
            let e = at + 8 * k;
            let (x, y) = (b.u16(e)?, b.u16(e + 2)?);
            ensure!(
                (x as u32) < width && (y as u32) < height,
                "a bounce sample outside {width}x{height}"
            );
            Ok(((x, y), b.f32(e + 4)?))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Transport {
        width,
        height,
        dependencies,
        segments,
        block_neighbours,
        block_error,
        bounce_samples,
        bounce,
    })
}

/// Where each cluster takes its albedo and emission from: per cluster, groups of points of one
/// renderer (instance), each group sampling texels of the system's material textures (system
/// resolution, row 0 at v = 0) with integer weights that add up to its point count.
#[derive(Debug, Clone)]
pub struct ClusterMaterials {
    /// Per instance, the renderer it is within the system's renderers.
    pub instance_renderers: Vec<u16>,
    /// Per cluster, its first group; one more entry ends the last.
    pub cluster_groups: Vec<u32>,
    /// Groups: an instance and how many of the cluster's points it covers.
    pub groups: Vec<(u16, u16)>,
    /// Per group, its first sample; one more entry ends the last.
    pub group_samples: Vec<u32>,
    /// Samples: a texel and its weight.
    pub samples: Vec<((u16, u16), u16)>,
}

/// `width`, `height`: the system's resolution, which the samples' texels must be inside.
pub fn read_cluster_materials(bytes: &[u8], width: u32, height: u32) -> Result<ClusterMaterials> {
    let blocks = file_blocks(bytes, MATERIAL_VERSION, 16)?;
    let main = block(&blocks, MATERIAL_BLOCK)?;
    let r = Reader { bytes: main };
    let instances = r.usize(4)?;
    let clusters = r.usize(8)?;
    let sample_count = r.usize(12)?;
    let instances_at = r.usize(16)?;
    ensure!(
        8 * instances + 2 * clusters + 6 * sample_count <= main.len(),
        "malformed cluster materials"
    );
    let counts_at = r.usize(20)?;
    let groups_at = r.usize(24)?;
    let samples_at = r.usize(28)?;
    let weights_at = r.usize(32)?;
    let instance_renderers = (0..instances)
        .map(|i| Ok((r.u32(instances_at + 8 * i + 4)? >> 16) as u16))
        .collect::<Result<Vec<_>>>()?;
    let mut cluster_groups = Vec::with_capacity(clusters + 1);
    let mut sum = 0u32;
    for c in 0..clusters {
        cluster_groups.push(sum);
        sum += r.u16(counts_at + 2 * c)? as u32;
    }
    cluster_groups.push(sum);
    let groups = (0..sum as usize)
        .map(|g| {
            let points = r.u16(groups_at + 4 * g)?;
            let instance = r.u16(groups_at + 4 * g + 2)?;
            ensure!(
                (instance as usize) < instances,
                "group of an unknown instance"
            );
            Ok((instance, points))
        })
        .collect::<Result<Vec<_>>>()?;
    let samples = (0..sample_count)
        .map(|k| {
            let texel = (r.u16(samples_at + 4 * k)?, r.u16(samples_at + 4 * k + 2)?);
            ensure!(
                (texel.0 as u32) < width && (texel.1 as u32) < height,
                "a material sample outside {width}x{height}"
            );
            Ok((texel, r.u16(weights_at + 2 * k)?))
        })
        .collect::<Result<Vec<_>>>()?;
    // A group takes samples until their weights reach its point count.
    let mut group_samples = Vec::with_capacity(groups.len() + 1);
    let mut next = 0usize;
    for &(_, points) in &groups {
        group_samples.push(next as u32);
        let mut sum = 0u32;
        while sum < points as u32 {
            let (_, weight) = samples
                .get(next)
                .context("material samples end before their groups")?;
            sum += *weight as u32;
            next += 1;
        }
        ensure!(
            sum == points as u32,
            "material sample weights of {sum} for {points} points"
        );
    }
    group_samples.push(next as u32);
    ensure!(
        next == samples.len(),
        "{} material samples, {next} of them in groups",
        samples.len()
    );
    Ok(ClusterMaterials {
        instance_renderers,
        cluster_groups,
        groups,
        group_samples,
        samples,
    })
}

/// The value of a chart mask texel no chart covers.
pub const NO_CHART: u32 = u32::MAX;

/// A system's chart mask: `width * height` texels (row-major from v = 0), each the chart it
/// belongs to or [`NO_CHART`].
pub fn read_chart_mask(bytes: &[u8], width: u32, height: u32) -> Result<Vec<u32>> {
    let r = Reader { bytes };
    let (w, h) = (r.i32(0)?, r.i32(4)?);
    ensure!(
        w == width as i32 && h == height as i32,
        "a {w}x{h} chart mask for a {width}x{height} system"
    );
    (0..(width * height) as usize)
        .map(|k| r.u32(8 + 4 * k))
        .collect()
}

/// A system of the scene mapping and its data.
#[derive(Debug, Clone)]
pub struct System {
    pub hash: [u8; 16],
    /// The hash of its input samples: what transports and probe sets name it by as a dependency
    /// (the system's own hash when a scene has one system; tests/projects/realtimegi RoomSystems).
    pub input_hash: [u8; 16],
    /// Its renderers: a range of [`Precomputed::renderers`].
    pub first_renderer: usize,
    pub renderer_count: usize,
    pub atlas: usize,
    pub atlas_offset: (u32, u32),
    pub input: InputSamples,
    pub transport: Transport,
    pub materials: ClusterMaterials,
    /// The chart each texel belongs to ([`read_chart_mask`]).
    pub chart_mask: Vec<u32>,
    /// The precomputed visibility directional lights read, or why it could not be read (then
    /// only directional lights fail).
    pub visibility: std::result::Result<crate::visibility::Visibility, String>,
}

/// A light probe set's transport: per probe, the input values it references (dependency and
/// index, as in a system's transport) and, per reference, its weight for each of the 9
/// coefficients of Unity's SphericalHarmonicsL2 (a probe's coefficients are the weighted sums
/// of its references' RGB values).
#[derive(Debug, Clone)]
pub struct ProbeSet {
    pub hash: [u8; 16],
    pub dependencies: Vec<[u8; 16]>,
    pub probes: Vec<Probe>,
}

#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub references: Vec<(u8, u32)>,
    pub weights: Vec<[f32; SH_COEFFICIENTS]>,
}

pub fn read_probe_set(hash: [u8; 16], bytes: &[u8]) -> Result<ProbeSet> {
    let blocks = file_blocks(bytes, PROBE_VERSION, PROBE_HEADER)?;
    let order = Reader { bytes }.slice(PROBE_ORDER_AT, SH_COEFFICIENTS)?;
    let mut band = [0f32; SH_COEFFICIENTS];
    for (b, &o) in band.iter_mut().zip(order) {
        *b = *PROBE_BAND_SCALES
            .get(o as usize)
            .context("a malformed probe coefficient order")?;
    }
    let main = block(&blocks, PROBE_BLOCK)?;
    let r = Reader { bytes: main };
    ensure!(r.u32(0)? == PROBE_MAGIC, "malformed light probe transport");
    let count = r.usize(8)?;
    let dependency_count = r.usize(12)?;
    // Counts are checked against the data before anything is sized by them.
    let dependencies = (0..dependency_count)
        .map(|d| Ok(r.slice(0x10 + 16 * count + 16 * d, 16)?.try_into().unwrap()))
        .collect::<Result<Vec<[u8; 16]>>>()?;
    ensure!(
        dependency_count <= u8::MAX as usize,
        "{dependency_count} light probe dependencies"
    );
    let probes = (0..count)
        .map(|i| {
            let header = 0x10 + 16 * i;
            let references = r.u16(header)? as usize;
            let coefficients = r.u16(header + 2)? as usize;
            if r.u16(header + 6)? == PROBE_EMPTY {
                return Ok(Probe::default());
            }
            ensure!(
                coefficients == SH_COEFFICIENTS,
                "light probes of {coefficients} coefficients (only L2 probes are supported)"
            );
            let at = header + r.usize(header + 12)?;
            let bytes = r.slice(at, references * SH_COEFFICIENTS)?;
            let scales_at = at + align(references * SH_COEFFICIENTS, 16);
            let mut scale = [0f32; SH_COEFFICIENTS];
            for (k, s) in scale.iter_mut().enumerate() {
                *s = r.u16(scales_at + 2 * k)? as f32 * PROBE_SCALE * band[k];
            }
            let indices_at = scales_at + 2 * align(SH_COEFFICIENTS, 2);
            let counts_at = indices_at + 4 * references;
            let mut refs = Vec::with_capacity(references);
            for d in 0..dependency_count {
                for _ in 0..r.u16(counts_at + 2 * d)? {
                    refs.push((d as u8, r.u32(indices_at + 4 * refs.len())?));
                }
            }
            ensure!(
                refs.len() == references,
                "light probe reference counts do not add up"
            );
            let weights = bytes
                .chunks_exact(SH_COEFFICIENTS)
                .map(|b| std::array::from_fn(|k| (b[k] as f32 - PROBE_BYTE_ZERO) * scale[k]))
                .collect();
            Ok(Probe {
                references: refs,
                weights,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ProbeSet {
        hash,
        dependencies,
        probes,
    })
}

/// A scene's precomputed realtime GI.
#[derive(Debug, Clone)]
pub struct Precomputed {
    pub systems: Vec<System>,
    /// The light probe sets lit by the systems, and why the others could not be read (they
    /// light nothing; the lightmaps are unaffected).
    pub probe_sets: Vec<ProbeSet>,
    pub probe_errors: Vec<String>,
    /// Realtime lightmap atlas sizes.
    pub atlas_sizes: Vec<u32>,
    /// The scene mapping's renderers (scene object id, prefab id) in mapping order.
    pub renderers: Vec<(i64, i64)>,
    /// Per renderer, its realtime lightmap scale and offset within its system's texture (where
    /// its meta pass draws).
    pub renderer_st: Vec<[f32; 4]>,
}

fn hash128(v: &Value) -> Result<[u8; 16]> {
    let mut out = [0u8; 16];
    for (k, o) in out.iter_mut().enumerate() {
        *o = v
            .get(&format!("bytes[{k}]"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .context("a malformed hash")?;
    }
    Ok(out)
}

fn int(v: &Value, key: &str) -> Result<i64> {
    v.get(key)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .with_context(|| format!("no {key}"))
}

fn count(v: &Value, key: &str) -> Result<usize> {
    let n = int(v, key)?;
    usize::try_from(n).with_context(|| format!("negative {key} {n}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Result<Vec<u8>> {
    ensure!(text.len() % 2 == 0, "odd hex length");
    (0..text.len() / 2)
        .map(|k| u8::from_str_radix(&text[2 * k..2 * k + 2], 16).context("bad hex"))
        .collect()
}

/// The precomputed realtime GI of a LightingDataAsset object, or None without any.
pub fn read_precomputed(lighting_data: &Value) -> Result<Option<Precomputed>> {
    let payload = match lighting_data.get("m_EnlightenData") {
        Some(Value::Bytes(bytes)) if !bytes.is_empty() => bytes.clone(),
        Some(Value::Scalar(text)) if !text.is_empty() => from_hex(text)?,
        _ => return Ok(None),
    };
    let bundle = Bundle::parse(&payload).context("reading the precomputed realtime GI payload")?;
    let file = |hash: &[u8; 16], ext: &str| -> Result<&[u8]> {
        let name = hex(hash);
        let path = format!("{}/{name}.{ext}", &name[..2]);
        bundle
            .file(&path)
            .map(|f| f.data.as_slice())
            .with_context(|| {
                let names: Vec<&str> = bundle.files.iter().map(|f| f.path.as_str()).collect();
                format!("no {path} in the precomputed realtime GI payload ({names:?})")
            })
    };
    let mapping = lighting_data
        .get("m_EnlightenSceneMapping")
        .context("no scene mapping")?;
    let seq = |v: &Value, key: &str| {
        v.get(key)
            .and_then(Value::as_seq)
            .unwrap_or_default()
            .to_vec()
    };
    let renderers = seq(lighting_data, "m_EnlightenSceneMappingRendererIDs")
        .iter()
        .map(|r| Ok((int(r, "targetObject")?, int(r, "targetPrefab")?)))
        .collect::<Result<Vec<_>>>()?;
    let renderer_st = seq(mapping, "m_Renderers")
        .iter()
        .map(|r| {
            let st = r
                .get("dynamicLightmapSTInSystem")
                .context("no dynamicLightmapSTInSystem")?;
            ["x", "y", "z", "w"]
                .map(|k| {
                    st.get(k)
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<f32>().ok())
                })
                .into_iter()
                .collect::<Option<Vec<f32>>>()
                .map(|v| [v[0], v[1], v[2], v[3]])
                .context("a malformed dynamicLightmapSTInSystem")
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        renderer_st.len() == renderers.len(),
        "{} mapped renderers for {} renderer ids",
        renderer_st.len(),
        renderers.len()
    );
    let atlas_sizes = seq(mapping, "m_SystemAtlases")
        .iter()
        .map(|a| Ok(count(a, "atlasSize")?.min(u32::MAX as usize) as u32))
        .collect::<Result<Vec<_>>>()?;
    let mut systems = Vec::new();
    for s in seq(mapping, "m_Systems") {
        let input_hash = hash128(s.get("inputSystemHash").context("no input hash")?)?;
        let hash = hash128(s.get("radiositySystemHash").context("no system hash")?)?;
        let first_renderer = count(&s, "rendererIndex")?;
        let renderer_count = count(&s, "rendererSize")?;
        let atlas = count(&s, "atlasIndex")?;
        let offset = (count(&s, "atlasOffsetX")?, count(&s, "atlasOffsetY")?);
        if first_renderer
            .checked_add(renderer_count)
            .is_none_or(|end| end > renderers.len())
            || atlas >= atlas_sizes.len()
        {
            bail!("a system outside the scene mapping");
        }
        // A system's files are named by its hash, not its input hash (tests/projects/realtimegi
        // RoomSystems). Use the packed transport layout (`rsc.sse`) when present, matching the
        // Unity 6000.0.71f1 Editor on x86_64, falling back to `rsc.ref` when absent.
        let input = read_input_samples(file(&hash, "iws.ref")?)?;
        let transport = match file(&hash, "rsc.sse") {
            Ok(bytes) => read_transport(bytes)?,
            Err(_) => read_transport(file(&hash, "rsc.ref")?)?,
        };
        let materials =
            read_cluster_materials(file(&hash, "caw")?, transport.width, transport.height)?;
        let chart_mask = read_chart_mask(file(&hash, "ecm")?, transport.width, transport.height)?;
        let visibility = file(&hash, "vis")
            .and_then(crate::visibility::Visibility::read)
            .map_err(|e| format!("{e:#}"));
        let size = atlas_sizes[atlas] as usize;
        ensure!(
            offset.0 + transport.width as usize <= size
                && offset.1 + transport.height as usize <= size,
            "a system outside its {size}x{size} atlas"
        );
        ensure!(
            transport.bounce_samples.len() == input.cluster_points.len()
                && materials.cluster_groups.len() == input.cluster_points.len(),
            "system files of different cluster counts"
        );
        systems.push(System {
            hash,
            input_hash,
            first_renderer,
            renderer_count,
            atlas,
            atlas_offset: (offset.0 as u32, offset.1 as u32),
            input,
            transport,
            materials,
            chart_mask,
            visibility,
        });
    }
    let (mut probe_sets, mut probe_errors) = (Vec::new(), Vec::new());
    for h in seq(mapping, "m_Probesets") {
        let set = hash128(&h).and_then(|hash| {
            read_probe_set(hash, file(&hash, "rpc.ref")?)
                .with_context(|| format!("light probe set {}", hex(&hash)))
        });
        match set {
            Ok(set) => probe_sets.push(set),
            Err(e) => probe_errors.push(format!("{e:#}")),
        }
    }
    Ok(Some(Precomputed {
        systems,
        probe_sets,
        probe_errors,
        atlas_sizes,
        renderers,
        renderer_st,
    }))
}

fn push_align(buf: &mut Vec<u8>, a: usize) {
    let rem = buf.len() % a;
    if rem != 0 {
        buf.resize(buf.len() + (a - rem), 0);
    }
}

fn write_file_blocks(version: i32, header_len: usize, blocks: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&FILE_MAGIC.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.resize(8 + header_len, 0);
    for &(kind, data) in blocks {
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
    }
    out
}

/// Serializes a system's input samples in the `.iws.ref` format read by [`read_input_samples`].
pub fn write_input_samples(input: &InputSamples) -> Result<Vec<u8>> {
    ensure!(
        !input.cluster_points.is_empty(),
        "input samples without cluster boundaries"
    );
    let clusters = input.clusters();
    let mut quad_counts = Vec::with_capacity(clusters);
    let mut quads = Vec::new();
    let mut boxes = Vec::with_capacity(32 * clusters);

    for c in 0..clusters {
        let start = input.cluster_points[c] as usize;
        let end = input.cluster_points[c + 1] as usize;
        ensure!(
            start <= end && end <= input.positions.len() && end <= input.normals.len(),
            "cluster {c} points out of bounds"
        );
        let pts = &input.positions[start..end];
        let norms = &input.normals[start..end];
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for p in pts {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        if pts.is_empty() {
            lo = [0.0; 3];
            hi = [0.0; 3];
        }
        for &v in &lo {
            boxes.extend_from_slice(&v.to_le_bytes());
        }
        boxes.extend_from_slice(&0.0f32.to_le_bytes());
        for &v in &hi {
            boxes.extend_from_slice(&v.to_le_bytes());
        }
        boxes.extend_from_slice(&0.0f32.to_le_bytes());

        let count = pts.len().div_ceil(4);
        ensure!(
            count <= u8::MAX as usize,
            "cluster {c} has {count} point quads (max {})",
            u8::MAX
        );
        quad_counts.push(count as u8);
        let inv: [f32; 3] = std::array::from_fn(|k| {
            let span = hi[k] - lo[k];
            if span > 0.0 { 255.0 / span } else { 0.0 }
        });
        for q_idx in 0..count {
            let mut q = [0u8; 16];
            let mut nsum = [0.0f32; 3];
            for p_idx in 0..4 {
                let idx = (q_idx * 4 + p_idx).min(pts.len() - 1);
                let p = pts[idx];
                for k in 0..3 {
                    q[4 * p_idx + k] = ((p[k] - lo[k]) * inv[k]).round().clamp(0.0, 255.0) as u8;
                }
                for k in 0..3 {
                    nsum[k] += norms[idx][k];
                }
            }
            let len = (nsum[0] * nsum[0] + nsum[1] * nsum[1] + nsum[2] * nsum[2]).sqrt();
            let n = if len > 0.0 {
                nsum.map(|v| v / len)
            } else {
                [0.0, 1.0, 0.0]
            };
            q[3] = ((n[0] + 1.0) * 127.0).round().clamp(0.0, 254.0) as u8;
            q[7] = ((n[1] + 1.0) * 127.0).round().clamp(0.0, 254.0) as u8;
            q[11] = ((n[2] + 1.0) * 127.0).round().clamp(0.0, 254.0) as u8;
            q[15] = 0;
            quads.extend_from_slice(&q);
        }
    }

    let mut main = vec![0u8; 0x50];
    main[0x20..0x24].copy_from_slice(&INPUT_MAGIC.to_le_bytes());
    main[0x28..0x2c].copy_from_slice(&(clusters as u32).to_le_bytes());
    let quads_at = main.len();
    main.extend_from_slice(&quads);
    push_align(&mut main, 16);
    let boxes_at = main.len();
    main.extend_from_slice(&boxes);
    push_align(&mut main, 16);
    let tree_at = main.len();
    main.extend_from_slice(&TREE_MAGIC.to_le_bytes());
    main.extend_from_slice(&0u32.to_le_bytes());
    main.extend_from_slice(&(clusters as u32).to_le_bytes());
    main.extend_from_slice(&(input.tree_children.len() as u32).to_le_bytes());
    main.extend_from_slice(&quad_counts);
    main.extend_from_slice(&input.tree_children);
    main.extend_from_slice(&input.tree_weights);
    main[0x30..0x34].copy_from_slice(&(quads_at as u32).to_le_bytes());
    main[0x34..0x38].copy_from_slice(&(boxes_at as u32).to_le_bytes());
    main[0x40..0x44].copy_from_slice(&(tree_at as u32).to_le_bytes());
    Ok(write_file_blocks(
        INPUT_VERSION,
        16,
        &[(INPUT_MAIN_BLOCK, &main)],
    ))
}

/// Serializes a system's transport and bounce resampling in the `.rsc.ref` format read by
/// [`read_transport`].
pub fn write_transport(transport: &Transport) -> Result<Vec<u8>> {
    ensure!(
        transport.width <= u16::MAX as u32 && transport.height <= u16::MAX as u32,
        "transport dimensions {}x{} exceed u16",
        transport.width,
        transport.height
    );
    let seg_count = transport.segments.len();
    let dep_count = transport.dependencies.len();
    ensure!(dep_count <= u16::MAX as usize, "too many dependencies");

    let header_end = 0x20 + 0x20 * seg_count;
    let mut main = vec![0u8; header_end];
    main[0x00..0x04].copy_from_slice(&TRANSPORT_MAGIC.to_le_bytes());
    main[0x08..0x0c].copy_from_slice(&(seg_count as u32).to_le_bytes());
    main[0x0c..0x10].copy_from_slice(&(dep_count as u32).to_le_bytes());
    main[0x10..0x12].copy_from_slice(&(transport.width as u16).to_le_bytes());
    main[0x12..0x14].copy_from_slice(&(transport.height as u16).to_le_bytes());

    for dep in &transport.dependencies {
        main.extend_from_slice(dep);
    }
    main.resize(main.len() + 4 * align(dep_count, 4), 0);
    let expected_blocks = ((transport.width / 2) * (transport.height / 2)) as usize;
    if transport.block_neighbours.len() == expected_blocks {
        main.extend_from_slice(&transport.block_neighbours);
    } else {
        main.resize(main.len() + expected_blocks, 0);
    }
    push_align(&mut main, 16);

    for (s, seg) in transport.segments.iter().enumerate() {
        let texels = seg.texels.len();
        let blocks = seg.block_normals.len();
        let copies = seg.copies.len();
        let refs = seg.references.len();
        ensure!(
            texels <= u16::MAX as usize
                && blocks <= texels
                && copies <= u16::MAX as usize
                && refs <= u16::MAX as usize,
            "segment {s} exceeds u16 counts"
        );
        // Group references by dependency index (preserving order within each dependency).
        let mut perm: Vec<usize> = (0..refs).collect();
        perm.sort_by_key(|&k| seg.references[k].0);
        let mut dep_counts = vec![0u16; dep_count];
        for &k in &perm {
            let d = seg.references[k].0 as usize;
            ensure!(d < dep_count, "segment {s} dependency {d} out of bounds");
            dep_counts[d] += 1;
        }
        let packed = seg.packed_weights && refs % 2 == 0;
        let shift: u16 = if packed { 1 } else { 0 };

        push_align(&mut main, 16);
        let h = 0x20 + 0x20 * s;
        let base = main.len();
        main[h..h + 2].copy_from_slice(&(texels as u16).to_le_bytes());
        main[h + 2..h + 4].copy_from_slice(&(blocks as u16).to_le_bytes());
        main[h + 4..h + 6].copy_from_slice(&(copies as u16).to_le_bytes());
        main[h + 6..h + 8].copy_from_slice(&(seg.block_copies as u16).to_le_bytes());
        main[h + 8..h + 10].copy_from_slice(&(refs as u16).to_le_bytes());
        main[h + 10..h + 12].copy_from_slice(&shift.to_le_bytes());
        main[h + 12..h + 14].copy_from_slice(&(dep_count as u16).to_le_bytes());
        main[h + 16..h + 20].copy_from_slice(&((base - h) as u32).to_le_bytes());

        for &k in &perm {
            main.extend_from_slice(&seg.reference_weights[k].to_le_bytes());
        }
        push_align(&mut main, 4);
        for &k in &perm {
            main.extend_from_slice(&seg.references[k].1.to_le_bytes());
        }
        for &c in &dep_counts {
            main.extend_from_slice(&c.to_le_bytes());
        }
        main.resize(main.len() + 2 * dep_count, 0);
        push_align(&mut main, 16);
        for b in 0..blocks {
            for &k in &perm {
                main.push(seg.block_directions[b * refs + k]);
            }
        }
        if packed {
            for t in 0..texels {
                for pair in perm.chunks_exact(2) {
                    let lo = (seg.weights[t * refs + pair[0]] as f32)
                        .sqrt()
                        .round()
                        .clamp(0.0, 15.0) as u8;
                    let hi = (seg.weights[t * refs + pair[1]] as f32)
                        .sqrt()
                        .round()
                        .clamp(0.0, 15.0) as u8;
                    main.push(lo | (hi << 4));
                }
            }
        } else {
            for t in 0..texels {
                for &k in &perm {
                    let w = seg.weights[t * refs + k];
                    // If a packed (0..=225) segment falls back to uncompressed 8-bit storage
                    // (odd ref count), rescale from 225 to 255 so the reloaded scale matches.
                    let byte = if seg.packed_weights {
                        ((w as u32 * 255 + 112) / 225).min(255) as u8
                    } else {
                        w
                    };
                    main.push(byte);
                }
            }
        }
        push_align(&mut main, 4);
        for &(x, _) in &seg.texels {
            main.extend_from_slice(&x.to_le_bytes());
        }
        for &(_, y) in &seg.texels {
            main.extend_from_slice(&y.to_le_bytes());
        }
        for row in 0..4 {
            for &((dx, dy), (sx, sy)) in &seg.copies {
                let v = [dx, dy, sx, sy][row];
                main.extend_from_slice(&v.to_le_bytes());
            }
        }
        for n in &seg.block_normals {
            for c in n {
                main.push(((c + 1.0) / BLOCK_NORMAL_SCALE).round().clamp(0.0, 255.0) as u8);
            }
            main.push(0);
        }
    }

    ensure!(
        !transport.bounce_samples.is_empty(),
        "transport without bounce sample boundaries"
    );
    let clusters = transport.bounce_samples.len() - 1;
    let total = transport.bounce.len();
    let mut bounce = vec![0u8; 0x20];
    bounce[0x00..0x04].copy_from_slice(&BOUNCE_MAGIC.to_le_bytes());
    bounce[0x08..0x0c].copy_from_slice(&(clusters as u32).to_le_bytes());
    bounce[0x10..0x14].copy_from_slice(&(total as u32).to_le_bytes());
    for c in 0..clusters {
        let count = transport.bounce_samples[c + 1] - transport.bounce_samples[c];
        ensure!(count <= u16::MAX as u32, "bounce sample count overflow");
        bounce.extend_from_slice(&(count as u16).to_le_bytes());
    }
    push_align(&mut bounce, 16);
    for &((x, y), weight) in &transport.bounce {
        bounce.extend_from_slice(&x.to_le_bytes());
        bounce.extend_from_slice(&y.to_le_bytes());
        bounce.extend_from_slice(&weight.to_le_bytes());
    }

    Ok(write_file_blocks(
        TRANSPORT_VERSION,
        48,
        &[(TRANSPORT_BLOCK, &main), (BOUNCE_BLOCK, &bounce)],
    ))
}

/// Serializes a system's cluster material samples in the `.caw` format read by
/// [`read_cluster_materials`].
pub fn write_cluster_materials(materials: &ClusterMaterials) -> Result<Vec<u8>> {
    ensure!(
        !materials.cluster_groups.is_empty(),
        "cluster materials without cluster boundaries"
    );
    let instances = materials.instance_renderers.len();
    let clusters = materials.cluster_groups.len() - 1;
    let sample_count = materials.samples.len();

    let mut main = vec![0u8; 0x28];
    main[4..8].copy_from_slice(&(instances as u32).to_le_bytes());
    main[8..12].copy_from_slice(&(clusters as u32).to_le_bytes());
    main[12..16].copy_from_slice(&(sample_count as u32).to_le_bytes());

    let instances_at = main.len();
    for &renderer in &materials.instance_renderers {
        main.extend_from_slice(&0u32.to_le_bytes());
        main.extend_from_slice(&((renderer as u32) << 16).to_le_bytes());
    }
    let counts_at = main.len();
    for c in 0..clusters {
        let count = materials.cluster_groups[c + 1] - materials.cluster_groups[c];
        ensure!(count <= u16::MAX as u32, "cluster group count overflow");
        main.extend_from_slice(&(count as u16).to_le_bytes());
    }
    push_align(&mut main, 4);
    let groups_at = main.len();
    for &(instance, points) in &materials.groups {
        main.extend_from_slice(&points.to_le_bytes());
        main.extend_from_slice(&instance.to_le_bytes());
    }
    let samples_at = main.len();
    for &((x, y), _) in &materials.samples {
        main.extend_from_slice(&x.to_le_bytes());
        main.extend_from_slice(&y.to_le_bytes());
    }
    let weights_at = main.len();
    for &(_, w) in &materials.samples {
        main.extend_from_slice(&w.to_le_bytes());
    }

    main[16..20].copy_from_slice(&(instances_at as u32).to_le_bytes());
    main[20..24].copy_from_slice(&(counts_at as u32).to_le_bytes());
    main[24..28].copy_from_slice(&(groups_at as u32).to_le_bytes());
    main[28..32].copy_from_slice(&(samples_at as u32).to_le_bytes());
    main[32..36].copy_from_slice(&(weights_at as u32).to_le_bytes());
    Ok(write_file_blocks(
        MATERIAL_VERSION,
        16,
        &[(MATERIAL_BLOCK, &main)],
    ))
}

/// Serializes a system's chart mask in the `.ecm` format read by [`read_chart_mask`].
pub fn write_chart_mask(mask: &[u32], width: u32, height: u32) -> Result<Vec<u8>> {
    ensure!(
        mask.len() == (width * height) as usize,
        "chart mask of {} texels for {width}x{height}",
        mask.len()
    );
    let mut out = Vec::with_capacity(8 + 4 * mask.len());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    for &v in mask {
        out.extend_from_slice(&v.to_le_bytes());
    }
    Ok(out)
}

/// Serializes a light probe set's transport in the `.rpc.ref` format read by [`read_probe_set`].
pub fn write_probe_set(set: &ProbeSet) -> Result<Vec<u8>> {
    let count = set.probes.len();
    let dep_count = set.dependencies.len();
    ensure!(
        dep_count <= u8::MAX as usize,
        "{dep_count} light probe dependencies"
    );

    let mut main = vec![0u8; 0x10 + 16 * count];
    main[0..4].copy_from_slice(&PROBE_MAGIC.to_le_bytes());
    main[8..12].copy_from_slice(&(count as u32).to_le_bytes());
    main[12..16].copy_from_slice(&(dep_count as u32).to_le_bytes());
    for dep in &set.dependencies {
        main.extend_from_slice(dep);
    }
    push_align(&mut main, 16);

    for (i, probe) in set.probes.iter().enumerate() {
        let header = 0x10 + 16 * i;
        if probe.references.is_empty() {
            main[header + 6..header + 8].copy_from_slice(&PROBE_EMPTY.to_le_bytes());
            continue;
        }
        let refs = probe.references.len();
        ensure!(
            refs <= u16::MAX as usize && probe.weights.len() == refs,
            "malformed probe {i}"
        );
        let mut perm: Vec<usize> = (0..refs).collect();
        perm.sort_by_key(|&k| probe.references[k].0);
        let mut dep_counts = vec![0u16; dep_count];
        for &k in &perm {
            let d = probe.references[k].0 as usize;
            ensure!(d < dep_count, "probe {i} dependency {d} out of bounds");
            dep_counts[d] += 1;
        }

        push_align(&mut main, 16);
        let at = main.len();
        main[header..header + 2].copy_from_slice(&(refs as u16).to_le_bytes());
        main[header + 2..header + 4].copy_from_slice(&(SH_COEFFICIENTS as u16).to_le_bytes());
        main[header + 12..header + 16].copy_from_slice(&((at - header) as u32).to_le_bytes());

        let mut scales_u16 = [0u16; SH_COEFFICIENTS];
        let mut scales_f32 = [0f32; SH_COEFFICIENTS];
        for k in 0..SH_COEFFICIENTS {
            let max_abs = probe
                .weights
                .iter()
                .map(|w| w[k].abs())
                .fold(0.0f32, f32::max);
            if max_abs > 0.0 {
                let unit =
                    PROBE_BYTE_ZERO as f64 * PROBE_SCALE as f64 * PROBE_BAND_SCALES[k] as f64;
                let q = ((max_abs as f64 / unit) - 1e-6)
                    .ceil()
                    .clamp(1.0, u16::MAX as f64) as u16;
                scales_u16[k] = q;
                scales_f32[k] = q as f32 * PROBE_SCALE * PROBE_BAND_SCALES[k];
            }
        }
        for &idx in &perm {
            let w = probe.weights[idx];
            for k in 0..SH_COEFFICIENTS {
                let b = if scales_f32[k] > 0.0 {
                    (w[k] / scales_f32[k] + PROBE_BYTE_ZERO)
                        .round()
                        .clamp(0.0, 254.0) as u8
                } else {
                    PROBE_BYTE_ZERO as u8
                };
                main.push(b);
            }
        }
        let padded = at + align(refs * SH_COEFFICIENTS, 16);
        main.resize(padded, 0);
        for &s in &scales_u16 {
            main.extend_from_slice(&s.to_le_bytes());
        }
        // Align 9 u16s to 2 u16s (matches `2 * align(SH_COEFFICIENTS, 2)`).
        main.extend_from_slice(&0u16.to_le_bytes());
        for &idx in &perm {
            main.extend_from_slice(&probe.references[idx].1.to_le_bytes());
        }
        for &c in &dep_counts {
            main.extend_from_slice(&c.to_le_bytes());
        }
    }

    let mut out = write_file_blocks(PROBE_VERSION, PROBE_HEADER, &[(PROBE_BLOCK, &main)]);
    for k in 0..SH_COEFFICIENTS {
        out[PROBE_ORDER_AT + k] = k as u8;
    }
    Ok(out)
}

impl Precomputed {
    /// Serializes this scene's precomputed realtime GI into the UnityFS archive stored in
    /// `LightingDataAsset.m_EnlightenData`.
    pub fn write_bundle(&self, unity_version: &str) -> Result<Vec<u8>> {
        let mut files = Vec::new();
        let entry = |hash: &[u8; 16], ext: &str, data: Vec<u8>| -> BundleFile {
            let name = hex(hash);
            BundleFile {
                path: format!("{}/{name}.{ext}", &name[..2]),
                flags: 0,
                data,
            }
        };
        for system in &self.systems {
            files.push(entry(
                &system.hash,
                "caw",
                write_cluster_materials(&system.materials)?,
            ));
            files.push(entry(
                &system.hash,
                "ecm",
                write_chart_mask(
                    &system.chart_mask,
                    system.transport.width,
                    system.transport.height,
                )?,
            ));
            files.push(entry(
                &system.hash,
                "iws.ref",
                write_input_samples(&system.input)?,
            ));
            files.push(entry(
                &system.hash,
                "rsc.ref",
                write_transport(&system.transport)?,
            ));
            if let Ok(vis) = &system.visibility {
                files.push(entry(&system.hash, "vis", vis.write()));
            }
        }
        for set in &self.probe_sets {
            files.push(entry(&set.hash, "rpc.ref", write_probe_set(set)?));
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Bundle {
            unity_version: unity_version.to_string(),
            files,
        }
        .write())
    }
}

crate::codec::codec_struct!(InputSamples {
    positions,
    normals,
    cluster_points,
    tree_children,
    tree_weights,
});
crate::codec::codec_struct!(Segment {
    references,
    reference_weights,
    weights,
    packed_weights,
    texels,
    copies,
    block_normals,
    block_directions,
    block_copies,
});
crate::codec::codec_struct!(Transport {
    width,
    height,
    dependencies,
    segments,
    block_neighbours,
    block_error,
    bounce_samples,
    bounce,
});
crate::codec::codec_struct!(ClusterMaterials {
    instance_renderers,
    cluster_groups,
    groups,
    group_samples,
    samples,
});
crate::codec::codec_struct!(System {
    hash,
    input_hash,
    first_renderer,
    renderer_count,
    atlas,
    atlas_offset,
    input,
    transport,
    materials,
    chart_mask,
    visibility,
});
crate::codec::codec_struct!(Probe {
    references,
    weights,
});
crate::codec::codec_struct!(ProbeSet {
    hash,
    dependencies,
    probes,
});
crate::codec::codec_struct!(Precomputed {
    systems,
    probe_sets,
    probe_errors,
    atlas_sizes,
    renderers,
    renderer_st,
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_precomputed_accepts_value_bytes_enlighten_data() {
        // Non-empty Value::Bytes must reach Bundle::parse (returning a parse error on bogus bytes)
        // rather than silently returning Ok(None) as if m_EnlightenData were absent.
        let non_empty = Value::Map(
            vec![(
                "m_EnlightenData".to_string(),
                Value::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]),
            )]
            .into(),
        );
        let err = read_precomputed(&non_empty)
            .expect_err("non-empty Value::Bytes m_EnlightenData must be parsed, not ignored");
        assert!(
            err.to_string()
                .contains("reading the precomputed realtime GI payload"),
            "unexpected error: {err:#}"
        );

        // Empty Value::Bytes stays None, matching empty Value::Scalar.
        let empty =
            Value::Map(vec![("m_EnlightenData".to_string(), Value::Bytes(Vec::new()))].into());
        assert!(read_precomputed(&empty).unwrap().is_none());
    }
}
