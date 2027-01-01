use super::*;

pub(crate) fn decode_texture_blocks(
    format: i32,
    width: u32,
    height: u32,
    floats: bool,
    eac16: bool,
    blocks: &[u8],
) -> Result<Vec<u8>> {
    // Signed EAC and PVRTC, which only layered textures keep as blocks: RGBA8, or signed
    // EAC's snorm channels (with `eac16`) for the renderer.
    if unbound_assets::texture::layered::is_layered_block_format(format) {
        use unbound_assets::texture::layered;
        return if eac16 {
            layered::decode_signed_eac_gpu(format, blocks, width, height)
        } else {
            layered::decode_rgba(format, blocks, width, height)
        };
    }
    let block_format = unbound_assets::texture::BlockFormat::from_unity_format(format)
        .with_context(|| format!("texture format {format} is not a block format"))?;
    let rgba = if eac16 {
        anyhow::ensure!(
            block_format.is_eac(),
            "normalized channel decoding requires unsigned EAC blocks"
        );
        let measured = STATE.get().is_some_and(|s| {
            s.texture_importer
                .read_or_recover()
                .project
                .encoders
                .measured_runtime_encoder
        });
        decode_eac_norm_rgba_f32(block_format, blocks, width, height, measured)
    } else if floats {
        let floats = if block_format == unbound_assets::texture::BlockFormat::Bc6h {
            unbound_assets::texture::decode_bc6h_f32(blocks, width, height)
        } else {
            anyhow::ensure!(
                block_format.is_astc_hdr(),
                "float decoding requires BC6H or ASTC HDR blocks"
            );
            unbound_assets::texture::decode_blocks_f32(blocks, width, height, block_format)
        };
        floats.into_iter().flat_map(f32::to_le_bytes).collect()
    } else {
        unbound_assets::texture::decode_blocks(block_format, blocks, width, height)
    };
    Ok(rgba)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compress_texture_blocks(
    format: i32,
    width: u32,
    height: u32,
    high_quality: bool,
    import: bool,
    quality: Option<i32>,
    srgb: bool,
    rgba: &[u8],
) -> Result<Vec<u8>> {
    let block_format = unbound_assets::texture::BlockFormat::from_unity_format(format)
        .filter(|f| *f != unbound_assets::texture::BlockFormat::Bc6h && !f.is_astc_hdr())
        .with_context(|| format!("texture format {format} is not an 8-bit block format"))?;
    let needed = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .context("texture-compress-blocks: image dimensions overflow")?;
    anyhow::ensure!(
        rgba.len() >= needed,
        "texture-compress-blocks: {} bytes for a {}x{} level",
        rgba.len(),
        width,
        height
    );
    let (measured, bc7_compressor) = STATE.get().map_or((false, 0), |s| {
        let imp = s.texture_importer.read_or_recover();
        (
            imp.project.encoders.measured_runtime_encoder,
            imp.project.bc7_compressor,
        )
    });
    let blocks = if let Some(quality) = quality {
        unbound_assets::texture::compress_editor_level(
            block_format,
            rgba,
            width,
            height,
            quality,
            srgb,
            bc7_compressor,
            measured,
        )
    } else if measured && !import {
        unbound_assets::texture::compress_runtime_level(
            block_format,
            rgba,
            width,
            height,
            high_quality,
        )
    } else {
        unbound_assets::texture::compress_level(block_format, rgba, width, height)
    };
    Ok(blocks)
}

/// The texture importer for the active build target; BC7 for the GPU when it samples BC.
pub(super) fn texture_importer(s: &RuntimeState) -> TextureImporter {
    TextureImporter {
        compress: GPU_BC.load(std::sync::atomic::Ordering::Relaxed),
        ..s.texture_importer.read_or_recover().clone()
    }
}

/// The active build target; `normal_maps_xyz` when its shaders read XYZ normal maps
/// (`UNITY_NO_DXT5nm`), else textures import normal maps DXT5nm-encoded; `lighting` how it
/// stores lightmaps and HDR cubemaps.
pub fn set_build_target(
    target: &str,
    normal_maps_xyz: bool,
    lighting: unbound_compat::LightingEncodings,
) {
    state().audio_importer.write_or_recover().build_target = target.to_string();
    let mut textures = state().texture_importer.write_or_recover();
    textures.build_target = target.to_string();
    textures.normal_maps_xyz = normal_maps_xyz;
    textures.lighting = lighting;
    drop(textures);
    state().texture_importer_rev.fetch_add(1, Ordering::AcqRel);
    state().texture_source_by_guid.write_or_recover().clear();
}

/// A downloaded audio file of the Unity `AudioType` `audio_type` decoded into a mixer clip handle
/// (`header_only`: the format and length a partial WAV announces, no clip made); None when the
/// type is one Unbound does not decode or, header only, the header is not all there.
pub fn decode_download(
    handle: u64,
    data: &[u8],
    audio_type: i32,
    header_only: bool,
) -> Result<Option<crate::audio::protocol::AudioClipInfo>> {
    use unbound_assets::audio_download::{Codec, Container, decode_at_rate, header};
    let Some(container) = Container::of_audio_type(audio_type) else {
        return Ok(None);
    };
    let info = |channels: u16, rate: u32, frames: u64| crate::audio::protocol::AudioClipInfo {
        frames: frames.min(i32::MAX as u64) as i32,
        channels: channels as i32,
        frequency: rate as i32,
        ..Default::default()
    };
    if header_only {
        return Ok(
            header(data, container).map(|(channels, rate, frames)| info(channels, rate, frames))
        );
    }
    let output_rate = state().audio.configuration().sample_rate;
    let decoded = decode_at_rate(data, container, output_rate)?;
    let frames = decoded.samples.len() / decoded.channels.max(1) as usize;
    let is_tracker = decoded.codec == Codec::Tracker;
    let result = crate::audio::protocol::AudioClipInfo {
        // Unity's AudioCompressionFormat of the file's coding.
        compression_format: match decoded.codec {
            Codec::Pcm | Codec::Tracker => 0,
            Codec::Vorbis => 1,
            Codec::ImaAdpcm => 2,
            Codec::Mpeg => 3,
        },
        is_tracker: is_tracker as i32,
        ..info(decoded.channels, decoded.rate, frames as u64)
    };
    let s = state();
    s.release_bundle_audio_source(handle);
    let clip = crate::audio::Clip::unloaded(decoded.channels as usize, decoded.rate, frames);
    let pcm = crate::audio::mixer::prepare_clip_pcm_compact(decoded.samples);
    s.audio.add_clip_pcm(handle, clip, pcm);
    Ok(Some(result))
}

struct SymphoniaCompressedDecoder(unbound_assets::audio::AudioStreamDecoder);

impl crate::audio::mixer::CompressedDecoder for SymphoniaCompressedDecoder {
    fn seek(&mut self, frame: usize) -> Result<()> {
        self.0.seek(frame)
    }

    fn read_frames(&mut self, out: &mut [f32]) -> usize {
        self.0.read_frames(out)
    }
}

struct SymphoniaCompressedSource {
    backing: unbound_assets::audio::AudioStreamBacking,
    force_to_mono: bool,
}

impl crate::audio::mixer::CompressedClipSource for SymphoniaCompressedSource {
    fn resident_bytes(&self) -> usize {
        self.backing.resident_bytes()
    }

    fn open_decoder(&self) -> Result<Box<dyn crate::audio::mixer::CompressedDecoder>> {
        let dec = unbound_assets::audio::AudioStreamDecoder::open(
            self.backing.clone(),
            self.force_to_mono,
        )?;
        Ok(Box::new(SymphoniaCompressedDecoder(dec)))
    }
}

pub(super) fn audio_clip_info_from_header(
    header: &unbound_assets::audio::AudioCacheHeader,
) -> crate::audio::protocol::AudioClipInfo {
    use unbound_assets::audio::LoadType;
    let settings = &header.settings;
    crate::audio::protocol::AudioClipInfo {
        frames: header.frames.min(i32::MAX as usize) as i32,
        channels: i32::from(header.channels),
        frequency: header.sample_rate.min(i32::MAX as u32) as i32,
        load_type: match settings.sample.load_type {
            LoadType::DecompressOnLoad => 0,
            LoadType::CompressedInMemory => 1,
            LoadType::Streaming => 2,
        },
        preload: settings.sample.preload_audio_data as i32,
        load_in_background: settings.load_in_background as i32,
        ambisonic: settings.ambisonic as i32,
        compression_format: settings.sample.compression_format,
        is_tracker: header.is_tracker as i32,
    }
}

/// Attempts to open a compressed or disk-streaming decoder source when the clip's import settings
/// permit direct streaming without altering the imported signal or violating Unity's negative-pitch
/// / `GetData` contracts.
fn try_open_compressed_source(
    file: &Path,
    settings: &unbound_assets::audio::AudioSettings,
    expected_frames: usize,
    expected_channels: usize,
    expected_rate: u32,
    is_tracker: bool,
) -> Option<Arc<dyn crate::audio::mixer::CompressedClipSource>> {
    use unbound_assets::audio::{
        AudioStreamBacking, AudioStreamDecoder, LoadType, can_stream_settings,
    };
    if is_tracker || settings.sample.compression_format == 0 {
        return None;
    }
    let backing = match settings.sample.load_type {
        LoadType::DecompressOnLoad => return None,
        LoadType::Streaming => AudioStreamBacking::File {
            path: file.to_path_buf(),
        },
        LoadType::CompressedInMemory => {
            let pcm16_bytes = (expected_frames as u64)
                .saturating_mul(expected_channels.max(1) as u64)
                .saturating_mul(std::mem::size_of::<i16>() as u64);
            let file_len = std::fs::metadata(file).ok()?.len();
            if file_len == 0 || file_len >= pcm16_bytes {
                return None;
            }
            let raw: Arc<[u8]> = std::fs::read(file).ok()?.into();
            if raw.is_empty() || (raw.len() as u64) >= pcm16_bytes {
                return None;
            }
            let extension = file
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_string);
            AudioStreamBacking::Bytes {
                data: raw,
                extension,
            }
        }
    };
    let dec = AudioStreamDecoder::open(backing.clone(), settings.force_to_mono).ok()?;
    if !can_stream_settings(
        settings,
        dec.source_channels(),
        dec.sample_rate(),
        is_tracker,
    ) {
        return None;
    }
    if dec.channels() != expected_channels.max(1) || dec.sample_rate() != expected_rate.max(1) {
        return None;
    }
    Some(Arc::new(SymphoniaCompressedSource {
        backing,
        force_to_mono: settings.force_to_mono,
    }))
}

