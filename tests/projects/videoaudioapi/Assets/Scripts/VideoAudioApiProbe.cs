using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEngine;
using UnityEngine.Experimental.Audio;
using UnityEngine.Experimental.Video;
using UnityEngine.Video;

/// <summary>
/// Measures VideoPlayer AudioOutputMode.APIOnly and AudioSampleProvider in Editor Play mode
/// on Assets/Video/tone.webm (VP8 64x48, 10 fps, 3s, 48 kHz stereo Vorbis stepping every 0.5 s
/// through 300, 450, 600, 750, 900, 1050 Hz, left amp 0.5, right amp 0.25).
/// </summary>
public sealed class VideoAudioApiProbe : MonoBehaviour
{
    sealed class Block
    {
        public string Phase;
        public double RmsLeft, RmsRight, Frequency;
        public int Frames;
    }

    StringBuilder m_Output;
    string m_Directory;
    readonly List<Block> m_Blocks = new List<Block>();
    readonly List<float> m_ListenerRms = new List<float>();
    bool m_SampleListener;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("VIDEO_AUDIO_API_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        var probe = new GameObject("VideoAudioApiProbe").AddComponent<VideoAudioApiProbe>();
        probe.m_Directory = directory;
        probe.m_Output = new StringBuilder();
        new GameObject("Listener").AddComponent<AudioListener>();
    }

