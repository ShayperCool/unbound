//! The sampler a graphics program samples a texture through, by device.
//!
//! On the OpenGL Core device (`SystemInfo.graphicsDeviceType`) the state is the texture's
//! (`GraphicsDevice::samples_through_texture_state`): the Unity 6000.0 Manual (Using sampler
//! states) says "Inline samplers don't work if you target the OpenGL ES or OpenGL Core graphics
//! APIs", and the Editor there samples a texture through its own sampler state whatever sampler
//! the program names, an inline one (tests/projects/urp: `upscale_point` equals
//! `upscale_linear`; `inline_sampler`) or another texture's
//! (`_Detail.Sample(sampler_MainTex, uv)`), in either stage, and with comparisons too
//! (tests/projects/samplerstates). On the other devices a program samples through the sampler
//! it names, as the Vulkan Editor does (tests/projects/samplerstates, `--device vulkan`): an
//! inline state is that state, another texture's sampler that texture's state.
//!
//! Compute kernels retain predefined sampler states (tests/projects/renderapi computeSamplers).
//!
//! [`own_samplers`] is the OpenGL Core rule: it rewrites a graphics program's SPIR-V so that
//! every sample of a texture through an inline sampler (`sampler_PointClamp`,
//! `s_linear_clamp_sampler`: a sampler named like no texture's, whose name spells a state) or
//! through another texture's uses the texture's own sampler (`sampler<texture>`, declared when
//! the program does not). glslang passes textures and samplers to functions resolved, so every
//! sample names its texture and sampler variables. A sample whose texture is not a variable
//! keeps its sampler (an inline state is then what the sampler binds).
//!
//! A texture has an own sampler of each kind, both named `sampler<texture>`: the one its
//! comparisons go through and the one its other samples do (a sampler variable is one kind or
//! the other, by what samples through it; glslang likewise declares a texture sampled both
//! ways as two variables of one name). A comparison goes through the texture's own comparing
//! one whatever comparison sampler it names (samplerstates CmpTwo.map, CmpOther.mapLinear).

use crate::InlineSampler;
use crate::spirv::{self, decoration, op, storage_class};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// `OpTypeImage`'s Depth operand of a depth image.
const IMAGE_DEPTH: u32 = 1;

/// The texture whose own sampler a sampler named `name` is (`sampler_MainTex` is `_MainTex`'s),
/// as the renderer pairs them.
fn sampler_texture(name: &str) -> Option<&str> {
    name.strip_prefix("sampler").filter(|t| !t.is_empty())
}

/// Whether a sampler named `name` is an inline state: named like no texture of `textures`, its
/// name spelling a filter and a wrap mode. Comparison states (`..._Compare`) are left alone.
fn inline_state(name: &str, textures: &HashSet<&str>) -> bool {
    sampler_texture(name).is_none_or(|t| !textures.contains(t))
        && InlineSampler::from_name(name).is_some()
        && !name.to_ascii_lowercase().contains("compare")
}

/// What the rewrites read of a module: its texture and sampler variables and its samples.
struct Sampling<'a> {
    words: &'a [u32],
    list: Vec<(usize, usize)>,
    names: HashMap<u32, String>,
    /// Texture variables: id → (pointer type, name, instruction index).
    textures: HashMap<u32, (u32, String, usize)>,
    /// The texture variables of depth images (sampled with comparisons): glslang declares a
    /// texture sampled both ways as two variables of one name, one of each kind.
    depth: HashSet<u32>,
    /// The texture variables of integer texels.
    integer: HashSet<u32>,
    /// Sampler variables: id → (pointer type, instruction index).
    samplers: BTreeMap<u32, (u32, usize)>,
    /// The values loaded or copied (and what function-local variables hold).
    loads: HashMap<u32, u32>,
    stores: HashMap<u32, u32>,
    /// The type of each loaded or copied value.
    value_types: HashMap<u32, u32>,
    /// The sampled images sampled with a depth reference.
    depth_samples: HashSet<u32>,
    /// The `OpSampledImage` instructions.
    samples: Vec<usize>,
}