/// The end of a bundle clip's key when the clip is ambisonic (`AudioClip.AmbisonicKeySuffix`).
pub(super) const BUNDLE_AMBISONIC_SUFFIX: &str = "#ambisonic";

/// A bundle clip's key without its ambisonic mark, and whether it had one.
pub(super) fn split_bundle_audio_key(key: &str) -> (&str, bool) {
    match key.strip_suffix(BUNDLE_AMBISONIC_SUFFIX) {
        Some(key) => (key, true),
        None => (key, false),
    }
}

#[derive(Clone)]
struct BundleAudio {
    bytes: Arc<[u8]>,
    subsound: usize,
    info: crate::audio::protocol::AudioClipInfo,
}

fn probe_bundle_audio(bytes: Arc<[u8]>, subsound: usize) -> Result<BundleAudio> {
    let sound = unbound_assets::fsb5::probe(&bytes, subsound)?;
    let info = crate::audio::protocol::AudioClipInfo {
        frames: sound.frames as i32,
        channels: sound.channels as i32,
        frequency: sound.rate as i32,
        ..Default::default()
    };
    Ok(BundleAudio {
        bytes,
        subsound,
        info,
    })
}

// Shared only while a bounded request batch holds its lease. IDs are unique across
// opens, so a cancelled worker and a new Play session cannot alias a stream.
// A forced getter may overlap a speculative read of the same stream.
struct AudioLease {
    readers: usize,
    source: Result<BundleAudio, String>,
}
static PREPARED_AUDIO: std::sync::LazyLock<Mutex<HashMap<String, AudioLease>>> =
    std::sync::LazyLock::new(Default::default);

pub(super) fn prepare_bundle_audio(key: &str) {
    if let Some(lease) = PREPARED_AUDIO.lock_or_recover().get_mut(key) {
        lease.readers += 1;
        return;
    }
    // Never hold the cache lock while the archive reads and decompresses a bank.
    let source = crate::bundles::audio_bytes(key)
        .and_then(|(bytes, index)| probe_bundle_audio(bytes, index))
        .map_err(|error| format!("{error:#}"));
    PREPARED_AUDIO
        .lock_or_recover()
        .entry(key.to_owned())
        .and_modify(|lease| lease.readers += 1)
        .or_insert(AudioLease { readers: 1, source });
}

pub(super) fn release_bundle_audio(key: &str) {
    let mut prepared = PREPARED_AUDIO.lock_or_recover();
    if let Some(lease) = prepared.get_mut(key) {
        lease.readers -= 1;
        if lease.readers == 0 {
            prepared.remove(key);
        }
    }
}

/// Transfer only the compact FSB5 slice into the mixer. PCM remains lazy even
/// after an asynchronous import, and remains available across Unload(false).
pub(super) fn import_bundle_audio_into(
    s: &RuntimeState,
    handle: u64,
    guid: &str,
) -> Result<crate::audio::protocol::AudioClipInfo> {
    let (key, ambisonic) = split_bundle_audio_key(guid);
    let prepared = PREPARED_AUDIO
        .lock_or_recover()
        .get(key)
        .map(|lease| lease.source.clone());
    let BundleAudio {
        bytes,
        subsound,
        mut info,
    } = match prepared {
        Some(result) => result.map_err(anyhow::Error::msg)?,
        None => {
            let (bytes, index) = match crate::bundles::audio_bytes(key) {
                Ok(source) => source,
                Err(err) => s
                    .bundle_audio_sources
                    .lock_or_recover()
                    .get(&handle)
                    .cloned()
                    .ok_or(err)?,
            };
            probe_bundle_audio(bytes, index)?
        }
    };
    info.ambisonic = ambisonic as i32;
    s.bundle_audio_sources
        .lock_or_recover()
        .insert(handle, (bytes, subsound));
    let mut clip = crate::audio::Clip::unloaded(
        info.channels.max(1) as usize,
        info.frequency.max(1) as u32,
        info.frames as usize,
    );
    clip.ambisonic = ambisonic;
    s.audio.add_backed_clip(handle, clip, guid.to_string());
    Ok(info)
}

