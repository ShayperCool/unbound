using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEngine;
using UnityEngine.Audio;

/// <summary>
/// Measures Unity 6000.0.71f1 native audio DSP plugins:
/// 1. Plain / AudioMixer native DSP effects (discovery, parameter defaults/clamping/overrides/snapshots,
///    wet mix, bypass, group bypass, multiple instances, AudioSettings.Reset, surround layouts)
/// 2. Sidechain target native DSP effects (IS_SIDECHAIN_TARGET, Send routing, clearing when idle)
/// 3. NEEDS_SPATIALIZER_DATA global listener matrix on plain mixer DSP effects
/// 4. getfloatbuffer callback (AudioMixerEffectController.GetFloatBuffer & AudioMixerEffectPlugin.GetFloatBuffer)
/// 5. setposition callback on ambisonic decoder, spatializer, and plain mixer DSP effects
/// 6. Non-stereo spatializer plugins across Mono, Stereo, Quad, Surround (5.0), Mode5point1, Mode7point1, Prologic
/// </summary>
public sealed class AudioNativeDspProbe : MonoBehaviour
{
    const int KindGain = 0;
    const int KindSidechain = 1;
    const int KindSpatialData = 2;
    const int KindNoBuf = 3;
    const int KindSpatializer = 4;
    const int KindAmbisonic = 5;
    const int KindFixed2ChMixer = 6;
    const int KindFixed2ChSpat = 7;