impl<'a> Sampling<'a> {
    fn scan(words: &'a [u32]) -> Result<Self> {
        let list = spirv::instructions(words)?;
        let mut s = Sampling {
            words,
            list,
            names: HashMap::new(),
            textures: HashMap::new(),
            depth: HashSet::new(),
            integer: HashSet::new(),
            samplers: BTreeMap::new(),
            loads: HashMap::new(),
            stores: HashMap::new(),
            value_types: HashMap::new(),
            depth_samples: HashSet::new(),
            samples: Vec::new(),
        };
        let mut int_types = HashSet::new();
        // Image types: id → (of integer texels, a depth image).
        let mut image_types: HashMap<u32, (bool, bool)> = HashMap::new();
        let mut sampler_types = HashSet::new();
        let mut pointers: HashMap<u32, u32> = HashMap::new();
        let mut in_function = false;
        for k in 0..s.list.len() {
            let w = s.inst(k);
            match s.op(k) {
                op::NAME if w.len() >= 3 => {
                    s.names.insert(w[1], spirv::decode_string(&w[2..]));
                }
                op::TYPE_INT => {
                    int_types.insert(w[1]);
                }
                op::TYPE_IMAGE if w.len() >= 3 => {
                    let depth = w.get(4) == Some(&IMAGE_DEPTH);
                    image_types.insert(w[1], (int_types.contains(&w[2]), depth));
                }
                op::TYPE_SAMPLER => {
                    sampler_types.insert(w[1]);
                }
                op::TYPE_POINTER if w.len() >= 4 && w[2] == storage_class::UNIFORM_CONSTANT => {
                    pointers.insert(w[1], w[3]);
                }
                op::FUNCTION => in_function = true,
                op::FUNCTION_END => in_function = false,
                op::VARIABLE
                    if !in_function && w.len() >= 4 && w[3] == storage_class::UNIFORM_CONSTANT =>
                {
                    let Some(pointee) = pointers.get(&w[1]) else {
                        continue;
                    };
                    if let Some(&(integer, depth)) = image_types.get(pointee) {
                        let name = s.names.get(&w[2]).cloned().unwrap_or_default();
                        s.textures.insert(w[2], (w[1], name, k));
                        if integer {
                            s.integer.insert(w[2]);
                        }
                        if depth {
                            s.depth.insert(w[2]);
                        }
                    } else if sampler_types.contains(pointee) {
                        s.samplers.insert(w[2], (w[1], k));
                    }
                }
                op::LOAD | op::COPY_OBJECT if w.len() >= 4 => {
                    s.loads.insert(w[2], w[3]);
                    s.value_types.insert(w[2], w[1]);
                }
                op::STORE if w.len() >= 3 => {
                    s.stores.insert(w[1], w[2]);
                }
                op::SAMPLED_IMAGE if w.len() >= 5 => s.samples.push(k),
                o if op::DEPTH_REFERENCE_SAMPLING.contains(&o) && w.len() >= 4 => {
                    s.depth_samples.insert(w[3]);
                }
                _ => {}
            }
        }
        Ok(s)
    }

    fn inst(&self, k: usize) -> &'a [u32] {
        &self.words[self.list[k].0..self.list[k].0 + self.list[k].1]
    }

    fn op(&self, k: usize) -> u32 {
        spirv::opcode(self.inst(k)[0])
    }

    /// The texture or sampler variable a value comes from (glslang passes textures and samplers
    /// to functions resolved: every sample names its globals).
    fn origin(&self, mut id: u32) -> Option<u32> {
        for _ in 0..64 {
            if self.textures.contains_key(&id) || self.samplers.contains_key(&id) {
                return Some(id);
            }
            id = *self.loads.get(&id).or_else(|| self.stores.get(&id))?;
        }
        None
    }

    /// Every sample of a named texture variable through a named sampler variable: the
    /// instruction, the texture and the sampler.
    fn pairs(&self) -> Vec<(usize, u32, u32)> {
        self.samples
            .iter()
            .filter_map(|&k| {
                let w = self.inst(k);
                let (t, s) = (self.origin(w[3])?, self.origin(w[4])?);
                (self
                    .textures
                    .get(&t)
                    .is_some_and(|(_, name, _)| !name.is_empty())
                    && self.samplers.contains_key(&s)
                    && self.names.contains_key(&s))
                .then_some((k, t, s))
            })
            .collect()
    }

    /// A texture variable as [`Texture`].
    fn texture(&self, id: u32) -> Texture {
        (self.textures[&id].1.clone(), self.depth.contains(&id))
    }

    /// The binding after the program's last.
    fn next_binding(&self) -> u32 {
        (0..self.list.len())
            .map(|k| self.inst(k))
            .filter(|i| {
                spirv::opcode(i[0]) == op::DECORATE && i.len() >= 4 && i[2] == decoration::BINDING
            })
            .map(|i| i[3] + 1)
            .max()
            .unwrap_or(0)
    }
}