/// Hydrates an unloaded AssetBundle clip from its retained compact FSB5 bytes outside all locks.
pub(super) fn load_bundle_audio_into(s: &RuntimeState, handle: u64) -> Result<bool> {
    let source = s
        .bundle_audio_sources
        .lock_or_recover()
        .get(&handle)
        .cloned();
    let Some((fsb_bytes, subsound)) = source else {
        return Ok(false);
    };
    let decoded = unbound_assets::fsb5::decode(&fsb_bytes, subsound)?;
    let pcm = crate::audio::mixer::prepare_clip_pcm_compact(decoded.samples);
    let (installed, displaced) = s.audio.set_clip_pcm(handle, pcm);
    drop(displaced);
    Ok(installed)
}

/// Imports an asset audio clip's metadata into a mixer clip handle without eagerly retaining
/// decoded PCM in RAM. PCM samples (or compressed/streaming sources) are hydrated on demand via
/// [`load_audio_clip_data`] when the clip is explicitly loaded, played, or accessed through
/// `GetData`/`SetData`, and freed again by [`unload_audio_clip_data`].
pub fn import_audio(handle: u64, guid: &str) -> Result<crate::audio::protocol::AudioClipInfo> {
    import_audio_into(state(), handle, guid)
}

pub(super) fn import_audio_into(
    s: &RuntimeState,
    handle: u64,
    guid: &str,
) -> Result<crate::audio::protocol::AudioClipInfo> {
    if guid.starts_with("bundle:") {
        return import_bundle_audio_into(s, handle, guid);
    }
    s.release_bundle_audio_source(handle);
    if let Some(pack) = &s.standalone_pack {
        let importer = s.audio_importer_snapshot();
        return pack.import_audio(handle, guid, &s.audio, &importer);
    }
    let parsed_guid = Guid::parse(guid).context("bad guid")?;
    let db = s.db();
    let asset = db.by_guid(parsed_guid).context("no such asset")?;
    let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
    let importer = s.audio_importer.read_or_recover().clone();
    let entry_key = s.imports.entry_key(&importer, &asset.file, &meta)?;
    let cached = s.audio_meta.lock_or_recover().get(&entry_key);
    let info = match cached {
        Some(info) => info,
        None => {
            let info = if let Some(header) = s
                .imports
                .read_header::<unbound_assets::audio::AudioCacheHeader>(
                    <AudioImporter as unbound_assets::Importer>::KIND,
                    &entry_key,
                ) {
                audio_clip_info_from_header(&header)
            } else {
                let imported = s.imports.get_or_import(&importer, &asset.file, &meta)?;
                let info = audio_clip_info_from_imported(&imported);
                drop(imported);
                info
            };
            s.audio_meta.lock_or_recover().insert(entry_key, info);
            info
        }
    };
    let mut clip = crate::audio::Clip::unloaded(
        info.channels.max(1) as usize,
        info.frequency.max(1) as u32,
        info.frames.max(0) as usize,
    );
    clip.ambisonic = info.ambisonic != 0;
    clip.disallows_negative_pitch = info.load_type != 0 && info.compression_format != 0;
    s.audio.add_backed_clip(handle, clip, guid.to_string());
    s.loaded_audio_guids.lock_or_recover().insert(parsed_guid);
    Ok(info)
}

/// Hydrates a backed clip's audio data on demand, doing disk/cache decoding, compact PCM16
/// quantization or compressed/streaming setup, and any buffer deallocation outside the mixer lock
/// so the audio render thread is never stalled.
pub fn load_audio_clip_data(handle: u64) -> Result<bool> {
    load_audio_clip_data_into(state(), handle)
}

pub(super) fn load_audio_clip_data_into(s: &RuntimeState, handle: u64) -> Result<bool> {
    let backing = s.audio.clip_backing_if_unloaded(handle);
    let Some(backing) = backing else {
        return Ok(true);
    };
    if backing.starts_with("bundle:") {
        return load_bundle_audio_into(s, handle);
    }
    if let Some(pack) = &s.standalone_pack {
        let importer = s.audio_importer_snapshot();
        return pack.load_audio_clip_data(handle, &backing, &s.audio, &importer);
    }
    let parsed_guid = Guid::parse(&backing).context("bad guid")?;
    let db = s.db();
    let asset = db.by_guid(parsed_guid).context("no such asset")?;
    let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
    let importer = s.audio_importer.read_or_recover().clone();
    let entry_key = s.imports.entry_key(&importer, &asset.file, &meta).ok();

    // Fast path for `CompressedInMemory` / `Streaming`: install a compressed or disk-streaming
    // source using the compact cache header (or cached metadata + `.meta`) without ever allocating
    // or decompressing full PCM.
    if let Some(key) = &entry_key {
        let compressed_candidate = if let Some(header) = s
            .imports
            .read_header::<unbound_assets::audio::AudioCacheHeader>(
            <AudioImporter as unbound_assets::Importer>::KIND,
            key,
        ) {
            Some((
                header.settings,
                header.frames,
                header.channels as usize,
                header.sample_rate,
                header.is_tracker,
            ))
        } else if !importer.guid_only_section
            && !s.imports.has_settings_override(&meta)
            && let Some(info) = s.audio_meta.lock_or_recover().get(key)
            && info.load_type != 0
            && info.compression_format != 0
            && info.is_tracker == 0
        {
            let meta_val = std::fs::read_to_string(&meta)
                .ok()
                .and_then(|text| unbound_yaml::parse_value(&text).ok())
                .unwrap_or(unbound_yaml::Value::Null);
            let settings =
                unbound_assets::audio::AudioSettings::read(&meta_val, &importer.build_target);
            Some((
                settings,
                info.frames.max(0) as usize,
                info.channels.max(1) as usize,
                info.frequency.max(1) as u32,
                false,
            ))
        } else {
            None
        };
        if let Some((settings, frames, channels, rate, is_tracker)) = compressed_candidate
            && let Some(source) = try_open_compressed_source(
                &asset.file,
                &settings,
                frames,
                channels,
                rate,
                is_tracker,
            )
        {
            let (installed, displaced) = s.audio.set_clip_compressed(handle, source);
            drop(displaced);
            return Ok(installed);
        }
    }

    let pcm = if let Some(key) = &entry_key
        && let Some(prefetched) = s.scene_prefetch.lock_or_recover().take_audio_pcm(key)
    {
        prefetched
    } else {
        let imported = s.imports.get_or_import(&importer, &asset.file, &meta)?;
        // Cold-cache fallback for CompressedInMemory / Streaming clips whose header was absent
        // before the first import: still install a compressed/streaming source and drop full PCM.
        if let Some(source) = try_open_compressed_source(
            &asset.file,
            &imported.settings,
            imported.frames(),
            imported.channels as usize,
            imported.sample_rate,
            imported.is_tracker,
        ) {
            drop(imported);
            let (installed, displaced) = s.audio.set_clip_compressed(handle, source);
            drop(displaced);
            return Ok(installed);
        }
        let samples = match Arc::try_unwrap(imported) {
            Ok(owned) => owned.samples,
            Err(shared) => shared.samples.clone(),
        };
        crate::audio::mixer::prepare_clip_pcm_compact(samples)
    };
    let (installed, displaced) = s.audio.set_clip_pcm(handle, pcm);
    drop(displaced);
    Ok(installed)
}

/// Releases decoded PCM or compressed data of an unused backed clip, dropping the freed buffer
/// outside the mixer lock.
pub fn unload_audio_clip_data(handle: u64) -> bool {
    unload_audio_clip_data_into(state(), handle)
}

pub(super) fn unload_audio_clip_data_into(s: &RuntimeState, handle: u64) -> bool {
    let (unloaded, freed) = s.audio.unload_clip_samples(handle);
    drop(freed);
    unloaded
}

