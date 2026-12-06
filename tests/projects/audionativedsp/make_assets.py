#!/usr/bin/env python3
"""Generate deterministic WAV fixtures, AudioMixer assets, and metadata for tests/projects/audionativedsp."""
from pathlib import Path
import struct
import wave

PROBE = Path(__file__).resolve().parent
AUDIO = PROBE / 'Assets' / 'Audio'
RES = PROBE / 'Assets' / 'Resources'
RATE = 48000
FRAMES = 24000  # 0.5 s


def write_wav(path: Path, channels: list[float], frames: int = FRAMES):
    nch = len(channels)
    frame = struct.pack('<' + 'h' * nch, *(int(round(v * 32767.0)) for v in channels))
    with wave.open(str(path), 'wb') as w:
        w.setnchannels(nch)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(frame * frames)


def folder_meta(guid: str) -> str:
    return (
        'fileFormatVersion: 2\n'
        f'guid: {guid}\n'
        'folderAsset: yes\n'
        'DefaultImporter:\n'
        '  externalObjects: {}\n'
        '  userData: \n'
        '  assetBundleName: \n'
        '  assetBundleVariant: \n'
    )


def script_meta(guid: str) -> str:
    return (
        'fileFormatVersion: 2\n'
        f'guid: {guid}\n'
        'MonoImporter:\n'
        '  externalObjects: {}\n'
        '  serializedVersion: 2\n'
        '  defaultReferences: []\n'
        '  executionOrder: 0\n'
        '  icon: {instanceID: 0}\n'
        '  userData: \n'
        '  assetBundleName: \n'
        '  assetBundleVariant: \n'
    )


def native_format_meta(guid: str) -> str:
    return (
        'fileFormatVersion: 2\n'
        f'guid: {guid}\n'
        'NativeFormatImporter:\n'
        '  externalObjects: {}\n'
        '  mainObjectFileID: 24100000\n'
        '  userData: \n'
        '  assetBundleName: \n'
        '  assetBundleVariant: \n'
    )


def audio_meta(guid: str, ambisonic: int = 0) -> str:
    return (
        'fileFormatVersion: 2\n'
        f'guid: {guid}\n'
        'AudioImporter:\n'
        '  externalObjects: {}\n'
        '  serializedVersion: 8\n'
        '  defaultSettings:\n'
        '    serializedVersion: 2\n'
        '    loadType: 0\n'
        '    sampleRateSetting: 0\n'
        '    sampleRateOverride: 44100\n'
        '    compressionFormat: 0\n'
        '    quality: 1\n'
        '    conversionMode: 0\n'
        '    preloadAudioData: 1\n'
        '  platformSettingOverrides: {}\n'
        '  forceToMono: 0\n'
        '  normalize: 1\n'
        '  loadInBackground: 0\n'
        f'  ambisonic: {ambisonic}\n'
        '  3D: 1\n'
        '  userData: \n'
        '  assetBundleName: \n'
        '  assetBundleVariant: \n'
    )


