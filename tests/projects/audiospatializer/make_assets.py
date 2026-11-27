#!/usr/bin/env python3
"""Generate deterministic WAV fixtures and metadata for tests/projects/audiospatializer."""
from pathlib import Path
import struct
import wave

PROBE = Path(__file__).resolve().parent
AUDIO = PROBE / 'Assets' / 'Audio'
RATE = 48000
FRAMES = 24000  # 0.5 s


def write_wav(path: Path, channels: list[float]):
    nch = len(channels)
    frame = struct.pack('<' + 'h' * nch, *(int(round(v * 32767.0)) for v in channels))
    with wave.open(str(path), 'wb') as w:
        w.setnchannels(nch)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(frame * FRAMES)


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


def main():
    AUDIO.mkdir(parents=True, exist_ok=True)
    (PROBE / 'Assets' / 'Scripts').mkdir(parents=True, exist_ok=True)
    (PROBE / 'Assets' / 'Audio.meta').write_text(folder_meta('a8410300000000000000000000000010'))
    (PROBE / 'Assets' / 'Scripts.meta').write_text(folder_meta('a8410300000000000000000000000011'))
    (PROBE / 'Assets' / 'Scripts' / 'AudioSpatializerProbe.cs.meta').write_text(
        script_meta('a8410300000000000000000000000012'))

    fixtures = [
        ('mono_dc.wav', [0.5], 'a8410300000000000000000000000020', 0),
        ('stereo_dc.wav', [0.6, 0.2], 'a8410300000000000000000000000021', 0),
        ('ambi4ch.wav', [0.4, 0.2, 0.1, 0.3], 'a8410300000000000000000000000022', 1),
        ('plain4ch.wav', [0.4, 0.2, 0.1, 0.3], 'a8410300000000000000000000000023', 0),
    ]
    for name, ch, guid, ambi in fixtures:
        write_wav(AUDIO / name, ch)
        (AUDIO / f'{name}.meta').write_text(audio_meta(guid, ambisonic=ambi))


if __name__ == '__main__':
    main()