/// The GPU texels of an imported RGBA8 texture that keeps one channel
/// ([`ImportedTexture::gpu_channel`](unbound_assets::texture::ImportedTexture::gpu_channel)):
/// alpha alone (the renderer's Alpha8, sampled (0, 0, 0, a)), opaque RGB as (r, g, b, 1), red
/// and red-green ones in one and two channels ([`texture_format::R8_UNORM`],
/// [`texture_format::RG8_UNORM`]: (r, 0, 0, 1), (r, g, 0, 1)) where they report R8 or RG16 and
/// are not `srgb_sampled` (sRGB in a linear project; in a gamma project they are R8_UNorm and
/// R8G8_UNorm), as the managed side uploads such textures (copies between them need one
/// storage). Others keep four channels, as R8_SRGB and R8G8_SRGB sample: (r, 0, 0, 1) and
/// (r, g, 1, 1) (the Unity 6000.0.71f1 Editor, tests/projects/texturecompression channels.*);
/// the device has no one- or two-channel sRGB formats. Other textures keep `format` and their
/// data.
pub(super) fn single_channel_texels(
    channel: Option<unbound_assets::texture::GpuChannel>,
    reported: Option<i32>,
    format: i32,
    srgb_sampled: bool,
    mut data: Vec<u8>,
) -> (i32, Vec<u8>) {
    use unbound_assets::texture::GpuChannel;
    use unbound_assets::texture::unity_format::{R8, RG16};
    let keep = |data: &[u8], channels: usize| -> Vec<u8> {
        data.chunks_exact(4)
            .flat_map(|p| p[..channels].iter().copied())
            .collect()
    };
    match channel {
        Some(GpuChannel::Alpha) => (
            texture_format::ALPHA8,
            data.chunks_exact(4).map(|p| p[3]).collect(),
        ),
        Some(GpuChannel::Red) if !srgb_sampled && reported == Some(R8) => {
            (texture_format::R8_UNORM, keep(&data, 1))
        }
        Some(GpuChannel::RedGreen) if !srgb_sampled && reported == Some(RG16) => {
            (texture_format::RG8_UNORM, keep(&data, 2))
        }
        Some(GpuChannel::Red) => {
            for p in data.chunks_exact_mut(4) {
                p[1] = 0;
                p[2] = 0;
                p[3] = 255;
            }
            (format, data)
        }
        Some(GpuChannel::RedGreen) => {
            for p in data.chunks_exact_mut(4) {
                p[2] = if srgb_sampled { 255 } else { 0 };
                p[3] = 255;
            }
            (format, data)
        }
        Some(GpuChannel::Opaque) => {
            for p in data.chunks_exact_mut(4) {
                p[3] = 255;
            }
            (format, data)
        }
        None => (format, data),
    }
}

/// Mip levels' blocks one after another.
pub(super) fn concat<B: AsRef<[u8]>>(levels: &[B]) -> Vec<u8> {
    let mut data = Vec::with_capacity(levels.iter().map(|b| b.as_ref().len()).sum());
    for level in levels {
        data.extend_from_slice(level.as_ref());
    }
    data
}

pub(super) fn decode_eac_norm_rgba_f32(
    format: unbound_assets::texture::BlockFormat,
    blocks: &[u8],
    width: u32,
    height: u32,
    measured: bool,
) -> Vec<u8> {
    let packed =
        unbound_assets::texture::etc::decode_eac_gpu(format, blocks, width, height, measured);
    let channels = if format == unbound_assets::texture::BlockFormat::EacR {
        1
    } else {
        2
    };
    let mut rgba = Vec::with_capacity(width.max(1) as usize * height.max(1) as usize * 16);
    for pixel in packed.chunks_exact(channels * 2) {
        let red = f32::from(u16::from_le_bytes([pixel[0], pixel[1]])) / 65535.0;
        let green = if channels == 2 {
            f32::from(u16::from_le_bytes([pixel[2], pixel[3]])) / 65535.0
        } else {
            0.0
        };
        rgba.extend(
            [red, green, 0.0, 1.0]
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
    }
    rgba
}

/// The renderer's code for an import's block format.
pub(super) fn block_code(format: unbound_assets::texture::BlockFormat, srgb: bool) -> i32 {
    use unbound_assets::texture::BlockFormat as B;
    let colour = |color: i32, data: i32| if srgb { color } else { data };
    match format {
        B::Bc1 => colour(texture_format::BC1_COLOR, texture_format::BC1_DATA),
        B::Bc3 => colour(texture_format::BC3_COLOR, texture_format::BC3_DATA),
        B::Bc7 => colour(texture_format::BC7_COLOR, texture_format::BC7_DATA),
        B::Bc4 => texture_format::BC4,
        B::Bc5 => texture_format::BC5,
        B::Bc6h => texture_format::BC6H,
        b if b.is_astc() => {
            let unity = b.unity_format();
            if b.is_astc_hdr() {
                texture_format::ASTC_HDR_FIRST + unity - 66
            } else {
                colour(
                    texture_format::ASTC_COLOR_FIRST,
                    texture_format::ASTC_DATA_FIRST,
                ) + unity
                    - 48
            }
        }
        B::Etc1 | B::Etc2Rgb => colour(texture_format::ETC_RGB_COLOR, texture_format::ETC_RGB_DATA),
        B::Etc2Rgba8 => colour(
            texture_format::ETC_RGBA_COLOR,
            texture_format::ETC_RGBA_DATA,
        ),
        _ => unreachable!("EAC and ETC2_RGBA1 blocks upload as decoded pixels"),
    }
}

/// Imports an asset texture (through the import cache) into a renderer handle.
/// Imports an asset texture, or a sprite atlas page (`atlas:<guid>:<page>`), into a renderer
/// handle.
pub fn import_texture(handle: u64, guid: &str) -> Result<ImportedTextureInfo> {
    let s = state();
    if let Some(page) = guid.strip_prefix(crate::sprite_atlases::PAGE_KEY_PREFIX) {
        let blob = resolve_atlas_page_blob(s, page)?;
        let texture = match s.scene_prefetch.lock_or_recover().take_atlas_page(&blob) {
            Some(prefetched) => prefetched,
            None => crate::sprite_atlases::load_page(&s.imports, &blob)?,
        };
        let info = upload_imported(s, handle, texture, None, 0)?;
        s.loaded_atlas_blobs.write_or_recover().insert(blob);
        return Ok(info);
    }
    if guid.starts_with(GENERATED_KEY_PREFIX) {
        let texture = s.generated.read_or_recover().get(guid).cloned();
        let texture = texture.context("the generated texture was destroyed")?;
        let parsed = texture_guid(guid)?;
        let sprites = s
            .textures
            .read_or_recover()
            .get(&parsed)
            .map_or(0, |t| t.sprites.len());
        let info = upload_imported(s, handle, (*texture).clone(), None, sprites)?;
        s.rebind_texture_handle(handle, parsed);
        return Ok(info);
    }
    if let Some(pack) = &s.standalone_pack {
        return pack.import_texture(handle, guid, backend().as_ref());
    }
    // A (re)import replaces the texels a trace may have kept.
    {
        let mut recent = s.traced_texels.lock_or_recover();
        if recent
            .as_ref()
            .is_some_and(|(key, _)| key.eq_ignore_ascii_case(guid))
        {
            *recent = None;
        }
    }
    let guid = Guid::parse(guid).context("bad guid")?;
    let db = s.db();
    let asset = db.by_guid(guid).context("no such asset")?;
    let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
    note_guid_only_texture(s, asset, &meta);
    let importer = texture_importer(s);
    let entry_key = s.imports.entry_key(&importer, &asset.file, &meta).ok();
    let mut texture = if let Some(ref key) = entry_key
        && let Some(prefetched) = s.scene_prefetch.lock_or_recover().take_texture(key)
    {
        prefetched
    } else {
        let texture = s
            .imports
            .get_or_import_shallow(&importer, &asset.file, &meta)?;
        // The import is ours alone (the cache is on disk): take its data instead of copying it.
        Arc::try_unwrap(texture).unwrap_or_else(|shared| (*shared).clone())
    };
    let source_header = unbound_assets::texture::TextureSourceHeader::from_texture(&texture);
    if let Some(key) = entry_key {
        s.texture_sources
            .write_or_recover()
            .insert(key, source_header);
    }
    if let Some((f_stamp, m_stamp)) = file_stamp(&asset.file)
        .filter(|st| st.0 != 0)
        .zip(file_stamp(&meta).filter(|st| st.0 != 0))
    {
        s.texture_source_by_guid.write_or_recover().insert(
            guid,
            TextureSourceStampEntry {
                file_stamp: f_stamp,
                meta_stamp: m_stamp,
                importer_rev: s.texture_importer_rev.load(Ordering::Acquire),
                compress: GPU_BC.load(Ordering::Relaxed),
                header: source_header,
            },
        );
    }
    let name = texture.name.clone();
    let sprites = std::mem::take(&mut texture.sprites);
    let polygon = texture.settings.sprite.mode == unbound_assets::sprite::SpriteMode::Polygon;
    let sprite_count = sprites.len();
    let info = upload_imported(s, handle, texture, Some((&asset.file, &meta)), sprite_count)?;
    s.register_texture_sprites(handle, guid, name, sprites, polygon);
    Ok(info)
}

/// Imports a script's texels (rows bottom-up: RGBA8, or linear RGBA float colour with
/// `linearColor`) with a `.meta`-shaped settings document under a new `generated:` key and uploads
/// them to `handle` (TextureGenerator.GenerateTexture).
pub fn generate_texture(handle: u64, request: &str, texels: &[u8]) -> Result<ImportedTextureInfo> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        key: String,
        name: String,
        width: u32,
        height: u32,
        meta: String,
        #[serde(default)]
        linear_color: bool,
    }
    let s = state();
    let r: Request = serde_json::from_str(request)?;
    let guid = texture_guid(&r.key)?;
    anyhow::ensure!(
        r.key.starts_with(GENERATED_KEY_PREFIX),
        "not a generated texture key: {}",
        r.key
    );
    let meta = unbound_yaml::parse_value(&r.meta).context("the generation settings")?;
    let importer = texture_importer(s);
    let settings = importer.settings(&meta);
    let polygon = settings.sprite.mode == unbound_assets::sprite::SpriteMode::Polygon;
    let texels = if r.linear_color {
        anyhow::ensure!(
            texels.len() % 16 == 0,
            "{} bytes of float colour",
            texels.len()
        );
        unbound_assets::texture::GeneratedTexels::LinearColor(
            texels
                .as_chunks::<16>()
                .0
                .iter()
                .map(|c| {
                    std::array::from_fn(|i| {
                        f32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap())
                    })
                })
                .collect(),
        )
    } else {
        unbound_assets::texture::GeneratedTexels::Rgba8(texels.to_vec())
    };
    let mut texture = unbound_assets::texture::import_generated(
        &r.name, r.width, r.height, texels, &meta, settings,
    )?;
    importer.store(&mut texture)?;
    let name = texture.name.clone();
    let sprites = std::mem::take(&mut texture.sprites);
    let sprite_count = sprites.len();
    let cached = Arc::new(texture.clone());
    let info = upload_imported(s, handle, texture, None, sprite_count)?;
    s.register_texture_sprites(handle, guid, name, sprites, polygon);
    s.generated.write_or_recover().insert(r.key, cached);
    Ok(info)
}