/// The SPIR-V with every sample of a texture through the texture's own sampler of its kind,
/// whatever sampler it names (see the module).
pub(crate) fn own_samplers(words: &[u32]) -> Result<Vec<u32>> {
    let scan = Sampling::scan(words)?;
    let list = &scan.list;
    let inst = |k: usize| scan.inst(k);
    let op = |k: usize| scan.op(k);
    let names = &scan.names;
    let samplers = &scan.samplers;
    let value_types = &scan.value_types;
    let depth_samples = &scan.depth_samples;
    // Integer textures are read unfiltered (the renderer binds them a point sampler): their
    // samples keep the sampler they name.
    let textures: HashMap<u32, String> = scan
        .textures
        .iter()
        .filter(|(id, _)| !scan.integer.contains(id))
        .map(|(id, (_, name, _))| (*id, name.clone()))
        .collect();
    let texture_names: HashSet<&str> = textures.values().map(String::as_str).collect();
    let inline: HashSet<u32> = samplers
        .keys()
        .copied()
        .filter(|id| {
            names
                .get(id)
                .is_some_and(|n| inline_state(n, &texture_names))
        })
        .collect();
    let origin = |id: u32| scan.origin(id);
    // A sampler of another texture than the one it samples (its own is the one of the
    // texture's property, as the renderer pairs them).
    let foreign = |t: u32, s: u32| {
        let property = crate::fit::texture_property(&textures[&t], false);
        names
            .get(&s)
            .is_some_and(|sampler| crate::fit::texture_property(sampler, true) != property)
    };
    // The samplers that compare (their samples have a depth reference).
    let comparing: HashSet<u32> = scan
        .samples
        .iter()
        .filter(|&&k| depth_samples.contains(&inst(k)[2]))
        .filter_map(|&k| origin(inst(k)[4]))
        .collect();
    // A texture's own sampler of a kind, when the program declares it.
    let own_of = |t: u32, compares: bool| {
        let own = format!("sampler{}", textures[&t]);
        samplers
            .keys()
            .copied()
            .find(|id| names.get(id) == Some(&own) && comparing.contains(id) == compares)
    };
    // Each sample that goes through its texture's own sampler instead of the one it names: an
    // inline sampler, another texture's, and for a comparison any other.
    let mut replaced = HashSet::new();
    let rewrite_samples: Vec<(usize, (u32, bool))> = scan
        .samples
        .iter()
        .filter_map(|&k| {
            let w = inst(k);
            let (t, s) = (origin(w[3])?, origin(w[4])?);
            if !textures.contains_key(&t) || !samplers.contains_key(&s) {
                return None;
            }
            let compares = depth_samples.contains(&w[2]);
            let rewrite = (compares || inline.contains(&s) || foreign(t, s))
                && own_of(t, compares) != Some(s);
            if rewrite {
                replaced.insert(s);
            }
            rewrite.then_some((k, (t, compares)))
        })
        .collect();
    if rewrite_samples.is_empty() {
        return Ok(words.to_vec());
    }

    // The textures' own samplers, declared after a replaced one where the program has none.
    let mut bound = words[3];
    let &(pointer_type, declared_at) = samplers
        .iter()
        .find(|(id, _)| replaced.contains(id))
        .map(|(_, v)| v)
        .expect("a replaced sampler");
    // New variables are bound after the program's (the renderer rebinds them by name).
    let mut next_binding = scan.next_binding();
    let mut own: HashMap<(u32, bool), u32> = HashMap::new();
    let mut declarations: Vec<(u32, String)> = Vec::new();
    for &(_, (t, compares)) in &rewrite_samples {
        if own.contains_key(&(t, compares)) {
            continue;
        }
        let id = own_of(t, compares).unwrap_or_else(|| {
            let id = bound;
            bound += 1;
            declarations.push((id, format!("sampler{}", textures[&t])));
            id
        });
        own.insert((t, compares), id);
    }

    let mut out =
        spirv::ModuleBuilder::from_header(words, 8 * (declarations.len() + rewrite_samples.len()))?;
    out.set_bound(bound);
    let samples_at: HashMap<usize, (u32, bool)> = rewrite_samples.into_iter().collect();
    let (mut named, mut decorated) = (false, false);
    for k in 0..list.len() {
        let w = inst(k);
        if op(k) == op::NAME && !named {
            named = true;
            for (id, name) in &declarations {
                out.push_name(*id, name);
            }
        }
        if !decorated
            && (op(k) == op::DECORATE
                || (op::TYPE_VOID..=op::TYPE_FORWARD_POINTER).contains(&op(k)))
        {
            decorated = true;
            for (id, _) in &declarations {
                out.push_decorate(*id, decoration::DESCRIPTOR_SET, &[0]);
                out.push_decorate(*id, decoration::BINDING, &[next_binding]);
                next_binding += 1;
            }
        }
        if let Some(sample) = samples_at.get(&k)
            && let Some(&sampler_type) = value_types.get(&w[4])
        {
            // A load of the texture's own sampler, sampled with instead.
            let loaded = out.fresh_id();
            out.push_op(op::LOAD, &[sampler_type, loaded, own[sample]]);
            out.push_patched(w, 4, loaded);
            continue;
        }
        out.push_raw(w);
        if k == declared_at {
            for (id, _) in &declarations {
                out.push_op(
                    op::VARIABLE,
                    &[pointer_type, *id, storage_class::UNIFORM_CONSTANT],
                );
            }
        }
    }
    Ok(out.finish())
}

