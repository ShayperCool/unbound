using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Measures native audio spatializer and ambisonic decoder plugins (AudioPluginInterface.h):
/// - Plugin discovery (AudioPlugin prefix vs non-prefix, plain effect exclusion)
/// - AudioSettings.GetSpatializerPluginNames / GetSpatializerPluginName / SetSpatializerPluginName
/// - AudioSource.SetSpatializerFloat / GetSpatializerFloat (defaults, clamping, out-of-range,
///   before/during/after playback, spatialize=false vs true, plugin switching & clearing)
/// - UnityAudioEffectState & UnityAudioSpatializerData fields (matrices, spatialblend, spread,
///   stereopan, reverbzonemix, minDistance, maxDistance, inchannels, outchannels)
/// - AudioSource.spatializePostEffects ordering relative to OnAudioFilterRead
/// - AppliesDistanceAttenuation & distanceattenuationcallback behavior
/// - Ambisonic decoder plugin (IsAmbisonicDecoder | UseOutputChannelCount), ambisonic clip vs
///   non-ambisonic clip, SetAmbisonicDecoderFloat / GetAmbisonicDecoderFloat,
///   UnityAudioAmbisonicData fields (ambisonicOutChannels, volume, mute, matrices) and interaction
///   with AudioSource.spatialize.
/// </summary>
public sealed class AudioSpatializerProbe : MonoBehaviour
{
    [StructLayout(LayoutKind.Sequential)]
    struct ProbeStats
    {
        public int creates;
        public int releases;
        public int resets;
        public int process_calls;
        public int set_calls;
        public int get_calls;
        public int attn_calls;
        public uint structsize;
        public uint samplerate;
        public uint dspbuffersize;
        public uint hostapiversion;
        public uint state_flags;
        public int inchannels;
        public int outchannels;
        public uint length;
        public int has_spatializerdata;
        public int has_ambisonicdata;
        public int ambisonic_out_channels;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
        public float[] listenermatrix;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
        public float[] sourcematrix;
        public float spatialblend;
        public float reverbzonemix;
        public float spread;
        public float stereopan;
        public float minDistance;
        public float maxDistance;
        public float volume;
        public float attn_distance_in;
        public float attn_in;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 4)]
        public float[] in_ch_max;
        public float last_param0;
        public float last_param1;
    }

    [DllImport("AudioPluginSpatializerProbe")]
    static extern void probe_reset_stats(int kind);

    [DllImport("AudioPluginSpatializerProbe")]
    static extern void probe_get_stats(int kind, ref ProbeStats stats);

    // The discovery controls' libraries (run.py LIBRARIES), first called after the startup names.
    [DllImport("NonAudioPrefixProbe", EntryPoint = "probe_extra_ping")]
    static extern int NonPrefixPing();

    [DllImport("PreloadOnlyProbe", EntryPoint = "probe_extra_ping")]
    static extern int PreloadOnlyPing();

    [DllImport("AudioPluginLazyProbe", EntryPoint = "probe_extra_ping")]
    static extern int LibPrefixPing();

    [DllImport("AudioPluginBareProbe", EntryPoint = "probe_extra_ping")]
    static extern int BarePrefixPing();

    [DllImport("audiopluginLowerProbe", EntryPoint = "probe_extra_ping")]
    static extern int LowerPrefixPing();

    sealed class FilterSpy : MonoBehaviour
    {
        public volatile int Calls;
        public volatile int LastChannels;
        public float MaxAbsL;
        public float MaxAbsR;
        public float Scale = 0.5f;

        public void Clear()
        {
            Calls = 0;
            LastChannels = 0;
            MaxAbsL = 0f;
            MaxAbsR = 0f;
        }

        void OnAudioFilterRead(float[] data, int channels)
        {
            Calls++;
            LastChannels = channels;
            int frames = channels > 0 ? data.Length / channels : 0;
            float ml = 0f, mr = 0f;
            for (int i = 0; i < frames; i++)
            {
                float l = data[i * channels];
                float r = channels > 1 ? data[i * channels + 1] : l;
                if (Mathf.Abs(l) > ml) ml = Mathf.Abs(l);
                if (Mathf.Abs(r) > mr) mr = Mathf.Abs(r);
                data[i * channels] = l * Scale;
                if (channels > 1) data[i * channels + 1] = r * Scale;
            }
            if (ml > MaxAbsL) MaxAbsL = ml;
            if (mr > MaxAbsR) MaxAbsR = mr;
        }
    }

    StringBuilder m_Output;
    string m_Directory;
    int m_ConfigChangedCount;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("AUDIO_SPATIALIZER_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var probe = new GameObject("AudioSpatializerProbe").AddComponent<AudioSpatializerProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
    }

    void Put(string key, object value) =>
        m_Output.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(value)).Append("}\n");

    void PutArr(string key, params object[] values) => Put(key, values);

    static ProbeStats ReadStats(int kind)
    {
        var st = new ProbeStats
        {
            listenermatrix = new float[16],
            sourcematrix = new float[16],
            in_ch_max = new float[4],
        };
        probe_get_stats(kind, ref st);
        return st;
    }

    static double R(double v, int digits = 4) => Math.Round(v, digits);

    static double[] RArr(float[] arr, int digits = 4)
    {
        var res = new double[arr.Length];
        for (int i = 0; i < arr.Length; i++) res[i] = Math.Round(arr[i], digits);
        return res;
    }

    static void RenderBlocks(int blocks, int blockFrames, out float steadyL, out float steadyR, out float peakL, out float peakR)
    {
        int ch = AudioRenderer.GetSampleCountForCaptureFrame() > 0 ? 2 : 2;
        using (var buf = new NativeArray<float>(blockFrames * ch, Allocator.Temp))
        {
            steadyL = 0f;
            steadyR = 0f;
            peakL = 0f;
            peakR = 0f;
            for (int b = 0; b < blocks; b++)
            {
                AudioRenderer.Render(buf);
                float sumL = 0f, sumR = 0f;
                for (int i = 0; i < blockFrames; i++)
                {
                    float l = buf[i * ch];
                    float r = buf[i * ch + 1];
                    if (Mathf.Abs(l) > peakL) peakL = Mathf.Abs(l);
                    if (Mathf.Abs(r) > peakR) peakR = Mathf.Abs(r);
                    sumL += l;
                    sumR += r;
                }
                if (b == blocks - 1)
                {
                    steadyL = sumL / blockFrames;
                    steadyR = sumR / blockFrames;
                }
            }
        }
    }

    /// <summary>Renders <paramref name="blocks"/> blocks and returns how many frames carry
    /// sound (either channel above 1e-4), the first and the last of them (-1 when none), counted
    /// from the first rendered frame.</summary>
    static object[] RenderSpan(int blocks, int blockFrames)
    {
        const int ch = 2;
        int count = 0, first = -1, last = -1;
        using (var buf = new NativeArray<float>(blockFrames * ch, Allocator.Temp))
        {
            for (int b = 0; b < blocks; b++)
            {
                AudioRenderer.Render(buf);
                for (int i = 0; i < blockFrames; i++)
                {
                    if (Mathf.Abs(buf[i * ch]) <= 1e-4f && Mathf.Abs(buf[i * ch + 1]) <= 1e-4f) continue;
                    int frame = b * blockFrames + i;
                    count++;
                    if (first < 0) first = frame;
                    last = frame;
                }
            }
        }
        return new object[] { count, first, last };
    }

    IEnumerator Start()
    {
        yield return null;
        yield return null;

        AudioSettings.OnAudioConfigurationChanged += _ => m_ConfigChangedCount++;

        // Start AudioRenderer first (which also ensures newly imported native audio plugins
        // are initialized on fresh project copies) and verify AudioSettings spatializer APIs.
        var listenerGo = new GameObject("Listener");
        listenerGo.transform.position = new Vector3(1f, 2f, 3f);
        listenerGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        listenerGo.AddComponent<AudioListener>();

        var cfg = AudioSettings.GetConfiguration();
        int blockFrames = cfg.dspBufferSize > 0 ? cfg.dspBufferSize : 1024;
        PutArr("env", cfg.sampleRate, blockFrames, (int)cfg.speakerMode);

        bool rendererStarted = AudioRenderer.Start();
        Put("renderer.started", rendererStarted);
        yield return null;

        // 1. Discovery & AudioSettings spatializer plugin APIs
        var names = AudioSettings.GetSpatializerPluginNames();
        Array.Sort(names, StringComparer.Ordinal);
        Put("settings.names", names);
        Put("settings.initial_name", AudioSettings.GetSpatializerPluginName());

        // A script's first call into each extra library, then the names again.
        PutArr("settings.extra_pings", NonPrefixPing(), PreloadOnlyPing(), LibPrefixPing(),
            BarePrefixPing(), LowerPrefixPing());
        var namesAfterCalls = AudioSettings.GetSpatializerPluginNames();
        Array.Sort(namesAfterCalls, StringComparer.Ordinal);
        Put("settings.names_after_calls", namesAfterCalls);

        Put("settings.set_invalid", TrySetSpat("NoSuchPlugin"));
        Put("settings.set_ambisonic_as_spat", TrySetSpat("ProbeAmbisonic"));
        Put("settings.set_plain_as_spat", TrySetSpat("ProbePlainEffect"));

        int cfgBefore = m_ConfigChangedCount;
        Put("settings.set_empty", TrySetSpat(""));
        Put("settings.after_empty", AudioSettings.GetSpatializerPluginName());
        Put("settings.set_null", TrySetSpat(null));
        Put("settings.after_null", AudioSettings.GetSpatializerPluginName());
        Put("settings.set_valid", TrySetSpat("ProbeSpatializer"));
        Put("settings.after_valid", AudioSettings.GetSpatializerPluginName());
        Put("settings.config_changed_on_set", m_ConfigChangedCount - cfgBefore);

        // Load test clips
        var monoDc = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/mono_dc.wav");
        var stereoDc = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/stereo_dc.wav");
        var ambi4ch = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/ambi4ch.wav");
        var plain4ch = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/plain4ch.wav");
        PutArr("clips.meta",
            monoDc != null ? monoDc.channels : -1,
            stereoDc != null ? stereoDc.channels : -1,
            ambi4ch != null ? ambi4ch.channels : -1,
            ambi4ch != null && ambi4ch.ambisonic,
            plain4ch != null ? plain4ch.channels : -1,
            plain4ch != null && plain4ch.ambisonic);

        // 2. Spatializer parameter API before Play, spatialize=false vs true
        var srcGo = new GameObject("SpatSource");
        srcGo.transform.position = new Vector3(4f, 6f, 3f);
        srcGo.transform.rotation = Quaternion.Euler(0f, 45f, 0f);
        var src = srcGo.AddComponent<AudioSource>();
        src.clip = monoDc;
        src.loop = true;
        src.volume = 0.8f;
        src.spatialBlend = 0.75f;
        src.spread = 45f;
        src.panStereo = -0.25f;
        src.reverbZoneMix = 0.8f;
        src.minDistance = 2f;
        src.maxDistance = 50f;
        src.rolloffMode = AudioRolloffMode.Linear;
        src.spatialize = false;

        bool g0f = src.GetSpatializerFloat(0, out float v0f);
        bool s0f = src.SetSpatializerFloat(0, 1.25f);
        bool g0f2 = src.GetSpatializerFloat(0, out float v0f2);
        PutArr("spat.param_spatialize_false", g0f, R(v0f), s0f, g0f2, R(v0f2));

        probe_reset_stats(0);
        src.spatialize = true;
        bool g0t = src.GetSpatializerFloat(0, out float v0t);
        bool g1t = src.GetSpatializerFloat(1, out float v1t);
        bool gNeg = src.GetSpatializerFloat(-1, out float vNeg);
        bool gOob = src.GetSpatializerFloat(2, out float vOob);
        bool sNeg = src.SetSpatializerFloat(-1, 1f);
        bool sOob = src.SetSpatializerFloat(2, 1f);
        bool sOverMax = src.SetSpatializerFloat(0, 10f);
        bool gOverMax = src.GetSpatializerFloat(0, out float vOverMax);
        bool sSet0 = src.SetSpatializerFloat(0, 0.9f);
        bool sSet1 = src.SetSpatializerFloat(1, 0.3f);
        bool gAfterSet0 = src.GetSpatializerFloat(0, out float vAfterSet0);
        bool gAfterSet1 = src.GetSpatializerFloat(1, out float vAfterSet1);
        PutArr("spat.param_before_play", g0t, R(v0t), g1t, R(v1t), gNeg, R(vNeg), gOob, R(vOob),
            sNeg, sOob, sOverMax, gOverMax, R(vOverMax), sSet0, sSet1, gAfterSet0, R(vAfterSet0), gAfterSet1, R(vAfterSet1));

        src.Play();
        yield return null;
        RenderBlocks(6, blockFrames, out float spL, out float spR, out float spPeakL, out float spPeakR);
        var stSpat = ReadStats(0);

        bool gPlay0 = src.GetSpatializerFloat(0, out float vPlay0);
        bool gPlay1 = src.GetSpatializerFloat(1, out float vPlay1);
        PutArr("spat.play_params", gPlay0, R(vPlay0), gPlay1, R(vPlay1));
        PutArr("spat.play_state",
            stSpat.creates > 0, stSpat.process_calls > 0,
            stSpat.structsize, stSpat.samplerate, stSpat.dspbuffersize,
            stSpat.hostapiversion, stSpat.inchannels, stSpat.outchannels, stSpat.length,
            stSpat.has_spatializerdata, stSpat.has_ambisonicdata);
        Put("spat.listenermatrix", RArr(stSpat.listenermatrix, 3));
        Put("spat.sourcematrix", RArr(stSpat.sourcematrix, 3));
        PutArr("spat.data_fields",
            R(stSpat.spatialblend), R(stSpat.reverbzonemix), R(stSpat.spread),
            R(stSpat.stereopan), R(stSpat.minDistance), R(stSpat.maxDistance));
        PutArr("spat.play_audio",
            R(stSpat.in_ch_max[0], 3), R(stSpat.in_ch_max[1], 3),
            R(spL, 3), R(spR, 3), R(spPeakL, 3), R(spPeakR, 3));

        // Live parameter change while playing
        src.SetSpatializerFloat(0, 1.5f);
        src.SetSpatializerFloat(1, -0.5f);
        yield return null;
        RenderBlocks(4, blockFrames, out float liveL, out float liveR, out _, out _);
        PutArr("spat.live_param_audio", R(liveL, 3), R(liveR, 3));

        src.Stop();
        yield return null;
        RenderBlocks(2, blockFrames, out _, out _, out _, out _);
        bool gAfterStop = src.GetSpatializerFloat(0, out float vAfterStop);
        PutArr("spat.param_after_stop", gAfterStop, R(vAfterStop));

        // 3. spatializePostEffects ordering relative to OnAudioFilterRead
        var spy = srcGo.AddComponent<FilterSpy>();
        src.volume = 1f;
        src.spatialBlend = 1f;
        src.minDistance = 100f;
        src.maxDistance = 200f;
        src.SetSpatializerFloat(0, 0.5f);
        src.SetSpatializerFloat(1, 0.5f);

        spy.Clear();
        src.spatializePostEffects = false;
        src.Play();
        yield return null;
        RenderBlocks(5, blockFrames, out float preL, out float preR, out _, out _);
        PutArr("spat.post_effects_false", spy.Calls > 0, spy.LastChannels,
            R(spy.MaxAbsL, 3), R(spy.MaxAbsR, 3), R(preL, 3), R(preR, 3));
        src.Stop();
        yield return null;
        RenderBlocks(2, blockFrames, out _, out _, out _, out _);

        spy.Clear();
        src.spatializePostEffects = true;
        src.Play();
        yield return null;
        RenderBlocks(5, blockFrames, out float postL, out float postR, out _, out _);
        PutArr("spat.post_effects_true", spy.Calls > 0, spy.LastChannels,
            R(spy.MaxAbsL, 3), R(spy.MaxAbsR, 3), R(postL, 3), R(postR, 3));
        src.Stop();
        DestroyImmediate(spy);
        yield return null;
        RenderBlocks(2, blockFrames, out _, out _, out _, out _);

        // 4. AppliesDistanceAttenuation & distanceattenuationcallback
        // Listener at (1,2,3), source at (6,2,3) -> distance = 5.0
        // Linear rolloff min=2, max=12 -> Unity attenuation = 1 - (5-2)/(12-2) = 0.7
        srcGo.transform.position = new Vector3(6f, 2f, 3f);
        src.volume = 1f;
        src.spatialBlend = 1f;
        src.minDistance = 2f;
        src.maxDistance = 12f;
        src.rolloffMode = AudioRolloffMode.Linear;
        src.spatializePostEffects = false;

        // First with ProbeSpatializer (no AppliesDistanceAttenuation)
        probe_reset_stats(0);
        src.SetSpatializerFloat(0, 1.0f);
        src.SetSpatializerFloat(1, 0.0f);
        src.Play();
        yield return null;
        RenderBlocks(5, blockFrames, out float noAttnL, out float noAttnR, out _, out _);
        var stNoAttn = ReadStats(0);
        PutArr("spat.no_applies_attn", R(stNoAttn.in_ch_max[0], 3), R(noAttnL, 3), R(noAttnR, 3));
        src.Stop();
        yield return null;
        RenderBlocks(2, blockFrames, out _, out _, out _, out _);

        // Now switch to ProbeSpatializerAttn (AppliesDistanceAttenuation + callback).
        // Existing source keeps its prior DSP until spatialize is re-enabled (or a new source is created).
        probe_reset_stats(1);
        AudioSettings.SetSpatializerPluginName("ProbeSpatializerAttn");
        yield return null;
        bool keptSet0 = src.SetSpatializerFloat(0, 0.4f);
        bool keptSet1 = src.SetSpatializerFloat(1, 0.8f);
        var stAttnBeforeToggle = ReadStats(1);
        PutArr("spat.kept_on_switch", keptSet0, keptSet1, stAttnBeforeToggle.creates > 0);

        src.spatialize = false;
        src.spatialize = true;
        bool attnSet0 = src.SetSpatializerFloat(0, 0.4f);
        bool attnSet1 = src.SetSpatializerFloat(1, 0.8f);
        src.Play();
        yield return null;
        RenderBlocks(5, blockFrames, out float attnL, out float attnR, out _, out _);
        var stAttn = ReadStats(1);
        PutArr("spat.applies_attn", attnSet0, attnSet1,
            stAttn.creates > 0, stAttn.process_calls > 0, stAttn.attn_calls > 0,
            R(stAttn.attn_distance_in, 3), R(stAttn.attn_in, 3),
            R(stAttn.in_ch_max[0], 3), R(attnL, 3), R(attnR, 3));
        src.Stop();
        yield return null;
        RenderBlocks(2, blockFrames, out _, out _, out _, out _);

        // 5. Cleared spatializer plugin
        AudioSettings.SetSpatializerPluginName("");
        yield return null;
        bool clrKeepGet = src.GetSpatializerFloat(0, out float clrKeepVal);
        src.spatialize = false;
        src.spatialize = true;
        bool clrGet = src.GetSpatializerFloat(0, out float clrVal);
        bool clrSet = src.SetSpatializerFloat(0, 1.0f);
        PutArr("spat.cleared", AudioSettings.GetSpatializerPluginName(), clrKeepGet, R(clrKeepVal), clrGet, R(clrVal), clrSet);
        DestroyImmediate(srcGo);
        yield return null;

        // 6. Ambisonic decoder plugin (ProbeAmbisonic)
        var ambiGo = new GameObject("AmbiSource");
        ambiGo.transform.position = new Vector3(4f, 6f, 3f);
        ambiGo.transform.rotation = Quaternion.Euler(0f, 30f, 0f);
        var ambiSrc = ambiGo.AddComponent<AudioSource>();
        ambiSrc.loop = true;
        ambiSrc.volume = 0.6f;
        ambiSrc.spatialBlend = 1f;
        ambiSrc.spread = 30f;
        ambiSrc.panStereo = 0.2f;
        ambiSrc.reverbZoneMix = 0.9f;
        ambiSrc.minDistance = 100f;
        ambiSrc.maxDistance = 200f;

        // Null clip / non-ambisonic clip controls
        bool anNullG = ambiSrc.GetAmbisonicDecoderFloat(0, out float anNullV);
        bool anNullS = ambiSrc.SetAmbisonicDecoderFloat(0, 1.2f);
        ambiSrc.clip = plain4ch;
        bool anPlainG = ambiSrc.GetAmbisonicDecoderFloat(0, out float anPlainV);
        bool anPlainS = ambiSrc.SetAmbisonicDecoderFloat(0, 1.2f);
        PutArr("ambi.non_ambisonic_params", anNullG, R(anNullV), anNullS, anPlainG, R(anPlainV), anPlainS);

        // Ambisonic clip
        probe_reset_stats(2);
        ambiSrc.clip = ambi4ch;
        bool aG0 = ambiSrc.GetAmbisonicDecoderFloat(0, out float aV0);
        bool aG1 = ambiSrc.GetAmbisonicDecoderFloat(1, out float aV1);
        bool aGNeg = ambiSrc.GetAmbisonicDecoderFloat(-1, out float aVNeg);
        bool aGOob = ambiSrc.GetAmbisonicDecoderFloat(2, out float aVOob);
        bool aS0 = ambiSrc.SetAmbisonicDecoderFloat(0, 1.5f);
        bool aS1 = ambiSrc.SetAmbisonicDecoderFloat(1, 0.5f);
        bool aG0After = ambiSrc.GetAmbisonicDecoderFloat(0, out float aV0After);
        PutArr("ambi.param_before_play", aG0, R(aV0), aG1, R(aV1), aGNeg, R(aVNeg), aGOob, R(aVOob),
            aS0, aS1, aG0After, R(aV0After));

        ambiSrc.Play();
        yield return null;
        RenderBlocks(6, blockFrames, out float ambL, out float ambR, out _, out _);
        var stAmbi = ReadStats(2);
        bool aPlayG0 = ambiSrc.GetAmbisonicDecoderFloat(0, out float aPlayV0);
        PutArr("ambi.play_state",
            stAmbi.creates > 0, stAmbi.process_calls > 0,
            stAmbi.inchannels, stAmbi.outchannels, stAmbi.length,
            stAmbi.has_ambisonicdata, stAmbi.has_spatializerdata,
            stAmbi.ambisonic_out_channels, R(stAmbi.volume, 3),
            aPlayG0, R(aPlayV0));
        Put("ambi.listenermatrix", RArr(stAmbi.listenermatrix, 3));
        Put("ambi.sourcematrix", RArr(stAmbi.sourcematrix, 3));
        PutArr("ambi.data_fields",
            R(stAmbi.spatialblend), R(stAmbi.reverbzonemix), R(stAmbi.spread), R(stAmbi.stereopan));
        PutArr("ambi.play_audio",
            R(stAmbi.in_ch_max[0], 3), R(stAmbi.in_ch_max[1], 3),
            R(stAmbi.in_ch_max[2], 3), R(stAmbi.in_ch_max[3], 3),
            R(ambL, 3), R(ambR, 3));

        // Mute check: does ambisonicdata->volume become 0?
        probe_reset_stats(2);
        ambiSrc.mute = true;
        yield return null;
        RenderBlocks(4, blockFrames, out float muteL, out float muteR, out _, out _);
        var stMute = ReadStats(2);
        PutArr("ambi.mute", stMute.process_calls > 0, R(stMute.volume, 3), R(muteL, 3), R(muteR, 3));

        // Interaction: ambisonic clip + spatialize=true with ProbeSpatializer active
        ambiSrc.mute = false;
        AudioSettings.SetSpatializerPluginName("ProbeSpatializer");
        probe_reset_stats(0);
        probe_reset_stats(2);
        ambiSrc.spatialize = true;
        yield return null;
        RenderBlocks(4, blockFrames, out float bothL, out float bothR, out _, out _);
        var stBothSpat = ReadStats(0);
        var stBothAmbi = ReadStats(2);
        PutArr("ambi.with_spatialize",
            stBothAmbi.process_calls > 0, stBothSpat.process_calls > 0,
            R(bothL, 3), R(bothR, 3));

        ambiSrc.Stop();
        DestroyImmediate(ambiGo);
        yield return null;
        RenderBlocks(2, blockFrames, out _, out _, out _, out _);

        // 7. Distance attenuation with spatializePostEffects (distance 5, Linear 2..12:
        // attenuation 0.7), a stereo clip, and where a non-looping clip's samples start and end
        // on a spatialized and a plain source (Play, PlayOneShot, a second PlayOneShot).
        AudioSettings.SetSpatializerPluginName("ProbeSpatializer");
        var exGo = new GameObject("ExtraSource");
        exGo.transform.position = new Vector3(6f, 2f, 3f);
        var ex = exGo.AddComponent<AudioSource>();
        ex.clip = monoDc;
        ex.loop = true;
        ex.volume = 1f;
        ex.spatialBlend = 1f;
        ex.minDistance = 2f;
        ex.maxDistance = 12f;
        ex.rolloffMode = AudioRolloffMode.Linear;
        ex.spatialize = true;
        ex.SetSpatializerFloat(0, 1f);
        ex.SetSpatializerFloat(1, 0f);
        var exSpy = exGo.AddComponent<FilterSpy>();
        exSpy.Scale = 1f;
        foreach (bool post in new[] { false, true })
        {
            exSpy.Clear();
            ex.spatializePostEffects = post;
            ex.Play();
            yield return null;
            RenderBlocks(5, blockFrames, out float attnSpyL, out float attnSpyR, out _, out _);
            PutArr(post ? "spat.post_effects_true_attn" : "spat.post_effects_false_attn", exSpy.Calls > 0,
                R(exSpy.MaxAbsL, 3), R(exSpy.MaxAbsR, 3), R(attnSpyL, 3), R(attnSpyR, 3));
            ex.Stop();
            yield return null;
            RenderBlocks(2, blockFrames, out _, out _, out _, out _);
        }
        DestroyImmediate(exSpy);

        ex.spatializePostEffects = false;
        ex.minDistance = 100f;
        ex.maxDistance = 200f;
        ex.clip = stereoDc;
        probe_reset_stats(0);
        ex.Play();
        yield return null;
        RenderBlocks(5, blockFrames, out float stereoL, out float stereoR, out _, out _);
        var stStereo = ReadStats(0);
        PutArr("spat.stereo_clip", stStereo.inchannels, R(stStereo.in_ch_max[0], 3), R(stStereo.in_ch_max[1], 3),
            R(stereoL, 3), R(stereoR, 3));
        ex.Stop();
        yield return null;
        RenderBlocks(2, blockFrames, out _, out _, out _, out _);

        ex.clip = monoDc;
        ex.loop = false;
        foreach (bool spatial in new[] { true, false })
        {
            ex.spatialize = spatial;
            string prefix = spatial ? "spat" : "plain";
            ex.Play();
            yield return null;
            PutArr(prefix + ".play_once", RenderSpan(30, blockFrames));
            ex.PlayOneShot(monoDc);
            yield return null;
            PutArr(prefix + ".one_shot", RenderSpan(30, blockFrames));
            ex.PlayOneShot(monoDc);
            yield return null;
            PutArr(prefix + ".one_shot_again", RenderSpan(30, blockFrames));
        }
        DestroyImmediate(exGo);
        yield return null;

        AudioRenderer.Stop();
        DestroyImmediate(listenerGo);

        m_Output.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(m_Directory);
        File.WriteAllText(Path.Combine(m_Directory, "values.jsonl"), m_Output.ToString());
#if UNITY_EDITOR
        if (Application.isBatchMode) EditorApplication.Exit(0);
#endif
        Application.Quit();
    }

    static string TrySetSpat(string name)
    {
        try
        {
            AudioSettings.SetSpatializerPluginName(name);
            return "ok";
        }
        catch (Exception ex)
        {
            return ex.GetType().Name + ":" + ex.Message;
        }
    }

    static string Json(object value)
    {
        if (value == null) return "null";
        if (value is bool b) return b ? "true" : "false";
        if (value is int i) return i.ToString(CultureInfo.InvariantCulture);
        if (value is uint u) return u.ToString(CultureInfo.InvariantCulture);
        if (value is float f) return float.IsNaN(f) || float.IsInfinity(f) ? Json(f.ToString(CultureInfo.InvariantCulture)) : f.ToString("G9", CultureInfo.InvariantCulture);
        if (value is double d) return double.IsNaN(d) || double.IsInfinity(d) ? Json(d.ToString(CultureInfo.InvariantCulture)) : d.ToString("G15", CultureInfo.InvariantCulture);
        if (value is string s)
        {
            var sb = new StringBuilder(s.Length + 2);
            sb.Append('"');
            foreach (char c in s)
            {
                if (c == '"') sb.Append("\\\"");
                else if (c == '\\') sb.Append("\\\\");
                else if (c == '\n') sb.Append("\\n");
                else if (c == '\r') sb.Append("\\r");
                else if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                else sb.Append(c);
            }
            sb.Append('"');
            return sb.ToString();
        }
        if (value is IEnumerable seq)
        {
            var sb = new StringBuilder("[");
            bool first = true;
            foreach (var item in seq)
            {
                if (!first) sb.Append(',');
                first = false;
                sb.Append(Json(item));
            }
            sb.Append(']');
            return sb.ToString();
        }
        return Json(value.ToString());
    }
}