/// Forgets a generated texture's texels and sprites (its texture was destroyed).
pub fn release_generated_texture(key: &str) {
    let s = state();
    if s.generated.write_or_recover().remove(key).is_some()
        && let Ok(guid) = texture_guid(key)
    {
        s.remove_texture_by_guid(guid);
    }
    // Nor does the last traced texture keep them.
    let mut recent = s.traced_texels.lock_or_recover();
    if recent.as_ref().is_some_and(|(traced, _)| traced == key) {
        *recent = None;
    }
}

/// Where a request's texels come from: an imported texture (its GUID), or the caller's RGBA8
/// texels (base64, rows bottom-up) of a `width` x `height` texture, all of them or only those of
/// `window` (`[x, y, width, height]`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TexelSource {
    guid: Option<String>,
    rgba: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    window: Option<[u32; 4]>,
}

pub(super) enum Texels {
    Imported(Arc<unbound_assets::texture::ImportedTexture>),
    Given {
        width: u32,
        height: u32,
        window: [u32; 4],
        rgba: Vec<u8>,
    },
}

impl Texels {
    pub(super) fn texture(&self) -> unbound_assets::sprite_mesh::Texture<'_> {
        use unbound_assets::sprite_mesh::Texture;
        match self {
            Texels::Imported(texture) => match texture.mips.first() {
                // A floating-point texture has no 8-bit alpha to trace.
                Some(mip) => Texture::whole(
                    mip.width as i32,
                    mip.height as i32,
                    (texture.format == unbound_assets::texture::TextureFormat::Rgba8)
                        .then_some(&mip.data[..]),
                ),
                None => Texture::whole(0, 0, None),
            },
            Texels::Given {
                width,
                height,
                window,
                rgba,
            } => Texture {
                window: window.map(|v| v as i32),
                ..Texture::whole(*width as i32, *height as i32, Some(rgba))
            },
        }
    }
}

pub(super) fn texel_source(s: &RuntimeState, source: &TexelSource) -> Result<Arc<Texels>> {
    if let Some(guid) = &source.guid {
        let guid = guid.to_ascii_lowercase();
        let mut recent = s.traced_texels.lock_or_recover();
        if let Some((key, texels)) = recent.as_ref()
            && *key == guid
        {
            return Ok(texels.clone());
        }
        let texels = Arc::new(Texels::Imported(imported_texture(s, &guid)?));
        *recent = Some((guid, texels.clone()));
        return Ok(texels);
    }
    let (Some(rgba), Some(width), Some(height)) = (&source.rgba, source.width, source.height)
    else {
        bail!("no texels: a texture GUID or RGBA texels with their size are needed");
    };
    let window = source.window.unwrap_or([0, 0, width, height]);
    let [x, y, w, h] = window;
    anyhow::ensure!(
        x.checked_add(w).is_some_and(|r| r <= width)
            && y.checked_add(h).is_some_and(|t| t <= height),
        "the texel window {window:?} is outside the {width}x{height} texture"
    );
    let rgba = crate::fonts::decode_base64(rgba).context("texels are not base64")?;
    anyhow::ensure!(
        rgba.len() == w as usize * h as usize * 4,
        "the texels do not fill a {w}x{h} window"
    );
    Ok(Arc::new(Texels::Given {
        width,
        height,
        window,
        rgba,
    }))
}

/// An imported texture by its asset GUID, or a sprite atlas page by its key.
pub(super) fn imported_texture(
    s: &RuntimeState,
    key: &str,
) -> Result<Arc<unbound_assets::texture::ImportedTexture>> {
    imported_texture_with_mips(s, key, true)
}

