//! Unbound's own precompute of realtime GI, for scenes without the Editor's precomputed data:
//! which renderers form a system and where they lie ([`systems`]),
//! the clusters of a system's surfaces ([`clusters`]) and the transport into its realtime
//! lightmap texels ([`transport`]) and the visibility of directional lights ([`visibility`]),
//! traced through [`geometry`], every system of a scene through all of them ([`scene`]); the
//! clusters' tree ([`tree`]) and the budget of references it serves ([`reduction`]).
//! See docs/REALTIME_GI.md.

/// The version of what the precompute makes: a change of any stage's output (the systems,
/// clusters, transport, visibility or probes) changes it, so that cached bakes made before it
/// are made again (`unbound-runtime` keys its cache by it).
/// 1: the first bake of a scene from its renderers.
/// 2: the cluster tree by what clusters see, references cut by the change of light.
/// 3: `Segment::packed_weights` distinguishes squared 4-bit weights from 8-bit weights.
/// 4: coplanar edge-sharing cluster merging, adaptive ray-origin pushoff, validity and
///    connected-component filtering, and iterative same-chart texel extrapolation.
/// 5: pushoff distance includes the start offset and clamps to `floor_push`; origin validity
///    bounds the grazing backup strictly below the applied pushoff and checks grazing surfaces
///    consistently across sky-escaping rays.
pub const FORMAT_VERSION: u32 = 5;
pub mod bake;
pub mod clusters;
pub mod geometry;
mod math;
pub mod probes;
mod reduction;
pub mod scene;
pub mod systems;
pub mod transport;
mod tree;
pub mod visibility;

#[cfg(test)]
mod tests;
