//! UnityFS AssetBundle archives, Unity binary serialized files, FSB5 audio banks, and mobile
//! asset containers shared between `unbound-assets` (desktop/host) and `unbound-android`.

pub mod astc_hdr;
pub mod audio_meta;
pub mod bundle;
mod crunch_unpack;
pub mod font_features;
pub mod font_wire;
pub mod fsb5;
pub mod lighting;
pub mod serialized;
pub mod specular;
pub mod streaming_assets;
pub mod udoc;
pub mod udocpack;
pub mod umesh;
pub mod utex;
pub mod vorbis;