/// Like [`imported_texture`], keeping offloaded CPU `mips` dehydrated when GPU blocks are present.
pub(super) fn imported_texture_shallow(
    s: &RuntimeState,
    key: &str,
) -> Result<Arc<unbound_assets::texture::ImportedTexture>> {
    imported_texture_with_mips(s, key, false)
}

pub(super) fn imported_texture_with_mips(
    s: &RuntimeState,
    key: &str,
    hydrate_mips: bool,
) -> Result<Arc<unbound_assets::texture::ImportedTexture>> {
    if let Some(page) = key.strip_prefix(crate::sprite_atlases::PAGE_KEY_PREFIX) {
        let blob = resolve_atlas_page_blob(s, page)?;
        return Ok(Arc::new(crate::sprite_atlases::load_page(
            &s.imports, &blob,
        )?));
    }
    if key.starts_with(GENERATED_KEY_PREFIX) {
        let texture = s.generated.read_or_recover().get(key).cloned();
        return texture.context("the generated texture was destroyed");
    }
    let guid = Guid::parse(key).context("bad guid")?;
    let db = s.db();
    let asset = db.by_guid(guid).context("no such asset")?;
    let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
    note_guid_only_texture(s, asset, &meta);
    let importer = texture_importer(s);
    if hydrate_mips {
        s.imports.get_or_import(&importer, &asset.file, &meta)
    } else {
        s.imports
            .get_or_import_shallow(&importer, &asset.file, &meta)
    }
}

/// Compact source/import metadata for `texture-source` without loading or decompressing texture
/// payloads when a cached `UAI2` header or in-memory entry is available.
pub(super) fn texture_source_header(
    s: &RuntimeState,
    key: &str,
) -> Result<unbound_assets::texture::TextureSourceHeader> {
    use unbound_assets::{Importer, texture::TextureSourceHeader};
    if key.starts_with(crate::sprite_atlases::PAGE_KEY_PREFIX)
        || key.starts_with(GENERATED_KEY_PREFIX)
    {
        let texture = imported_texture_shallow(s, key)?;
        return Ok(TextureSourceHeader::from_texture(&texture));
    }
    let guid = Guid::parse(key).context("bad guid")?;
    let db = s.db();
    let asset = db.by_guid(guid).context("no such asset")?;
    let mut meta_os = asset.file.as_os_str().to_owned();
    meta_os.push(".meta");
    let meta = PathBuf::from(meta_os);
    note_guid_only_texture(s, asset, &meta);
    let importer_rev = s.texture_importer_rev.load(Ordering::Acquire);
    let compress = GPU_BC.load(Ordering::Relaxed);
    let stamps = file_stamp(&asset.file)
        .filter(|st| st.0 != 0)
        .zip(file_stamp(&meta).filter(|st| st.0 != 0));
    if let Some((f_stamp, m_stamp)) = stamps
        && let Some(entry) = s.texture_source_by_guid.read_or_recover().get(&guid)
        && entry.file_stamp == f_stamp
        && entry.meta_stamp == m_stamp
        && entry.importer_rev == importer_rev
        && entry.compress == compress
    {
        return Ok(entry.header);
    }
    let importer = texture_importer(s);
    let cache_key = s.imports.entry_key(&importer, &asset.file, &meta)?;
    let header = if let Some(header) = s.texture_sources.read_or_recover().get(&cache_key).copied()
    {
        header
    } else {
        let header = match s
            .imports
            .read_header::<TextureSourceHeader>(TextureImporter::KIND, &cache_key)
        {
            Some(header) => header,
            None => {
                let texture = s
                    .imports
                    .get_or_import_shallow(&importer, &asset.file, &meta)?;
                TextureSourceHeader::from_texture(&texture)
            }
        };
        s.texture_sources
            .write_or_recover()
            .insert(cache_key, header);
        header
    };
    if let Some((f_stamp, m_stamp)) = stamps {
        s.texture_source_by_guid.write_or_recover().insert(
            guid,
            TextureSourceStampEntry {
                file_stamp: f_stamp,
                meta_stamp: m_stamp,
                importer_rev,
                compress,
                header,
            },
        );
    }
    Ok(header)
}

/// Runs `f` on the lightweight Play-mode sprite atlas index, building it on first use from YAML
/// and `.meta` definitions without decoding images or compressing atlas pages.
pub(super) fn with_atlas_index<R>(
    s: &RuntimeState,
    f: impl FnOnce(&crate::sprite_atlases::AtlasIndex) -> R,
) -> R {
    {
        let guard = s.atlas_index.read_or_recover();
        if let Some(index) = guard.as_ref() {
            return f(index);
        }
    }
    let built = crate::sprite_atlases::build_index(
        s.play_mode_atlases
            .as_ref()
            .map(|a| a.paths.as_slice())
            .unwrap_or_default(),
        &s.db(),
    );
    let mut guard = s.atlas_index.write_or_recover();
    let index = guard.get_or_insert(built);
    f(index)
}

/// Ensures the requested Play-mode atlases (plus any variant masters) are packed and merged into
/// `s.atlases`, skipping atlases that are already packed.
pub(super) fn ensure_play_mode_atlases(s: &RuntimeState, guids: &[Guid]) {
    ensure_play_mode_atlases_inner(s, guids, true);
}

pub(super) fn ensure_play_mode_atlases_inner(s: &RuntimeState, guids: &[Guid], blocking: bool) {
    if guids.is_empty() {
        return;
    }
    // Fast read-only check before acquiring the pack lock.
    {
        let guard = s.atlases.read_or_recover();
        if let Some(set) = guard.as_ref() {
            if set.cancelled.is_some() {
                return;
            }
            let needs_any = with_atlas_index(s, |idx| {
                !idx.expand_paths(guids.iter().copied(), |g| set.is_resolved(g))
                    .is_empty()
            });
            if !needs_any {
                return;
            }
        }
    }
    let _pack_guard = if blocking {
        s.atlas_pack_lock.lock_or_recover()
    } else {
        match s.atlas_pack_lock.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        }
    };
    let missing_paths = {
        let guard = s.atlases.read_or_recover();
        if let Some(set) = guard.as_ref()
            && set.cancelled.is_some()
        {
            return;
        }
        with_atlas_index(s, |idx| {
            idx.expand_paths(guids.iter().copied(), |g| {
                guard.as_ref().is_some_and(|set| set.is_resolved(g))
            })
        })
    };
    if missing_paths.is_empty() {
        return;
    }
    let packed =
        crate::sprite_atlases::pack_all(&missing_paths, &s.db(), &texture_importer(s), &s.imports);
    let mut guard = s.atlases.write_or_recover();
    guard
        .get_or_insert_with(crate::sprite_atlases::AtlasSet::default)
        .merge_play_mode(packed);
}

/// Resolves an atlas page key (`<atlas guid>:<page>[?<property>]`) to its cached page blob key,
/// lazily packing only the referenced atlas if it has not been packed yet.
pub(super) fn resolve_atlas_page_blob(s: &RuntimeState, page: &str) -> Result<String> {
    if let Some((guid_str, _)) = page.split_once(':')
        && let Some(guid) = Guid::parse(guid_str)
    {
        ensure_play_mode_atlases(s, &[guid]);
    }
    let guard = s.atlases.read_or_recover();
    let set = guard.as_ref().context("no packed sprite atlases")?;
    crate::sprite_atlases::page_blob(set, page)
}

