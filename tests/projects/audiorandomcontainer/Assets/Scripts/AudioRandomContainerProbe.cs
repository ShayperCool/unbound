using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEngine;
using UnityEngine.Audio;

/// <summary>
/// Measures Unity 6000.0.71f1 AudioRandomContainer / AudioContainerElement YAML deserialization,
/// AudioSource.resource integration, diagnostics, lifecycle, and rendered playback output.
/// </summary>
public sealed class AudioRandomContainerProbe : MonoBehaviour
{
    StringBuilder m_Output;
    string m_Directory;
    readonly List<string> m_LogLines = new List<string>();

    static Type s_ArcType;
    static Type s_ElemType;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("AUDIO_RANDOM_CONTAINER_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var probe = new GameObject("AudioRandomContainerProbe").AddComponent<AudioRandomContainerProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
        new GameObject("Listener").AddComponent<AudioListener>();
    }

    void OnEnable() => Application.logMessageReceived += CaptureLog;
    void OnDisable() => Application.logMessageReceived -= CaptureLog;

    void CaptureLog(string condition, string stackTrace, LogType type)
    {
        if (type == LogType.Error || type == LogType.Warning || type == LogType.Exception || type == LogType.Assert)
        {
            var firstLine = (condition ?? "").Split('\n')[0].Trim();
            lock (m_LogLines)
                m_LogLines.Add(type + ":" + firstLine);
        }
    }

    string DrainLogs()
    {
        lock (m_LogLines)
        {
            if (m_LogLines.Count == 0) return "";
            var joined = string.Join(" | ", m_LogLines);
            m_LogLines.Clear();
            return joined;
        }
    }

    void Record(string key, object value)
    {
        string jsonVal = value switch
        {
            null => "null",
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            long l => l.ToString(CultureInfo.InvariantCulture),
            float f => float.IsNaN(f) || float.IsInfinity(f) ? "\"" + f.ToString(CultureInfo.InvariantCulture) + "\"" : f.ToString("R", CultureInfo.InvariantCulture),
            double d => double.IsNaN(d) || double.IsInfinity(d) ? "\"" + d.ToString(CultureInfo.InvariantCulture) + "\"" : d.ToString("R", CultureInfo.InvariantCulture),
            _ => "\"" + Escape(value.ToString()) + "\"",
        };
        m_Output.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(jsonVal).Append("}\n");
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "").Replace("\n", "\\n");

    static object GetProp(object obj, string name)
    {
        var p = obj.GetType().GetProperty(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        return p != null ? p.GetValue(obj) : null;
    }

