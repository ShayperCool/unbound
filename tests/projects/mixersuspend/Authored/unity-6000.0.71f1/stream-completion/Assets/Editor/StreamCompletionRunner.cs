using System;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class StreamCompletionRunner
{
    static void WriteWav(string path, int frames, int channels, int frequency)
    {
        int bytes = frames * channels * 2;
        using var w = new BinaryWriter(File.Create(path));
        w.Write(Encoding.ASCII.GetBytes("RIFF"));
        w.Write(36 + bytes);
        w.Write(Encoding.ASCII.GetBytes("WAVEfmt "));
        w.Write(16);
        w.Write((short)1);
        w.Write((short)channels);
        w.Write(frequency);
        w.Write(frequency * channels * 2);
        w.Write((short)(channels * 2));
        w.Write((short)16);
        w.Write(Encoding.ASCII.GetBytes("data"));
        w.Write(bytes);
        for (int i = 0; i < frames; i++)
        {
            double phase = 2.0 * Math.PI * 440.0 * i / frequency;
            for (int c = 0; c < channels; c++)
            {
                double s = Math.Sin(phase + c * 0.5) * 0.25;
                w.Write((short)Math.Round(s * 32767.0));
            }
        }
    }

    static void Import(string name, int frames, int channels, int frequency,
        AudioClipLoadType loadType, AudioCompressionFormat format, bool preload)
    {
        string path = "Assets/Resources/" + name + ".wav";
        WriteWav(path, frames, channels, frequency);
        AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceSynchronousImport);
        var importer = (AudioImporter)AssetImporter.GetAtPath(path);
        var settings = importer.defaultSampleSettings;
        settings.preloadAudioData = preload;
        settings.loadType = loadType;
        settings.compressionFormat = format;
        settings.quality = 1f;
        importer.defaultSampleSettings = settings;
        importer.SaveAndReimport();
    }

    public static void Record()
    {
        Directory.CreateDirectory("Assets/Resources");
        Import("pcm_long", 36000, 2, 48000, AudioClipLoadType.Streaming, AudioCompressionFormat.PCM, false);
        Import("pcm_48_below", 23999, 2, 48000, AudioClipLoadType.Streaming, AudioCompressionFormat.PCM, true);
        Import("pcm_48_at", 24000, 2, 48000, AudioClipLoadType.Streaming, AudioCompressionFormat.PCM, true);
        Import("pcm_44_below", 22049, 2, 44100, AudioClipLoadType.Streaming, AudioCompressionFormat.PCM, true);
        Import("pcm_44_at", 22050, 2, 44100, AudioClipLoadType.Streaming, AudioCompressionFormat.PCM, true);
        Import("vorbis_long", 36000, 2, 48000, AudioClipLoadType.Streaming, AudioCompressionFormat.Vorbis, true);
        Import("vorbis_short", 11265, 1, 48000, AudioClipLoadType.Streaming, AudioCompressionFormat.Vorbis, true);
        Import("vorbis_decomp", 36000, 2, 48000, AudioClipLoadType.DecompressOnLoad, AudioCompressionFormat.Vorbis, true);
        Import("vorbis_cim", 36000, 2, 48000, AudioClipLoadType.CompressedInMemory, AudioCompressionFormat.Vorbis, true);
        Import("adpcm_long", 36000, 2, 48000, AudioClipLoadType.Streaming, AudioCompressionFormat.ADPCM, true);
        Import("adpcm_short", 11265, 1, 48000, AudioClipLoadType.Streaming, AudioCompressionFormat.ADPCM, true);
        Import("vorbis_4ch_cim", 36000, 4, 48000, AudioClipLoadType.CompressedInMemory, AudioCompressionFormat.Vorbis, true);
        Import("vorbis_4ch_stream_short", 11265, 4, 48000, AudioClipLoadType.Streaming, AudioCompressionFormat.Vorbis, true);
        Import("pcm_4ch_cim", 36000, 4, 48000, AudioClipLoadType.CompressedInMemory, AudioCompressionFormat.PCM, true);

        EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        new GameObject("stream_completion").AddComponent<StreamCompletionProbe>();
        Directory.CreateDirectory("Assets/Scenes");
        EditorSceneManager.SaveScene(UnityEngine.SceneManagement.SceneManager.GetActiveScene(),
            "Assets/Scenes/StreamCompletion.unity");
        AssetDatabase.SaveAssets();
        EditorApplication.EnterPlaymode();
    }
}
