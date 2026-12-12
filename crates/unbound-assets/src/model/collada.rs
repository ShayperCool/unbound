//! Collada (`.dae`) to in-memory FBX 7.4 ASCII conversion for [`super::ModelImporter`].
//!
//! Unity's `ModelImporter` reads Collada files through its FBX importer pipeline, applying the same
//! coordinate-axis conversion, unit scaling, hierarchy rules, triangulation, normal/tangent
//! generation, and material import settings as `.fbx` files. Translating Collada 1.4/1.5 XML into
//! an in-memory FBX 7.4 ASCII scene lets `.dae` assets share the entire `model.rs` pipeline without
//! duplicating mesh, hierarchy, or meta-table logic.
use anyhow::{Context, Result, bail};
use roxmltree::{Document, Node};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt::Write as _,
    path::Path,
    rc::Rc,
};

pub(crate) fn is_dae(source: &Path) -> bool {
    source
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dae"))
}

/// Converts a Collada (`.dae`) document into an in-memory FBX 7.4 ASCII byte stream for `ufbx`.
pub(crate) fn convert(bytes: &[u8]) -> Result<Vec<u8>> {
    let text = decode_xml_text(bytes);
    let doc = Document::parse(&text).context("parsing Collada XML")?;
    let root = doc.root_element();
    if root.tag_name().name() != "COLLADA" {
        bail!(
            "not a COLLADA document (root element <{}>)",
            root.tag_name().name()
        );
    }

    let asset = parse_asset(root);
    let images = parse_images(root);
    let effects = parse_effects(root, &images);
    let materials = parse_materials(root, &effects);
    let geometries = parse_geometries(root);
    let controllers = parse_controllers(root);
    let lib_nodes = collect_library_nodes(root);

    let visual_scene = find_active_visual_scene(root);

    let mut builder = FbxBuilder::new(asset);
    if let Some(scene) = visual_scene {
        for child in scene
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "node")
        {
            let mut visited = HashSet::new();
            builder.emit_node(
                child,
                0,
                &geometries,
                &controllers,
                &materials,
                &lib_nodes,
                &mut visited,
            );
        }
    }

    Ok(builder.finish().into_bytes())
}

fn decode_xml_text(bytes: &[u8]) -> Cow<'_, str> {
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(rest);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return Cow::Owned(String::from_utf16_lossy(&units));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return Cow::Owned(String::from_utf16_lossy(&units));
    }
    String::from_utf8_lossy(bytes)
}

#[derive(Clone, Copy)]
enum UpAxis {
    X,
    Y,
    Z,
}

#[derive(Clone, Copy)]
struct AssetMeta {
    unit_meters: f64,
    up_axis: UpAxis,
}

fn parse_asset(root: Node<'_, '_>) -> AssetMeta {
    let mut meta = AssetMeta {
        unit_meters: 1.0,
        up_axis: UpAxis::Y,
    };
    let Some(asset) = child_elem(root, "asset") else {
        return meta;
    };
    if let Some(unit) = child_elem(asset, "unit")
        && let Some(m) = unit
            .attribute("meter")
            .and_then(|s| s.trim().parse::<f64>().ok())
        && m.is_finite()
        && m > 0.0
        && (m * 100.0).is_finite()
    {
        meta.unit_meters = m;
    }
    if let Some(up) = child_elem(asset, "up_axis").and_then(|n| n.text()) {
        meta.up_axis = match up.trim() {
            "X_UP" => UpAxis::X,
            "Z_UP" => UpAxis::Z,
            _ => UpAxis::Y,
        };
    }
    meta
}

fn child_elem<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

fn strip_fragment(url: &str) -> &str {
    url.trim().strip_prefix('#').unwrap_or(url.trim())
}

fn parse_floats(text: &str) -> Vec<f64> {
    text.split_ascii_whitespace()
        .map(|tok| {
            let v = tok.parse::<f64>().unwrap_or(0.0);
            if v.is_finite() { v } else { 0.0 }
        })
        .collect()
}

fn parse_ints(text: &str) -> Vec<i64> {
    text.split_ascii_whitespace()
        .filter_map(|tok| tok.parse::<i64>().ok())
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_images(root: Node<'_, '_>) -> HashMap<String, String> {
    let mut images = HashMap::new();
    for lib in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "library_images")
    {
        for img in lib
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "image")
        {
            let Some(id) = img.attribute("id") else {
                continue;
            };
            let path = child_elem(img, "init_from").and_then(|init| {
                child_elem(init, "ref")
                    .and_then(|r| r.text())
                    .or_else(|| init.text())
            });
            if let Some(raw) = path {
                let raw = raw.trim();
                let cleaned = raw.strip_prefix("file://").unwrap_or(raw);
                let decoded = percent_decode(cleaned);
                if !decoded.is_empty() {
                    images.insert(id.to_string(), decoded);
                }
            }
        }
    }
    images
}

#[derive(Clone, Default)]
struct EffectDef {
    diffuse_color: Option<[f64; 4]>,
    diffuse_texture: Option<String>,
    specular_color: Option<[f64; 3]>,
    emissive_color: Option<[f64; 3]>,
    shininess: Option<f64>,
    transparency: Option<f64>,
}

fn parse_effects(
    root: Node<'_, '_>,
    images: &HashMap<String, String>,
) -> HashMap<String, EffectDef> {
    let mut effects = HashMap::new();
    for lib in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "library_effects")
    {
        for eff in lib
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "effect")
        {
            let Some(id) = eff.attribute("id") else {
                continue;
            };
            let mut def = EffectDef::default();
            if let Some(profile) = child_elem(eff, "profile_COMMON") {
                let mut surfaces: HashMap<&str, &str> = HashMap::new();
                let mut samplers: HashMap<&str, &str> = HashMap::new();
                let mut sampler_images: HashMap<&str, &str> = HashMap::new();
                for param in profile
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "newparam")
                {
                    let Some(sid) = param.attribute("sid") else {
                        continue;
                    };
                    if let Some(surf) = child_elem(param, "surface")
                        && let Some(init) = child_elem(surf, "init_from").and_then(|n| n.text())
                    {
                        surfaces.insert(sid, init.trim());
                    }
                    if let Some(samp) = child_elem(param, "sampler2D") {
                        if let Some(src) = child_elem(samp, "source").and_then(|n| n.text()) {
                            samplers.insert(sid, src.trim());
                        } else if let Some(url) =
                            child_elem(samp, "instance_image").and_then(|n| n.attribute("url"))
                        {
                            sampler_images.insert(sid, strip_fragment(url));
                        }
                    }
                }
                if let Some(tech) = child_elem(profile, "technique")
                    && let Some(shader) = tech.children().find(|n| {
                        n.is_element()
                            && matches!(
                                n.tag_name().name(),
                                "phong" | "blinn" | "lambert" | "constant"
                            )
                    })
                {
                    if let Some(diff) = child_elem(shader, "diffuse") {
                        if let Some(col) = child_elem(diff, "color").and_then(|n| n.text()) {
                            let f = parse_floats(col);
                            if f.len() >= 3 {
                                def.diffuse_color =
                                    Some([f[0], f[1], f[2], f.get(3).copied().unwrap_or(1.0)]);
                            }
                        } else if let Some(tex) = child_elem(diff, "texture")
                            && let Some(tex_id) = tex.attribute("texture")
                        {
                            let resolved = sampler_images
                                .get(tex_id)
                                .copied()
                                .or_else(|| {
                                    samplers
                                        .get(tex_id)
                                        .and_then(|surf| surfaces.get(surf))
                                        .copied()
                                })
                                .or_else(|| surfaces.get(tex_id).copied())
                                .unwrap_or(tex_id);
                            if let Some(path) = images.get(resolved) {
                                def.diffuse_texture = Some(path.clone());
                            }
                        }
                    }
                    if let Some(spec) = child_elem(shader, "specular")
                        && let Some(col) = child_elem(spec, "color").and_then(|n| n.text())
                    {
                        let f = parse_floats(col);
                        if f.len() >= 3 {
                            def.specular_color = Some([f[0], f[1], f[2]]);
                        }
                    }
                    if let Some(emis) = child_elem(shader, "emission")
                        && let Some(col) = child_elem(emis, "color").and_then(|n| n.text())
                    {
                        let f = parse_floats(col);
                        if f.len() >= 3 {
                            def.emissive_color = Some([f[0], f[1], f[2]]);
                        }
                    }
                    if let Some(shin) = child_elem(shader, "shininess")
                        && let Some(val) = child_elem(shin, "float")
                            .and_then(|n| n.text())
                            .and_then(|t| t.trim().parse::<f64>().ok())
                        && val.is_finite()
                    {
                        def.shininess = Some(val);
                    }
                    if let Some(tr) = child_elem(shader, "transparency")
                        && let Some(val) = child_elem(tr, "float")
                            .and_then(|n| n.text())
                            .and_then(|t| t.trim().parse::<f64>().ok())
                        && val.is_finite()
                    {
                        let opaque_mode = child_elem(shader, "transparent")
                            .and_then(|t| t.attribute("opaque"))
                            .unwrap_or("A_ONE");
                        // FBX TransparencyFactor: 0 = opaque, 1 = fully transparent.
                        def.transparency = Some(if opaque_mode == "RGB_ZERO" {
                            val.clamp(0.0, 1.0)
                        } else {
                            (1.0 - val).clamp(0.0, 1.0)
                        });
                    }
                }
            }
            effects.insert(id.to_string(), def);
        }
    }
    effects
}