/// A texture as a program declares it: its name, and whether the variable is the depth image
/// of the name (a texture sampled with and without comparisons is a variable of each kind).
pub(crate) type Texture = (String, bool);

/// The texture and the sampler variable (its name) of every sample of a module.
pub(crate) fn sampled_pairs(words: &[u32]) -> Result<BTreeSet<(Texture, String)>> {
    let scan = Sampling::scan(words)?;
    Ok(scan
        .pairs()
        .into_iter()
        .map(|(_, t, s)| (scan.texture(t), scan.names[&s].clone()))
        .collect())
}

/// For each texture a program samples through several samplers (`pairs`: every stage's), the
/// sampler its own variable stays with: the texture's own sampler (`sampler<texture>`) when
/// the program samples through it, else the first by name. One rule for the whole program, so
/// that its stages agree.
pub(crate) fn primary_samplers(pairs: &BTreeSet<(Texture, String)>) -> HashMap<Texture, String> {
    let mut through: BTreeMap<&Texture, Vec<&str>> = BTreeMap::new();
    for (texture, sampler) in pairs {
        through.entry(texture).or_default().push(sampler);
    }
    through
        .into_iter()
        .filter(|(_, samplers)| samplers.len() > 1)
        .map(|(texture, samplers)| {
            let own = samplers
                .iter()
                .find(|s| sampler_texture(s) == Some(texture.0.as_str()))
                .unwrap_or(&samplers[0]);
            (texture.clone(), own.to_string())
        })
        .collect()
}

/// The texture a texture variable named `name` shows: a further variable of a texture, for
/// another sampler, is named `<texture>@<sampler>` ([`one_sampler_per_texture`]).
pub(crate) fn variable_texture(name: &str) -> &str {
    name.split_once(FURTHER)
        .map_or(name, |(texture, _)| texture)
}

/// Between a texture's name and a sampler's in the name of a further variable of the texture.
const FURTHER: char = '@';