    [StructLayout(LayoutKind.Sequential)]
    struct NativeDspStats
    {
        public int creates;
        public int releases;
        public int resets;
        public int process_calls;
        public int set_calls;
        public int get_calls;
        public int setpos_calls;
        public int getbuf_calls;
        public uint structsize;
        public uint samplerate;
        public uint dspbuffersize;
        public uint hostapiversion;
        public uint state_flags;
        public int inchannels;
        public int outchannels;
        public uint length;
        public int has_sidechain;
        public int has_spatializerdata;
        public int has_ambisonicdata;
        public int ambisonic_out_channels;
        public uint last_tick_delta;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 3)]
        public float[] last_param;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 8)]
        public float[] in_mean;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 8)]
        public float[] in_max;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 8)]
        public float[] sc_mean;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 8)]
        public float[] sc_max;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
        public float[] listenermatrix;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
        public uint[] setpos_history;
        public int setpos_history_count;
    }

    [DllImport("AudioPluginNativeDspProbe")]
    static extern void ndsp_reset_stats(int kind);

    [DllImport("AudioPluginNativeDspProbe")]
    static extern void ndsp_get_stats(int kind, ref NativeDspStats stats);

    sealed class FilterSpy : MonoBehaviour
    {
        public volatile int Calls;
        public volatile int LastChannels;
        public float Scale = 0.5f;
        public readonly float[] LastMean = new float[8];

        void OnAudioFilterRead(float[] data, int channels)
        {
            Calls++;
            LastChannels = channels;
            int frames = channels > 0 ? data.Length / channels : 0;
            int lim = Math.Min(channels, 8);
            for (int c = 0; c < lim; c++)
            {
                double sum = 0;
                for (int f = 0; f < frames; f++) sum += data[f * channels + c];
                LastMean[c] = frames > 0 ? (float)(sum / frames) : 0f;
            }
            for (int i = 0; i < data.Length; i++) data[i] *= Scale;
        }
    }

    StringBuilder m_Output;
    string m_Directory;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("AUDIO_NATIVE_DSP_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var probe = new GameObject("AudioNativeDspProbe").AddComponent<AudioNativeDspProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
    }

    void Put(string key, object value) =>
        m_Output.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(value)).Append("}\n");

    void PutArr(string key, params object[] values) => Put(key, values);

    static NativeDspStats ReadStats(int kind)
    {
        var st = new NativeDspStats
        {
            last_param = new float[3],
            in_mean = new float[8],
            in_max = new float[8],
            sc_mean = new float[8],
            sc_max = new float[8],
            listenermatrix = new float[16],
            setpos_history = new uint[16],
        };
        ndsp_get_stats(kind, ref st);
        return st;
    }

    static double R(double v, int digits = 4) => Math.Round(v, digits);

    static double[] RArr(float[] arr, int count, int digits = 4)
    {
        int n = Math.Min(arr.Length, count);
        var res = new double[n];
        for (int i = 0; i < n; i++) res[i] = Math.Round(arr[i], digits);
        return res;
    }

    static uint[] TrimSetpos(NativeDspStats st)
    {
        int n = Math.Min(st.setpos_history_count, st.setpos_history.Length);
        var res = new uint[n];
        for (int i = 0; i < n; i++) res[i] = st.setpos_history[i];
        return res;
    }

    static int SpeakerChannels(AudioSpeakerMode mode)
    {
        switch (mode)
        {
            case AudioSpeakerMode.Mono: return 1;
            case AudioSpeakerMode.Stereo: return 2;
            case AudioSpeakerMode.Quad: return 4;
            case AudioSpeakerMode.Surround: return 5;
            case AudioSpeakerMode.Mode5point1: return 6;
            case AudioSpeakerMode.Mode7point1: return 8;
            case AudioSpeakerMode.Prologic: return 2;
            default: return 2;
        }
    }

    static float[] RenderSteady(int blocks, int blockFrames, int ch)
    {
        var steady = new float[ch];
        using (var buf = new NativeArray<float>(blockFrames * ch, Allocator.Temp))
        {
            for (int b = 0; b < blocks; b++)
            {
                AudioRenderer.Render(buf);
                if (b == blocks - 1)
                {
                    var sums = new double[ch];
                    for (int f = 0; f < blockFrames; f++)
                        for (int c = 0; c < ch; c++)
                            sums[c] += buf[f * ch + c];
                    for (int c = 0; c < ch; c++)
                        steady[c] = (float)(sums[c] / blockFrames);
                }
            }
        }
        return steady;
    }

    static AudioMixerGroup FindGroup(AudioMixer mixer, string name)
    {
        var groups = mixer.FindMatchingGroups(name);
        if (groups == null || groups.Length == 0)
            throw new Exception("Missing mixer group " + name);
        return groups[0];
    }

    IEnumerator Start()
    {
        const BindingFlags BF = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.Static;

        Put("driver_capabilities", AudioSettings.driverCapabilities.ToString());
        var initCfg = AudioSettings.GetConfiguration();
        int blockFrames = initCfg.dspBufferSize;
        PutArr("init.config", initCfg.sampleRate, initCfg.dspBufferSize, initCfg.speakerMode.ToString());

        var monoDc = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/mono_dc.wav");
        var stereoDc = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/stereo_dc.wav");
        var quadDc = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/quad_dc.wav");
        var sixDc = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/six_dc.wav");
        var ambi4 = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/ambi4ch.wav");
        var ambiShort = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/ambi_short.wav");

        var mixerPlain = Resources.Load<AudioMixer>("MixerPlain");
        var mixerSc = Resources.Load<AudioMixer>("MixerSidechain");
        Put("assets.loaded", monoDc != null && stereoDc != null && quadDc != null && sixDc != null
            && ambi4 != null && ambiShort != null && mixerPlain != null && mixerSc != null);

        // =====================================================================
        // 1. MixerEffectDefinitions discovery & metadata
        // =====================================================================
        var medType = typeof(Editor).Assembly.GetType("UnityEditor.Audio.MixerEffectDefinitions");
        var effectNames = (string[])medType.GetMethod("GetAudioEffectNames", BF).Invoke(null, null);
        Put("mixer.def.has_gain", Array.IndexOf(effectNames, "ProbeMixerGain") >= 0);
        Put("mixer.def.has_sidechain", Array.IndexOf(effectNames, "ProbeMixerSidechain") >= 0);
        Put("mixer.def.has_spatialdata", Array.IndexOf(effectNames, "ProbeMixerSpatialData") >= 0);
        Put("mixer.def.has_nobuf", Array.IndexOf(effectNames, "ProbeMixerNoBuf") >= 0);
        Put("mixer.def.excludes_spat", Array.IndexOf(effectNames, "ProbeMultiSpatializer") < 0);
        Put("mixer.def.excludes_ambi", Array.IndexOf(effectNames, "ProbeMultiAmbisonic") < 0);

        var gainParams = (Array)medType.GetMethod("GetAudioEffectParameterDesc", BF).Invoke(null, new object[] { "ProbeMixerGain" });
        var paramSummary = new List<object>();
        if (gainParams != null)
        {
            foreach (var p in gainParams)
            {
                var pt = p.GetType();
                paramSummary.Add(new object[] {
                    pt.GetField("name", BF).GetValue(p),
                    R(Convert.ToDouble(pt.GetField("minRange", BF).GetValue(p))),
                    R(Convert.ToDouble(pt.GetField("maxRange", BF).GetValue(p))),
                    R(Convert.ToDouble(pt.GetField("defaultValue", BF).GetValue(p))),
                });
            }
        }
        Put("mixer.def.gain_params", paramSummary);
        var unknownParams = (Array)medType.GetMethod("GetAudioEffectParameterDesc", BF).Invoke(null, new object[] { "NoSuchNativeEffect" });
        Put("mixer.def.unknown_params_count", unknownParams == null ? -1 : unknownParams.Length);

        // Load AudioMixerEffectController sub-assets for sidechain check & GetFloatBuffer
        var plainSubAssets = AssetDatabase.LoadAllAssetsAtPath("Assets/Resources/MixerPlain.mixer");
        var scSubAssets = AssetDatabase.LoadAllAssetsAtPath("Assets/Resources/MixerSidechain.mixer");
        var effCtrlType = typeof(Editor).Assembly.GetType("UnityEditor.Audio.AudioMixerEffectController");
        var mixerCtrlType = typeof(Editor).Assembly.GetType("UnityEditor.Audio.AudioMixerController");
        var effNameProp = effCtrlType.GetProperty("effectName", BF);
        var effBypassProp = effCtrlType.GetProperty("bypass", BF);
        var effWetProp = effCtrlType.GetProperty("enableWetMix", BF);
        var canSidechainMethod = medType.GetMethod("EffectCanBeSidechainTarget", BF);
        var getBufCtrlMethod = effCtrlType.GetMethod("GetFloatBuffer", BF);

        UnityEngine.Object plainGainCtrl = null;
        UnityEngine.Object plainNoBufCtrl = null;
        foreach (var obj in plainSubAssets)
        {
            if (obj == null || !effCtrlType.IsInstanceOfType(obj)) continue;
            string en = (string)effNameProp.GetValue(obj);
            bool byp = (bool)effBypassProp.GetValue(obj);
            bool wet = (bool)effWetProp.GetValue(obj);
            if (en == "ProbeMixerGain" && !byp && !wet && plainGainCtrl == null) plainGainCtrl = obj;
            if (en == "ProbeMixerNoBuf" && plainNoBufCtrl == null) plainNoBufCtrl = obj;
        }
        UnityEngine.Object scEffectCtrl = null;
        UnityEngine.Object duckEffectCtrl = null;
        foreach (var obj in scSubAssets)
        {
            if (obj == null || !effCtrlType.IsInstanceOfType(obj)) continue;
            string en = (string)effNameProp.GetValue(obj);
            if (en == "ProbeMixerSidechain") scEffectCtrl = obj;
            if (en == "Duck Volume") duckEffectCtrl = obj;
        }
        Put("mixer.def.plain_is_controller", mixerCtrlType.IsInstanceOfType(mixerPlain));
        Put("mixer.def.found_effect_ctrls", plainGainCtrl != null && plainNoBufCtrl != null && scEffectCtrl != null && duckEffectCtrl != null);
        Put("mixer.def.can_sidechain_gain", (bool)canSidechainMethod.Invoke(null, new object[] { plainGainCtrl }));
        Put("mixer.def.can_sidechain_sc", (bool)canSidechainMethod.Invoke(null, new object[] { scEffectCtrl }));
        Put("mixer.def.can_sidechain_duck", (bool)canSidechainMethod.Invoke(null, new object[] { duckEffectCtrl }));

        // =====================================================================
        // Listener setup & start AudioRenderer
        // =====================================================================
        var listenerGo = new GameObject("Listener");
        listenerGo.transform.position = new Vector3(2f, 3f, 4f);
        listenerGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        listenerGo.AddComponent<AudioListener>();
        yield return null;

        AudioRenderer.Start();

        // =====================================================================
        // 2. Plain AudioMixer native DSP effect: defaults, state, exposed params,
        //    clamping, snapshots, ClearFloat, bypass, group bypass, wet mix, dual
        // =====================================================================
        var gainGrp = FindGroup(mixerPlain, "GainGrp");
        var bypassGrp = FindGroup(mixerPlain, "BypassGrp");
        var grpBypassGrp = FindGroup(mixerPlain, "GroupBypassGrp");
        var wetGrp = FindGroup(mixerPlain, "WetGrp");
        var dualGrp = FindGroup(mixerPlain, "DualGrp");
        var noBufGrp = FindGroup(mixerPlain, "NoBufGrp");
        var spatDataGrp = FindGroup(mixerPlain, "SpatDataGrp");
        var fixed2ChGrp = FindGroup(mixerPlain, "Fixed2ChGrp");

        var srcGo = new GameObject("PlainSrc");
        var src = srcGo.AddComponent<AudioSource>();
        src.clip = stereoDc;
        src.loop = true;
        src.spatialBlend = 0f;
        src.volume = 1f;

        // Zero-latency block-0 control: 2 native plugins in series (DualGrp: 0.5 * 1.5 = 0.75)
        // must produce non-zero output on the very first DSP block (no 1-block-per-plugin delay).
        ndsp_reset_stats(KindGain);
        src.outputAudioMixerGroup = dualGrp;
        src.Play();
        yield return null;
        var outBlock0Dual = RenderSteady(1, blockFrames, 2);
        var outBlock1Dual = RenderSteady(1, blockFrames, 2);
        PutArr("mixer.plain.block0_dual",
            R(outBlock0Dual[0]), R(outBlock0Dual[1]),
            R(outBlock1Dual[0]), R(outBlock1Dual[1]));

        // Parallel dry (BypassGrp) + native-FX (GainGrp at Gain=1.0) alignment on block 0
        // (volume 0.25 keeps the sum [0.30, 0.10] well below 1.0 clipping).
        src.Stop();
        yield return null;
        RenderSteady(2, blockFrames, 2);
        var parDryGo = new GameObject("ParDrySrc");
        var parDry = parDryGo.AddComponent<AudioSource>();
        parDry.clip = stereoDc;
        parDry.loop = true;
        parDry.spatialBlend = 0f;
        parDry.volume = 0.25f;
        parDry.outputAudioMixerGroup = bypassGrp;
        mixerPlain.SetFloat("Gain", 1.0f);
        src.volume = 0.25f;
        src.outputAudioMixerGroup = gainGrp;
        src.Play();
        parDry.Play();
        yield return null;
        var outBlock0Par = RenderSteady(1, blockFrames, 2);
        PutArr("mixer.plain.block0_parallel", R(outBlock0Par[0]), R(outBlock0Par[1]));
        parDry.Stop();
        DestroyImmediate(parDryGo);
        mixerPlain.ClearFloat("Gain");
        src.Stop();
        src.volume = 1f;
        yield return null;
        RenderSteady(2, blockFrames, 2);

        ndsp_reset_stats(KindGain);
        src.outputAudioMixerGroup = gainGrp;
        src.Play();
        yield return null;
        var outDefault = RenderSteady(6, blockFrames, 2);
        var stGain = ReadStats(KindGain);
        bool gotGainDefault = mixerPlain.GetFloat("Gain", out float valGainDefault);
        PutArr("mixer.plain.default_state",
            stGain.structsize, stGain.samplerate, stGain.dspbuffersize, stGain.hostapiversion,
            stGain.state_flags, stGain.inchannels, stGain.outchannels, stGain.length,
            stGain.has_sidechain, stGain.has_spatializerdata, stGain.last_tick_delta);
        PutArr("mixer.plain.default_audio", gotGainDefault, R(valGainDefault),
            R(outDefault[0]), R(outDefault[1]), stGain.process_calls > 0);

        // Exposed parameter override
        mixerPlain.SetFloat("Gain", 1.5f);
        mixerPlain.SetFloat("Bias", 0.05f);
        mixerPlain.SetFloat("Pan", 0.5f);
        yield return null;
        var outSet = RenderSteady(4, blockFrames, 2);
        stGain = ReadStats(KindGain);
        mixerPlain.GetFloat("Gain", out float valGainSet);
        PutArr("mixer.plain.set_float", R(valGainSet), R(stGain.last_param[0]), R(stGain.last_param[1]), R(stGain.last_param[2]),
            R(outSet[0]), R(outSet[1]));

        // Clamping control: set above max (4.0) and below min (0.0)
        mixerPlain.SetFloat("Gain", 10.0f);
        mixerPlain.SetFloat("Bias", 0.0f);
        mixerPlain.SetFloat("Pan", 0.0f);
        yield return null;
        var outHigh = RenderSteady(4, blockFrames, 2);
        stGain = ReadStats(KindGain);
        mixerPlain.GetFloat("Gain", out float valGainHigh);
        PutArr("mixer.plain.clamp_high", R(valGainHigh), R(stGain.last_param[0]), R(outHigh[0]), R(outHigh[1]));

        mixerPlain.SetFloat("Gain", -2.0f);
        yield return null;
        var outLow = RenderSteady(4, blockFrames, 2);
        stGain = ReadStats(KindGain);
        mixerPlain.GetFloat("Gain", out float valGainLow);
        PutArr("mixer.plain.clamp_low", R(valGainLow), R(stGain.last_param[0]), R(outLow[0]), R(outLow[1]));

        // ClearFloat restores snapshot value (default 0.5 in SnapA)
        mixerPlain.ClearFloat("Gain");
        mixerPlain.ClearFloat("Bias");
        mixerPlain.ClearFloat("Pan");
        yield return null;
        var outCleared = RenderSteady(4, blockFrames, 2);
        stGain = ReadStats(KindGain);
        mixerPlain.GetFloat("Gain", out float valGainCleared);
        PutArr("mixer.plain.clear_float", R(valGainCleared), R(stGain.last_param[0]), R(outCleared[0]), R(outCleared[1]));

        // Snapshot transition to SnapB (Gain=1.5, Bias=0.1, Pan=0.5)
        var snapA = mixerPlain.FindSnapshot("SnapA");
        var snapB = mixerPlain.FindSnapshot("SnapB");
        var snapWetM6 = mixerPlain.FindSnapshot("SnapWetM6");
        var snapWetDry = mixerPlain.FindSnapshot("SnapWetDry");
        var snapWetBoost = mixerPlain.FindSnapshot("SnapWetBoost");
        snapB.TransitionTo(0f);
        yield return null;
        var outSnapB = RenderSteady(4, blockFrames, 2);
        stGain = ReadStats(KindGain);
        mixerPlain.GetFloat("Gain", out float valGainSnapB);
        PutArr("mixer.plain.snap_b", R(valGainSnapB), R(stGain.last_param[0]), R(stGain.last_param[1]), R(stGain.last_param[2]),
            R(outSnapB[0]), R(outSnapB[1]));
        snapA.TransitionTo(0f);
        yield return null;
        RenderSteady(2, blockFrames, 2);

        // =====================================================================
        // 3. getfloatbuffer callback (while MixerPlain runtime is active!)
        // =====================================================================
        // Set Gain to 1.25 and render so ProbeMixerGain's Peak buffer has fresh live values.
        mixerPlain.SetFloat("Gain", 1.25f);
        yield return null;
        RenderSteady(3, blockFrames, 2);
        ndsp_reset_stats(KindGain);
        RenderSteady(2, blockFrames, 2);

        object[] argsPeak = { mixerPlain, "Peak", null, 4 };
        bool okPeak = (bool)getBufCtrlMethod.Invoke(plainGainCtrl, argsPeak);
        float[] dataPeak = (float[])argsPeak[2];
        PutArr("getfloatbuf.ctrl_peak", okPeak, dataPeak != null ? dataPeak.Length : -1,
            dataPeak != null ? (object)RArr(dataPeak, 3) : null,
            dataPeak != null && dataPeak.Length >= 4 && dataPeak[3] > 0f);

        object[] argsErr = { mixerPlain, "ErrorNonZero", null, 4 };
        bool okErr = (bool)getBufCtrlMethod.Invoke(plainGainCtrl, argsErr);
        float[] dataErr = (float[])argsErr[2];
        PutArr("getfloatbuf.ctrl_nonzero", okErr, dataErr != null ? (object)RArr(dataErr, 4) : null);

        object[] argsUnk = { mixerPlain, "UnknownBuffer", null, 4 };
        bool okUnk = (bool)getBufCtrlMethod.Invoke(plainGainCtrl, argsUnk);
        float[] dataUnk = (float[])argsUnk[2];
        PutArr("getfloatbuf.ctrl_unknown", okUnk, dataUnk != null ? (object)RArr(dataUnk, 4) : null);

        object[] argsNoBuf = { mixerPlain, "Peak", null, 4 };
        bool okNoBuf = (bool)getBufCtrlMethod.Invoke(plainNoBufCtrl, argsNoBuf);
        float[] dataNoBuf = (float[])argsNoBuf[2];
        PutArr("getfloatbuf.ctrl_null_cb", okNoBuf, dataNoBuf != null ? (object)RArr(dataNoBuf, 4) : null);

        object[] argsNonFinite = { mixerPlain, "NonFinite", null, 4 };
        bool okNonFinite = (bool)getBufCtrlMethod.Invoke(plainGainCtrl, argsNonFinite);
        float[] dataNonFinite = (float[])argsNonFinite[2];
        PutArr("getfloatbuf.ctrl_nonfinite", okNonFinite,
            dataNonFinite != null && dataNonFinite.Length == 4,
            dataNonFinite != null && float.IsNaN(dataNonFinite[0]),
            dataNonFinite != null && float.IsNegativeInfinity(dataNonFinite[1]),
            dataNonFinite != null && float.IsPositiveInfinity(dataNonFinite[2]),
            dataNonFinite != null ? R(dataNonFinite[3]) : -1.0);

        // Also test via public UnityEditor.Audio.AudioMixerEffectPlugin (IAudioEffectPlugin)
        var pluginType = typeof(Editor).Assembly.GetType("UnityEditor.Audio.AudioMixerEffectPlugin");
        var pluginObj = (IAudioEffectPlugin)Activator.CreateInstance(pluginType);
        pluginType.GetField("m_Controller", BF).SetValue(pluginObj, mixerPlain);
        pluginType.GetField("m_Effect", BF).SetValue(pluginObj, plainGainCtrl);
        bool plugOkPeak = pluginObj.GetFloatBuffer("Peak", out float[] plugDataPeak, 4);
        bool plugOkErr = pluginObj.GetFloatBuffer("ErrorNonZero", out float[] plugDataErr, 4);
        PutArr("getfloatbuf.plugin_peak", plugOkPeak, RArr(plugDataPeak, 3));
        PutArr("getfloatbuf.plugin_nonzero", plugOkErr, RArr(plugDataErr, 4));
        stGain = ReadStats(KindGain);
        Put("getfloatbuf.calls", stGain.getbuf_calls);

        mixerPlain.ClearFloat("Gain");
        yield return null;

        // =====================================================================
        // 4. Bypass, Group Bypass, Wet Mix, Dual Instance
        // =====================================================================
        src.outputAudioMixerGroup = bypassGrp;
        yield return null;
        var outBypass = RenderSteady(4, blockFrames, 2);
        PutArr("mixer.plain.effect_bypass", R(outBypass[0]), R(outBypass[1]));

        src.outputAudioMixerGroup = grpBypassGrp;
        yield return null;
        var outGrpBypass = RenderSteady(4, blockFrames, 2);
        PutArr("mixer.plain.group_bypass", R(outGrpBypass[0]), R(outGrpBypass[1]));

        // Wet mix: Gain = 2.0 on stereoDc [0.6, 0.2] * vol 0.5 -> dry = [0.3, 0.1], wet = [0.6, 0.2] (unclipped)
        src.volume = 0.5f;
        src.outputAudioMixerGroup = wetGrp;
        snapA.TransitionTo(0f); // WetLevel = 0 dB (full wet)
        yield return null;
        var outWet0 = RenderSteady(6, blockFrames, 2);
        PutArr("mixer.wet.0db", R(outWet0[0]), R(outWet0[1]));

        snapWetM6.TransitionTo(0f); // WetLevel = -6 dB
        yield return null;
        var outWetM6 = RenderSteady(6, blockFrames, 2);
        PutArr("mixer.wet.m6db", R(outWetM6[0]), R(outWetM6[1]));

        snapWetDry.TransitionTo(0f); // WetLevel = -80 dB (dry)
        yield return null;
        var outWetDry = RenderSteady(6, blockFrames, 2);
        PutArr("mixer.wet.m80db", R(outWetDry[0]), R(outWetDry[1]));

        snapWetBoost.TransitionTo(0f); // WetLevel = +6 dB
        yield return null;
        var outWetBoost = RenderSteady(6, blockFrames, 2);
        PutArr("mixer.wet.p6db", R(outWetBoost[0]), R(outWetBoost[1]));

        // Live exposed wet mix change via SetFloat
        mixerPlain.SetFloat("WetLevel", -12.0f);
        yield return null;
        var outWetLive = RenderSteady(6, blockFrames, 2);
        PutArr("mixer.wet.live_m12db", R(outWetLive[0]), R(outWetLive[1]));
        mixerPlain.ClearFloat("WetLevel");
        snapA.TransitionTo(0f);
        src.volume = 1f;
        yield return null;

        // Dual independent instances in one group (0.5 * 1.5 = 0.75)
        src.outputAudioMixerGroup = dualGrp;
        yield return null;
        var outDual = RenderSteady(4, blockFrames, 2);
        PutArr("mixer.plain.dual_instances", R(outDual[0]), R(outDual[1]));

        // =====================================================================
        // 5. NEEDS_SPATIALIZER_DATA on plain mixer DSP
        // =====================================================================
        ndsp_reset_stats(KindSpatialData);
        src.outputAudioMixerGroup = spatDataGrp;
        yield return null;
        RenderSteady(4, blockFrames, 2);
        var stSd1 = ReadStats(KindSpatialData);
        PutArr("mixer.spatialdata.pose1", stSd1.has_spatializerdata, RArr(stSd1.listenermatrix, 16));

        listenerGo.transform.position = new Vector3(-1f, 0.5f, 2f);
        listenerGo.transform.rotation = Quaternion.identity;
        yield return null;
        RenderSteady(4, blockFrames, 2);
        var stSd2 = ReadStats(KindSpatialData);
        PutArr("mixer.spatialdata.pose2", stSd2.has_spatializerdata, RArr(stSd2.listenermatrix, 16));

        src.Stop();
        DestroyImmediate(srcGo);
        yield return null;
        RenderSteady(2, blockFrames, 2);

        // =====================================================================
        // 6. Sidechain target native DSP effect (IS_SIDECHAIN_TARGET)
        // =====================================================================
        var recvGrp = FindGroup(mixerSc, "RecvGrp");
        var sendGrp = FindGroup(mixerSc, "SendGrp");

        var recvGo = new GameObject("RecvSrc");
        var recvSrc = recvGo.AddComponent<AudioSource>();
        recvSrc.clip = monoDc; // 0.5 * 1/sqrt(2) = 0.3536 per stereo ch
        recvSrc.loop = true;
        recvSrc.spatialBlend = 0f;
        recvSrc.volume = 0.5f;
        recvSrc.outputAudioMixerGroup = recvGrp;

        var sendGo = new GameObject("SendSrc");
        var sendSrc = sendGo.AddComponent<AudioSource>();
        sendSrc.clip = stereoDc; // [0.6, 0.2]
        sendSrc.loop = true;
        sendSrc.spatialBlend = 0f;
        sendSrc.volume = 1f;
        sendSrc.outputAudioMixerGroup = sendGrp;

        ndsp_reset_stats(KindSidechain);
        recvSrc.Play();
        sendSrc.Play();
        yield return null;
        var outScFull = RenderSteady(6, blockFrames, 2);
        var stSc = ReadStats(KindSidechain);
        PutArr("mixer.sidechain.active",
            stSc.has_sidechain, stSc.state_flags, stSc.inchannels, stSc.outchannels,
            R(stSc.in_mean[0]), R(stSc.in_mean[1]),
            R(stSc.sc_mean[0]), R(stSc.sc_mean[1]),
            R(outScFull[0]), R(outScFull[1]));

        // Lower SendLevel to -6 dB
        mixerSc.SetFloat("SendLevel", -6.0f);
        yield return null;
        var outScM6 = RenderSteady(6, blockFrames, 2);
        stSc = ReadStats(KindSidechain);
        PutArr("mixer.sidechain.send_m6db",
            R(stSc.sc_mean[0]), R(stSc.sc_mean[1]),
            R(outScM6[0]), R(outScM6[1]));

        // Control: stop Send source while Recv continues -> sidechain buffer must clear to 0!
        sendSrc.Stop();
        yield return null;
        var outScStopped = RenderSteady(6, blockFrames, 2);
        stSc = ReadStats(KindSidechain);
        PutArr("mixer.sidechain.send_stopped",
            R(stSc.sc_mean[0]), R(stSc.sc_mean[1]),
            R(outScStopped[0]), R(outScStopped[1]));

        mixerSc.ClearFloat("SendLevel");
        recvSrc.Stop();
        DestroyImmediate(recvGo);
        DestroyImmediate(sendGo);
        yield return null;
        RenderSteady(2, blockFrames, 2);

        // =====================================================================
        // 7. setposition callback on Ambisonic, Spatializer, and Plain Mixer DSP
        // =====================================================================
        // 7a. Ambisonic decoder setposition
        var posGo = new GameObject("PosSrc");
        var posSrc = posGo.AddComponent<AudioSource>();
        posSrc.clip = ambi4;
        posSrc.loop = false;
        posSrc.spatialBlend = 1f;
        posSrc.spatialize = false;
        posSrc.volume = 1f;

        ndsp_reset_stats(KindAmbisonic);
        posSrc.Play();
        yield return null;
        RenderSteady(2, blockFrames, 2);
        var stAmbiPos = ReadStats(KindAmbisonic);
        PutArr("setpos.ambi.play_zero", stAmbiPos.setpos_calls, TrimSetpos(stAmbiPos));

        // Seek while playing via timeSamples
        ndsp_reset_stats(KindAmbisonic);
        posSrc.timeSamples = 4096;
        yield return null;
        RenderSteady(2, blockFrames, 2);
        stAmbiPos = ReadStats(KindAmbisonic);
        PutArr("setpos.ambi.seek_playing_samples", stAmbiPos.setpos_calls, TrimSetpos(stAmbiPos));

        // Seek while playing via time (seconds)
        ndsp_reset_stats(KindAmbisonic);
        posSrc.time = 0.25f;
        yield return null;
        RenderSteady(2, blockFrames, 2);
        stAmbiPos = ReadStats(KindAmbisonic);
        PutArr("setpos.ambi.seek_playing_time", stAmbiPos.setpos_calls, TrimSetpos(stAmbiPos));

        // Stop, set timeSamples before Play(), then Play()
        posSrc.Stop();
        yield return null;
        RenderSteady(2, blockFrames, 2);
        ndsp_reset_stats(KindAmbisonic);
        posSrc.timeSamples = 8192;
        posSrc.Play();
        yield return null;
        RenderSteady(2, blockFrames, 2);
        stAmbiPos = ReadStats(KindAmbisonic);
        PutArr("setpos.ambi.seek_before_play", stAmbiPos.setpos_calls, TrimSetpos(stAmbiPos));

        // Looping wrap control on short ambisonic clip (2048 frames)
        posSrc.Stop();
        posSrc.clip = ambiShort;
        posSrc.loop = true;
        yield return null;
        RenderSteady(1, blockFrames, 2);
        posSrc.Play();
        yield return null;
        RenderSteady(1, blockFrames, 2);
        ndsp_reset_stats(KindAmbisonic);
        // Render 4 blocks (4096 frames > 2048 frame clip -> crosses 2 loop wraps)
        RenderSteady(4, blockFrames, 2);
        stAmbiPos = ReadStats(KindAmbisonic);
        PutArr("setpos.ambi.loop_wrap", stAmbiPos.setpos_calls, TrimSetpos(stAmbiPos));
        posSrc.Stop();

        // 7b. Spatializer setposition control (spatializer lives on source ChannelGroup)
        posSrc.clip = monoDc;
        posSrc.loop = true;
        posSrc.spatialize = true;
        ndsp_reset_stats(KindSpatializer);
        posSrc.timeSamples = 4096;
        posSrc.Play();
        yield return null;
        RenderSteady(2, blockFrames, 2);
        posSrc.timeSamples = 8192;
        yield return null;
        RenderSteady(2, blockFrames, 2);
        var stSpatPos = ReadStats(KindSpatializer);
        PutArr("setpos.spat.seek", stSpatPos.setpos_calls, TrimSetpos(stSpatPos));

        // 7c. Plain mixer DSP setposition control
        posSrc.spatialize = false;
        posSrc.outputAudioMixerGroup = gainGrp;
        ndsp_reset_stats(KindGain);
        posSrc.timeSamples = 4096;
        posSrc.Play();
        yield return null;
        RenderSteady(2, blockFrames, 2);
        posSrc.timeSamples = 8192;
        yield return null;
        RenderSteady(2, blockFrames, 2);
        var stGainPos = ReadStats(KindGain);
        PutArr("setpos.mixer.seek", stGainPos.setpos_calls, TrimSetpos(stGainPos));

        posSrc.Stop();
        DestroyImmediate(posGo);
        yield return null;
        RenderSteady(2, blockFrames, 2);

        // =====================================================================
        // 8. Non-stereo Spatializer (and Ambisonic & Plain Mixer) across speaker modes
        // =====================================================================
        var modes = new[] {
            AudioSpeakerMode.Mono,
            AudioSpeakerMode.Stereo,
            AudioSpeakerMode.Quad,
            AudioSpeakerMode.Surround,
            AudioSpeakerMode.Mode5point1,
            AudioSpeakerMode.Mode7point1,
            AudioSpeakerMode.Prologic,
        };

        // Track AudioSettings.Reset release/create lifecycle on first reset
        ndsp_reset_stats(KindGain);
        bool checkedResetLifecycle = false;

        foreach (var mode in modes)
        {
            AudioRenderer.Stop();
            var cfg = AudioSettings.GetConfiguration();
            cfg.speakerMode = mode;
            cfg.sampleRate = 48000;
            cfg.dspBufferSize = 1024;
            bool resetOk = AudioSettings.Reset(cfg);
            yield return null;
            var actualCfg = AudioSettings.GetConfiguration();
            int ch = SpeakerChannels(actualCfg.speakerMode);
            AudioRenderer.Start();

            string mKey = "layout." + mode.ToString().ToLowerInvariant();
            PutArr(mKey + ".cfg", resetOk, actualCfg.speakerMode.ToString(), actualCfg.sampleRate, actualCfg.dspBufferSize);

            if (!checkedResetLifecycle)
            {
                checkedResetLifecycle = true;
                var stReset = ReadStats(KindGain);
                PutArr("mixer.plain.after_reset", stReset.releases > 0, stReset.creates);
            }

            // 8a. Spatializer with mono clip (Mode=0 passthrough & Mode=1 channel-tagged fan-out)
            var spGo = new GameObject("Spat_" + mode);
            spGo.transform.position = new Vector3(1f, 0f, 0f);
            var sp = spGo.AddComponent<AudioSource>();
            sp.clip = monoDc;
            sp.loop = true;
            sp.spatialBlend = 1f;
            sp.spatialize = true;
            sp.spatializePostEffects = false;
            sp.volume = 1f;

            ndsp_reset_stats(KindSpatializer);
            sp.SetSpatializerFloat(0, 1.0f);
            sp.SetSpatializerFloat(1, 0.0f);
            sp.Play();
            yield return null;
            var outMonoPass = RenderSteady(4, 1024, ch);
            var stSp = ReadStats(KindSpatializer);
            PutArr(mKey + ".spat_mono_pass",
                stSp.inchannels, stSp.outchannels,
                RArr(stSp.in_mean, Math.Min(ch, 8)),
                RArr(outMonoPass, ch));

            // Mode=1: plugin writes distinct tagged values to every outchannel -> verifies all output channels route cleanly
            sp.SetSpatializerFloat(1, 1.0f);
            yield return null;
            var outMonoTag = RenderSteady(4, 1024, ch);
            PutArr(mKey + ".spat_mono_tag", RArr(outMonoTag, ch));

            // 8b. Spatializer with stereo clip (Mode=0 passthrough)
            sp.Stop();
            sp.clip = stereoDc;
            sp.SetSpatializerFloat(1, 0.0f);
            ndsp_reset_stats(KindSpatializer);
            sp.Play();
            yield return null;
            var outStereoPass = RenderSteady(4, 1024, ch);
            stSp = ReadStats(KindSpatializer);
            PutArr(mKey + ".spat_stereo_pass",
                stSp.inchannels, stSp.outchannels,
                RArr(stSp.in_mean, Math.Min(ch, 8)),
                RArr(outStereoPass, ch));

            // 8c. Spatializer with quad clip (4ch) on Quad/5.1/7.1 and 6ch clip on 5.1/7.1
            if (mode == AudioSpeakerMode.Quad || mode == AudioSpeakerMode.Mode5point1 || mode == AudioSpeakerMode.Mode7point1)
            {
                sp.Stop();
                sp.clip = quadDc;
                sp.SetSpatializerFloat(1, 0.0f);
                ndsp_reset_stats(KindSpatializer);
                sp.Play();
                yield return null;
                var outQuadPass = RenderSteady(4, 1024, ch);
                stSp = ReadStats(KindSpatializer);
                PutArr(mKey + ".spat_quad_pass",
                    stSp.inchannels, stSp.outchannels,
                    RArr(stSp.in_mean, Math.Min(ch, 8)),
                    RArr(outQuadPass, ch));
            }

            if (mode == AudioSpeakerMode.Mode5point1 || mode == AudioSpeakerMode.Mode7point1)
            {
                sp.Stop();
                sp.clip = sixDc;
                sp.SetSpatializerFloat(1, 0.0f);
                ndsp_reset_stats(KindSpatializer);
                sp.Play();
                yield return null;
                var outSixPass = RenderSteady(4, 1024, ch);
                stSp = ReadStats(KindSpatializer);
                PutArr(mKey + ".spat_six_pass",
                    stSp.inchannels, stSp.outchannels,
                    RArr(stSp.in_mean, Math.Min(ch, 8)),
                    RArr(outSixPass, ch));
            }

            // 8d. SpatializePostEffects controls on Quad and 5.1 (including separating
            // spatializePostEffects from OnAudioFilterRead on 5.1)
            if (mode == AudioSpeakerMode.Quad || mode == AudioSpeakerMode.Mode5point1)
            {
                sp.Stop();
                sp.clip = monoDc;
                sp.SetSpatializerFloat(1, 1.0f);
                var spy = spGo.AddComponent<FilterSpy>();
                spy.Scale = 0.5f;
                sp.spatializePostEffects = true;
                ndsp_reset_stats(KindSpatializer);
                sp.Play();
                yield return null;
                var outPost = RenderSteady(4, 1024, ch);
                stSp = ReadStats(KindSpatializer);
                PutArr(mKey + ".spat_post_fx",
                    spy.LastChannels, stSp.inchannels, stSp.outchannels,
                    RArr(spy.LastMean, Math.Min(ch, 8)),
                    RArr(stSp.in_mean, Math.Min(ch, 8)),
                    RArr(outPost, ch));

                if (mode == AudioSpeakerMode.Mode5point1)
                {
                    // Pre-effects spatializer WITH OnAudioFilterRead
                    sp.Stop();
                    sp.spatializePostEffects = false;
                    sp.SetSpatializerFloat(1, 0.0f);
                    ndsp_reset_stats(KindSpatializer);
                    sp.Play();
                    yield return null;
                    var outPreWithFilter = RenderSteady(4, 1024, ch);
                    stSp = ReadStats(KindSpatializer);
                    PutArr(mKey + ".spat_pre_withfilter",
                        spy.LastChannels, stSp.inchannels, stSp.outchannels,
                        RArr(spy.LastMean, Math.Min(ch, 8)),
                        RArr(stSp.in_mean, Math.Min(ch, 8)),
                        RArr(outPreWithFilter, ch));
                }

                DestroyImmediate(spy);

                if (mode == AudioSpeakerMode.Mode5point1)
                {
                    // Post-effects spatializer WITHOUT OnAudioFilterRead
                    sp.Stop();
                    sp.spatializePostEffects = true;
                    sp.SetSpatializerFloat(1, 0.0f);
                    ndsp_reset_stats(KindSpatializer);
                    sp.Play();
                    yield return null;
                    var outPostNoFilter = RenderSteady(4, 1024, ch);
                    stSp = ReadStats(KindSpatializer);
                    PutArr(mKey + ".spat_post_nofilter",
                        stSp.inchannels, stSp.outchannels,
                        RArr(stSp.in_mean, Math.Min(ch, 8)),
                        RArr(outPostNoFilter, ch));
                    sp.spatializePostEffects = false;
                }
            }

            sp.Stop();
            DestroyImmediate(spGo);

            // 8e. Ambisonic decoder on non-stereo layouts (Mono, Quad, 5.1, 7.1)
            if (mode == AudioSpeakerMode.Mono || mode == AudioSpeakerMode.Quad || mode == AudioSpeakerMode.Mode5point1 || mode == AudioSpeakerMode.Mode7point1)
            {
                var amGo = new GameObject("Ambi_" + mode);
                var am = amGo.AddComponent<AudioSource>();
                am.clip = ambi4;
                am.loop = true;
                am.spatialBlend = 1f;
                am.spatialize = false;
                am.volume = 1f;
                ndsp_reset_stats(KindAmbisonic);
                am.Play();
                yield return null;
                var outAmbi = RenderSteady(4, 1024, ch);
                var stAm = ReadStats(KindAmbisonic);
                PutArr(mKey + ".ambi",
                    stAm.inchannels, stAm.outchannels, stAm.ambisonic_out_channels,
                    RArr(outAmbi, ch));
                am.Stop();
                DestroyImmediate(amGo);
            }

            // 8f. Plain AudioMixer DSP + def.channels=2 controls on Mono and 5.1
            if (mode == AudioSpeakerMode.Mono || mode == AudioSpeakerMode.Mode5point1)
            {
                var mxGo = new GameObject("Mx_" + mode);
                var mxSrc = mxGo.AddComponent<AudioSource>();
                mxSrc.clip = mode == AudioSpeakerMode.Mono ? monoDc : sixDc;
                mxSrc.loop = true;
                mxSrc.spatialBlend = 0f;
                mxSrc.volume = 1f;
                mxSrc.outputAudioMixerGroup = gainGrp;
                ndsp_reset_stats(KindGain);
                mxSrc.Play();
                yield return null;
                var outMx = RenderSteady(6, 1024, ch);
                var stMx = ReadStats(KindGain);
                PutArr(mKey + ".mixer_plain",
                    stMx.inchannels, stMx.outchannels,
                    RArr(stMx.in_mean, ch),
                    RArr(outMx, ch));

                // Fixed def.channels=2 plain AudioMixer DSP
                mxSrc.Stop();
                mxSrc.outputAudioMixerGroup = fixed2ChGrp;
                ndsp_reset_stats(KindFixed2ChMixer);
                mxSrc.Play();
                yield return null;
                var outFix2Mx = RenderSteady(6, 1024, ch);
                var stFix2Mx = ReadStats(KindFixed2ChMixer);
                PutArr(mKey + ".mixer_fixed2ch",
                    stFix2Mx.inchannels, stFix2Mx.outchannels,
                    RArr(stFix2Mx.in_mean, ch),
                    RArr(outFix2Mx, ch));
                mxSrc.Stop();
                DestroyImmediate(mxGo);

                // Fixed def.channels=2 spatializer
                AudioSettings.SetSpatializerPluginName("ProbeSpatFixed2Ch");
                var fspGo = new GameObject("Fix2Spat_" + mode);
                fspGo.transform.position = new Vector3(1f, 0f, 0f);
                var fsp = fspGo.AddComponent<AudioSource>();
                fsp.clip = monoDc;
                fsp.loop = true;
                fsp.spatialBlend = 1f;
                fsp.spatialize = true;
                fsp.volume = 1f;
                ndsp_reset_stats(KindFixed2ChSpat);
                fsp.Play();
                yield return null;
                var outFix2Sp = RenderSteady(4, 1024, ch);
                var stFix2Sp = ReadStats(KindFixed2ChSpat);
                PutArr(mKey + ".spat_fixed2ch",
                    stFix2Sp.inchannels, stFix2Sp.outchannels,
                    RArr(stFix2Sp.in_mean, ch),
                    RArr(outFix2Sp, ch));
                fsp.Stop();
                DestroyImmediate(fspGo);
                AudioSettings.SetSpatializerPluginName("ProbeMultiSpatializer");
            }

            yield return null;
        }

        // Restore stereo before quitting
        AudioRenderer.Stop();
        var restoreCfg = AudioSettings.GetConfiguration();
        restoreCfg.speakerMode = AudioSpeakerMode.Stereo;
        restoreCfg.sampleRate = 48000;
        restoreCfg.dspBufferSize = 1024;
        AudioSettings.Reset(restoreCfg);
        DestroyImmediate(listenerGo);

        m_Output.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(m_Directory);
        File.WriteAllText(Path.Combine(m_Directory, "values.jsonl"), m_Output.ToString());
#if UNITY_EDITOR
        if (Application.isBatchMode) EditorApplication.Exit(0);
#endif
        Application.Quit();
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
