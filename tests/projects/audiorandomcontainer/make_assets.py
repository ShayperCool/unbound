#!/usr/bin/env python3
"""Generate deterministic WAV tones, AudioRandomContainer .asset files, and a prefab fixture."""
import math
from pathlib import Path
import struct
import wave

PROBE = Path(__file__).resolve().parent
RES = PROBE / 'Assets/Resources'

WAV_META_TMPL = """fileFormatVersion: 2
guid: {guid}
AudioImporter:
  externalObjects: {{}}
  serializedVersion: 8
  defaultSettings:
    serializedVersion: 2
    loadType: 0
    sampleRateSetting: 0
    sampleRateOverride: 48000
    compressionFormat: 0
    quality: 1
    conversionMode: 0
    preloadAudioData: 1
  platformSettingOverrides: {{}}
  forceToMono: 0
  normalize: 0
  loadInBackground: 0
  ambisonic: 0
  3D: 1
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

NATIVE_META_TMPL = """fileFormatVersion: 2
guid: {guid}
NativeFormatImporter:
  externalObjects: {{}}
  mainObjectFileID: {main_id}
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

PREFAB_META_TMPL = """fileFormatVersion: 2
guid: {guid}
PrefabImporter:
  externalObjects: {{}}
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

FOLDER_META_TMPL = """fileFormatVersion: 2
guid: {guid}
folderAsset: yes
DefaultImporter:
  externalObjects: {{}}
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"""

GUIDS = {
    'Resources': 'a1010101010101010101010101010101',
    'Scripts': 'a1010101010101010101010101010102',
    'ToneA': 'b2020202020202020202020202020201',
    'ToneB': 'b2020202020202020202020202020202',
    'ToneC': 'b2020202020202020202020202020203',
    'ShortPulse': 'b2020202020202020202020202020204',
    'SeqManual': 'c3030303030303030303030303030301',
    'AutoOffsetClips': 'c3030303030303030303030303030302',
    'AutoPulseCycles': 'c3030303030303030303030303030303',
    'RandomAvoid': 'c3030303030303030303030303030304',
    'ShuffleAuto': 'c3030303030303030303030303030305',
    'EmptyContainer': 'c3030303030303030303030303030306',
    'BadInfinitePulse': 'c3030303030303030303030303030307',
    'BadLoopPulse': 'c3030303030303030303030303030308',
    'SerializedSource': 'd4040404040404040404040404040401',
}


def write_wav(name: str, freq_hz: float, duration_sec: float, amp: float = 0.8, rate: int = 48000):
    path = RES / f'{name}.wav'
    frames = int(round(duration_sec * rate))
    samples = bytearray()
    for i in range(frames):
        s = amp * math.sin(2.0 * math.pi * freq_hz * i / rate)
        v = max(-32767, min(32767, int(round(s * 32767.0))))
        samples.extend(struct.pack('<h', v))
    with wave.open(str(path), 'wb') as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(rate)
        wf.writeframes(samples)
    (RES / f'{name}.wav.meta').write_text(WAV_META_TMPL.format(guid=GUIDS[name]))


def write_container(
    name: str,
    elements: list[tuple[str | None, float, int]],
    *,
    volume: float = 0.0,
    pitch: float = 0.0,
    trigger_time: float = 0.0,
    loop_count: int = 1,
    vol_range: tuple[float, float] = (0.0, 0.0),
    pitch_range: tuple[float, float] = (0.0, 0.0),
    time_range: tuple[float, float] = (0.0, 0.0),
    loop_range: tuple[float, float] = (0.0, 0.0),
    avoid_last: int = 0,
    playback_mode: int = 0,
    trigger_mode: int = 1,
    auto_trigger_mode: int = 1,
    loop_mode: int = 2,
    vol_rand: int = 0,
    pitch_rand: int = 0,
    time_rand: int = 0,
    loop_rand: int = 0,
):
    main_id = 11400000
    lines = [
        '%YAML 1.1',
        '%TAG !u! tag:unity3d.com,2011:',
        f'--- !u!1307931743 &{main_id}',
        'AudioRandomContainer:',
        '  m_ObjectHideFlags: 0',
        '  m_CorrespondingSourceObject: {fileID: 0}',
        '  m_PrefabInstance: {fileID: 0}',
        '  m_PrefabAsset: {fileID: 0}',
        f'  m_Name: {name}',
        f'  m_Volume: {volume}',
        f'  m_Pitch: {pitch}',
        f'  m_AutomaticTriggerTime: {trigger_time}',
        f'  m_LoopCount: {loop_count}',
        f'  m_VolumeRandomizationRange: {{x: {vol_range[0]}, y: {vol_range[1]}}}',
        f'  m_PitchRandomizationRange: {{x: {pitch_range[0]}, y: {pitch_range[1]}}}',
        f'  m_AutomaticTriggerTimeRandomizationRange: {{x: {time_range[0]}, y: {time_range[1]}}}',
        f'  m_LoopCountRandomizationRange: {{x: {loop_range[0]}, y: {loop_range[1]}}}',
    ]
    if elements:
        lines.append('  m_Elements:')
        for idx in range(len(elements)):
            lines.append(f'  - {{fileID: {20000001 + idx}}}')
    else:
        lines.append('  m_Elements: []')
    lines.extend([
        f'  m_AvoidRepeatingLast: {avoid_last}',
        f'  m_PlaybackMode: {playback_mode}',
        f'  m_TriggerMode: {trigger_mode}',
        f'  m_AutomaticTriggerMode: {auto_trigger_mode}',
        f'  m_LoopMode: {loop_mode}',
        f'  m_VolumeRandomizationEnabled: {vol_rand}',
        f'  m_PitchRandomizationEnabled: {pitch_rand}',
        f'  m_AutomaticTriggerTimeRandomizationEnabled: {time_rand}',
        f'  m_LoopCountRandomizationEnabled: {loop_rand}',
    ])
    for idx, (clip_name, elem_vol, enabled) in enumerate(elements):
        elem_id = 20000001 + idx
        if clip_name is None:
            clip_ref = '{fileID: 0}'
        else:
            clip_ref = f'{{fileID: 8300000, guid: {GUIDS[clip_name]}, type: 3}}'
        lines.extend([
            f'--- !u!1233149941 &{elem_id}',
            'AudioContainerElement:',
            '  m_ObjectHideFlags: 0',
            '  m_CorrespondingSourceObject: {fileID: 0}',
            '  m_PrefabInstance: {fileID: 0}',
            '  m_PrefabAsset: {fileID: 0}',
            f'  m_Name: Elem{idx}',
            f'  m_AudioClip: {clip_ref}',
            f'  m_Volume: {elem_vol}',
            f'  m_Enabled: {enabled}',
        ])
    (RES / f'{name}.asset').write_text('\n'.join(lines) + '\n')
    (RES / f'{name}.asset.meta').write_text(NATIVE_META_TMPL.format(guid=GUIDS[name], main_id=main_id))


def write_prefab():
    prefab = f"""%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100000
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 400000}}
  - component: {{fileID: 820000}}
  m_Layer: 0
  m_Name: SerializedSource
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &400000
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 100000}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 0}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!82 &820000
AudioSource:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 100000}}
  m_Enabled: 1
  serializedVersion: 4
  OutputAudioMixerGroup: {{fileID: 0}}
  m_audioClip: {{fileID: 0}}
  m_Resource: {{fileID: 11400000, guid: {GUIDS['SeqManual']}, type: 2}}
  m_PlayOnAwake: 1
  m_Volume: 1
  m_Pitch: 1
  Loop: 0
  Mute: 0
  Spatialize: 0
  SpatializePostEffects: 0
  Priority: 128
  DopplerLevel: 1
  MinDistance: 1
  MaxDistance: 500
  Pan2D: 0
  rolloffMode: 0
  BypassEffects: 0
  BypassListenerEffects: 0
  BypassReverbZones: 0
  rolloffCustomCurve:
    serializedVersion: 2
    m_Curve:
    - serializedVersion: 3
      time: 0
      value: 1
      inSlope: 0
      outSlope: 0
      tangentMode: 0
      weightedMode: 0
      inWeight: 0.33333334
      outWeight: 0.33333334
    - serializedVersion: 3
      time: 1
      value: 0
      inSlope: 0
      outSlope: 0
      tangentMode: 0
      weightedMode: 0
      inWeight: 0.33333334
      outWeight: 0.33333334
    m_PreInfinity: 2
    m_PostInfinity: 2
    m_RotationOrder: 4
  panLevelCustomCurve:
    serializedVersion: 2
    m_Curve:
    - serializedVersion: 3
      time: 0
      value: 0
      inSlope: 0
      outSlope: 0
      tangentMode: 0
      weightedMode: 0
      inWeight: 0.33333334
      outWeight: 0.33333334
    m_PreInfinity: 2
    m_PostInfinity: 2
    m_RotationOrder: 4
  spreadCustomCurve:
    serializedVersion: 2
    m_Curve:
    - serializedVersion: 3
      time: 0
      value: 0
      inSlope: 0
      outSlope: 0
      tangentMode: 0
      weightedMode: 0
      inWeight: 0.33333334
      outWeight: 0.33333334
    m_PreInfinity: 2
    m_PostInfinity: 2
    m_RotationOrder: 4
  reverbZoneMixCustomCurve:
    serializedVersion: 2
    m_Curve:
    - serializedVersion: 3
      time: 0
      value: 1
      inSlope: 0
      outSlope: 0
      tangentMode: 0
      weightedMode: 0
      inWeight: 0.33333334
      outWeight: 0.33333334
    m_PreInfinity: 2
    m_PostInfinity: 2
    m_RotationOrder: 4