class MixerBuilder:
    def __init__(self, name: str, seed_prefix: str):
        self.name = name
        self.seed = seed_prefix
        self.counter = 1
        self.groups = []
        self.effects = []
        self.snapshots = []
        self.exposed = []

    def guid(self) -> str:
        val = f'{self.seed}{self.counter:024x}'
        self.counter += 1
        return val

    def add_effect(self, file_id: int, effect_name: str, param_names: list[str], *,
                   enable_wet: int = 0, bypass: int = 0, send_target: int = 0):
        eid = self.guid()
        mix = self.guid()
        params = [(p, self.guid()) for p in param_names]
        eff = {
            'file_id': file_id,
            'effect_id': eid,
            'name': effect_name,
            'mix_level': mix,
            'params': params,
            'enable_wet': enable_wet,
            'bypass': bypass,
            'send_target': send_target,
        }
        self.effects.append(eff)
        return eff

    def add_group(self, file_id: int, name: str, effect_ids: list[int], children: list[int] = None,
                  bypass_effects: int = 0):
        grp = {
            'file_id': file_id,
            'name': name,
            'group_id': self.guid(),
            'volume': self.guid(),
            'pitch': self.guid(),
            'effects': effect_ids,
            'children': children or [],
            'bypass': bypass_effects,
        }
        self.groups.append(grp)
        return grp

    def add_snapshot(self, file_id: int, name: str, values: dict[str, float]):
        snap = {
            'file_id': file_id,
            'name': name,
            'snapshot_id': self.guid(),
            'values': values,
        }
        self.snapshots.append(snap)
        return snap

    def expose(self, name: str, guid: str):
        self.exposed.append((name, guid))

    def render(self, master_id: int, start_snap_id: int) -> str:
        lines = ['%YAML 1.1', '%TAG !u! tag:unity3d.com,2011:']
        # AudioMixerController
        lines.append('--- !u!241 &24100000')
        lines.append('AudioMixerController:')
        lines.append('  m_ObjectHideFlags: 0')
        lines.append('  m_CorrespondingSourceObject: {fileID: 0}')
        lines.append('  m_PrefabInstance: {fileID: 0}')
        lines.append('  m_PrefabAsset: {fileID: 0}')
        lines.append(f'  m_Name: {self.name}')
        lines.append('  m_OutputGroup: {fileID: 0}')
        lines.append(f'  m_MasterGroup: {{fileID: {master_id}}}')
        lines.append('  m_Snapshots:')
        for s in self.snapshots:
            lines.append(f'  - {{fileID: {s["file_id"]}}}')
        lines.append(f'  m_StartSnapshot: {{fileID: {start_snap_id}}}')
        lines.append('  m_SuspendThreshold: -80')
        lines.append('  m_EnableSuspend: 0')
        lines.append('  m_UpdateMode: 0')
        if self.exposed:
            lines.append('  m_ExposedParameters:')
            for ename, eguid in self.exposed:
                lines.append(f'  - guid: {eguid}')
                lines.append(f'    name: {ename}')
        else:
            lines.append('  m_ExposedParameters: []')
        lines.append('  m_AudioMixerGroupViews: []')
        lines.append('  m_CurrentViewIndex: 0')
        lines.append(f'  m_TargetSnapshot: {{fileID: {start_snap_id}}}')

        for g in self.groups:
            lines.append(f'--- !u!243 &{g["file_id"]}')
            lines.append('AudioMixerGroupController:')
            lines.append('  m_ObjectHideFlags: 0')
            lines.append('  m_CorrespondingSourceObject: {fileID: 0}')
            lines.append('  m_PrefabInstance: {fileID: 0}')
            lines.append('  m_PrefabAsset: {fileID: 0}')
            lines.append(f'  m_Name: {g["name"]}')
            lines.append('  m_AudioMixer: {fileID: 24100000}')
            lines.append(f'  m_GroupID: {g["group_id"]}')
            if g['children']:
                lines.append('  m_Children:')
                for cid in g['children']:
                    lines.append(f'  - {{fileID: {cid}}}')
            else:
                lines.append('  m_Children: []')
            lines.append(f'  m_Volume: {g["volume"]}')
            lines.append(f'  m_Pitch: {g["pitch"]}')
            lines.append('  m_Send: 00000000000000000000000000000000')
            lines.append('  m_Effects:')
            for eid in g['effects']:
                lines.append(f'  - {{fileID: {eid}}}')
            lines.append('  m_UserColorIndex: 0')
            lines.append('  m_Mute: 0')
            lines.append('  m_Solo: 0')
            lines.append(f'  m_BypassEffects: {g["bypass"]}')

        for e in self.effects:
            lines.append(f'--- !u!244 &{e["file_id"]}')
            lines.append('AudioMixerEffectController:')
            lines.append('  m_ObjectHideFlags: 3')
            lines.append('  m_CorrespondingSourceObject: {fileID: 0}')
            lines.append('  m_PrefabInstance: {fileID: 0}')
            lines.append('  m_PrefabAsset: {fileID: 0}')
            lines.append('  m_Name: ')
            lines.append(f'  m_EffectID: {e["effect_id"]}')
            lines.append(f'  m_EffectName: {e["name"]}')
            lines.append(f'  m_MixLevel: {e["mix_level"]}')
            if e['params']:
                lines.append('  m_Parameters:')
                for pname, pguid in e['params']:
                    lines.append(f'  - m_ParameterName: {pname}')
                    lines.append(f'    m_GUID: {pguid}')
            else:
                lines.append('  m_Parameters: []')
            lines.append(f'  m_SendTarget: {{fileID: {e["send_target"]}}}')
            lines.append(f'  m_EnableWetMix: {e["enable_wet"]}')
            lines.append(f'  m_Bypass: {e["bypass"]}')

        for s in self.snapshots:
            lines.append(f'--- !u!245 &{s["file_id"]}')
            lines.append('AudioMixerSnapshotController:')
            lines.append('  m_ObjectHideFlags: 0')
            lines.append('  m_CorrespondingSourceObject: {fileID: 0}')
            lines.append('  m_PrefabInstance: {fileID: 0}')
            lines.append('  m_PrefabAsset: {fileID: 0}')
            lines.append(f'  m_Name: {s["name"]}')
            lines.append('  m_AudioMixer: {fileID: 24100000}')
            lines.append(f'  m_SnapshotID: {s["snapshot_id"]}')
            if s['values']:
                lines.append('  m_FloatValues:')
                for k, v in s['values'].items():
                    lines.append(f'    {k}: {v}')
            else:
                lines.append('  m_FloatValues: {}')
            lines.append('  m_TransitionOverrides: {}')
        return '\n'.join(lines) + '\n'