/// The SPIR-V with one texture variable for each sampler a texture is sampled through: the
/// texture's own variable for its primary sampler ([`primary_samplers`], of the whole
/// program), a further variable of the same type named `<texture>@<sampler>` for each other
/// one (bound after the program's; the renderer binds it the texture). OpenGL samples through
/// combined texture-and-sampler units, so a texture sampled through two sampler states is two
/// units of one texture: the OpenGL Core Editor's kernels do sample one texture through
/// several states (tests/projects/renderapi computeSamplers), and wgpu's OpenGL backend takes
/// one sampler for each texture variable. Programs that sample each texture through one
/// sampler are unchanged.
pub(crate) fn one_sampler_per_texture(
    words: &[u32],
    primary: &HashMap<Texture, String>,
) -> Result<Vec<u32>> {
    if primary.is_empty() {
        return Ok(words.to_vec());
    }
    let scan = Sampling::scan(words)?;
    let mut bound = words[3];
    // A variable for each further sampler of a texture: (texture, sampler name) → id.
    let mut further: BTreeMap<(u32, &str), u32> = BTreeMap::new();
    let mut samples_at: HashMap<usize, u32> = HashMap::new();
    for (k, t, s) in scan.pairs() {
        let sampler = scan.names[&s].as_str();
        if primary
            .get(&scan.texture(t))
            .is_none_or(|own| own == sampler)
        {
            continue;
        }
        let variable = *further.entry((t, sampler)).or_insert_with(|| {
            bound += 1;
            bound - 1
        });
        samples_at.insert(k, variable);
    }
    if further.is_empty() {
        return Ok(words.to_vec());
    }
    let mut next_binding = scan.next_binding();

    let mut out =
        spirv::ModuleBuilder::from_header(words, 16 * further.len() + 4 * samples_at.len())?;
    out.set_bound(bound);
    let (mut named, mut decorated) = (false, false);
    for k in 0..scan.list.len() {
        let w = scan.inst(k);
        if scan.op(k) == op::NAME && !named {
            named = true;
            for (&(t, sampler), &id) in &further {
                let name = format!("{}{FURTHER}{sampler}", scan.textures[&t].1);
                out.push_name(id, &name);
            }
        }
        if !decorated
            && (scan.op(k) == op::DECORATE
                || (op::TYPE_VOID..=op::TYPE_FORWARD_POINTER).contains(&scan.op(k)))
        {
            decorated = true;
            for &id in further.values() {
                out.push_decorate(id, decoration::DESCRIPTOR_SET, &[0]);
                out.push_decorate(id, decoration::BINDING, &[next_binding]);
                next_binding += 1;
            }
        }
        if let Some(&variable) = samples_at.get(&k)
            && let Some(&image_type) = scan.value_types.get(&w[3])
        {
            // A load of the texture's variable for this sampler, sampled instead.
            let loaded = out.fresh_id();
            out.push_op(op::LOAD, &[image_type, loaded, variable]);
            out.push_patched(w, 3, loaded);
            continue;
        }
        out.push_raw(w);
        // Each further variable is declared after its texture's own (of its pointer type).
        for (&(t, _), &id) in &further {
            let (pointer_type, _, declared_at) = scan.textures[&t];
            if k == declared_at {
                out.push_op(
                    op::VARIABLE,
                    &[pointer_type, id, storage_class::UNIFORM_CONSTANT],
                );
            }
        }
    }
    Ok(out.finish())
}