    static void SetProp(object obj, string name, object value)
    {
        var p = obj.GetType().GetProperty(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        p?.SetValue(obj, value);
    }

    static IEnumerator WaitFrames(int count)
    {
        for (int i = 0; i < count; i++) yield return null;
    }

    static (float rms, float estHz, float peak) RenderAndMeasure(int sampleRate, int channels, int totalFrames)
    {
        const int chunkFrames = 1024;
        var buf = new NativeArray<float>(chunkFrames * channels, Allocator.Temp);
        double sumSq = 0.0;
        float peak = 0f;
        int posCrossings = 0;
        int activeFrames = 0;
        int remaining = totalFrames;
        try
        {
            while (remaining > 0)
            {
                int n = Math.Min(chunkFrames, remaining);
                if (n != chunkFrames)
                {
                    buf.Dispose();
                    buf = new NativeArray<float>(n * channels, Allocator.Temp);
                }
                AudioRenderer.Render(buf);
                double chunkSq = 0.0;
                for (int f = 0; f < n; f++)
                {
                    float s = buf[f * channels];
                    float abs = Math.Abs(s);
                    if (abs > peak) peak = abs;
                    chunkSq += (double)s * s;
                }
                sumSq += chunkSq;
                float chunkRms = n > 0 ? (float)Math.Sqrt(chunkSq / n) : 0f;
                if (chunkRms > 0.02f)
                {
                    activeFrames += n;
                    for (int f = 1; f < n; f++)
                    {
                        float prev = buf[(f - 1) * channels];
                        float cur = buf[f * channels];
                        if (prev <= 0f && cur > 0f) posCrossings++;
                    }
                }
                remaining -= n;
            }
        }
        finally
        {
            if (buf.IsCreated) buf.Dispose();
        }
        float rms = totalFrames > 0 ? (float)Math.Sqrt(sumSq / totalFrames) : 0f;
        float estHz = activeFrames > 128 ? (float)posCrossings * sampleRate / activeFrames : 0f;
        return (rms, estHz, peak);
    }

    IEnumerator Start()
    {
        s_ArcType = typeof(AudioResource).Assembly.GetType("UnityEngine.Audio.AudioRandomContainer");
        s_ElemType = typeof(AudioResource).Assembly.GetType("UnityEngine.Audio.AudioContainerElement");

        yield return null;
        DrainLogs();

        // 1. Asset loading & deserialized fields
        var toneA = Resources.Load<AudioClip>("ToneA");
        var toneB = Resources.Load<AudioClip>("ToneB");
        var toneC = Resources.Load<AudioClip>("ToneC");
        var seqManual = Resources.Load<AudioResource>("SeqManual");
        var autoOffset = Resources.Load<AudioResource>("AutoOffsetClips");
        var autoPulse = Resources.Load<AudioResource>("AutoPulseCycles");
        var randomAvoid = Resources.Load<AudioResource>("RandomAvoid");
        var shuffleAuto = Resources.Load<AudioResource>("ShuffleAuto");
        var emptyCont = Resources.Load<AudioResource>("EmptyContainer");
        var badPulse = Resources.Load<AudioResource>("BadInfinitePulse");
        var badLoopPulse = Resources.Load<AudioResource>("BadLoopPulse");

        Record("load.seqManual.notNull", seqManual != null);
        Record("load.seqManual.type", seqManual != null ? seqManual.GetType().FullName : "null");
        Record("load.seqManual.name", seqManual != null ? seqManual.name : "");
        Record("load.seqManual.playbackMode", GetProp(seqManual, "playbackMode")?.ToString());
        Record("load.seqManual.triggerMode", GetProp(seqManual, "triggerMode")?.ToString());
        var elems = (Array)GetProp(seqManual, "elements");
        Record("load.seqManual.elements.len", elems != null ? elems.Length : -1);
        for (int i = 0; i < (elems?.Length ?? 0); i++)
        {
            var e = elems.GetValue(i);
            var c = GetProp(e, "audioClip") as AudioClip;
            Record($"load.seqManual.elem{i}.clip", c != null ? c.name : "null");
            Record($"load.seqManual.elem{i}.volume", Convert.ToSingle(GetProp(e, "volume"), CultureInfo.InvariantCulture));
            Record($"load.seqManual.elem{i}.enabled", Convert.ToBoolean(GetProp(e, "enabled"), CultureInfo.InvariantCulture));
        }

        Record("load.autoOffset.volume", Convert.ToSingle(GetProp(autoOffset, "volume"), CultureInfo.InvariantCulture));
        Record("load.autoOffset.pitch", Convert.ToSingle(GetProp(autoOffset, "pitch"), CultureInfo.InvariantCulture));
        Record("load.autoOffset.triggerTime", Convert.ToSingle(GetProp(autoOffset, "automaticTriggerTime"), CultureInfo.InvariantCulture));
        Record("load.autoOffset.loopCount", Convert.ToInt32(GetProp(autoOffset, "loopCount"), CultureInfo.InvariantCulture));
        Record("load.autoOffset.triggerMode", GetProp(autoOffset, "triggerMode")?.ToString());
        Record("load.autoOffset.autoTriggerMode", GetProp(autoOffset, "automaticTriggerMode")?.ToString());
        Record("load.autoOffset.loopMode", GetProp(autoOffset, "loopMode")?.ToString());

        Record("load.randomAvoid.avoidRepeatingLast", Convert.ToInt32(GetProp(randomAvoid, "avoidRepeatingLast"), CultureInfo.InvariantCulture));
        Record("load.randomAvoid.volRandEnabled", Convert.ToBoolean(GetProp(randomAvoid, "volumeRandomizationEnabled"), CultureInfo.InvariantCulture));
        Record("load.randomAvoid.volRandRange", GetProp(randomAvoid, "volumeRandomizationRange")?.ToString());
        Record("load.randomAvoid.pitchRandEnabled", Convert.ToBoolean(GetProp(randomAvoid, "pitchRandomizationEnabled"), CultureInfo.InvariantCulture));
        Record("load.randomAvoid.pitchRandRange", GetProp(randomAvoid, "pitchRandomizationRange")?.ToString());
        Record("load.randomAvoid.playbackMode", GetProp(randomAvoid, "playbackMode")?.ToString());

        Record("load.shuffleAuto.playbackMode", GetProp(shuffleAuto, "playbackMode")?.ToString());
        Record("load.badInfinitePulse.triggerTime", Convert.ToSingle(GetProp(badPulse, "automaticTriggerTime"), CultureInfo.InvariantCulture));
        Record("load.badLoopPulse.triggerTime", Convert.ToSingle(GetProp(badLoopPulse, "automaticTriggerTime"), CultureInfo.InvariantCulture));

        // Clone / Instantiate check
        var clonedArc = UnityEngine.Object.Instantiate(seqManual);
        Record("clone.notNull", clonedArc != null);
        Record("clone.sameType", clonedArc != null && clonedArc.GetType() == seqManual.GetType());
        var clonedElems = (Array)GetProp(clonedArc, "elements");
        Record("clone.elements.len", clonedElems != null ? clonedElems.Length : -1);
        Record("clone.elem0.sameRef", clonedElems != null && elems != null && ReferenceEquals(clonedElems.GetValue(0), elems.GetValue(0)));
        UnityEngine.Object.Destroy(clonedArc);

        // Prefab m_Resource + playOnAwake
        var prefab = Resources.Load<GameObject>("SerializedSource");
        var prefabInst = UnityEngine.Object.Instantiate(prefab);
        var prefabSrc = prefabInst.GetComponent<AudioSource>();
        Record("prefab.resource.same", ReferenceEquals(prefabSrc.resource, seqManual));
        Record("prefab.clip.isNull", prefabSrc.clip == null);
        Record("prefab.playOnAwake.isPlaying", prefabSrc.isPlaying);
        prefabSrc.Stop();
        UnityEngine.Object.Destroy(prefabInst);
        yield return null;
        DrainLogs();

        // 2. AudioSource.resource <-> AudioSource.clip & controls
        var srcGo = new GameObject("TestSource");
        var src = srcGo.AddComponent<AudioSource>();
        src.playOnAwake = false;

        // Control: clip mode works without warnings
        src.resource = toneA;
        Record("ctrl.clip.resourceEqClip", ReferenceEquals(src.resource, toneA) && ReferenceEquals(src.clip, toneA));
        src.pitch = -1.5f;
        Record("ctrl.clip.negativePitch", src.pitch);
        src.Play();
        float clipTime = src.time;
        int clipSamples = src.timeSamples;
        src.time = 0.01f;
        src.timeSamples = 100;
        src.SetScheduledStartTime(AudioSettings.dspTime + 1.0);
        src.SetScheduledEndTime(AudioSettings.dspTime + 2.0);
        Record("ctrl.clip.logs", DrainLogs());
        Record("ctrl.clip.isPlaying", src.isPlaying);

        // Switch resource to container while clip is playing + negative pitch sanitization
        src.resource = seqManual;
        Record("switch.toContainer.isPlaying", src.isPlaying);
        Record("switch.toContainer.clipIsNull", src.clip == null);
        Record("switch.toContainer.resourceEq", ReferenceEquals(src.resource, seqManual));
        Record("switch.toContainer.sanitizedPitch", src.pitch);
        Record("switch.toContainer.logs", DrainLogs());

        // Zero pitch sanitization on Play
        src.pitch = 0f;
        DrainLogs();
        src.Play();
        Record("zeroPitch.play.sanitizedPitch", src.pitch);
        Record("zeroPitch.play.logs", DrainLogs());
        src.Stop();
        src.pitch = 1f;
        DrainLogs();

        // Clip-only APIs on container log exact Unity warnings
        float contTime = src.time;
        Record("container.getTime.val", contTime);
        Record("container.getTime.log", DrainLogs());
        src.time = 0.05f;
        Record("container.setTime.log", DrainLogs());
        int contSamples = src.timeSamples;
        Record("container.getTimeSamples.val", contSamples);
        Record("container.getTimeSamples.log", DrainLogs());
        src.timeSamples = 100;
        Record("container.setTimeSamples.log", DrainLogs());
        src.SetScheduledStartTime(AudioSettings.dspTime + 1.0);
        Record("container.setScheduledStart.log", DrainLogs());
        src.SetScheduledEndTime(AudioSettings.dspTime + 2.0);
        Record("container.setScheduledEnd.log", DrainLogs());

        // 3. Lifecycle: disabled source, empty container, Play/Pause/UnPause/Stop, PlayOneShot, switch to clip/null
        src.enabled = false;
        src.Play();
        Record("disabled.play.isPlaying", src.isPlaying);
        Record("disabled.play.log", DrainLogs());
        src.enabled = true;

        src.resource = emptyCont;
        src.Play();
        Record("empty.play.isPlaying", src.isPlaying);
        Record("empty.play.log", DrainLogs());

        src.resource = seqManual;
        DrainLogs();
        src.Play();
        Record("lifecycle.afterPlay.isPlaying", src.isPlaying);
        yield return null;
        src.Pause();
        Record("lifecycle.afterPause.isPlaying", src.isPlaying);
        src.UnPause();
        Record("lifecycle.afterUnPause.isPlaying", src.isPlaying);
        src.Stop();
        Record("lifecycle.afterStop.isPlaying", src.isPlaying);

        // Switch from playing container to clip, then to null
        src.Play();
        yield return null;
        src.clip = toneA;
        Record("switch.toClip.isPlaying", src.isPlaying);
        Record("switch.toClip.resourceEqClip", ReferenceEquals(src.resource, toneA) && ReferenceEquals(src.clip, toneA));

        src.resource = seqManual;
        src.Play();
        yield return null;
        src.resource = null;
        Record("switch.toNull.isPlaying", src.isPlaying);
        Record("switch.toNull.resourceIsNull", src.resource == null && src.clip == null);

        // PlayDelayed & PlayScheduled
        src.resource = seqManual;
        src.PlayDelayed(0.15f);
        Record("delayed.afterCall.isPlaying", src.isPlaying);
        src.Stop();
        src.PlayScheduled(AudioSettings.dspTime + 0.15);
        Record("scheduled.afterCall.isPlaying", src.isPlaying);
        src.Stop();

        // PlayOneShot on a source holding a container
        src.PlayOneShot(toneB, 0.5f);
        Record("oneshot.isPlaying", src.isPlaying);
        Record("oneshot.keepsResource", ReferenceEquals(src.resource, seqManual) && src.clip == null);
        src.Stop();
        yield return null;
        DrainLogs();

        // Infinite zero-interval Pulse loop guard:
        // 1) Infinite+Pulse asset is clamped to 0.01s on load so loop=false and loop=true both keep playing.
        src.resource = badPulse;
        src.loop = false;
        src.Play();
        yield return WaitFrames(3);
        Record("badInfinitePulse.loopFalse.isPlaying", src.isPlaying);
        Record("badInfinitePulse.loopFalse.log", DrainLogs());
        src.Stop();
        yield return null;
        DrainLogs();

        src.loop = true;
        src.Play();
        yield return WaitFrames(4);
        Record("badInfinitePulse.loopTrue.isPlaying", src.isPlaying);
        Record("badInfinitePulse.loopTrue.log", DrainLogs());
        src.loop = false;
        src.Stop();
        yield return null;
        DrainLogs();

        // 2) Clips+Pulse asset with triggerTime=0: loop=false stays playing cleanly, loop=true triggers the infinite-pulse stop guard.
        src.resource = badLoopPulse;
        src.loop = false;
        src.Play();
        yield return WaitFrames(2);
        Record("badLoopPulse.loopFalse.isPlaying", src.isPlaying);
        Record("badLoopPulse.loopFalse.log", DrainLogs());
        src.Stop();
        yield return null;
        DrainLogs();

        src.loop = true;
        src.Play();
        yield return WaitFrames(4);
        Record("badLoopPulse.loopTrue.isPlaying", src.isPlaying);
        Record("badLoopPulse.loopTrue.log", DrainLogs());
        src.loop = false;
        src.Stop();
        yield return null;

        // 4. Rendered waveform & playback semantics via AudioRenderer
        int rate = AudioSettings.outputSampleRate;
        int channels = AudioRenderer.GetSampleCountForCaptureFrame() > 0 ? 2 : 2;
        if (AudioSettings.speakerMode == AudioSpeakerMode.Mono) channels = 1;

        AudioRenderer.Start();
        yield return null;
        // Flush any residual buffers
        RenderAndMeasure(rate, channels, 4096);

        // 4a. SeqManual: Trigger 1 -> ToneA (500 Hz, 0 dB), Trigger 2 -> skips disabled ToneB & null -> ToneC (2000 Hz, -6.02 dB), Trigger 3 -> wraps to ToneA
        src.resource = seqManual;
        src.volume = 1f;
        src.pitch = 1f;
        src.Play();
        yield return null;
        var m1 = RenderAndMeasure(rate, channels, (int)(rate * 0.16f));
        Record("render.seq1.audible", m1.rms > 0.1f);
        Record("render.seq1.isToneA", m1.estHz > 400f && m1.estHz < 650f);

        yield return WaitFrames(2);
        src.Play();
        yield return null;
        var m2 = RenderAndMeasure(rate, channels, (int)(rate * 0.16f));
        Record("render.seq2.audible", m2.rms > 0.05f);
        Record("render.seq2.isToneC", m2.estHz > 1700f && m2.estHz < 2300f);
        float rmsRatio = m1.rms > 0f ? m2.rms / m1.rms : 0f;
        Record("render.seq2.rmsRatio", rmsRatio);

        yield return WaitFrames(2);
        src.Play();
        yield return null;
        var m3 = RenderAndMeasure(rate, channels, (int)(rate * 0.16f));
        Record("render.seq3.wrapsToToneA", m3.estHz > 400f && m3.estHz < 650f);
        src.Stop();
        yield return null;
        RenderAndMeasure(rate, channels, 2048);

        // 4b. AutoOffsetClips: -6.0206 dB (~0.5x), +1200 cents (2x pitch: ToneA 500->1000 Hz, ToneC 2000->4000 Hz), Offset 0.05s, Clips=2
        src.resource = autoOffset;
        src.Play();
        yield return null;
        // First clip plays at 2x speed -> 0.06s duration, 1000 Hz
        var ao1 = RenderAndMeasure(rate, channels, (int)(rate * 0.07f));
        Record("render.autoOffset.clip1.is1000Hz", ao1.estHz > 850f && ao1.estHz < 1150f);
        Record("render.autoOffset.clip1.attenuated", ao1.peak > 0.2f && ao1.peak < 0.6f);
        // Advance through offset gap + second clip (~0.18s total)
        float maxClip2Hz = 0f;
        for (int step = 0; step < 12; step++)
        {
            yield return null;
            var seg = RenderAndMeasure(rate, channels, (int)(rate * 0.025f));
            if (seg.estHz > maxClip2Hz) maxClip2Hz = seg.estHz;
        }
        Record("render.autoOffset.clip2.is4000Hz", maxClip2Hz > 3400f && maxClip2Hz < 4600f);
        for (int step = 0; step < 10; step++)
        {
            yield return null;
            RenderAndMeasure(rate, channels, (int)(rate * 0.025f));
        }
        Record("render.autoOffset.finished", !src.isPlaying);

        // 4c. AutoPulseCycles: 2 clips at Pulse 0.06s, Cycles=1 -> finishes cleanly
        src.resource = autoPulse;
        src.Play();
        yield return null;
        bool pulseStarted = src.isPlaying;
        float pulsePeak = 0f;
        for (int step = 0; step < 16; step++)
        {
            yield return null;
            var seg = RenderAndMeasure(rate, channels, (int)(rate * 0.025f));
            if (seg.peak > pulsePeak) pulsePeak = seg.peak;
        }
        Record("render.autoPulse.started", pulseStarted);
        Record("render.autoPulse.audible", pulsePeak > 0.2f);
        Record("render.autoPulse.finished", !src.isPlaying);

        // 4d. RandomAvoid: avoidRepeatingLast=2 on 3 elements -> no element repeats within 2 consecutive triggers!
        src.resource = randomAvoid;
        var pickedOrder = new List<int>();
        bool randBoundsOk = true;
        for (int t = 0; t < 9; t++)
        {
            src.Play();
            yield return null;
            var seg = RenderAndMeasure(rate, channels, (int)(rate * 0.16f));
            // Map measured Hz (within +-200 cents = [0.891x, 1.122x]) back to ToneA(500)/ToneB(1000)/ToneC(2000)
            int idx = seg.estHz < 720f ? 0 : seg.estHz < 1450f ? 1 : 2;
            pickedOrder.Add(idx);
            if (seg.peak < 0.25f || seg.peak > 0.95f) randBoundsOk = false;
            yield return WaitFrames(2);
        }
        bool avoidOk = true;
        for (int i = 1; i < pickedOrder.Count; i++)
        {
            if (pickedOrder[i] == pickedOrder[i - 1]) avoidOk = false;
            if (i >= 2 && pickedOrder[i] == pickedOrder[i - 2]) avoidOk = false;
        }
        Record("render.randomAvoid.noRepeatWithin2", avoidOk);
        Record("render.randomAvoid.boundsOk", randBoundsOk);
        src.Stop();
        yield return null;
        RenderAndMeasure(rate, channels, 2048);

        // 4e. ShuffleAuto: Cycles=1 on 3 elements -> plays all 3 distinct clips and stops!
        src.resource = shuffleAuto;
        src.Play();
        yield return null;
        var seenShuffle = new HashSet<int>();
        for (int step = 0; step < 30; step++)
        {
            yield return null;
            var seg = RenderAndMeasure(rate, channels, (int)(rate * 0.03f));
            if (seg.rms > 0.1f && seg.estHz > 300f)
            {
                int idx = seg.estHz < 750f ? 0 : seg.estHz < 1500f ? 1 : 2;
                seenShuffle.Add(idx);
            }
        }
        Record("render.shuffle.sawAll3", seenShuffle.Count == 3);
        Record("render.shuffle.finished", !src.isPlaying);

        AudioRenderer.Stop();
        Destroy(srcGo);

        Record("complete", true);
        Directory.CreateDirectory(m_Directory);
        File.WriteAllText(Path.Combine(m_Directory, "values.jsonl"), m_Output.ToString());
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