def build_mixer_plain() -> str:
    mb = MixerBuilder('MixerPlain', 'b8410001')
    e_master_att = mb.add_effect(24400001, 'Attenuation', [])
    e_gain_att = mb.add_effect(24400002, 'Attenuation', [])
    e_gain = mb.add_effect(24400003, 'ProbeMixerGain', ['Gain', 'Bias', 'Pan'])
    e_byp_att = mb.add_effect(24400004, 'Attenuation', [])
    e_byp = mb.add_effect(24400005, 'ProbeMixerGain', ['Gain', 'Bias', 'Pan'], bypass=1)
    e_gbyp_att = mb.add_effect(24400006, 'Attenuation', [])
    e_gbyp = mb.add_effect(24400007, 'ProbeMixerGain', ['Gain', 'Bias', 'Pan'])
    e_wet_att = mb.add_effect(24400008, 'Attenuation', [])
    e_wet = mb.add_effect(24400009, 'ProbeMixerGain', ['Gain', 'Bias', 'Pan'], enable_wet=1)
    e_dual_att = mb.add_effect(24400010, 'Attenuation', [])
    e_dual1 = mb.add_effect(24400011, 'ProbeMixerGain', ['Gain', 'Bias', 'Pan'])
    e_dual2 = mb.add_effect(24400012, 'ProbeMixerGain', ['Gain', 'Bias', 'Pan'])
    e_nobuf_att = mb.add_effect(24400013, 'Attenuation', [])
    e_nobuf = mb.add_effect(24400014, 'ProbeMixerNoBuf', ['Gain'])
    e_spat_att = mb.add_effect(24400015, 'Attenuation', [])
    e_spat = mb.add_effect(24400016, 'ProbeMixerSpatialData', ['Scale'])
    e_fix2_att = mb.add_effect(24400017, 'Attenuation', [])
    e_fix2 = mb.add_effect(24400018, 'ProbeMixerFixed2Ch', ['Gain'])

    mb.add_group(24300002, 'Master', [e_master_att['file_id']],
                 children=[24300003, 24300004, 24300005, 24300006, 24300007, 24300008, 24300009, 24300010])
    mb.add_group(24300003, 'GainGrp', [e_gain_att['file_id'], e_gain['file_id']])
    mb.add_group(24300004, 'BypassGrp', [e_byp_att['file_id'], e_byp['file_id']])
    mb.add_group(24300005, 'GroupBypassGrp', [e_gbyp_att['file_id'], e_gbyp['file_id']], bypass_effects=1)
    mb.add_group(24300006, 'WetGrp', [e_wet_att['file_id'], e_wet['file_id']])
    mb.add_group(24300007, 'DualGrp', [e_dual_att['file_id'], e_dual1['file_id'], e_dual2['file_id']])
    mb.add_group(24300008, 'NoBufGrp', [e_nobuf_att['file_id'], e_nobuf['file_id']])
    mb.add_group(24300009, 'SpatDataGrp', [e_spat_att['file_id'], e_spat['file_id']])
    mb.add_group(24300010, 'Fixed2ChGrp', [e_fix2_att['file_id'], e_fix2['file_id']])

    p_gain = dict(e_gain['params'])
    p_wet = dict(e_wet['params'])
    p_dual1 = dict(e_dual1['params'])
    p_dual2 = dict(e_dual2['params'])

    mb.expose('Gain', p_gain['Gain'])
    mb.expose('Bias', p_gain['Bias'])
    mb.expose('Pan', p_gain['Pan'])
    mb.expose('WetLevel', e_wet['mix_level'])
    mb.expose('WetGain', p_wet['Gain'])
    mb.expose('DualGain1', p_dual1['Gain'])
    mb.expose('DualGain2', p_dual2['Gain'])

    # SnapA keeps GainGrp at defaults (not stored in m_FloatValues), sets WetGrp Gain=2.0, Mix=0dB.
    mb.add_snapshot(24500001, 'SnapA', {
        p_wet['Gain']: 2.0,
        e_wet['mix_level']: 0.0,
        p_dual1['Gain']: 0.5,
        p_dual2['Gain']: 1.5,
    })
    mb.add_snapshot(24500002, 'SnapB', {
        p_gain['Gain']: 1.5,
        p_gain['Bias']: 0.1,
        p_gain['Pan']: 0.5,
        p_wet['Gain']: 2.0,
        e_wet['mix_level']: 0.0,
        p_dual1['Gain']: 0.5,
        p_dual2['Gain']: 1.5,
    })
    mb.add_snapshot(24500003, 'SnapWetM6', {
        p_wet['Gain']: 2.0,
        e_wet['mix_level']: -6.0,
    })
    mb.add_snapshot(24500004, 'SnapWetDry', {
        p_wet['Gain']: 2.0,
        e_wet['mix_level']: -80.0,
    })
    mb.add_snapshot(24500005, 'SnapWetBoost', {
        p_wet['Gain']: 2.0,
        e_wet['mix_level']: 6.0,
    })
    return mb.render(24300002, 24500001)