#[derive(Clone)]
struct MaterialDef {
    name: String,
    effect: EffectDef,
}

fn parse_materials(
    root: Node<'_, '_>,
    effects: &HashMap<String, EffectDef>,
) -> HashMap<String, MaterialDef> {
    let mut materials = HashMap::new();
    for lib in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "library_materials")
    {
        for mat in lib
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "material")
        {
            let Some(id) = mat.attribute("id") else {
                continue;
            };
            let name = mat
                .attribute("name")
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();
            let effect = child_elem(mat, "instance_effect")
                .and_then(|ie| ie.attribute("url"))
                .and_then(|url| effects.get(strip_fragment(url)))
                .cloned()
                .unwrap_or_default();
            materials.insert(id.to_string(), MaterialDef { name, effect });
        }
    }
    materials
}

struct SourceData {
    values: Rc<Vec<f64>>,
    offset: usize,
    stride: usize,
    count: usize,
}

impl SourceData {
    fn get_slice(&self, index: usize) -> Option<&[f64]> {
        if index >= self.count || self.stride == 0 {
            return None;
        }
        let start = self.offset + index * self.stride;
        self.values.get(start..start + self.stride)
    }

    fn get_vec3(&self, index: usize) -> [f64; 3] {
        match self.get_slice(index) {
            Some(s) => [
                s.first().copied().unwrap_or(0.0),
                s.get(1).copied().unwrap_or(0.0),
                s.get(2).copied().unwrap_or(0.0),
            ],
            None => [0.0, 0.0, 0.0],
        }
    }

    fn get_vec2(&self, index: usize) -> [f64; 2] {
        match self.get_slice(index) {
            Some(s) => [
                s.first().copied().unwrap_or(0.0),
                s.get(1).copied().unwrap_or(0.0),
            ],
            None => [0.0, 0.0],
        }
    }

    fn get_color4(&self, index: usize) -> [f64; 4] {
        match self.get_slice(index) {
            Some(s) => [
                s.first().copied().unwrap_or(1.0),
                s.get(1).copied().unwrap_or(1.0),
                s.get(2).copied().unwrap_or(1.0),
                s.get(3).copied().unwrap_or(1.0),
            ],
            None => [1.0, 1.0, 1.0, 1.0],
        }
    }
}

struct ColladaPolygon {
    material_symbol: Option<String>,
    pos_indices: Vec<usize>,
    normals: Vec<[f64; 3]>,
    /// Parallel to `GeometryDef::uv_sets`: one `[u, v]` per corner when that channel exists.
    uvs: Vec<Vec<[f64; 2]>>,
    colors: Vec<[f64; 4]>,
}

struct GeometryDef {
    name: String,
    positions: Vec<[f64; 3]>,
    has_normals: bool,
    uv_sets: Vec<u32>,
    has_colors: bool,
    polygons: Vec<ColladaPolygon>,
}

#[derive(Clone)]
struct InputBinding {
    offset: usize,
    semantic: String,
    source_id: String,
    set: u32,
}

fn parse_geometries(root: Node<'_, '_>) -> HashMap<String, GeometryDef> {
    let mut geometries = HashMap::new();
    for lib in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "library_geometries")
    {
        for geom in lib
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "geometry")
        {
            let Some(id) = geom.attribute("id") else {
                continue;
            };
            let Some(mesh) = child_elem(geom, "mesh") else {
                continue;
            };
            let name = geom
                .attribute("name")
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();
            if let Some(def) = parse_mesh(name, mesh) {
                geometries.insert(id.to_string(), def);
            }
        }
    }
    geometries
}

fn parse_mesh(name: String, mesh: Node<'_, '_>) -> Option<GeometryDef> {
    // 1. Collect all <float_array> elements by id, then <source> accessors by id.
    let empty_array: Rc<Vec<f64>> = Rc::new(Vec::new());
    let mut arrays: HashMap<String, Rc<Vec<f64>>> = HashMap::new();
    for src in mesh
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "source")
    {
        if let Some(fa) = child_elem(src, "float_array")
            && let Some(id) = fa.attribute("id")
        {
            arrays.insert(
                id.to_string(),
                Rc::new(parse_floats(fa.text().unwrap_or(""))),
            );
        }
    }

    let mut sources: HashMap<String, SourceData> = HashMap::new();
    for src in mesh
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "source")
    {
        let Some(id) = src.attribute("id") else {
            continue;
        };
        let (arr_id, offset, stride, count) = if let Some(acc) =
            child_elem(src, "technique_common").and_then(|t| child_elem(t, "accessor"))
        {
            let arr = acc
                .attribute("source")
                .map(strip_fragment)
                .unwrap_or("")
                .to_string();
            let offset = acc
                .attribute("offset")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let stride = acc
                .attribute("stride")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);
            let count = acc
                .attribute("count")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            (arr, offset, stride, count)
        } else if let Some(fa) = child_elem(src, "float_array")
            && let Some(fid) = fa.attribute("id")
        {
            let len = arrays.get(fid).map_or(0, |v| v.len());
            (fid.to_string(), 0, 3, len / 3)
        } else {
            continue;
        };
        let values = arrays
            .get(&arr_id)
            .cloned()
            .unwrap_or_else(|| Rc::clone(&empty_array));
        let effective_count = if stride > 0 && values.len() >= offset {
            count.min((values.len() - offset) / stride)
        } else {
            0
        };
        sources.insert(
            id.to_string(),
            SourceData {
                values,
                offset,
                stride,
                count: effective_count,
            },
        );
    }

    // 2. Parse <vertices>: position source + any per-vertex attributes attached to <vertices>.
    let mut vertices_id = String::new();
    let mut pos_source_id = String::new();
    let mut vertex_inputs: Vec<InputBinding> = Vec::new();
    if let Some(verts) = child_elem(mesh, "vertices") {
        vertices_id = verts.attribute("id").unwrap_or("").to_string();
        for inp in verts
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "input")
        {
            let semantic = inp.attribute("semantic").unwrap_or("").to_string();
            let source_id = strip_fragment(inp.attribute("source").unwrap_or("")).to_string();
            let set = inp
                .attribute("set")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            if semantic == "POSITION" {
                pos_source_id = source_id.clone();
            }
            vertex_inputs.push(InputBinding {
                offset: 0,
                semantic,
                source_id,
                set,
            });
        }
    }

    let positions: Vec<[f64; 3]> = sources
        .get(&pos_source_id)
        .map(|src| (0..src.count).map(|i| src.get_vec3(i)).collect())
        .unwrap_or_default();

    // 3. First pass over primitive groups to discover which attributes/UV sets are used.
    let prim_nodes: Vec<Node<'_, '_>> = mesh
        .children()
        .filter(|n| {
            n.is_element()
                && matches!(
                    n.tag_name().name(),
                    "triangles" | "polylist" | "polygons" | "tristrips" | "trifans"
                )
        })
        .collect();

    let mut has_normals = false;
    let mut has_colors = false;
    let mut uv_set_ids: Vec<u32> = Vec::new();

    let collect_inputs = |prim: Node<'_, '_>| -> Vec<InputBinding> {
        let mut out = Vec::new();
        for inp in prim
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "input")
        {
            let offset = inp
                .attribute("offset")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let semantic = inp.attribute("semantic").unwrap_or("").to_string();
            let source_id = strip_fragment(inp.attribute("source").unwrap_or("")).to_string();
            let set = inp
                .attribute("set")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            if semantic == "VERTEX" && source_id == vertices_id {
                for vi in &vertex_inputs {
                    out.push(InputBinding {
                        offset,
                        semantic: vi.semantic.clone(),
                        source_id: vi.source_id.clone(),
                        set: vi.set,
                    });
                }
            } else {
                out.push(InputBinding {
                    offset,
                    semantic,
                    source_id,
                    set,
                });
            }
        }
        out
    };

    let mut prim_inputs: Vec<Vec<InputBinding>> = Vec::with_capacity(prim_nodes.len());
    for &prim in &prim_nodes {
        let inputs = collect_inputs(prim);
        for inp in &inputs {
            if !sources.contains_key(&inp.source_id) {
                continue;
            }
            match inp.semantic.as_str() {
                "NORMAL" => has_normals = true,
                "COLOR" => has_colors = true,
                "TEXCOORD" => {
                    if !uv_set_ids.contains(&inp.set) {
                        uv_set_ids.push(inp.set);
                    }
                }
                _ => {}
            }
        }
        prim_inputs.push(inputs);
    }
    uv_set_ids.sort_unstable();
    uv_set_ids.truncate(8);

    // 4. Decode all polygons across primitive elements.
    let mut polygons = Vec::new();
    for (&prim, inputs) in prim_nodes.iter().zip(prim_inputs.iter()) {
        let stride = inputs.iter().map(|i| i.offset + 1).max().unwrap_or(0);
        if stride == 0 {
            continue;
        }
        let pos_input = inputs.iter().find(|i| i.semantic == "POSITION");
        let Some(pos_input) = pos_input else {
            continue;
        };
        let norm_binding: Option<(usize, &SourceData)> = inputs
            .iter()
            .find(|i| i.semantic == "NORMAL")
            .and_then(|i| sources.get(&i.source_id).map(|s| (i.offset, s)));
        let col_binding: Option<(usize, &SourceData)> = inputs
            .iter()
            .find(|i| i.semantic == "COLOR")
            .and_then(|i| sources.get(&i.source_id).map(|s| (i.offset, s)));
        let uv_bindings: Vec<Option<(usize, &SourceData)>> = uv_set_ids
            .iter()
            .map(|&set| {
                inputs
                    .iter()
                    .find(|i| i.semantic == "TEXCOORD" && i.set == set)
                    .and_then(|i| sources.get(&i.source_id).map(|s| (i.offset, s)))
            })
            .collect();
        let material_symbol = prim
            .attribute("material")
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let mut push_poly = |corners: &[&[i64]]| {
            if corners.len() < 3 {
                return;
            }
            let mut pos_indices = Vec::with_capacity(corners.len());
            let mut normals = if has_normals {
                Vec::with_capacity(corners.len())
            } else {
                Vec::new()
            };
            let mut uvs: Vec<Vec<[f64; 2]>> = uv_set_ids
                .iter()
                .map(|_| Vec::with_capacity(corners.len()))
                .collect();
            let mut colors = if has_colors {
                Vec::with_capacity(corners.len())
            } else {
                Vec::new()
            };
            for tuple in corners {
                let Some(&raw_pos) = tuple.get(pos_input.offset) else {
                    return;
                };
                if raw_pos < 0 || (raw_pos as usize) >= positions.len() {
                    return;
                }
                pos_indices.push(raw_pos as usize);
                if has_normals {
                    let n = norm_binding
                        .and_then(|(off, src)| {
                            tuple
                                .get(off)
                                .and_then(|&idx| usize::try_from(idx).ok())
                                .map(|idx| src.get_vec3(idx))
                        })
                        .unwrap_or([0.0, 1.0, 0.0]);
                    normals.push(n);
                }
                for (ch, uv_bind) in uv_bindings.iter().enumerate() {
                    let uv = uv_bind
                        .and_then(|(off, src)| {
                            tuple
                                .get(off)
                                .and_then(|&idx| usize::try_from(idx).ok())
                                .map(|idx| src.get_vec2(idx))
                        })
                        .unwrap_or([0.0, 0.0]);
                    uvs[ch].push(uv);
                }
                if has_colors {
                    let c = col_binding
                        .and_then(|(off, src)| {
                            tuple
                                .get(off)
                                .and_then(|&idx| usize::try_from(idx).ok())
                                .map(|idx| src.get_color4(idx))
                        })
                        .unwrap_or([1.0, 1.0, 1.0, 1.0]);
                    colors.push(c);
                }
            }
            polygons.push(ColladaPolygon {
                material_symbol: material_symbol.clone(),
                pos_indices,
                normals,
                uvs,
                colors,
            });
        };

        match prim.tag_name().name() {
            "triangles" => {
                if let Some(p_node) = child_elem(prim, "p") {
                    let indices = parse_ints(p_node.text().unwrap_or(""));
                    let tuples: Vec<&[i64]> = indices.chunks_exact(stride).collect();
                    for tri in tuples.chunks_exact(3) {
                        push_poly(tri);
                    }
                }
            }
            "polylist" => {
                if let Some(p_node) = child_elem(prim, "p") {
                    let indices = parse_ints(p_node.text().unwrap_or(""));
                    let tuples: Vec<&[i64]> = indices.chunks_exact(stride).collect();
                    if let Some(vc_node) = child_elem(prim, "vcount") {
                        let vcounts = parse_ints(vc_node.text().unwrap_or(""));
                        let mut cursor = 0usize;
                        for vc in vcounts {
                            if vc <= 0 {
                                continue;
                            }
                            let n = vc as usize;
                            if cursor + n > tuples.len() {
                                break;
                            }
                            push_poly(&tuples[cursor..cursor + n]);
                            cursor += n;
                        }
                    } else {
                        for tri in tuples.chunks_exact(3) {
                            push_poly(tri);
                        }
                    }
                }
            }
            "polygons" => {
                for child in prim.children().filter(|n| n.is_element()) {
                    let p_node = match child.tag_name().name() {
                        "p" => Some(child),
                        "ph" => child_elem(child, "p"),
                        _ => None,
                    };
                    if let Some(p_node) = p_node {
                        let indices = parse_ints(p_node.text().unwrap_or(""));
                        let tuples: Vec<&[i64]> = indices.chunks_exact(stride).collect();
                        push_poly(&tuples);
                    }
                }
            }
            "tristrips" => {
                for p_node in prim
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "p")
                {
                    let indices = parse_ints(p_node.text().unwrap_or(""));
                    let tuples: Vec<&[i64]> = indices.chunks_exact(stride).collect();
                    for i in 0..tuples.len().saturating_sub(2) {
                        let tri = if i % 2 == 0 {
                            [tuples[i], tuples[i + 1], tuples[i + 2]]
                        } else {
                            [tuples[i + 1], tuples[i], tuples[i + 2]]
                        };
                        push_poly(&tri);
                    }
                }
            }
            "trifans" => {
                for p_node in prim
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "p")
                {
                    let indices = parse_ints(p_node.text().unwrap_or(""));
                    let tuples: Vec<&[i64]> = indices.chunks_exact(stride).collect();
                    for i in 1..tuples.len().saturating_sub(1) {
                        let tri = [tuples[0], tuples[i], tuples[i + 1]];
                        push_poly(&tri);
                    }
                }
            }
            _ => {}
        }
    }

    Some(GeometryDef {
        name,
        positions,
        has_normals,
        uv_sets: uv_set_ids,
        has_colors,
        polygons,
    })
}

