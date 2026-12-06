using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Threading;
using Unity.Collections;
using UnityEngine;

public class StreamCompletionProbe : MonoBehaviour
{
    const int Rate = 48000;
    const int Frames = 1024;
    const int SettleMs = 40;

    readonly List<string> rows = new List<string>();
    readonly List<string> capturedLogs = new List<string>();
    AudioConfiguration config;
    NativeArray<float> buffer;
    string outputDir;

    static string Esc(string s)
    {
        if (s == null) return "";
        return s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "").Replace("\n", "\\n");
    }

    void OnLog(string condition, string stackTrace, LogType type)
    {
        capturedLogs.Add(type + ":" + condition);
    }

    string TakeLog()
    {
        string result = capturedLogs.Count > 0 ? capturedLogs[capturedLogs.Count - 1] : "";
        capturedLogs.Clear();
        return result;
    }

    void Row(string key, string jsonValue) => rows.Add("\"" + key + "\":" + jsonValue);
    void RowStr(string key, string value) => Row(key, "\"" + Esc(value) + "\"");
    void RowInt(string key, int value) => Row(key, value.ToString());
    void RowBool(string key, bool value) => Row(key, value ? "true" : "false");

    void State(string key, AudioSource source, AudioClip clip)
    {
        Row(key, "{\"playing\":" + (source.isPlaying ? 1 : 0)
            + ",\"sample\":" + source.timeSamples
            + ",\"timeBits\":" + BitConverter.SingleToInt32Bits(source.time)
            + ",\"load\":" + (int)clip.loadState + "}");
    }

    float Peak()
    {
        float p = 0f;
        for (int i = 0; i < buffer.Length; i++)
        {
            float a = Math.Abs(buffer[i]);
            if (a > p) p = a;
        }
        return p;
    }

    void ResetRenderer()
    {
        if (!AudioSettings.Reset(config)) throw new Exception("AudioSettings.Reset failed");
        if (!AudioRenderer.Start()) throw new Exception("AudioRenderer.Start failed");
    }

    IEnumerator RecordBlocks(string key, AudioSource source, AudioClip clip, int blocks, bool savePcm)
    {
        BinaryWriter writer = savePcm ? new BinaryWriter(File.Create(Path.Combine(outputDir, key + ".f32"))) : null;
        try
        {
            for (int i = 0; i < blocks; i++)
            {
                yield return null;
                Thread.Sleep(SettleMs);
                State(key + ".before." + i, source, clip);
                if (!AudioRenderer.Render(buffer)) throw new Exception("AudioRenderer.Render failed");
                Thread.Sleep(SettleMs);
                State(key + ".render." + i, source, clip);
                RowBool(key + ".audible." + i, Peak() > 0.01f);
                if (writer != null)
                    foreach (float s in buffer) writer.Write(s);
            }
        }
        finally { writer?.Dispose(); }
        if (savePcm)
            Row(key, "{\"file\":\"" + key + ".f32\",\"frames\":" + (blocks * Frames) + ",\"channels\":2}");
    }

    IEnumerator Start()
    {
        Application.logMessageReceived += OnLog;
        config = AudioSettings.GetConfiguration();
        config.sampleRate = Rate;
        config.dspBufferSize = Frames;
        config.speakerMode = AudioSpeakerMode.Stereo;
        if (!AudioSettings.Reset(config)) throw new Exception("Initial Reset failed");
        Time.captureDeltaTime = (float)Frames / Rate;

        RowStr("release", Application.unityVersion);
        RowInt("rate", Rate);

        gameObject.AddComponent<AudioListener>();
        var source = gameObject.AddComponent<AudioSource>();
        var auxGo = new GameObject("aux_source");
        var source2 = auxGo.AddComponent<AudioSource>();
        source.playOnAwake = false;
        source2.playOnAwake = false;

        buffer = new NativeArray<float>(Frames * 2, Allocator.Persistent);
        if (!AudioRenderer.Start()) throw new Exception("AudioRenderer.Start failed");
        outputDir = Environment.GetEnvironmentVariable("P057_OUT");
        Directory.CreateDirectory(outputDir);

        string[] allClips =
        {
            "pcm_long", "pcm_48_below", "pcm_48_at", "pcm_44_below", "pcm_44_at",
            "vorbis_long", "vorbis_short", "vorbis_decomp", "vorbis_cim",
            "adpcm_long", "adpcm_short",
            "vorbis_4ch_cim", "vorbis_4ch_stream_short", "pcm_4ch_cim"
        };

        // 1. Asset metadata, <0.5s & >=3ch boundaries, GetData/SetData, and Stop release.
        foreach (string name in allClips)
        {
            var clip = Resources.Load<AudioClip>(name);
            string k = "asset." + name;
            RowInt(k + ".samples", clip.samples);
            RowInt(k + ".channels", clip.channels);
            RowInt(k + ".frequency", clip.frequency);
            RowInt(k + ".loadType", (int)clip.loadType);
            RowInt(k + ".initLoad", (int)clip.loadState);

            capturedLogs.Clear();
            float[] scratch = new float[clip.channels];
            bool gd = clip.GetData(scratch, 0);
            RowBool(k + ".getData", gd);
            RowStr(k + ".getDataLog", TakeLog());
            RowInt(k + ".afterGetDataLoad", (int)clip.loadState);

            float originalSample0 = scratch[0];
            scratch[0] = 0.125f;
            capturedLogs.Clear();
            bool sd = clip.SetData(scratch, 0);
            RowBool(k + ".setData", sd);
            RowStr(k + ".setDataLog", TakeLog());
            if (sd)
            {
                float[] verifyBuf = new float[clip.channels];
                bool gdVerify = clip.GetData(verifyBuf, 0);
                RowBool(k + ".setDataVerifyGet", gdVerify);
                RowInt(k + ".setDataReadBackBits", BitConverter.SingleToInt32Bits(verifyBuf[0]));
                scratch[0] = originalSample0;
                clip.SetData(scratch, 0);
            }

            source.clip = clip;
            source.loop = false;
            source.pitch = 1f;
            source.Play();
            RowInt(k + ".loadAfterPlay", (int)clip.loadState);
            source.Stop();
            RowInt(k + ".loadAfterStop", (int)clip.loadState);
            source.clip = null;
        }

        // 1b. Explicit UnloadAudioData on instantiated clones with shared references.
        foreach (string name in new[] { "vorbis_4ch_cim", "pcm_4ch_cim", "pcm_long", "pcm_48_below", "vorbis_short" })
        {
            var orig = Resources.Load<AudioClip>(name);
            orig.LoadAudioData();
            var clone = Instantiate(orig);
            string uk = "unload.clone." + name;
            RowInt(uk + ".origBefore", (int)orig.loadState);
            RowInt(uk + ".cloneBefore", (int)clone.loadState);
            bool unloaded = clone.UnloadAudioData();
            RowBool(uk + ".ret", unloaded);
            RowInt(uk + ".origAfter", (int)orig.loadState);
            RowInt(uk + ".cloneAfter", (int)clone.loadState);
            Destroy(clone);
        }

        // 2. Settled compressed & PCM completion clocks + automatic loadState transitions.
        var clockCases = new (string key, string clipName, string mode, int seek, int blocks, bool savePcm)[]
        {
            ("clock.vorbis_long.once", "vorbis_long", "once", -1, 38, false),
            ("clock.adpcm_long.once", "adpcm_long", "once", -1, 38, false),
            ("clock.vorbis_long.loop", "vorbis_long", "loop", -1, 38, false),
            ("clock.vorbis_long.delayed", "vorbis_long", "delayed", -1, 8, false),
            ("clock.vorbis_long.sched_end", "vorbis_long", "sched_end", -1, 10, false),
            ("clock.vorbis_long.pitch2", "vorbis_long", "pitch2", -1, 20, false),
            ("clock.vorbis_short.once", "vorbis_short", "once", -1, 14, false),
            ("clock.vorbis_4ch_cim.once", "vorbis_4ch_cim", "once", 31904, 7, false),
            ("clock.vorbis_4ch_stream_short.once", "vorbis_4ch_stream_short", "once", -1, 14, false),
            ("clock.pcm_4ch_cim.once", "pcm_4ch_cim", "once", 31904, 7, false),
            ("clock.pcm_48_below.once", "pcm_48_below", "once", 20000, 7, true),
            ("clock.pcm_48_at.once", "pcm_48_at", "once", 20000, 7, true),
        };

        foreach (var c in clockCases)
        {
            ResetRenderer();
            var clip = Resources.Load<AudioClip>(c.clipName);
            source.clip = clip;
            source.loop = c.mode == "loop";
            source.pitch = c.mode == "pitch2" ? 2f : 1f;
            if (c.seek >= 0) source.timeSamples = c.seek;
            if (c.mode == "delayed")
            {
                source.PlayDelayed((3 * Frames + 0.25f) / Rate);
            }
            else if (c.mode == "sched_end")
            {
                double start = (Math.Round(AudioSettings.dspTime * Rate) + 2 * Frames + 0.25) / Rate;
                source.PlayScheduled(start);
                source.SetScheduledEndTime(start + 4 * (double)Frames / Rate);
            }
            else
            {
                source.Play();
            }
            State(c.key + ".requested", source, clip);
            yield return StartCoroutine(RecordBlocks(c.key, source, clip, c.blocks, c.savePcm));
            source.Stop();
            State(c.key + ".stopped", source, clip);
        }

        // 3. Seek restoration (before play and during play) + Stop clears saved seek.
        var seekCases = new (string key, string clipName, bool during, int seek, bool savePcm)[]
        {
            ("seek.before.vorbis_long", "vorbis_long", false, 31904, false),
            ("seek.during.vorbis_long", "vorbis_long", true, 31904, false),
            ("seek.before.pcm_long", "pcm_long", false, 31904, true),
            ("seek.before.vorbis_decomp", "vorbis_decomp", false, 31904, false),
            ("seek.before.pcm_48_below", "pcm_48_below", false, 20000, false),
        };
        foreach (var c in seekCases)
        {
            ResetRenderer();
            var clip = Resources.Load<AudioClip>(c.clipName);
            source.clip = clip;
            source.loop = false;
            source.pitch = 1f;
            if (!c.during) source.timeSamples = c.seek;
            source.Play();
            if (c.during) source.timeSamples = c.seek;
            yield return StartCoroutine(RecordBlocks(c.key, source, clip, 6, c.savePcm));
            source.Stop();
            State(c.key + ".stopped", source, clip);
        }
        // 3b. Replacing clip after natural completion clears restored seek so a shorter clip plays from 0.
        {
            ResetRenderer();
            var clipA = Resources.Load<AudioClip>("pcm_long");
            var clipB = Resources.Load<AudioClip>("pcm_48_below");
            source.clip = clipA;
            source.loop = false;
            source.pitch = 1f;
            source.timeSamples = 31904;
            source.Play();
            yield return StartCoroutine(RecordBlocks("seek.replace.clipA", source, clipA, 5, false));
            source.clip = clipB;
            State("seek.replace.afterAssign", source, clipB);
            source.Play();
            yield return StartCoroutine(RecordBlocks("seek.replace.clipB", source, clipB, 3, true));
            source.Stop();
            State("seek.replace.stopped", source, clipB);
        }

        // 4. PlayOneShot natural completion (b35 audible -> b36 loadState Unloaded while isPlaying=1 -> b37 isPlaying=0).
        foreach (var c in new (string key, string clipName, int blocks, bool savePcm)[]
        {
            ("oneshot.vorbis_long", "vorbis_long", 39, false),
            ("oneshot.pcm_long", "pcm_long", 39, true),
            ("oneshot.vorbis_short", "vorbis_short", 15, false),
        })
        {
            ResetRenderer();
            var clip = Resources.Load<AudioClip>(c.clipName);
            source.clip = null;
            source.loop = false;
            source.pitch = 1f;
            source.PlayOneShot(clip);
            State(c.key + ".requested", source, clip);
            yield return StartCoroutine(RecordBlocks(c.key, source, clip, c.blocks, c.savePcm));
            source.Stop();
        }

        // 5. Overlapping stream-buffer ownership across two sources.
        {
            ResetRenderer();
            var clip = Resources.Load<AudioClip>("vorbis_long");
            source.clip = clip; source.loop = false; source.pitch = 1f;
            source2.clip = clip; source2.loop = false; source2.pitch = 1f;
            source.Play();
            for (int i = 0; i < 43; i++)
            {
                if (i == 5) source2.Play();
                yield return null;
                Thread.Sleep(SettleMs);
                Row("overlap.a.before." + i, "{\"s1\":" + (source.isPlaying ? 1 : 0)
                    + ",\"s2\":" + (source2.isPlaying ? 1 : 0) + ",\"load\":" + (int)clip.loadState + "}");
                if (!AudioRenderer.Render(buffer)) throw new Exception("AudioRenderer.Render failed");
                Thread.Sleep(SettleMs);
                Row("overlap.a.render." + i, "{\"s1\":" + (source.isPlaying ? 1 : 0)
                    + ",\"s2\":" + (source2.isPlaying ? 1 : 0) + ",\"load\":" + (int)clip.loadState + "}");
            }
            source.Stop(); source2.Stop();
        }
        {
            ResetRenderer();
            var clip = Resources.Load<AudioClip>("vorbis_long");
            source.clip = clip; source.loop = false; source.pitch = 1f;
            source2.clip = clip; source2.loop = false; source2.pitch = 1f;
            source.Play();
            for (int i = 0; i < 10; i++)
            {
                if (i == 2)
                {
                    source2.Play();
                    double endAt = (Math.Round(AudioSettings.dspTime * Rate) + 3 * Frames + 0.25) / Rate;
                    source2.SetScheduledEndTime(endAt);
                }
                yield return null;
                Thread.Sleep(SettleMs);
                Row("overlap.b.before." + i, "{\"s1\":" + (source.isPlaying ? 1 : 0)
                    + ",\"s2\":" + (source2.isPlaying ? 1 : 0) + ",\"load\":" + (int)clip.loadState + "}");
                if (!AudioRenderer.Render(buffer)) throw new Exception("AudioRenderer.Render failed");
                Thread.Sleep(SettleMs);
                Row("overlap.b.render." + i, "{\"s1\":" + (source.isPlaying ? 1 : 0)
                    + ",\"s2\":" + (source2.isPlaying ? 1 : 0) + ",\"load\":" + (int)clip.loadState + "}");
            }
            source.Stop(); source2.Stop();
        }

        // 6. Negative pitch rejection and pre-assigned negative pitch forward playback.
        foreach (string name in new[] { "vorbis_long", "vorbis_short", "adpcm_long", "vorbis_cim", "pcm_long", "vorbis_decomp" })
        {
            ResetRenderer();
            var clip = Resources.Load<AudioClip>(name);
            source.clip = clip;
            source.pitch = 1f;
            capturedLogs.Clear();
            source.pitch = -1f;
            Row("negpitch.set." + name + ".pitchBits", BitConverter.SingleToInt32Bits(source.pitch).ToString());
            RowStr("negpitch.set." + name + ".log", TakeLog());
            source.pitch = 1f;
            source.clip = null;
        }
        {
            ResetRenderer();
            var clip = Resources.Load<AudioClip>("vorbis_long");
            source.clip = null;
            source.pitch = -2f;
            Row("negpitch.preassign.pitchNoClipBits", BitConverter.SingleToInt32Bits(source.pitch).ToString());
            source.clip = clip;
            Row("negpitch.preassign.pitchAfterAssignBits", BitConverter.SingleToInt32Bits(source.pitch).ToString());
            capturedLogs.Clear();
            source.Play();
            RowStr("negpitch.preassign.playLog", TakeLog());
            yield return StartCoroutine(RecordBlocks("negpitch.preassign", source, clip, 3, false));
            source.Stop();
            source.pitch = 1f;
        }
        // 6b. Cross-format PlayOneShot under negative pitch: pitch direction is per-clip.
        {
            ResetRenderer();
            var vorbisClip = Resources.Load<AudioClip>("vorbis_long");
            var pcmClip = Resources.Load<AudioClip>("pcm_48_below");
            source.clip = null;
            source.pitch = -2f;
            source.clip = vorbisClip;
            capturedLogs.Clear();
            source.PlayOneShot(pcmClip);
            RowStr("negpitch.oneshot.pcm_on_vorbis.log", TakeLog());
            yield return StartCoroutine(RecordBlocks("negpitch.oneshot.pcm_on_vorbis", source, pcmClip, 15, true));
            source.Stop();
            source.pitch = 1f;
        }
        {
            ResetRenderer();
            var pcmClip = Resources.Load<AudioClip>("pcm_48_below");
            var vorbisShort = Resources.Load<AudioClip>("vorbis_short");
            source.clip = pcmClip;
            source.pitch = -2f;
            capturedLogs.Clear();
            source.PlayOneShot(vorbisShort);
            RowStr("negpitch.oneshot.vorbis_on_pcm.log", TakeLog());
            yield return StartCoroutine(RecordBlocks("negpitch.oneshot.vorbis_on_pcm", source, vorbisShort, 15, false));
            source.Stop();
            source.pitch = 1f;
        }

        // 7. Script-created AudioClip.Create(..., stream: true) completion and loop wrap with seek.
        foreach (bool loop in new[] { false, true })
        {
            ResetRenderer();
            int cursor = 0;
            var userClip = AudioClip.Create("user_stream", 11265, 1, Rate, true,
                data =>
                {
                    for (int i = 0; i < data.Length; i++)
                    {
                        data[i] = 0.25f * (float)Math.Sin(2.0 * Math.PI * 440.0 * cursor / Rate);
                        cursor = (cursor + 1) % 11265;
                    }
                },
                pos => { cursor = pos; });
            source.clip = userClip;
            source.loop = loop;
            source.pitch = 1f;
            source.timeSamples = 4096;
            source.Play();
            string key = loop ? "userstream.loop" : "userstream.once";
            yield return StartCoroutine(RecordBlocks(key, source, userClip, 10, true));
            source.Stop();
            State(key + ".stopped", source, userClip);
            Destroy(userClip);
        }

        Application.logMessageReceived -= OnLog;
        AudioRenderer.Stop();
        buffer.Dispose();
        Destroy(auxGo);
        File.WriteAllText(Path.Combine(outputDir, "capture.json"), "{" + string.Join(",", rows) + "}\n");
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }
}