def build_mixer_sidechain() -> str:
    mb = MixerBuilder('MixerSidechain', 'b8410002')
    e_master_att = mb.add_effect(24400001, 'Attenuation', [])
    e_recv_att = mb.add_effect(24400002, 'Attenuation', [])
    e_sc = mb.add_effect(24400003, 'ProbeMixerSidechain', ['Mix', 'DryGain'])
    e_send = mb.add_effect(24400004, 'Send', [], send_target=e_sc['file_id'])
    e_send_att = mb.add_effect(24400005, 'Attenuation', [])
    e_duck_att = mb.add_effect(24400006, 'Attenuation', [])
    e_duck = mb.add_effect(24400007, 'Duck Volume', [
        'Threshold', 'Ratio', 'Attack Time', 'Release Time', 'Make-up Gain', 'Knee', 'Sidechain Mix'
    ])

    mb.add_group(24300002, 'Master', [e_master_att['file_id']],
                 children=[24300003, 24300004, 24300005])
    mb.add_group(24300003, 'RecvGrp', [e_recv_att['file_id'], e_sc['file_id']])
    g_send = mb.add_group(24300004, 'SendGrp', [e_send['file_id'], e_send_att['file_id']])
    mb.add_group(24300005, 'DuckGrp', [e_duck_att['file_id'], e_duck['file_id']])

    p_sc = dict(e_sc['params'])
    mb.expose('ScMix', p_sc['Mix'])
    mb.expose('ScDryGain', p_sc['DryGain'])
    mb.expose('SendLevel', e_send['mix_level'])

    # Mute SendGrp dry path (-80 dB) so only the sidechain contribution reaches Master through RecvGrp.
    mb.add_snapshot(24500001, 'Default', {
        g_send['volume']: -80.0,
        e_send['mix_level']: 0.0,
        p_sc['Mix']: 1.0,
        p_sc['DryGain']: 1.0,
    })
    return mb.render(24300002, 24500001)


def main():
    AUDIO.mkdir(parents=True, exist_ok=True)
    RES.mkdir(parents=True, exist_ok=True)
    (PROBE / 'Assets' / 'Scripts').mkdir(parents=True, exist_ok=True)

    (PROBE / 'Assets' / 'Audio.meta').write_text(folder_meta('b8410300000000000000000000000010'))
    (PROBE / 'Assets' / 'Resources.meta').write_text(folder_meta('b8410300000000000000000000000011'))
    (PROBE / 'Assets' / 'Scripts.meta').write_text(folder_meta('b8410300000000000000000000000012'))
    (PROBE / 'Assets' / 'Scripts' / 'AudioNativeDspProbe.cs.meta').write_text(
        script_meta('b8410300000000000000000000000013'))

    fixtures = [
        ('mono_dc.wav', [0.5], 'b8410300000000000000000000000020', 0, FRAMES),
        ('stereo_dc.wav', [0.6, 0.2], 'b8410300000000000000000000000021', 0, FRAMES),
        ('quad_dc.wav', [0.5, 0.4, 0.3, 0.2], 'b8410300000000000000000000000022', 0, FRAMES),
        ('six_dc.wav', [0.6, 0.5, 0.4, 0.3, 0.2, 0.1], 'b8410300000000000000000000000023', 0, FRAMES),
        ('ambi4ch.wav', [0.4, 0.2, 0.1, 0.3], 'b8410300000000000000000000000024', 1, FRAMES),
        ('ambi_short.wav', [0.4, 0.2, 0.1, 0.3], 'b8410300000000000000000000000025', 1, 2048),
    ]
    for name, ch, guid, ambi, frames in fixtures:
        write_wav(AUDIO / name, ch, frames=frames)
        (AUDIO / f'{name}.meta').write_text(audio_meta(guid, ambisonic=ambi))

    (RES / 'MixerPlain.mixer').write_text(build_mixer_plain())
    (RES / 'MixerPlain.mixer.meta').write_text(native_format_meta('b8410300000000000000000000000030'))
    (RES / 'MixerSidechain.mixer').write_text(build_mixer_sidechain())
    (RES / 'MixerSidechain.mixer.meta').write_text(native_format_meta('b8410300000000000000000000000031'))


if __name__ == '__main__':
    main()