/// Integer-coordinate fetches use a non-comparing alias of a compared texture's property.
pub(crate) fn separate_depth_fetches(words: &[u32]) -> Result<Vec<u32>> {
    const IMAGE_OPERAND_LOD: u32 = 2;
    let scan = Sampling::scan(words)?;
    let zero_constants: HashSet<_> = (0..scan.list.len())
        .filter_map(|k| {
            let w = scan.inst(k);
            (scan.op(k) == op::CONSTANT && w.len() == 4 && w[3] == 0).then(|| w[2])
        })
        .collect();
    let mut fetches = BTreeMap::new();
    let mut variables = BTreeSet::new();
    for k in 0..scan.list.len() {
        let w = scan.inst(k);
        if scan.op(k) == op::IMAGE_FETCH
            && w.len() >= 4
            && let Some(variable) = scan.origin(w[3])
            && scan.depth.contains(&variable)
        {
            // The renderer's raw depth copy has one mip. Broader fetches retain the
            // previous explicit refusal until their resource views are supported.
            if w.get(5) != Some(&IMAGE_OPERAND_LOD)
                || !w.get(6).is_some_and(|lod| zero_constants.contains(lod))
            {
                bail!("OpenGL compared texture Load supports only constant mip zero");
            }
            fetches.insert(k, variable);
            variables.insert(variable);
        }
    }
    if fetches.is_empty() {
        return Ok(words.to_vec());
    }
    let mut bound = words[spirv::BOUND_WORD];
    let mut id = || {
        let next = bound;
        bound += 1;
        next
    };
    let mut raw_types = BTreeMap::new();
    let mut aliases = BTreeMap::new();
    let mut types_after: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for &variable in &variables {
        let (pointer, name, _) = &scan.textures[&variable];
        if name.is_empty() {
            bail!("a compared texture Load needs a named resource");
        }
        let (raw_image, raw_pointer) = match raw_types.get(pointer) {
            Some(types) => *types,
            None => {
                let p = (0..scan.list.len())
                    .find(|&k| scan.op(k) == op::TYPE_POINTER && scan.inst(k)[1] == *pointer)
                    .ok_or_else(|| {
                        anyhow::anyhow!("a compared texture Load has no pointer type")
                    })?;
                let image_type = scan.inst(p)[3];
                let t = (0..scan.list.len())
                    .find(|&k| scan.op(k) == op::TYPE_IMAGE && scan.inst(k)[1] == image_type)
                    .ok_or_else(|| anyhow::anyhow!("a compared texture Load has no image type"))?;
                let source_image = scan.inst(t);
                if source_image.get(3) != Some(&spirv::dim::DIM_2D)
                    || source_image.get(5) != Some(&0)
                    || source_image.get(6) != Some(&0)
                {
                    bail!(
                        "OpenGL compared texture Load supports only non-array, single-sampled 2D textures"
                    );
                }
                let (raw_image, raw_pointer) = (id(), id());
                let mut image = scan.inst(t).to_vec();
                image[1] = raw_image;
                image[4] = 0;
                types_after.entry(t).or_default().extend(image);
                types_after.entry(p).or_default().extend([
                    spirv::encode_header(4, op::TYPE_POINTER),
                    raw_pointer,
                    storage_class::UNIFORM_CONSTANT,
                    raw_image,
                ]);
                raw_types.insert(*pointer, (raw_image, raw_pointer));
                (raw_image, raw_pointer)
            }
        };
        aliases.insert(variable, (raw_image, raw_pointer, id()));
    }
    drop(id);
    let mut next_binding = scan.next_binding();
    let mut out = spirv::ModuleBuilder::from_header(words, aliases.len() * 32 + fetches.len() * 4)?;
    out.set_bound(bound);
    let (mut named, mut decorated) = (false, false);
    for k in 0..scan.list.len() {
        let w = scan.inst(k);
        if scan.op(k) == op::NAME && !named {
            named = true;
            for (&original, &(_, _, raw)) in &aliases {
                out.push_name(
                    raw,
                    &format!("{}{FURTHER}__unbound_load", scan.textures[&original].1),
                );
            }
        }
        if !decorated
            && (scan.op(k) == op::DECORATE
                || (op::TYPE_VOID..=op::TYPE_FORWARD_POINTER).contains(&scan.op(k)))
        {
            decorated = true;
            for &(_, _, raw) in aliases.values() {
                out.push_decorate(raw, decoration::DESCRIPTOR_SET, &[0]);
                out.push_decorate(raw, decoration::BINDING, &[next_binding]);
                next_binding += 1;
            }
        }
        if let Some(variable) = fetches.get(&k) {
            let &(image_type, _, raw) = &aliases[variable];
            let loaded = out.fresh_id();
            out.push_op(op::LOAD, &[image_type, loaded, raw]);
            out.push_patched(w, 3, loaded);
        } else {
            out.push_raw(w);
        }
        if let Some(types) = types_after.get(&k) {
            out.push_raw(types);
        }
        for (&original, &(_, pointer, raw)) in &aliases {
            if k == scan.textures[&original].2 {
                out.push_op(
                    op::VARIABLE,
                    &[pointer, raw, storage_class::UNIFORM_CONSTANT],
                );
            }
        }
    }
    Ok(out.finish())
}

#[cfg(test)]
#[path = "samplers_tests.rs"]
mod tests;