"""
    (RES / 'SerializedSource.prefab').write_text(prefab)
    (RES / 'SerializedSource.prefab.meta').write_text(PREFAB_META_TMPL.format(guid=GUIDS['SerializedSource']))


def main():
    RES.mkdir(parents=True, exist_ok=True)
    (PROBE / 'Assets/Scripts').mkdir(parents=True, exist_ok=True)
    (PROBE / 'Assets/Resources.meta').write_text(FOLDER_META_TMPL.format(guid=GUIDS['Resources']))
    (PROBE / 'Assets/Scripts.meta').write_text(FOLDER_META_TMPL.format(guid=GUIDS['Scripts']))

    write_wav('ToneA', 500.0, 0.12)
    write_wav('ToneB', 1000.0, 0.12)
    write_wav('ToneC', 2000.0, 0.12)
    write_wav('ShortPulse', 750.0, 0.08)

    write_container(
        'SeqManual',
        [
            ('ToneA', 0.0, 1),
            ('ToneB', -6.0, 0),
            (None, 0.0, 1),
            ('ToneC', -6.0206, 1),
        ],
        playback_mode=0,
        trigger_mode=0,
    )
    write_container(
        'AutoOffsetClips',
        [
            ('ToneA', 0.0, 1),
            ('ToneC', 0.0, 1),
        ],
        volume=-6.0206,
        pitch=1200.0,
        trigger_time=0.05,
        loop_count=2,
        playback_mode=0,
        trigger_mode=1,
        auto_trigger_mode=1,
        loop_mode=1,
    )
    write_container(
        'AutoPulseCycles',
        [
            ('ShortPulse', 0.0, 1),
            ('ToneA', 0.0, 1),
        ],
        trigger_time=0.06,
        loop_count=1,
        playback_mode=0,
        trigger_mode=1,
        auto_trigger_mode=0,
        loop_mode=2,
    )
    write_container(
        'RandomAvoid',
        [
            ('ToneA', 0.0, 1),
            ('ToneB', 0.0, 1),
            ('ToneC', 0.0, 1),
        ],
        vol_range=(-6.0, 0.0),
        pitch_range=(-200.0, 200.0),
        avoid_last=2,
        playback_mode=2,
        trigger_mode=0,
        vol_rand=1,
        pitch_rand=1,
    )
    write_container(
        'ShuffleAuto',
        [
            ('ToneA', 0.0, 1),
            ('ToneB', 0.0, 1),
            ('ToneC', 0.0, 1),
        ],
        trigger_time=0.0,
        loop_count=1,
        playback_mode=1,
        trigger_mode=1,
        auto_trigger_mode=1,
        loop_mode=2,
    )
    write_container(
        'EmptyContainer',
        [
            ('ToneA', 0.0, 0),
        ],
        playback_mode=0,
        trigger_mode=0,
    )
    write_container(
        'BadInfinitePulse',
        [
            ('ShortPulse', 0.0, 1),
        ],
        trigger_time=0.0,
        playback_mode=0,
        trigger_mode=1,
        auto_trigger_mode=0,
        loop_mode=0,
    )
    write_container(
        'BadLoopPulse',
        [
            ('ShortPulse', 0.0, 1),
        ],
        trigger_time=0.0,
        loop_count=1,
        playback_mode=0,
        trigger_mode=1,
        auto_trigger_mode=0,
        loop_mode=1,
    )
    write_prefab()
    print('Generated audiorandomcontainer assets in', RES)


if __name__ == '__main__':
    main()