    void Put(string key, params object[] values) =>
        m_Output.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(values)).Append("}\n");

    IEnumerator Start()
    {
        var clip = AssetDatabase.LoadAssetAtPath<VideoClip>("Assets/Video/tone.webm");
        yield return CheckValidationAndMeta(clip);
        yield return CheckPlayToEnd(clip);
        yield return CheckPauseResume(clip);
        yield return CheckSeek(clip);
        yield return CheckLoop(clip);
        yield return CheckEventsAndOverflow(clip);
        yield return CheckNativeConsumeAndLifecycle(clip);
        m_Output.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(m_Directory);
        File.WriteAllText(Path.Combine(m_Directory, "values.jsonl"), m_Output.ToString());
        EditorApplication.Exit(0);
    }

    void Update()
    {
        if (!m_SampleListener) return;
        var samples = new float[1024];
        AudioListener.GetOutputData(samples, 0);
        m_ListenerRms.Add((float)Math.Sqrt(samples.Select(s => (double)s * s).Average()));
    }

    static string CatchType(Action action)
    {
        try { action(); return "none"; }
        catch (Exception e) { return e.GetType().Name; }
    }

    VideoPlayer CreatePlayer(string name, VideoClip clip, bool loop, bool trackEnabled, out GameObject go, out AudioSource source)
    {
        go = new GameObject("VideoApi " + name);
        source = go.AddComponent<AudioSource>();
        source.playOnAwake = false;
        var vp = go.AddComponent<VideoPlayer>();
        vp.playOnAwake = false;
        vp.renderMode = VideoRenderMode.APIOnly;
        vp.clip = clip;
        vp.isLooping = loop;
        vp.audioOutputMode = VideoAudioOutputMode.APIOnly;
        vp.EnableAudioTrack(0, trackEnabled);
        return vp;
    }

    IEnumerator PrepareAndWait(VideoPlayer vp)
    {
        vp.Prepare();
        float waited = 0f;
        while (!vp.isPrepared && waited < 10f) { waited += Time.unscaledDeltaTime; yield return null; }
    }

    IEnumerator CheckValidationAndMeta(VideoClip clip)
    {
        var vp = CreatePlayer("validation", clip, false, true, out var go, out _);
        Put("validation.trackOutOfRange", CatchType(() => vp.GetAudioSampleProvider(1)));
        vp.audioOutputMode = VideoAudioOutputMode.Direct;
        Put("validation.wrongMode", CatchType(() => vp.GetAudioSampleProvider(0)));
        vp.audioOutputMode = VideoAudioOutputMode.APIOnly;
        Put("validation.notPrepared", CatchType(() => vp.GetAudioSampleProvider(0)));
        yield return PrepareAndWait(vp);

        var p1 = vp.GetAudioSampleProvider(0);
        var p2 = vp.GetAudioSampleProvider(0);
        Put("meta.basic", p1.valid, p1.id > 0, p1.trackIndex, p1.owner == vp, p1.channelCount, (int)p1.sampleRate, (int)p1.maxSampleFrameCount);
        Put("meta.defaults", (int)p1.freeSampleFrameCountLowThreshold, p1.enableSampleFramesAvailableEvents, p1.enableSilencePadding, ReferenceEquals(p1, p2));

        // Empty-buffer silence padding control: false -> 0 frames, true -> full requested zero frames.
        var padBuf = new NativeArray<float>(256 * p1.channelCount, Allocator.Temp);
        try
        {
            for (int i = 0; i < padBuf.Length; i++) padBuf[i] = 1f;
            p1.enableSilencePadding = false;
            uint cFalse = p1.ConsumeSampleFrames(padBuf);
            p1.enableSilencePadding = true;
            uint cTrue = p1.ConsumeSampleFrames(padBuf);
            float maxAbs = 0f;
            for (int i = 0; i < padBuf.Length; i++) maxAbs = Math.Max(maxAbs, Math.Abs(padBuf[i]));
            p1.enableSilencePadding = false;
            Put("meta.silencePadding", (int)cFalse, (int)cTrue, maxAbs);
        }
        finally { padBuf.Dispose(); }

        Destroy(go);
        yield return new WaitForSecondsRealtime(0.15f);

        var vpOff = CreatePlayer("trackOff", clip, false, false, out var goOff, out _);
        yield return PrepareAndWait(vpOff);
        Put("validation.trackDisabled", CatchType(() => vpOff.GetAudioSampleProvider(0)));
        Destroy(goOff);
        yield return new WaitForSecondsRealtime(0.15f);
    }

    void DrainIntoBlocks(AudioSampleProvider provider, string phase, NativeArray<float> buf)
    {
        int ch = provider.channelCount;
        int rate = (int)provider.sampleRate;
        int guard = 0;
        while (guard++ < 32)
        {
            uint got = provider.ConsumeSampleFrames(buf);
            if (got == 0) break;
            if (phase == "" || ch < 2) continue;
            int frames = (int)got;
            double left = 0, right = 0;
            int crossings = 0;
            for (int i = 0; i < frames; i++)
            {
                float l = buf[i * ch], r = buf[i * ch + 1];
                left += l * l;
                right += r * r;
                if (i > 0 && (buf[(i - 1) * ch] < 0) != (l < 0)) crossings++;
            }
            m_Blocks.Add(new Block
            {
                Phase = phase,
                Frames = frames,
                RmsLeft = Math.Sqrt(left / frames),
                RmsRight = Math.Sqrt(right / frames),
                Frequency = crossings * 0.5 * rate / frames,
            });
        }
    }

    IEnumerator PumpDrain(AudioSampleProvider provider, string phase, float seconds, NativeArray<float> buf)
    {
        float end = Time.realtimeSinceStartup + seconds;
        while (Time.realtimeSinceStartup < end)
        {
            DrainIntoBlocks(provider, phase, buf);
            yield return null;
        }
        DrainIntoBlocks(provider, phase, buf);
    }

    IEnumerator PumpPaced(AudioSampleProvider provider, string phase, float seconds, NativeArray<float> buf)
    {
        int ch = provider.channelCount;
        int rate = (int)provider.sampleRate;
        int chunkFrames = buf.Length / Math.Max(1, ch);
        float start = Time.realtimeSinceStartup;
        float end = start + seconds;
        double consumed = 0;
        while (Time.realtimeSinceStartup < end)
        {
            double budget = (Time.realtimeSinceStartup - start) * rate;
            int guard = 0;
            while (consumed + chunkFrames <= budget + chunkFrames && guard++ < 4)
            {
                uint got = provider.ConsumeSampleFrames(buf);
                if (got == 0) break;
                consumed += got;
                RecordBlock(phase, ch, rate, (int)got, buf);
            }
            yield return null;
        }
    }

    void RecordBlock(string phase, int ch, int rate, int frames, NativeArray<float> buf)
    {
        if (phase == "" || ch < 2 || frames <= 0) return;
        double left = 0, right = 0;
        int crossings = 0;
        for (int i = 0; i < frames; i++)
        {
            float l = buf[i * ch], r = buf[i * ch + 1];
            left += l * l;
            right += r * r;
            if (i > 0 && (buf[(i - 1) * ch] < 0) != (l < 0)) crossings++;
        }
        m_Blocks.Add(new Block
        {
            Phase = phase,
            Frames = frames,
            RmsLeft = Math.Sqrt(left / frames),
            RmsRight = Math.Sqrt(right / frames),
            Frequency = crossings * 0.5 * rate / frames,
        });
    }

    static object StepSummary(string name, List<int> steps)
    {
        if (name == "play") return steps.ToArray();
        if (name == "loop")
        {
            int at = Enumerable.Range(1, Math.Max(0, steps.Count - 1)).FirstOrDefault(i => steps[i] < steps[i - 1]);
            return at > 0 ? new object[] { steps[at - 1], steps[at] } : new object[] { steps.Count > 0 ? steps[steps.Count - 1] : -1, -1 };
        }
        bool ascending = Enumerable.Range(1, Math.Max(0, steps.Count - 1)).All(i => steps[i] == steps[i - 1] + 1);
        return new object[] { steps.Count > 0 ? steps[0] : -1, ascending };
    }

    void Summarize(string name, params string[] expectedPhases)
    {
        foreach (var phase in expectedPhases)
        {
            var mine = m_Blocks.Where(b => b.Phase == phase).ToList();
            var sounding = mine.Where(b => b.RmsLeft > 0.01 && b.Frames >= 256).ToList();
            var steps = new List<int>();
            int previous = -1, run = 0;
            foreach (var b in sounding)
            {
                int step = (int)Math.Round((b.Frequency - 300) / 150);
                if (step == previous) run++; else { previous = step; run = 1; }
                if (run == 2 && (steps.Count == 0 || steps[steps.Count - 1] != step)) steps.Add(step);
            }
            var steady = sounding.Where(b => Math.Abs((b.Frequency - 300) / 150 - Math.Round((b.Frequency - 300) / 150)) < 0.2).ToList();
            Put(name + "." + phase,
                sounding.Count > 0,
                StepSummary(name, steps),
                steady.Count == 0 ? 0 : Math.Round(steady.Average(b => b.RmsLeft), 2),
                steady.Count == 0 ? 0 : Math.Round(steady.Average(b => b.RmsRight), 2));
        }
        Put(name + ".listener", m_ListenerRms.Count > 0 && m_ListenerRms.Max() > 0.01);
        m_Blocks.Clear();
    }

    IEnumerator CheckPlayToEnd(VideoClip clip)
    {
        var vp = CreatePlayer("play", clip, false, true, out var go, out var source);
        yield return PrepareAndWait(vp);
        var provider = vp.GetAudioSampleProvider(0);
        m_ListenerRms.Clear();
        m_SampleListener = true;
        using (var buf = new NativeArray<float>(1024 * provider.channelCount, Allocator.Persistent))
        {
            vp.Play();
            yield return PumpDrain(provider, "a", 3.4f, buf);
        }
        m_SampleListener = false;
        Put("play.sourcePlaying", source.isPlaying);
        Summarize("play", "a");
        vp.Stop();
        Destroy(go);
        yield return new WaitForSecondsRealtime(0.2f);
    }

    IEnumerator CheckPauseResume(VideoClip clip)
    {
        var vp = CreatePlayer("pause", clip, false, true, out var go, out _);
        yield return PrepareAndWait(vp);
        var provider = vp.GetAudioSampleProvider(0);
        m_ListenerRms.Clear();
        m_SampleListener = true;
        using (var buf = new NativeArray<float>(1024 * provider.channelCount, Allocator.Persistent))
        {
            vp.Play();
            yield return PumpPaced(provider, "a", 0.7f, buf);
            vp.Pause();
            yield return new WaitForSecondsRealtime(0.15f);
            DrainIntoBlocks(provider, "", buf);
            yield return PumpPaced(provider, "paused", 0.45f, buf);
            vp.Play();
            yield return PumpPaced(provider, "resumed", 0.65f, buf);
        }
        m_SampleListener = false;
        Summarize("pause", "a", "paused", "resumed");
        vp.Stop();
        Destroy(go);
        yield return new WaitForSecondsRealtime(0.2f);
    }

    IEnumerator CheckSeek(VideoClip clip)
    {
        var vp = CreatePlayer("seek", clip, false, true, out var go, out _);
        yield return PrepareAndWait(vp);
        var provider = vp.GetAudioSampleProvider(0);
        m_ListenerRms.Clear();
        m_SampleListener = true;
        using (var buf = new NativeArray<float>(1024 * provider.channelCount, Allocator.Persistent))
        {
            vp.Play();
            yield return PumpPaced(provider, "a", 0.25f, buf);
            vp.Pause();
            yield return new WaitForSecondsRealtime(0.15f);
            DrainIntoBlocks(provider, "", buf);
            bool done = false;
            vp.seekCompleted += _ => done = true;
            vp.time = 2.0;
            float waited = 0f;
            while (!done && waited < 5f) { waited += Time.unscaledDeltaTime; yield return null; }
            DrainIntoBlocks(provider, "", buf);
            vp.Play();
            yield return PumpPaced(provider, "afterSeek", 0.5f, buf);
        }
        m_SampleListener = false;
        Summarize("seek", "a", "afterSeek");
        vp.Stop();
        Destroy(go);
        yield return new WaitForSecondsRealtime(0.2f);
    }

    IEnumerator CheckLoop(VideoClip clip)
    {
        var vp = CreatePlayer("loop", clip, true, true, out var go, out _);
        yield return PrepareAndWait(vp);
        var provider = vp.GetAudioSampleProvider(0);
        m_ListenerRms.Clear();
        m_SampleListener = true;
        using (var buf = new NativeArray<float>(1024 * provider.channelCount, Allocator.Persistent))
        {
            vp.Play();
            yield return PumpDrain(provider, "a", 4.2f, buf);
        }
        m_SampleListener = false;
        Summarize("loop", "a");
        vp.Stop();
        Destroy(go);
        yield return new WaitForSecondsRealtime(0.2f);
    }

    IEnumerator CheckEventsAndOverflow(VideoClip clip)
    {
        var vp = CreatePlayer("events", clip, false, true, out var go, out _);
        yield return PrepareAndWait(vp);
        var provider = vp.GetAudioSampleProvider(0);
        int availEvents = 0;
        uint consumedInEvent = 0;
        var eventBuf = new NativeArray<float>(2048 * provider.channelCount, Allocator.Persistent);
        vp.Play();
        yield return new WaitForSecondsRealtime(0.1f);
        // Drain one chunk so freeSampleFrameCount rises above threshold, then let the decoder refill across it.
        provider.ConsumeSampleFrames(eventBuf);
        provider.ConsumeSampleFrames(eventBuf);
        // Configure threshold and enable events BEFORE subscribing so only decoder pushes can fire onAvail,
        // and verify no synchronous firing as well as re-arming after draining above the threshold.
        AudioSampleProvider.SampleFramesHandler onAvail = (p, count) =>
        {
            availEvents++;
            consumedInEvent += p.ConsumeSampleFrames(eventBuf);
        };
        provider.freeSampleFrameCountLowThreshold = provider.maxSampleFrameCount - 1024;
        provider.enableSampleFramesAvailableEvents = true;
        provider.sampleFramesAvailable += onAvail;
        bool syncFired = availEvents > 0;
        yield return new WaitForSecondsRealtime(0.45f);
        int eventsAfterFirst = availEvents;
        while (provider.freeSampleFrameCount <= provider.freeSampleFrameCountLowThreshold)
        {
            if (provider.ConsumeSampleFrames(eventBuf) == 0) break;
        }
        yield return new WaitForSecondsRealtime(0.45f);
        bool rearmedFired = availEvents > eventsAfterFirst;
        provider.sampleFramesAvailable -= onAvail;
        provider.enableSampleFramesAvailableEvents = false;
        eventBuf.Dispose();

        // VideoPlayer backpressures to freeSampleFrameCount without overflowing the ring buffer.
        int overflowEvents = 0;
        uint overflowFrames = 0;
        AudioSampleProvider.SampleFramesHandler onOverflow = (p, count) =>
        {
            overflowEvents++;
            overflowFrames += count;
        };
        provider.sampleFramesOverflow += onOverflow;
        yield return new WaitForSecondsRealtime(1.5f);
        provider.sampleFramesOverflow -= onOverflow;

        Put("events.available", !syncFired, eventsAfterFirst > 0, consumedInEvent > 0, rearmedFired);
        Put("events.overflow", overflowEvents > 0, overflowFrames > 0);
        vp.Stop();
        Destroy(go);
        yield return new WaitForSecondsRealtime(0.2f);
    }

    IEnumerator CheckNativeConsumeAndLifecycle(VideoClip clip)
    {
        var vp = CreatePlayer("lifecycle", clip, false, true, out var go, out _);
        yield return PrepareAndWait(vp);
        var provider = vp.GetAudioSampleProvider(0);
        var fn = AudioSampleProvider.consumeSampleFramesNativeFunction;
        uint nativeFrames = 0;
        vp.Play();
        IntPtr nativeBuf = Marshal.AllocHGlobal(1024 * provider.channelCount * sizeof(float));
        try
        {
            float end = Time.realtimeSinceStartup + 0.4f;
            while (Time.realtimeSinceStartup < end)
            {
                if (fn != null)
                    nativeFrames += fn(provider.id, nativeBuf, 1024);
                yield return null;
            }
        }
        finally { Marshal.FreeHGlobal(nativeBuf); }
        Put("nativeConsume.ok", fn != null, nativeFrames > 0);

        uint idBeforeDispose = provider.id;
        provider.Dispose();
        bool validAfterDispose = provider.valid;
        uint idAfterDispose = provider.id;
        var provider2 = vp.GetAudioSampleProvider(0);
        bool relookupValid = provider2 != null && provider2.valid;
        bool relookupSameId = provider2 != null && provider2.id == idBeforeDispose;

        vp.Stop();
        bool validAfterStopImm = provider2 != null && provider2.valid;
        yield return new WaitForSecondsRealtime(0.2f);
        bool validAfterStopWait = provider2 != null && provider2.valid;
        DestroyImmediate(go);
        yield return new WaitForSecondsRealtime(0.1f);
        bool validAfterDestroy = provider2 != null && provider2.valid;
        Put("lifecycle.disposeAndStop", !validAfterDispose, idAfterDispose == 0, relookupValid, relookupSameId, validAfterStopImm, !validAfterStopWait, !validAfterDestroy);
    }

    static string Json(object value) => value switch
    {
        null => "null",
        string text => "\"" + text.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"",
        bool flag => flag ? "true" : "false",
        float f => f.ToString("R", CultureInfo.InvariantCulture),
        double d => d.ToString("R", CultureInfo.InvariantCulture),
        IEnumerable items => "[" + string.Join(",", items.Cast<object>().Select(Json)) + "]",
        _ => Convert.ToString(value, CultureInfo.InvariantCulture),
    };
}