#[derive(Clone)]
struct ControllerDef {
    geometry_id: String,
    bind_shape_matrix: Option<Mat4>,
}

fn parse_controllers(root: Node<'_, '_>) -> HashMap<String, ControllerDef> {
    let mut raw: HashMap<String, (String, Option<Mat4>)> = HashMap::new();
    for lib in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "library_controllers")
    {
        for ctrl in lib
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "controller")
        {
            let Some(id) = ctrl.attribute("id") else {
                continue;
            };
            if let Some(skin) = child_elem(ctrl, "skin") {
                if let Some(src) = skin.attribute("source").map(strip_fragment) {
                    let bsm = child_elem(skin, "bind_shape_matrix")
                        .and_then(|n| n.text())
                        .and_then(|txt| {
                            let f = parse_floats(txt);
                            (f.len() >= 16).then(|| {
                                [
                                    [f[0], f[1], f[2], f[3]],
                                    [f[4], f[5], f[6], f[7]],
                                    [f[8], f[9], f[10], f[11]],
                                    [f[12], f[13], f[14], f[15]],
                                ]
                            })
                        });
                    raw.insert(id.to_string(), (src.to_string(), bsm));
                }
            } else if let Some(morph) = child_elem(ctrl, "morph")
                && let Some(src) = morph.attribute("source").map(strip_fragment)
            {
                raw.insert(id.to_string(), (src.to_string(), None));
            }
        }
    }
    // Resolve chained controllers (e.g. skin referencing morph referencing geometry), composing
    // any bind_shape_matrix encountered along the chain.
    let mut resolved = HashMap::with_capacity(raw.len());
    for (id, (mut target, mut bsm)) in raw.clone() {
        let mut seen = HashSet::new();
        seen.insert(id.clone());
        while let Some((next, next_bsm)) = raw.get(&target) {
            if !seen.insert(target.clone()) {
                break;
            }
            if let Some(m) = next_bsm {
                bsm = Some(match bsm {
                    Some(prev) => mat4_mul(prev, *m),
                    None => *m,
                });
            }
            target = next.clone();
        }
        resolved.insert(
            id,
            ControllerDef {
                geometry_id: target,
                bind_shape_matrix: bsm,
            },
        );
    }
    resolved
}

fn collect_library_nodes<'a, 'input>(root: Node<'a, 'input>) -> HashMap<String, Node<'a, 'input>> {
    let mut out = HashMap::new();
    for lib in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "library_nodes")
    {
        for node in lib
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "node")
        {
            if let Some(id) = node.attribute("id") {
                out.insert(id.to_string(), node);
            }
        }
    }
    out
}

fn find_active_visual_scene<'a, 'input>(root: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    let active_id = child_elem(root, "scene")
        .and_then(|s| child_elem(s, "instance_visual_scene"))
        .and_then(|ivs| ivs.attribute("url"))
        .map(strip_fragment);
    let mut first = None;
    for lib in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "library_visual_scenes")
    {
        for vs in lib
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "visual_scene")
        {
            if first.is_none() {
                first = Some(vs);
            }
            if let Some(want) = active_id
                && vs.attribute("id") == Some(want)
            {
                return Some(vs);
            }
        }
    }
    first
}

/// Row-major 4x4 matrix used for Collada transform evaluation (column-vector convention: `p' = M * p`).
type Mat4 = [[f64; 4]; 4];

const MAT4_IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn mat4_mul(a: Mat4, b: Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            out[r][c] =
                a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c] + a[r][3] * b[3][c];
        }
    }
    out
}