/// Uploads an imported texture (`source`: its file and `.meta`, for an asset) to a handle.
pub(super) fn upload_imported(
    s: &RuntimeState,
    handle: u64,
    mut texture: unbound_assets::texture::ImportedTexture,
    source: Option<(&std::path::Path, &std::path::Path)>,
    sprite_count: usize,
) -> Result<ImportedTextureInfo> {
    let importer = texture_importer(s);
    if let Some(why) = &texture.approximation {
        static WARNED: std::sync::Mutex<std::collections::BTreeSet<String>> =
            std::sync::Mutex::new(std::collections::BTreeSet::new());
        if WARNED.lock_or_recover().insert(why.clone()) {
            let first =
                source.map_or_else(|| texture.name.clone(), |(f, _)| f.display().to_string());
            tracing::warn!("Unbound: {why} (first: {first})");
        }
    }
    let texture_format = texture.reported_format().unwrap_or(0);
    let format = match texture.format {
        unbound_assets::texture::TextureFormat::Rgba8 => {
            let linear = !texture.srgb
                || texture
                    .deferred_block_format
                    .is_some_and(unbound_assets::texture::BlockFormat::is_eac);
            i32::from(linear)
        }
        unbound_assets::texture::TextureFormat::Rgba32F => {
            // The importer retains float32 working pixels for both HDR storage formats.
            // Honour the target's explicit RGBAFloat override instead of narrowing it to Half.
            let meta = source.context("a floating-point atlas page")?.1;
            let document = unbound_yaml::parse_meta_value(&std::fs::read_to_string(meta)?)?;
            let settings = unbound_assets::meta::importer(&document, "TextureImporter");
            match unbound_assets::texture::platform_format(settings, &importer.build_target) {
                Some(20) => 9, // TextureImporterFormat.RGBAFloat -> TexturePacket RGBAFloat.
                _ => 2,
            }
        }
    };
    let mip_count = texture.mip_count();
    let dimension = texture.dimension();
    // The import's blocks, else BC7 blocks made for the GPU when it samples them, else the
    // pixels.
    let gpu_bc = GPU_BC.load(std::sync::atomic::Ordering::Relaxed);
    // Keep compressed blocks until the renderer chooses a device representation. ETC can
    // carry its cached BC7 fallback too, preserving imports that precede device initialization.
    let gpu_channel = texture.gpu_channel();
    let eac_blocks = texture.blocks.take_if(|b| b.format.is_eac());
    let blocks = texture.blocks.take().filter(|b| {
        b.format.is_bc()
            || b.format.is_astc()
            || (b.format.is_etc()
                && !b.format.is_eac()
                && b.format != unbound_assets::texture::BlockFormat::Etc2Rgba1)
    });
    let (gpu_format, data) = if let Some(eac) = eac_blocks {
        texture.ensure_mips(&s.imports)?;
        let measured = importer.project.encoders.measured_runtime_encoder;
        let mut data = Vec::new();
        for (mip, blocks) in texture.mips.iter().zip(&eac.mips) {
            data.extend_from_slice(&decode_eac_norm_rgba_f32(
                eac.format, blocks, mip.width, mip.height, measured,
            ));
        }
        let code = if eac.format == unbound_assets::texture::BlockFormat::EacR {
            texture_format::R16_UNORM
        } else {
            texture_format::RG16_UNORM
        };
        (code, data)
    } else {
        match (blocks, texture.bc7.take()) {
            (Some(blocks), fallback) => {
                let mut code = block_code(blocks.format, texture.srgb);
                let mut data = concat(&blocks.mips);
                if blocks.format.is_etc()
                    && let Some(fallback) = fallback
                {
                    code += texture_format::ETC_BC7_OFFSET;
                    data.reserve(fallback.iter().map(|m| m.len()).sum());
                    for mip in fallback {
                        data.extend_from_slice(&mip);
                    }
                }
                (code, data)
            }
            (None, Some(blocks)) if gpu_bc => (format + texture_format::BC7_COLOR, concat(&blocks)),
            _ => {
                texture.ensure_mips(&s.imports)?;
                if dimension == 4 {
                    // The import cache keeps bottom-up rows for CPU reads. Cube sampling addresses
                    // each GPU face top-down, so reverse each face's mip rows only for this upload
                    // (a compressed cubemap's blocks are top-down already).
                    for mip in &mut texture.mips {
                        let row = mip.data.len() / mip.height.max(1) as usize;
                        unbound_assets::texture::flip_rows(&mut mip.data, row);
                    }
                }
                // Mip 0 keeps its buffer; the smaller levels are appended to it.
                let total: usize = texture.mips.iter().map(|m| m.data.len()).sum();
                let mut mips = std::mem::take(&mut texture.mips).into_iter();
                let mut data = mips.next().map(|m| m.data).unwrap_or_default();
                data.reserve_exact(total - data.len());
                for mip in mips {
                    data.extend_from_slice(&mip.data);
                }
                let srgb_sampled = format == texture_format::SRGB_RGBA8 && !importer.gamma;
                single_channel_texels(
                    gpu_channel,
                    Some(texture_format),
                    format,
                    srgb_sampled,
                    data,
                )
            }
        }
    };
    let wrap = |w: unbound_assets::texture::WrapMode| w as i32;
    let filter = texture.filter as i32;
    s.backend.read_or_recover().upload_texture(
        handle,
        owned::Texture {
            width: texture.width as i32,
            height: texture.height as i32,
            format: gpu_format,
            mip_count: mip_count as i32,
            data,
            filter_mode: filter,
            wrap_u: wrap(texture.wrap_u),
            wrap_v: wrap(texture.wrap_v),
            wrap_w: wrap(texture.wrap_w),
            aniso_level: texture.aniso,
            render_target: false,
            random_write: false,
            auto_generate_mips: false,
            defer_mips: false,
            retain_resolve: false,
            bind_ms: false,
            depth_compare: None,
            samples: 1,
            depth_bits: 0,
            layers: texture.layers as i32,
            dimension,
            logical: None,
            screen_order: false,
            blue_first: false,
            packed: 0,
        },
    );
    set_texture_mip_bias(handle, texture.mip_bias);
    Ok(ImportedTextureInfo {
        width: texture.width as i32,
        height: texture.height as i32,
        mip_count: mip_count as i32,
        srgb: texture.srgb as i32,
        filter_mode: filter,
        wrap_u: wrap(texture.wrap_u),
        wrap_v: wrap(texture.wrap_v),
        aniso_level: texture.aniso,
        readable: texture.is_readable as i32,
        sprite_count: sprite_count as i32,
        format,
        dimension,
        wrap_w: wrap(texture.wrap_w),
        texture_format,
        usage_mode: texture.usage_mode,
        ignore_mipmap_limit: texture.settings.ignore_mipmap_limit as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{
        SourceParams,
        protocol::{AudioFramePacket, AudioSourceCommand, command, frame_flags},
    };

    fn write_audio_asset(
        assets: &Path,
        name: &str,
        guid: &str,
        src: &Path,
        load_type: i32,
        compression_format: i32,
        preload: i32,
    ) {
        std::fs::copy(src, assets.join(name)).unwrap();
        let meta = format!(
            "fileFormatVersion: 2\nguid: {guid}\nAudioImporter:\n  serializedVersion: 8\n  forceToMono: 0\n  normalize: 1\n  loadInBackground: 0\n  ambisonic: 0\n  defaultSettings:\n    loadType: {load_type}\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: {compression_format}\n    quality: 1\n    preloadAudioData: {preload}\n"
        );
        std::fs::write(assets.join(format!("{name}.meta")), meta).unwrap();
    }

    #[test]
    fn runtime_audio_load_types_slash_ram_and_skip_non_decompress_prefetch() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/networkcaching/Content/audio/stereo.ogg");
        let raw_len = std::fs::metadata(&fixture).unwrap().len() as usize;
        let tmp = std::env::temp_dir().join(format!(
            "unbound-runtime-audio-ram-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let assets = tmp.join("Assets");
        std::fs::create_dir_all(&assets).unwrap();

        let guid_decomp = "11111111111111111111111111111111";
        let guid_decomp_no_preload = "15151515151515151515151515151515";
        let guid_comp = "22222222222222222222222222222222";
        let guid_stream = "33333333333333333333333333333333";
        let guid_stream_pcm = "44444444444444444444444444444444";

        write_audio_asset(&assets, "decomp.ogg", guid_decomp, &fixture, 0, 1, 1);
        write_audio_asset(
            &assets,
            "decomp_no_preload.ogg",
            guid_decomp_no_preload,
            &fixture,
            0,
            1,
            0,
        );
        write_audio_asset(&assets, "comp.ogg", guid_comp, &fixture, 1, 1, 1);
        write_audio_asset(&assets, "stream.ogg", guid_stream, &fixture, 2, 1, 1);
        write_audio_asset(
            &assets,
            "stream_pcm.ogg",
            guid_stream_pcm,
            &fixture,
            2,
            0,
            1,
        );

        let mut s = super::super::test_runtime_state(&tmp, false);
        // Use a deterministic headless audio engine (no hardware audio device in unit tests).
        s.audio = crate::audio::Engine::new(crate::audio::ProjectAudioSettings::default(), false);
        s.audio.mixer().discard_output = false;
        let frame_pkt = AudioFramePacket {
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            ..Default::default()
        };
        let _ = s.audio.frame(&frame_pkt);
        let importer = s.audio_importer.read_or_recover().clone();

        // 1. DecompressOnLoad stores compact PCM16 (2x smaller than f32) and frees to 0 on unload.
        let info_decomp = import_audio_into(&s, 1, guid_decomp).unwrap();
        assert_eq!(
            s.audio.clip_memory(),
            (1, 0),
            "import_audio retains 0 PCM bytes"
        );
        assert!(load_audio_clip_data_into(&s, 1).unwrap());
        let expected_f32_bytes = info_decomp.frames as usize
            * info_decomp.channels as usize
            * std::mem::size_of::<f32>();
        let expected_i16_bytes = expected_f32_bytes / 2;
        assert_eq!(
            s.audio.clip_memory(),
            (1, expected_i16_bytes),
            "DecompressOnLoad must use compact PCM16 (50% of f32)"
        );
        let mut ref_data = vec![0.0f32; 2048 * info_decomp.channels as usize];
        assert!(s.audio.clip_data(1, 0, &mut ref_data, false));
        assert!(ref_data.iter().any(|v| v.abs() > 0.05));
        assert!(unload_audio_clip_data_into(&s, 1));
        assert_eq!(s.audio.clip_memory(), (1, 0), "unload must release PCM16");

        // 2. CompressedInMemory retains only raw Ogg bytes (>= 10x smaller than f32) and renders
        //    audio matching the decoded reference.
        let info_comp = import_audio_into(&s, 2, guid_comp).unwrap();
        assert_eq!(info_comp.load_type, 1);
        assert!(load_audio_clip_data_into(&s, 2).unwrap());
        let (_, comp_bytes) = s.audio.clip_memory();
        assert_eq!(comp_bytes, raw_len);
        assert!(
            comp_bytes * 10 <= expected_f32_bytes,
            "CompressedInMemory ({comp_bytes}) must be >=10x smaller than f32 ({expected_f32_bytes})"
        );
        let mut comp_data = vec![0.0f32; ref_data.len()];
        assert!(s.audio.clip_data(2, 0, &mut comp_data, false));
        let max_diff = comp_data
            .iter()
            .zip(&ref_data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 2e-4,
            "CompressedInMemory GetData differed from PCM16 reference by {max_diff}"
        );
        // Play through the virtual mixer and verify audible output matches.
        let mut params = SourceParams::default();
        params.clip = 2;
        params.volume = 1.0;
        params.pitch = 1.0;
        s.audio.update_source(100, params);
        s.audio.source_command(
            100,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        );
        let _ = s.audio.frame(&frame_pkt);
        let mut rendered = vec![0.0f32; 1024 * 2];
        s.audio.mixer().render(&mut rendered, 2);
        let peak = rendered.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        assert!(
            peak > 0.05,
            "CompressedInMemory playback should be audible (peak={peak})"
        );
        s.audio.source_command(
            100,
            AudioSourceCommand {
                kind: command::STOP,
                ..Default::default()
            },
        );
        let mut drain = vec![0.0f32; 64 * 2];
        s.audio.mixer().render(&mut drain, 2);
        assert!(unload_audio_clip_data_into(&s, 2));
        assert_eq!(
            s.audio.clip_memory(),
            (2, 0),
            "unload must release compressed bytes"
        );

        // 3. Streaming retains 0 resident bytes even while loaded and plays audibly from disk.
        let info_stream = import_audio_into(&s, 3, guid_stream).unwrap();
        assert_eq!(info_stream.load_type, 2);
        assert!(load_audio_clip_data_into(&s, 3).unwrap());
        assert_eq!(
            s.audio.clip_memory(),
            (3, 0),
            "Streaming clip must keep 0 resident bytes even when loaded"
        );
        let mut stream_params = SourceParams::default();
        stream_params.clip = 3;
        stream_params.volume = 1.0;
        stream_params.pitch = 1.0;
        s.audio.update_source(101, stream_params);
        s.audio.source_command(
            101,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        );
        let _ = s.audio.frame(&frame_pkt);
        let mut stream_rendered = vec![0.0f32; 1024 * 2];
        s.audio.mixer().render(&mut stream_rendered, 2);
        let stream_peak = stream_rendered.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        assert!(
            stream_peak > 0.05,
            "Streaming playback should be audible (peak={stream_peak})"
        );
        let max_render_diff = stream_rendered
            .iter()
            .zip(&rendered)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_render_diff < 1e-5,
            "Streaming and CompressedInMemory should render identically (diff={max_render_diff})"
        );

        // 4. Streaming + PCM (compressionFormat=0) stays PCM16 to preserve Unity negative-pitch
        //    and GetData/SetData guarantees.
        let _ = import_audio_into(&s, 4, guid_stream_pcm).unwrap();
        assert!(load_audio_clip_data_into(&s, 4).unwrap());
        assert_eq!(s.audio.clip_memory(), (4, expected_i16_bytes));

        // 5. Scene prefetch must NOT buffer PCM for CompressedInMemory or Streaming clips, while
        //    DecompressOnLoad + preloadAudioData prefetches compact PCM16.
        let (generation, cancel) = s
            .scene_prefetch
            .lock_or_recover()
            .begin_generation_with_token();
        for (name, expect_prefetched) in [
            ("decomp.ogg", true),
            ("decomp_no_preload.ogg", false),
            ("comp.ogg", false),
            ("stream.ogg", false),
        ] {
            let file = assets.join(name);
            let meta = assets.join(format!("{name}.meta"));
            super::super::prefetch_audio_clip(&s, generation, &cancel, &importer, &file, &meta);
            let key = s.imports.entry_key(&importer, &file, &meta).unwrap();
            let has_pcm = s.scene_prefetch.lock_or_recover().contains_audio_pcm(&key);
            assert_eq!(
                has_pcm, expect_prefetched,
                "prefetch_audio_clip({name}) unexpected PCM cache state"
            );
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