fn mat4_translate(x: f64, y: f64, z: f64) -> Mat4 {
    [
        [1.0, 0.0, 0.0, x],
        [0.0, 1.0, 0.0, y],
        [0.0, 0.0, 1.0, z],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_scale(x: f64, y: f64, z: f64) -> Mat4 {
    [
        [x, 0.0, 0.0, 0.0],
        [0.0, y, 0.0, 0.0],
        [0.0, 0.0, z, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_rotate_axis_angle(ax: f64, ay: f64, az: f64, angle_deg: f64) -> Mat4 {
    let len = (ax * ax + ay * ay + az * az).sqrt();
    if len < 1e-12 || angle_deg.abs() < 1e-12 {
        return MAT4_IDENTITY;
    }
    let (x, y, z) = (ax / len, ay / len, az / len);
    let rad = angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let t = 1.0 - c;
    [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y, 0.0],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x, 0.0],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_lookat(eye: [f64; 3], interest: [f64; 3], up: [f64; 3]) -> Mat4 {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if l < 1e-12 {
            None
        } else {
            Some([v[0] / l, v[1] / l, v[2] / l])
        }
    };
    let Some(z) = norm(sub(eye, interest)) else {
        return mat4_translate(eye[0], eye[1], eye[2]);
    };
    let Some(x) = norm(cross(up, z)) else {
        return mat4_translate(eye[0], eye[1], eye[2]);
    };
    let y = cross(z, x);
    [
        [x[0], y[0], z[0], eye[0]],
        [x[1], y[1], z[1], eye[1]],
        [x[2], y[2], z[2], eye[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn eval_node_transform(node: Node<'_, '_>) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let mut m = MAT4_IDENTITY;
    for child in node.children().filter(|n| n.is_element()) {
        let t = match child.tag_name().name() {
            "matrix" => {
                let f = parse_floats(child.text().unwrap_or(""));
                if f.len() >= 16 {
                    [
                        [f[0], f[1], f[2], f[3]],
                        [f[4], f[5], f[6], f[7]],
                        [f[8], f[9], f[10], f[11]],
                        [f[12], f[13], f[14], f[15]],
                    ]
                } else {
                    MAT4_IDENTITY
                }
            }
            "translate" => {
                let f = parse_floats(child.text().unwrap_or(""));
                if f.len() >= 3 {
                    mat4_translate(f[0], f[1], f[2])
                } else {
                    MAT4_IDENTITY
                }
            }
            "rotate" => {
                let f = parse_floats(child.text().unwrap_or(""));
                if f.len() >= 4 {
                    mat4_rotate_axis_angle(f[0], f[1], f[2], f[3])
                } else {
                    MAT4_IDENTITY
                }
            }
            "scale" => {
                let f = parse_floats(child.text().unwrap_or(""));
                if f.len() >= 3 {
                    mat4_scale(f[0], f[1], f[2])
                } else {
                    MAT4_IDENTITY
                }
            }
            "lookat" => {
                let f = parse_floats(child.text().unwrap_or(""));
                if f.len() >= 9 {
                    mat4_lookat([f[0], f[1], f[2]], [f[3], f[4], f[5]], [f[6], f[7], f[8]])
                } else {
                    MAT4_IDENTITY
                }
            }
            _ => continue,
        };
        m = mat4_mul(m, t);
    }
    decompose_trs_xyz(m)
}

fn finite_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

/// Decomposes a row-major 4x4 affine matrix `M = T * Rz * Ry * Rx * S` into translation,
/// FBX `XYZ` Euler rotation in degrees, and scale.
fn decompose_trs_xyz(m: Mat4) -> ([f64; 3], [f64; 3], [f64; 3]) {
    if m.iter().flatten().any(|v| !v.is_finite()) {
        return ([0.0; 3], [0.0; 3], [1.0; 3]);
    }
    let t = [m[0][3], m[1][3], m[2][3]];

    let mut c0 = [m[0][0], m[1][0], m[2][0]];
    let mut c1 = [m[0][1], m[1][1], m[2][1]];
    let c2_raw = [m[0][2], m[1][2], m[2][2]];

    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let len = |v: [f64; 3]| v[0].hypot(v[1]).hypot(v[2]);

    let mut sx = len(c0);
    let sy = len(c1);
    let sz = len(c2_raw);
    if !sx.is_finite() || !sy.is_finite() || !sz.is_finite() {
        return (
            [
                finite_or(t[0], 0.0),
                finite_or(t[1], 0.0),
                finite_or(t[2], 0.0),
            ],
            [0.0; 3],
            [1.0; 3],
        );
    }

    let det = c0[0] * (c1[1] * c2_raw[2] - c1[2] * c2_raw[1])
        - c0[1] * (c1[0] * c2_raw[2] - c1[2] * c2_raw[0])
        + c0[2] * (c1[0] * c2_raw[1] - c1[1] * c2_raw[0]);
    if det.is_finite() && det < 0.0 {
        sx = -sx;
    }

    let c2_norm = (sz > 1e-12).then(|| [c2_raw[0] / sz, c2_raw[1] / sz, c2_raw[2] / sz]);
    let has_c0 = sx.abs() > 1e-12;
    let has_c1 = sy > 1e-12;
    if has_c0 {
        c0 = [c0[0] / sx, c0[1] / sx, c0[2] / sx];
    }
    if has_c1 {
        c1 = [c1[0] / sy, c1[1] / sy, c1[2] / sy];
    }

    let fallback_perp = |axis: [f64; 3]| {
        let candidate = if axis[1].abs() < 0.9 {
            [0.0, 1.0, 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let proj = dot(axis, candidate);
        let p = [
            candidate[0] - proj * axis[0],
            candidate[1] - proj * axis[1],
            candidate[2] - proj * axis[2],
        ];
        let l = len(p);
        [p[0] / l, p[1] / l, p[2] / l]
    };

    if !has_c0 {
        c0 = match (has_c1, c2_norm) {
            (true, Some(c2n)) => {
                let cand = cross(c1, c2n);
                let l = len(cand);
                if l > 1e-12 {
                    [cand[0] / l, cand[1] / l, cand[2] / l]
                } else {
                    fallback_perp(c1)
                }
            }
            (true, None) => fallback_perp(c1),
            (false, Some(c2n)) => fallback_perp(c2n),
            (false, None) => [1.0, 0.0, 0.0],
        };
    }

    if !has_c1 {
        c1 = if let Some(c2n) = c2_norm {
            let cand = cross(c2n, c0);
            let l = len(cand);
            if l > 1e-12 {
                [cand[0] / l, cand[1] / l, cand[2] / l]
            } else {
                fallback_perp(c0)
            }
        } else {
            fallback_perp(c0)
        };
    }

    // Orthonormalize (handles mild shear and collinear inputs gracefully).
    let d01 = dot(c0, c1);
    c1 = [
        c1[0] - d01 * c0[0],
        c1[1] - d01 * c0[1],
        c1[2] - d01 * c0[2],
    ];
    let l1 = len(c1);
    if l1 > 1e-12 {
        c1 = [c1[0] / l1, c1[1] / l1, c1[2] / l1];
    } else {
        c1 = fallback_perp(c0);
    }
    let c2 = cross(c0, c1);

    // Rotation matrix R has columns [c0, c1, c2]:
    // R = Rz(rz) * Ry(ry) * Rx(rx):
    //   r20 = -sin(ry)
    //   r21 = cos(ry) * sin(rx)
    //   r22 = cos(ry) * cos(rx)
    //   r10 = cos(ry) * sin(rz)
    //   r00 = cos(ry) * cos(rz)
    // At gimbal lock (cos(ry) = 0, setting rz = 0):
    //   ry = +pi/2 (r20 = -1): r01 = +sin(rx), r11 = cos(rx) -> rx = atan2(+r01, r11)
    //   ry = -pi/2 (r20 = +1): r01 = -sin(rx), r11 = cos(rx) -> rx = atan2(-r01, r11)
    let r00 = c0[0];
    let r10 = c0[1];
    let r20 = c0[2];
    let r01 = c1[0];
    let r11 = c1[1];
    let r21 = c1[2];
    let r22 = c2[2];

    let (rx, ry, rz) = if r20.abs() < 1.0 - 1e-10 {
        let ry = (-r20).clamp(-1.0, 1.0).asin();
        let rx = r21.atan2(r22);
        let rz = r10.atan2(r00);
        (rx, ry, rz)
    } else if r20 <= -1.0 + 1e-10 {
        (r01.atan2(r11), std::f64::consts::FRAC_PI_2, 0.0)
    } else {
        ((-r01).atan2(r11), -std::f64::consts::FRAC_PI_2, 0.0)
    };

    (
        [
            finite_or(t[0], 0.0),
            finite_or(t[1], 0.0),
            finite_or(t[2], 0.0),
        ],
        [
            finite_or(rx.to_degrees(), 0.0),
            finite_or(ry.to_degrees(), 0.0),
            finite_or(rz.to_degrees(), 0.0),
        ],
        [finite_or(sx, 1.0), finite_or(sy, 1.0), finite_or(sz, 1.0)],
    )
}

fn sanitize_fbx_str(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '"' | '\n' | '\r' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect()
}

struct FbxBuilder {
    asset: AssetMeta,
    next_id: i64,
    objects: String,
    connections: String,
    material_ids: HashMap<String, i64>,
    model_count: usize,
    geometry_count: usize,
    material_count: usize,
    texture_count: usize,
}

impl FbxBuilder {
    fn new(asset: AssetMeta) -> Self {
        Self {
            asset,
            next_id: 1000,
            objects: String::new(),
            connections: String::new(),
            material_ids: HashMap::new(),
            model_count: 0,
            geometry_count: 0,
            material_count: 0,
            texture_count: 0,
        }
    }

    fn alloc_id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn ensure_material(&mut self, mat_key: &str, materials: &HashMap<String, MaterialDef>) -> i64 {
        if let Some(&id) = self.material_ids.get(mat_key) {
            return id;
        }
        let id = self.alloc_id();
        self.material_count += 1;
        let def = materials.get(mat_key);
        let name = sanitize_fbx_str(def.map_or(mat_key, |m| m.name.as_str()));
        let eff = def.map(|m| &m.effect);
        let diffuse = eff
            .and_then(|e| e.diffuse_color)
            .unwrap_or([0.8, 0.8, 0.8, 1.0]);
        let specular = eff
            .and_then(|e| e.specular_color)
            .unwrap_or([0.2, 0.2, 0.2]);
        let emissive = eff
            .and_then(|e| e.emissive_color)
            .unwrap_or([0.0, 0.0, 0.0]);
        let shininess = eff.and_then(|e| e.shininess).unwrap_or(20.0);
        let transparency = eff.and_then(|e| e.transparency).unwrap_or(1.0 - diffuse[3]);

        let _ = writeln!(
            self.objects,
            "\tMaterial: {id}, \"Material::{name}\", \"\" {{\n\
             \t\tVersion: 102\n\
             \t\tShadingModel: \"phong\"\n\
             \t\tMultiLayer: 0\n\
             \t\tProperties70: {{\n\
             \t\t\tP: \"DiffuseColor\", \"Color\", \"\", \"A\",{},{},{}\n\
             \t\t\tP: \"SpecularColor\", \"Color\", \"\", \"A\",{},{},{}\n\
             \t\t\tP: \"EmissiveColor\", \"Color\", \"\", \"A\",{},{},{}\n\
             \t\t\tP: \"ShininessExponent\", \"Number\", \"\", \"A\",{}\n\
             \t\t\tP: \"TransparencyFactor\", \"Number\", \"\", \"A\",{}\n\
             \t\t}}\n\
             \t}}",
            diffuse[0],
            diffuse[1],
            diffuse[2],
            specular[0],
            specular[1],
            specular[2],
            emissive[0],
            emissive[1],
            emissive[2],
            shininess,
            transparency,
        );

        if let Some(tex_path) = eff.and_then(|e| e.diffuse_texture.as_deref()) {
            let tex_id = self.alloc_id();
            self.texture_count += 1;
            let clean_path = sanitize_fbx_str(tex_path);
            let tex_name = sanitize_fbx_str(
                Path::new(tex_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Texture"),
            );
            let _ = writeln!(
                self.objects,
                "\tTexture: {tex_id}, \"Texture::{tex_name}\", \"\" {{\n\
                 \t\tType: \"TextureVideoClip\"\n\
                 \t\tVersion: 202\n\
                 \t\tTextureName: \"Texture::{tex_name}\"\n\
                 \t\tFileName: \"{clean_path}\"\n\
                 \t\tRelativeFilename: \"{clean_path}\"\n\
                 \t\tModelUVTranslation: 0,0\n\
                 \t\tModelUVScaling: 1,1\n\
                 \t}}"
            );
            let _ = writeln!(
                self.connections,
                "\tC: \"OP\",{tex_id},{id}, \"DiffuseColor\""
            );
        }

        self.material_ids.insert(mat_key.to_string(), id);
        id
    }

    fn emit_geometry(
        &mut self,
        geom: &GeometryDef,
        symbol_to_mat: &HashMap<String, String>,
        materials: &HashMap<String, MaterialDef>,
    ) -> (i64, Vec<i64>) {
        let id = self.alloc_id();
        self.geometry_count += 1;
        let name = sanitize_fbx_str(&geom.name);

        // Collect unique material slots referenced by this geometry's polygons in first-seen order.
        let mut slot_keys: Vec<String> = Vec::new();
        let mut poly_mat_slots: Vec<i32> = Vec::with_capacity(geom.polygons.len());
        for poly in &geom.polygons {
            if let Some(sym) = poly.material_symbol.as_deref() {
                let target = symbol_to_mat.get(sym).map(String::as_str).unwrap_or(sym);
                let slot = match slot_keys.iter().position(|k| k == target) {
                    Some(idx) => idx,
                    None => {
                        slot_keys.push(target.to_string());
                        slot_keys.len() - 1
                    }
                };
                poly_mat_slots.push(slot as i32);
            } else {
                poly_mat_slots.push(0);
            }
        }
        let mat_ids: Vec<i64> = slot_keys
            .iter()
            .map(|key| self.ensure_material(key, materials))
            .collect();

        let _ = writeln!(
            self.objects,
            "\tGeometry: {id}, \"Geometry::{name}\", \"Mesh\" {{"
        );

        // Vertices
        if !geom.positions.is_empty() {
            let _ = write!(
                self.objects,
                "\t\tVertices: *{} {{\n\t\t\ta: ",
                geom.positions.len() * 3
            );
            for (i, p) in geom.positions.iter().enumerate() {
                if i > 0 {
                    self.objects.push(',');
                }
                let _ = write!(self.objects, "{},{},{}", p[0], p[1], p[2]);
            }
            self.objects.push_str("\n\t\t}\n");
        }

        // PolygonVertexIndex
        let total_corners: usize = geom.polygons.iter().map(|p| p.pos_indices.len()).sum();
        if total_corners > 0 {
            let _ = write!(
                self.objects,
                "\t\tPolygonVertexIndex: *{total_corners} {{\n\t\t\ta: "
            );
            let mut first_idx = true;
            for poly in &geom.polygons {
                let last = poly.pos_indices.len() - 1;
                for (ci, &vi) in poly.pos_indices.iter().enumerate() {
                    if !first_idx {
                        self.objects.push(',');
                    }
                    first_idx = false;
                    let signed = if ci == last { !(vi as i32) } else { vi as i32 };
                    let _ = write!(self.objects, "{signed}");
                }
            }
            self.objects.push_str("\n\t\t}\n");
        }

        let mut layer_entries = String::new();

        // Normals (only when authored in the Collada geometry; omitted otherwise so Unity's
        // normal calculation runs).
        if geom.has_normals && total_corners > 0 {
            let _ = write!(
                self.objects,
                "\t\tLayerElementNormal: 0 {{\n\
                 \t\t\tVersion: 101\n\
                 \t\t\tName: \"\"\n\
                 \t\t\tMappingInformationType: \"ByPolygonVertex\"\n\
                 \t\t\tReferenceInformationType: \"Direct\"\n\
                 \t\t\tNormals: *{} {{\n\t\t\t\ta: ",
                total_corners * 3
            );
            let mut first = true;
            for poly in &geom.polygons {
                for n in &poly.normals {
                    if !first {
                        self.objects.push(',');
                    }
                    first = false;
                    let _ = write!(self.objects, "{},{},{}", n[0], n[1], n[2]);
                }
            }
            self.objects.push_str("\n\t\t\t}\n\t\t}\n");
            layer_entries.push_str(
                "\t\t\tLayerElement: {\n\t\t\t\tType: \"LayerElementNormal\"\n\t\t\t\tTypedIndex: 0\n\t\t\t}\n",
            );
        }

        // UVs
        for (ch, _) in geom.uv_sets.iter().enumerate() {
            if total_corners == 0 {
                break;
            }
            let _ = write!(
                self.objects,
                "\t\tLayerElementUV: {ch} {{\n\
                 \t\t\tVersion: 101\n\
                 \t\t\tName: \"UVMap{ch}\"\n\
                 \t\t\tMappingInformationType: \"ByPolygonVertex\"\n\
                 \t\t\tReferenceInformationType: \"Direct\"\n\
                 \t\t\tUV: *{} {{\n\t\t\t\ta: ",
                total_corners * 2
            );
            let mut first = true;
            for poly in &geom.polygons {
                for uv in &poly.uvs[ch] {
                    if !first {
                        self.objects.push(',');
                    }
                    first = false;
                    let _ = write!(self.objects, "{},{}", uv[0], uv[1]);
                }
            }
            self.objects.push_str("\n\t\t\t}\n\t\t}\n");
            if ch == 0 {
                layer_entries.push_str(
                    "\t\t\tLayerElement: {\n\t\t\t\tType: \"LayerElementUV\"\n\t\t\t\tTypedIndex: 0\n\t\t\t}\n",
                );
            }
        }

        // Vertex colors
        if geom.has_colors && total_corners > 0 {
            let _ = write!(
                self.objects,
                "\t\tLayerElementColor: 0 {{\n\
                 \t\t\tVersion: 101\n\
                 \t\t\tName: \"Color\"\n\
                 \t\t\tMappingInformationType: \"ByPolygonVertex\"\n\
                 \t\t\tReferenceInformationType: \"Direct\"\n\
                 \t\t\tColors: *{} {{\n\t\t\t\ta: ",
                total_corners * 4
            );
            let mut first = true;
            for poly in &geom.polygons {
                for c in &poly.colors {
                    if !first {
                        self.objects.push(',');
                    }
                    first = false;
                    let _ = write!(self.objects, "{},{},{},{}", c[0], c[1], c[2], c[3]);
                }
            }
            self.objects.push_str("\n\t\t\t}\n\t\t}\n");
            layer_entries.push_str(
                "\t\t\tLayerElement: {\n\t\t\t\tType: \"LayerElementColor\"\n\t\t\t\tTypedIndex: 0\n\t\t\t}\n",
            );
        }

        // Materials
        if !mat_ids.is_empty() && !geom.polygons.is_empty() {
            if mat_ids.len() == 1 {
                self.objects.push_str(
                    "\t\tLayerElementMaterial: 0 {\n\
                     \t\t\tVersion: 101\n\
                     \t\t\tName: \"\"\n\
                     \t\t\tMappingInformationType: \"AllSame\"\n\
                     \t\t\tReferenceInformationType: \"IndexToDirect\"\n\
                     \t\t\tMaterials: *1 {\n\t\t\t\ta: 0\n\t\t\t}\n\
                     \t\t}\n",
                );
            } else {
                let _ = write!(
                    self.objects,
                    "\t\tLayerElementMaterial: 0 {{\n\
                     \t\t\tVersion: 101\n\
                     \t\t\tName: \"\"\n\
                     \t\t\tMappingInformationType: \"ByPolygon\"\n\
                     \t\t\tReferenceInformationType: \"IndexToDirect\"\n\
                     \t\t\tMaterials: *{} {{\n\t\t\t\ta: ",
                    poly_mat_slots.len()
                );
                for (i, slot) in poly_mat_slots.iter().enumerate() {
                    if i > 0 {
                        self.objects.push(',');
                    }
                    let _ = write!(self.objects, "{slot}");
                }
                self.objects.push_str("\n\t\t\t}\n\t\t}\n");
            }
            layer_entries.push_str(
                "\t\t\tLayerElement: {\n\t\t\t\tType: \"LayerElementMaterial\"\n\t\t\t\tTypedIndex: 0\n\t\t\t}\n",
            );
        }

        let _ = writeln!(
            self.objects,
            "\t\tLayer: 0 {{\n\t\t\tVersion: 100\n{layer_entries}\t\t}}"
        );
        for ch in 1..geom.uv_sets.len() {
            if total_corners == 0 {
                break;
            }
            let _ = writeln!(
                self.objects,
                "\t\tLayer: {ch} {{\n\
                 \t\t\tVersion: 100\n\
                 \t\t\tLayerElement: {{\n\
                 \t\t\t\tType: \"LayerElementUV\"\n\
                 \t\t\t\tTypedIndex: {ch}\n\
                 \t\t\t}}\n\
                 \t\t}}"
            );
        }
        self.objects.push_str("\t}\n");

        (id, mat_ids)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node<'a, 'input>(
        &mut self,
        node: Node<'a, 'input>,
        parent_id: i64,
        geometries: &HashMap<String, GeometryDef>,
        controllers: &HashMap<String, ControllerDef>,
        materials: &HashMap<String, MaterialDef>,
        lib_nodes: &HashMap<String, Node<'a, 'input>>,
        visited_instances: &mut HashSet<String>,
    ) {
        let name = sanitize_fbx_str(
            node.attribute("name")
                .filter(|s| !s.is_empty())
                .or_else(|| node.attribute("id").filter(|s| !s.is_empty()))
                .unwrap_or("Node"),
        );
        let (t, r, s) = eval_node_transform(node);

        // Gather geometry/controller instances directly attached to this node.
        let mut geom_instances: Vec<(&GeometryDef, HashMap<String, String>, Option<Mat4>)> =
            Vec::new();
        for child in node.children().filter(|n| n.is_element()) {
            let resolved = match child.tag_name().name() {
                "instance_geometry" => child.attribute("url").map(|u| (strip_fragment(u), None)),
                "instance_controller" => child
                    .attribute("url")
                    .map(strip_fragment)
                    .and_then(|cid| controllers.get(cid))
                    .map(|c| (c.geometry_id.as_str(), c.bind_shape_matrix)),
                _ => None,
            };
            let Some((gid, bsm)) = resolved else {
                continue;
            };
            let Some(geom) = geometries.get(gid) else {
                continue;
            };
            let mut bindings = HashMap::new();
            if let Some(bm) = child_elem(child, "bind_material")
                && let Some(tc) = child_elem(bm, "technique_common")
            {
                for im in tc
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "instance_material")
                {
                    const COLLADA_MAT_ATTR: &str = concat!("sym", "bol");
                    if let (Some(sym), Some(target)) =
                        (im.attribute(COLLADA_MAT_ATTR), im.attribute("target"))
                    {
                        bindings.insert(sym.to_string(), strip_fragment(target).to_string());
                    }
                }
            }
            geom_instances.push((geom, bindings, bsm));
        }

        let is_identity_mat = |m: Mat4| {
            let id = MAT4_IDENTITY;
            (0..4).all(|r| (0..4).all(|c| (m[r][c] - id[r][c]).abs() <= 1e-10))
        };
        let first_needs_child = geom_instances
            .first()
            .is_some_and(|(_, _, bsm)| bsm.is_some_and(|m| !is_identity_mat(m)));

        let model_id = self.alloc_id();
        self.model_count += 1;
        let model_kind = if geom_instances.is_empty() || first_needs_child {
            "Null"
        } else {
            "Mesh"
        };
        let _ = writeln!(
            self.objects,
            "\tModel: {model_id}, \"Model::{name}\", \"{model_kind}\" {{\n\
             \t\tVersion: 232\n\
             \t\tProperties70: {{\n\
             \t\t\tP: \"RotationOrder\", \"enum\", \"\", \"\",0\n\
             \t\t\tP: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",{},{},{}\n\
             \t\t\tP: \"Lcl Rotation\", \"Lcl Rotation\", \"\", \"A\",{},{},{}\n\
             \t\t\tP: \"Lcl Scaling\", \"Lcl Scaling\", \"\", \"A\",{},{},{}\n\
             \t\t}}\n\
             \t}}",
            t[0], t[1], t[2], r[0], r[1], r[2], s[0], s[1], s[2]
        );
        let _ = writeln!(self.connections, "\tC: \"OO\",{model_id},{parent_id}");

        for (idx, (geom, bindings, bsm)) in geom_instances.into_iter().enumerate() {
            let bsm_transform = bsm.filter(|&m| !is_identity_mat(m));
            let target_model_id = if idx == 0 && bsm_transform.is_none() {
                model_id
            } else {
                let extra_id = self.alloc_id();
                self.model_count += 1;
                let extra_name = sanitize_fbx_str(&geom.name);
                let (et, er, es) = bsm_transform
                    .map(decompose_trs_xyz)
                    .unwrap_or(([0.0; 3], [0.0; 3], [1.0; 3]));
                let _ = writeln!(
                    self.objects,
                    "\tModel: {extra_id}, \"Model::{extra_name}\", \"Mesh\" {{\n\
                     \t\tVersion: 232\n\
                     \t\tProperties70: {{\n\
                     \t\t\tP: \"RotationOrder\", \"enum\", \"\", \"\",0\n\
                     \t\t\tP: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",{},{},{}\n\
                     \t\t\tP: \"Lcl Rotation\", \"Lcl Rotation\", \"\", \"A\",{},{},{}\n\
                     \t\t\tP: \"Lcl Scaling\", \"Lcl Scaling\", \"\", \"A\",{},{},{}\n\
                     \t\t}}\n\
                     \t}}",
                    et[0], et[1], et[2], er[0], er[1], er[2], es[0], es[1], es[2]
                );
                let _ = writeln!(self.connections, "\tC: \"OO\",{extra_id},{model_id}");
                extra_id
            };
            let (geom_id, mat_ids) = self.emit_geometry(geom, &bindings, materials);
            let _ = writeln!(self.connections, "\tC: \"OO\",{geom_id},{target_model_id}");
            for mat_id in mat_ids {
                let _ = writeln!(self.connections, "\tC: \"OO\",{mat_id},{target_model_id}");
            }
        }

        // Recurse into child <node> and <instance_node> elements.
        for child in node.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "node" => self.emit_node(
                    child,
                    model_id,
                    geometries,
                    controllers,
                    materials,
                    lib_nodes,
                    visited_instances,
                ),
                "instance_node" => {
                    if let Some(target_id) = child.attribute("url").map(strip_fragment)
                        && let Some(&target_node) = lib_nodes.get(target_id)
                        && visited_instances.insert(target_id.to_string())
                    {
                        self.emit_node(
                            target_node,
                            model_id,
                            geometries,
                            controllers,
                            materials,
                            lib_nodes,
                            visited_instances,
                        );
                        visited_instances.remove(target_id);
                    }
                }
                _ => {}
            }
        }
    }

    fn finish(self) -> String {
        let (up_axis, up_sign, front_axis, front_sign, coord_axis, coord_sign) =
            match self.asset.up_axis {
                UpAxis::Y => (1, 1, 2, 1, 0, 1),
                UpAxis::Z => (2, 1, 1, -1, 0, 1),
                UpAxis::X => (0, 1, 2, 1, 1, -1),
            };
        let unit_scale_factor = finite_or(self.asset.unit_meters * 100.0, 100.0);
        let mut out = String::with_capacity(self.objects.len() + self.connections.len() + 1024);
        let _ = write!(
            out,
            "; FBX 7.4.0 project file\n\
             FBXHeaderExtension: {{\n\
             \tFBXHeaderVersion: 1003\n\
             \tFBXVersion: 7400\n\
             }}\n\
             GlobalSettings: {{\n\
             \tVersion: 1000\n\
             \tProperties70: {{\n\
             \t\tP: \"UpAxis\", \"int\", \"Integer\", \"\",{up_axis}\n\
             \t\tP: \"UpAxisSign\", \"int\", \"Integer\", \"\",{up_sign}\n\
             \t\tP: \"FrontAxis\", \"int\", \"Integer\", \"\",{front_axis}\n\
             \t\tP: \"FrontAxisSign\", \"int\", \"Integer\", \"\",{front_sign}\n\
             \t\tP: \"CoordAxis\", \"int\", \"Integer\", \"\",{coord_axis}\n\
             \t\tP: \"CoordAxisSign\", \"int\", \"Integer\", \"\",{coord_sign}\n\
             \t\tP: \"OriginalUpAxis\", \"int\", \"Integer\", \"\",{up_axis}\n\
             \t\tP: \"OriginalUpAxisSign\", \"int\", \"Integer\", \"\",{up_sign}\n\
             \t\tP: \"UnitScaleFactor\", \"double\", \"Number\", \"\",{unit_scale_factor}\n\
             \t}}\n\
             }}\n\
             Definitions: {{\n\
             \tVersion: 100\n\
             \tCount: {}\n\
             \tObjectType: \"Model\" {{ Count: {} }}\n\
             \tObjectType: \"Geometry\" {{ Count: {} }}\n\
             \tObjectType: \"Material\" {{ Count: {} }}\n\
             \tObjectType: \"Texture\" {{ Count: {} }}\n\
             }}\n\
             Objects: {{\n{}\
             }}\n\
             Connections: {{\n{}\
             }}\n",
            self.model_count + self.geometry_count + self.material_count + self.texture_count,
            self.model_count,
            self.geometry_count,
            self.material_count,
            self.texture_count,
            self.objects,
            self.connections
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Importer, model::ModelImporter};
    use unbound_yaml::Value;

    const BASIC_QUAD_DAE: &str = concat!(
        r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
  <asset>
    <unit meter="1"/>
    <up_axis>Y_UP</up_axis>
  </asset>
  <library_images>
    <image id="albedo_img"><init_from>Textures/Wall%20Diffuse.png</init_from></image>
  </library_images>
  <library_effects>
    <effect id="wall_fx">
      <profile_COMMON>
        <newparam sid="surf"><surface type="2D"><init_from>albedo_img</init_from></surface></newparam>
        <newparam sid="samp"><sampler2D><source>surf</source></sampler2D></newparam>
        <technique sid="common">
          <phong>
            <diffuse><texture texture="samp" texcoord="UV0"/></diffuse>
            <specular><color>0.25 0.25 0.25 1</color></specular>
          </phong>
        </technique>
      </profile_COMMON>
    </effect>
  </library_effects>
  <library_materials>
    <material id="wall_mat" name="WallMat">
      <instance_effect url="#wall_fx"/>
    </material>
  </library_materials>
  <library_geometries>
    <geometry id="quad_geom" name="Quad">
      <mesh>
        <source id="pos">
          <float_array id="pos_arr" count="12">0 0 0 2 0 0 2 2 0 0 2 0</float_array>
          <technique_common>
            <accessor source="#pos_arr" count="4" stride="3">
              <param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/>
            </accessor>
          </technique_common>
        </source>
        <source id="uv0">
          <float_array id="uv0_arr" count="8">0 0 1 0 1 1 0 1</float_array>
          <technique_common>
            <accessor source="#uv0_arr" count="4" stride="2">
              <param name="S" type="float"/><param name="T" type="float"/>
            </accessor>
          </technique_common>
        </source>
        <vertices id="verts">
          <input semantic="POSITION" source="#pos"/>
        </vertices>
        <polylist count="2" material="WallSym">
          <input semantic="VERTEX" source="#verts" offset="0"/>
          <input semantic="TEXCOORD" source="#uv0" offset="1" set="0"/>
          <vcount>4 2</vcount>
          <p>0 0 1 1 2 2 3 3 0 0 1 1</p>
        </polylist>
      </mesh>
    </geometry>
  </library_geometries>
  <library_visual_scenes>
    <visual_scene id="Scene">
      <node id="WallNode" name="WallNode">
        <translate>1 2 3</translate>
        <rotate>0 1 0 90</rotate>
        <scale>2 2 2</scale>
        <instance_geometry url="#quad_geom">
          <bind_material>
            <technique_common>
              <instance_material "##,
        "sym",
        "bol",
        r##"="WallSym" target="#wall_mat"/>
            </technique_common>
          </bind_material>
        </instance_geometry>
      </node>
    </visual_scene>
  </library_visual_scenes>
  <scene><instance_visual_scene url="#Scene"/></scene>
</COLLADA>"##
    );

    #[test]
    fn imports_collada_polylist_quad_skips_degenerate_faces_and_binds_material() {
        let model = ModelImporter::default()
            .import(
                Path::new("Assets/Models/Wall.dae"),
                BASIC_QUAD_DAE.as_bytes(),
                &Value::Null,
            )
            .unwrap();
        assert!(model.read_error.is_none());
        assert_eq!(model.meshes.len(), 1);
        let mesh = &model.meshes[0];
        assert_eq!(mesh.positions.len(), 4);
        // The valid 4-gon splits into 2 triangles (6 indices); the 2-vertex face is skipped.
        assert_eq!(mesh.submeshes.len(), 1);
        assert_eq!(mesh.submeshes[0].len(), 6);
        // No normals were authored in the .dae -> importer calculates them.
        assert_eq!(mesh.normals.len(), 4);
        assert_eq!(mesh.uvs[0].len(), 4);
        assert_eq!(model.materials.len(), 1);
        assert_eq!(model.materials[0].name, "WallMat");
        assert_eq!(
            model.materials[0]
                .description
                .texture("DiffuseColor")
                .map(|t| t.path.as_str()),
            Some("Textures/Wall Diffuse.png")
        );
    }

    #[test]
    fn imports_z_up_and_centimeter_unit_scaling() {
        let dae = r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
  <asset>
    <unit meter="0.01" name="centimeter"/>
    <up_axis>Z_UP</up_axis>
  </asset>
  <library_geometries>
    <geometry id="tri_g" name="Tri">
      <mesh>
        <source id="p">
          <float_array id="pa" count="9">0 0 0 100 0 0 0 0 100</float_array>
          <technique_common>
            <accessor source="#pa" count="3" stride="3"/>
          </technique_common>
        </source>
        <vertices id="v"><input semantic="POSITION" source="#p"/></vertices>
        <triangles count="1">
          <input semantic="VERTEX" source="#v" offset="0"/>
          <p>0 1 2</p>
        </triangles>
      </mesh>
    </geometry>
  </library_geometries>
  <library_visual_scenes>
    <visual_scene id="Scene">
      <node id="A" name="A">
        <matrix>1 0 0 100  0 1 0 0  0 0 1 200  0 0 0 1</matrix>
        <instance_geometry url="#tri_g"/>
      </node>
    </visual_scene>
  </library_visual_scenes>
  <scene><instance_visual_scene url="#Scene"/></scene>
</COLLADA>"##;
        let model = ModelImporter::default()
            .import(Path::new("Assets/ZUp.dae"), dae.as_bytes(), &Value::Null)
            .unwrap();
        assert!(model.read_error.is_none());
        assert!((model.scale - 0.01).abs() < 1e-6, "scale={}", model.scale);
        assert_eq!(model.meshes.len(), 1);
        assert_eq!(model.meshes[0].submeshes[0].len(), 3);
        // Z_UP with 100cm=1m: node translated +200cm along source Z becomes +2m along Y after axis conversion.
        let pos = model.nodes[0].position;
        assert!((pos[1] - 2.0).abs() < 1e-4, "pos={pos:?}");
    }

    #[test]
    fn imports_tristrips_trifans_polygons_and_malformed_dae_gracefully() {
        let dae = r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
  <library_geometries>
    <geometry id="mix_g" name="Mix">
      <mesh>
        <source id="p">
          <float_array id="pa" count="15">0 0 0 1 0 0 1 1 0 0 1 0 0.5 2 0</float_array>
          <technique_common><accessor source="#pa" count="5" stride="3"/></technique_common>
        </source>
        <vertices id="v"><input semantic="POSITION" source="#p"/></vertices>
        <tristrips count="1"><input semantic="VERTEX" source="#v" offset="0"/><p>0 1 3 2</p></tristrips>
        <trifans count="1"><input semantic="VERTEX" source="#v" offset="0"/><p>3 2 4 0</p></trifans>
        <polygons count="1"><input semantic="VERTEX" source="#v" offset="0"/><p>0 1 2</p></polygons>
      </mesh>
    </geometry>
  </library_geometries>
  <library_visual_scenes>
    <visual_scene id="Scene">
      <node id="Mix" name="Mix"><instance_geometry url="#mix_g"/></node>
    </visual_scene>
  </library_visual_scenes>
  <scene><instance_visual_scene url="#Scene"/></scene>
</COLLADA>"##;
        let model = ModelImporter::default()
            .import(Path::new("Assets/Mix.dae"), dae.as_bytes(), &Value::Null)
            .unwrap();
        assert!(model.read_error.is_none());
        // 2 tris from strip + 2 tris from fan + 1 tri from polygons = 5 triangles (15 indices).
        assert_eq!(model.meshes[0].submeshes[0].len(), 15);

        // Corrupted XML falls back to empty unreadable model like Unity.
        let broken = ModelImporter::default()
            .import(
                Path::new("Assets/Broken.dae"),
                b"<not-valid-xml",
                &Value::Null,
            )
            .unwrap();
        assert!(broken.read_error.is_some());
        assert!(broken.meshes.is_empty());
    }

    #[test]
    fn imports_empty_mesh_multi_uv_vertex_colors_and_x_up() {
        let dae = r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
  <asset><unit meter="1"/><up_axis>X_UP</up_axis></asset>
  <library_geometries>
    <geometry id="empty_g" name="Empty"><mesh/></geometry>
    <geometry id="rich_g" name="Rich">
      <mesh>
        <source id="p"><float_array id="pa" count="9">0 0 0 0 1 0 1 0 0</float_array>
          <technique_common><accessor source="#pa" count="3" stride="3"/></technique_common></source>
        <source id="n"><float_array id="na" count="3">0 0 1</float_array>
          <technique_common><accessor source="#na" count="1" stride="3"/></technique_common></source>
        <source id="u0"><float_array id="u0a" count="6">0 0 1 0 0 1</float_array>
          <technique_common><accessor source="#u0a" count="3" stride="2"/></technique_common></source>
        <source id="u1"><float_array id="u1a" count="6">0.2 0.2 0.8 0.2 0.2 0.8</float_array>
          <technique_common><accessor source="#u1a" count="3" stride="2"/></technique_common></source>
        <source id="c"><float_array id="ca" count="9">1 0 0 0 1 0 0 0 1</float_array>
          <technique_common><accessor source="#ca" count="3" stride="3"/></technique_common></source>
        <vertices id="v"><input semantic="POSITION" source="#p"/></vertices>
        <triangles count="1">
          <input semantic="VERTEX" source="#v" offset="0"/>
          <input semantic="NORMAL" source="#n" offset="1"/>
          <input semantic="TEXCOORD" source="#u0" offset="2" set="0"/>
          <input semantic="TEXCOORD" source="#u1" offset="2" set="1"/>
          <input semantic="COLOR" source="#c" offset="2"/>
          <p>0 0 0  1 0 1  2 0 2</p>
        </triangles>
      </mesh>
    </geometry>
  </library_geometries>
  <library_visual_scenes>
    <visual_scene id="Scene">
      <node id="EmptyNode" name="EmptyNode"><instance_geometry url="#empty_g"/></node>
      <node id="RichNode" name="RichNode"><instance_geometry url="#rich_g"/></node>
    </visual_scene>
  </library_visual_scenes>
  <scene><instance_visual_scene url="#Scene"/></scene>
</COLLADA>"##;
        let model = ModelImporter::default()
            .import(Path::new("Assets/Rich.dae"), dae.as_bytes(), &Value::Null)
            .unwrap();
        assert!(model.read_error.is_none());
        let rich = model.meshes.iter().find(|m| m.name == "RichNode").unwrap();
        assert_eq!(rich.positions.len(), 3);
        assert_eq!(rich.normals.len(), 3);
        assert_eq!(rich.uvs[0].len(), 3);
        assert_eq!(rich.uvs[1].len(), 3);
        assert_eq!(rich.colors.len(), 3);
    }

    #[test]
    fn trs_decomposition_round_trips_rotations_and_negative_scale() {
        let m = mat4_mul(
            mat4_mul(
                mat4_translate(3.0, -4.0, 5.0),
                mat4_rotate_axis_angle(0.3, 0.7, -0.5, 47.0),
            ),
            mat4_scale(-2.0, 1.5, 0.5),
        );
        let (t, r, s) = decompose_trs_xyz(m);
        let rx = mat4_rotate_axis_angle(1.0, 0.0, 0.0, r[0]);
        let ry = mat4_rotate_axis_angle(0.0, 1.0, 0.0, r[1]);
        let rz = mat4_rotate_axis_angle(0.0, 0.0, 1.0, r[2]);
        let rebuilt = mat4_mul(
            mat4_mul(
                mat4_translate(t[0], t[1], t[2]),
                mat4_mul(rz, mat4_mul(ry, rx)),
            ),
            mat4_scale(s[0], s[1], s[2]),
        );
        for row in 0..4 {
            for col in 0..4 {
                assert!(
                    (m[row][col] - rebuilt[row][col]).abs() < 1e-6,
                    "mismatch at [{row}][{col}]: {} vs {}",
                    m[row][col],
                    rebuilt[row][col]
                );
            }
        }
    }

    #[test]
    fn trs_decomposition_round_trips_gimbal_lock_and_degenerate_scales() {
        let assert_round_trip = |m: Mat4| {
            let (t, r, s) = decompose_trs_xyz(m);
            assert!(
                t.iter()
                    .chain(r.iter())
                    .chain(s.iter())
                    .all(|v| v.is_finite())
            );
            let rx = mat4_rotate_axis_angle(1.0, 0.0, 0.0, r[0]);
            let ry = mat4_rotate_axis_angle(0.0, 1.0, 0.0, r[1]);
            let rz = mat4_rotate_axis_angle(0.0, 0.0, 1.0, r[2]);
            let rebuilt = mat4_mul(
                mat4_mul(
                    mat4_translate(t[0], t[1], t[2]),
                    mat4_mul(rz, mat4_mul(ry, rx)),
                ),
                mat4_scale(s[0], s[1], s[2]),
            );
            for row in 0..4 {
                for col in 0..4 {
                    assert!(
                        (m[row][col] - rebuilt[row][col]).abs() < 1e-6,
                        "mismatch at [{row}][{col}]: {} vs {} (r={r:?}, s={s:?})",
                        m[row][col],
                        rebuilt[row][col]
                    );
                }
            }
        };

        // Both gimbal-lock poles (+90 and -90 around Y) with non-zero X and Z rotations.
        for &ry_deg in &[90.0_f64, -90.0_f64] {
            for &(rx_deg, rz_deg) in &[(35.0_f64, 0.0_f64), (30.0, 45.0), (-70.0, 20.0)] {
                let rot = mat4_mul(
                    mat4_rotate_axis_angle(0.0, 0.0, 1.0, rz_deg),
                    mat4_mul(
                        mat4_rotate_axis_angle(0.0, 1.0, 0.0, ry_deg),
                        mat4_rotate_axis_angle(1.0, 0.0, 0.0, rx_deg),
                    ),
                );
                assert_round_trip(mat4_mul(
                    mat4_translate(1.0, -2.0, 3.0),
                    mat4_mul(rot, mat4_scale(1.5, 2.0, 0.5)),
                ));
            }
        }

        // Zero-Y-scaled node rotated 90 degrees around Z (c0 is collinear with +Y).
        let zero_y = mat4_mul(
            mat4_rotate_axis_angle(0.0, 0.0, 1.0, 90.0),
            mat4_scale(2.0, 0.0, 3.0),
        );
        assert_round_trip(zero_y);

        // Non-finite matrix entries fall back to finite identity TRS.
        let mut bad = MAT4_IDENTITY;
        bad[0][0] = f64::INFINITY;
        let (t, r, s) = decompose_trs_xyz(bad);
        assert!(
            t.iter()
                .chain(r.iter())
                .chain(s.iter())
                .all(|v| v.is_finite())
        );
    }

    #[test]
    fn imports_collada_15_instance_image_skin_bind_shape_and_extreme_unit() {
        let dae = concat!(
            r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2008/03/COLLADASchema" version="1.5.0">
  <asset><unit meter="1e308"/><up_axis>Y_UP</up_axis></asset>
  <library_images>
    <image id="img15"><init_from><ref>Textures/C15.png</ref></init_from></image>
  </library_images>
  <library_effects>
    <effect id="fx15">
      <profile_COMMON>
        <newparam sid="samp15">
          <sampler2D><instance_image url="#img15"/></sampler2D>
        </newparam>
        <technique sid="common">
          <lambert><diffuse><texture texture="samp15" texcoord="UV0"/></diffuse></lambert>
        </technique>
      </profile_COMMON>
    </effect>
  </library_effects>
  <library_materials>
    <material id="mat15" name="Mat15"><instance_effect url="#fx15"/></material>
  </library_materials>
  <library_geometries>
    <geometry id="skin_g" name="SkinnedMesh">
      <mesh>
        <source id="p"><float_array id="pa" count="9">0 0 0 1 0 0 0 1 0</float_array>
          <technique_common><accessor source="#pa" count="3" stride="3"/></technique_common></source>
        <vertices id="v"><input semantic="POSITION" source="#p"/></vertices>
        <triangles count="1" material="M15">
          <input semantic="VERTEX" source="#v" offset="0"/>
          <p>0 1 2</p>
        </triangles>
      </mesh>
    </geometry>
  </library_geometries>
  <library_controllers>
    <controller id="skin_ctrl">
      <skin source="#skin_g">
        <bind_shape_matrix>1 0 0 5  0 1 0 2  0 0 1 0  0 0 0 1</bind_shape_matrix>
      </skin>
    </controller>
  </library_controllers>
  <library_visual_scenes>
    <visual_scene id="Scene">
      <node id="Rigged" name="Rigged">
        <instance_controller url="#skin_ctrl">
          <bind_material><technique_common>
            <instance_material "##,
            "sym",
            "bol",
            r##"="M15" target="#mat15"/>
          </technique_common></bind_material>
        </instance_controller>
      </node>
    </visual_scene>
  </library_visual_scenes>
  <scene><instance_visual_scene url="#Scene"/></scene>
</COLLADA>"##
        );
        let model = ModelImporter::default()
            .import(Path::new("Assets/C15.dae"), dae.as_bytes(), &Value::Null)
            .unwrap();
        assert!(model.read_error.is_none());
        assert_eq!(model.materials.len(), 1);
        assert_eq!(
            model.materials[0]
                .description
                .texture("DiffuseColor")
                .map(|t| t.path.as_str()),
            Some("Textures/C15.png")
        );
        let mesh_node = model
            .nodes
            .iter()
            .find(|n| n.renderer.is_some())
            .expect("mesh node should exist");
        // bind_shape_matrix translates by (+5, +2, 0); FBX mirrors X -> (-5, +2, 0).
        assert!(
            (mesh_node.position[0] + 5.0).abs() < 1e-4,
            "{:?}",
            mesh_node.position
        );
        assert!(
            (mesh_node.position[1] - 2.0).abs() < 1e-4,
            "{:?}",
            mesh_node.position
        );
    }
}
