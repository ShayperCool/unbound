using System;
using System.Collections.Generic;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using UnityEngine.Experimental.Audio;
using UnityEngine.Experimental.Video;
using UnityEngine.Video;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public sealed class AudioSampleProviderTests
    {
        sealed class LogCapture : ILogHandler
        {
            internal readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception.ToString()));
        }

        [Fact]
        public void RingBufferRoundTripWraparoundAndDispose()
        {
            var provider = AudioSampleProvider.Create(2, 1024);
            try
            {
                Assert.True(provider.valid);
                Assert.True(provider.id > 0);
                Assert.Equal((ushort)2, provider.channelCount);
                Assert.Equal(1024u, provider.sampleRate);
                Assert.Equal(1024u, provider.maxSampleFrameCount);
                Assert.Equal(0u, provider.availableSampleFrameCount);
                Assert.Equal(1024u, provider.freeSampleFrameCount);
                Assert.Equal(0u, provider.freeSampleFrameCountLowThreshold);
                Assert.False(provider.enableSampleFramesAvailableEvents);
                Assert.False(provider.enableSilencePadding);
                Assert.Equal(1f, provider.GetSpeed());

                var src = new NativeArray<float>(600 * 2, Allocator.Temp);
                var dst = new NativeArray<float>(512 * 2, Allocator.Temp);
                try
                {
                    for (int i = 0; i < 600; i++)
                    {
                        src[i * 2] = 0.5f;
                        src[i * 2 + 1] = -0.25f;
                    }
                    Assert.Equal(600u, provider.QueueSampleFrames(src));
                    Assert.Equal(600u, provider.availableSampleFrameCount);
                    Assert.Equal(424u, provider.freeSampleFrameCount);

                    uint got = provider.ConsumeSampleFrames(dst);
                    Assert.Equal(512u, got);
                    Assert.Equal(0.5f, dst[0]);
                    Assert.Equal(-0.25f, dst[1]);
                    Assert.Equal(0.5f, dst[511 * 2]);
                    Assert.Equal(-0.25f, dst[511 * 2 + 1]);
                    Assert.Equal(88u, provider.availableSampleFrameCount);

                    // Queue distinct values across ring buffer wraparound boundary and read them back.
                    for (int i = 0; i < 600; i++)
                    {
                        src[i * 2] = 0.75f;
                        src[i * 2 + 1] = -0.125f;
                    }
                    Assert.Equal(600u, provider.QueueSampleFrames(src));
                    Assert.Equal(688u, provider.availableSampleFrameCount);
                    Assert.Equal(512u, provider.ConsumeSampleFrames(dst));
                    // First 88 frames from first batch, next 424 frames from wrapped second batch.
                    Assert.Equal(0.5f, dst[87 * 2]);
                    Assert.Equal(-0.25f, dst[87 * 2 + 1]);
                    Assert.Equal(0.75f, dst[88 * 2]);
                    Assert.Equal(-0.125f, dst[88 * 2 + 1]);
                    Assert.Equal(0.75f, dst[511 * 2]);
                    Assert.Equal(-0.125f, dst[511 * 2 + 1]);

                    // Remaining 176 wrapped frames read cleanly.
                    Assert.Equal(176u, provider.ConsumeSampleFrames(dst));
                    Assert.Equal(0.75f, dst[175 * 2]);
                    Assert.Equal(-0.125f, dst[175 * 2 + 1]);
                    Assert.Equal(0u, provider.availableSampleFrameCount);

                    // Lookup returns the same scripting wrapper instance.
                    var again = AudioSampleProvider.Lookup(provider.id, null, 0);
                    Assert.Same(provider, again);
                }
                finally
                {
                    src.Dispose();
                    dst.Dispose();
                }
            }
            finally
            {
                uint id = provider.id;
                provider.Dispose();
                Assert.False(provider.valid);
                Assert.Equal(0u, provider.id);
                Assert.False(AudioSampleProvider.InternalIsValid(id));
            }
        }

        [Fact]
        public void SilencePaddingControlsEmptyAndPartialUnderflow()
        {
            using var provider = AudioSampleProvider.Create(2, 512);
            var dst = new NativeArray<float>(256 * 2, Allocator.Temp);
            var src = new NativeArray<float>(100 * 2, Allocator.Temp);
            try
            {
                for (int i = 0; i < dst.Length; i++) dst[i] = 1f;

                provider.enableSilencePadding = false;
                Assert.Equal(0u, provider.ConsumeSampleFrames(dst));
                Assert.Equal(1f, dst[0]);

                provider.enableSilencePadding = true;
                Assert.Equal(256u, provider.ConsumeSampleFrames(dst));
                Assert.Equal(0f, dst[0]);
                Assert.Equal(0f, dst[dst.Length - 1]);

                for (int i = 0; i < src.Length; i++) src[i] = 0.5f;
                provider.QueueSampleFrames(src);
                for (int i = 0; i < dst.Length; i++) dst[i] = 1f;
                provider.enableSilencePadding = false;
                uint shortRead = provider.ConsumeSampleFrames(dst);
                Assert.Equal(100u, shortRead);
                Assert.Equal(0.5f, dst[0]);
                Assert.Equal(0.5f, dst[99 * 2]);
                Assert.Equal(1f, dst[100 * 2]);

                provider.QueueSampleFrames(src);
                for (int i = 0; i < dst.Length; i++) dst[i] = 1f;
                provider.enableSilencePadding = true;
                Assert.Equal(256u, provider.ConsumeSampleFrames(dst));
                Assert.Equal(0.5f, dst[0]);
                Assert.Equal(0f, dst[100 * 2]);
                Assert.Equal(0f, dst[dst.Length - 1]);

                // Small-chunk (<= 64 frames) consumption advances ReadPos without livelock.
                provider.enableSilencePadding = false;
                provider.QueueSampleFrames(src);
                var small = new NativeArray<float>(32 * 2, Allocator.Temp);
                try
                {
                    Assert.Equal(32u, provider.ConsumeSampleFrames(small));
                    Assert.Equal(0.5f, small[0]);
                    Assert.Equal(68u, provider.availableSampleFrameCount);
                    Assert.Equal(32u, provider.ConsumeSampleFrames(small));
                    Assert.Equal(36u, provider.availableSampleFrameCount);
                    Assert.Equal(32u, provider.ConsumeSampleFrames(small));
                    Assert.Equal(4u, provider.ConsumeSampleFrames(small));
                    Assert.Equal(0u, provider.availableSampleFrameCount);
                }
                finally { small.Dispose(); }
            }
            finally
            {
                dst.Dispose();
                src.Dispose();
            }
        }

        [Fact]
        public unsafe void ThresholdEventsOverflowWarningAndNativeConsumeWork()
        {
            var prev = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            Debug.unityLogger.logHandler = capture;
            try
            {
                using var provider = AudioSampleProvider.Create(2, 256);
                int availManaged = 0;
                int availNative = 0;
                int overflowManaged = 0;
                int overflowNative = 0;
                uint overflowCount = 0;
                uint consumedInHandler = 0;

                using var eventBuf = new NativeArray<float>(128 * 2, Allocator.Temp);
                provider.freeSampleFrameCountLowThreshold = 192; // triggers when >= 64 frames queued
                provider.enableSampleFramesAvailableEvents = true;
                provider.sampleFramesAvailable += (p, _) =>
                {
                    availManaged++;
                    consumedInHandler += p.ConsumeSampleFrames(eventBuf);
                };
                provider.SetSampleFramesAvailableNativeHandler((ud, id, count) => { availNative++; }, IntPtr.Zero);
                provider.sampleFramesOverflow += (p, dropped) => { overflowManaged++; overflowCount += dropped; };
                provider.SetSampleFramesOverflowNativeHandler((ud, id, dropped) => { overflowNative++; }, IntPtr.Zero);

                var chunk = new NativeArray<float>(100 * 2, Allocator.Temp);
                try
                {
                    for (int i = 0; i < chunk.Length; i++) chunk[i] = 0.25f;
                    Assert.Equal(100u, provider.QueueSampleFrames(chunk));
                }
                finally { chunk.Dispose(); }
                Assert.Equal(1, availManaged);
                Assert.Equal(1, availNative);
                Assert.True(consumedInHandler > 0u);

                // Clear available handler & fill past capacity to trigger overflow.
                provider.enableSampleFramesAvailableEvents = false;
                provider.ClearSampleFramesAvailableNativeHandler();
                using var big = new NativeArray<float>(300 * 2, Allocator.Temp);
                uint queued = provider.QueueSampleFrames(big);
                Assert.True(queued <= 256u);
                Assert.Equal(1, overflowManaged);
                Assert.Equal(1, overflowNative);
                Assert.Equal(300u - queued, overflowCount);
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("buffer overflow"));

                // Direct native consume function reads buffered samples.
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    var fn = AudioSampleProvider.consumeSampleFramesNativeFunction;
                    Assert.NotNull(fn);
                    using var nativeOut = new NativeArray<float>(128 * 2, Allocator.Temp);
                    uint got = fn(provider.id, (IntPtr)NativeArrayUnsafeUtility.GetUnsafePtr(nativeOut), 128u);
                    Assert.Equal(128u, got);
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
            }
        }

        [Fact]
        public void SubscribeBeforeOutputEnabledTriggersOnEnableWithoutWedge()
        {
            using var provider = AudioSampleProvider.Create(2, 256);
            AudioSampleProvider.SetOutputEnabledInternal(provider.id, false);
            int availEvents = 0;
            uint consumed = 0;
            var eventBuf = new NativeArray<float>(128 * 2, Allocator.Temp);
            var fill = new NativeArray<float>(256 * 2, Allocator.Temp);
            try
            {
                for (int i = 0; i < fill.Length; i++) fill[i] = 0.25f;
                provider.sampleFramesAvailable += (p, _) =>
                {
                    availEvents++;
                    consumed += p.ConsumeSampleFrames(eventBuf);
                };
                provider.freeSampleFrameCountLowThreshold = 128;
                provider.enableSampleFramesAvailableEvents = true;

                // Pre-filling while output is disabled does not fire prematurely.
                Assert.Equal(256u, provider.QueueSampleFrames(fill));
                Assert.Equal(0, availEvents);
                Assert.Equal(0u, consumed);

                // Enabling output fires the armed threshold event and drains frames.
                AudioSampleProvider.SetOutputEnabledInternal(provider.id, true);
                Assert.Equal(1, availEvents);
                Assert.Equal(128u, consumed);
            }
            finally
            {
                eventBuf.Dispose();
                fill.Dispose();
            }
        }

        [Fact]
        public void OutputDisabledPreservesBufferedFramesAndRespectsSilencePadding()
        {
            using var provider = AudioSampleProvider.Create(2, 512);
            var src = new NativeArray<float>(200 * 2, Allocator.Temp);
            var dst = new NativeArray<float>(128 * 2, Allocator.Temp);
            try
            {
                for (int i = 0; i < src.Length; i++) src[i] = 0.5f;
                Assert.Equal(200u, provider.QueueSampleFrames(src));
                Assert.Equal(312u, AudioSampleProvider.FreeSampleFrameCountInternal(provider.id));

                AudioSampleProvider.SetOutputEnabledInternal(provider.id, false);
                provider.enableSilencePadding = false;
                Assert.Equal(0u, provider.ConsumeSampleFrames(dst));
                Assert.Equal(200u, provider.availableSampleFrameCount);

                for (int i = 0; i < dst.Length; i++) dst[i] = 1f;
                provider.enableSilencePadding = true;
                Assert.Equal(128u, provider.ConsumeSampleFrames(dst));
                Assert.Equal(0f, dst[0]);
                Assert.Equal(200u, provider.availableSampleFrameCount);

                AudioSampleProvider.SetOutputEnabledInternal(provider.id, true);
                provider.enableSilencePadding = false;
                Assert.Equal(128u, provider.ConsumeSampleFrames(dst));
                Assert.True(provider.availableSampleFrameCount < 200u);
            }
            finally
            {
                src.Dispose();
                dst.Dispose();
            }
        }

        [Fact]
        public void VideoPlayerExtensionsValidationAndUnmeasuredGate()
        {
            var go = new GameObject("vp-api-test");
            try
            {
                var vp = go.AddComponent<VideoPlayer>();
                vp.controlledAudioTrackCount = 1;
                vp.audioOutputMode = VideoAudioOutputMode.APIOnly;

                Assert.Throws<NullReferenceException>(() => ((VideoPlayer)null).GetAudioSampleProvider(0));
                Assert.Throws<ArgumentOutOfRangeException>(() => vp.GetAudioSampleProvider(1));
                vp.audioOutputMode = VideoAudioOutputMode.Direct;
                Assert.Throws<InvalidOperationException>(() => vp.GetAudioSampleProvider(0));
                vp.audioOutputMode = VideoAudioOutputMode.APIOnly;

                if (Unbound.Runtime.Compat.VideoAudioApiOnlyMeasured)
                {
                    Assert.Throws<InvalidOperationException>(() => vp.GetAudioSampleProvider(0));
                }

                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var prev = Debug.unityLogger.logHandler;
                    var capture = new LogCapture();
                    Debug.unityLogger.logHandler = capture;
                    try
                    {
                        Unbound.Runtime.Stubs.Forget("UnityEngine.Experimental.Video.VideoPlayerExtensions.GetAudioSampleProvider");
                        Unbound.Runtime.Stubs.Forget("UnityEngine.Experimental.Audio.AudioSampleProvider.consumeSampleFramesNativeFunction");
                        Assert.Null(vp.GetAudioSampleProvider(0));
                        Assert.Null(AudioSampleProvider.consumeSampleFramesNativeFunction);
                        Assert.Contains(capture.Entries, e => e.Message.Contains("VideoPlayerExtensions.GetAudioSampleProvider"));
                        Assert.Contains(capture.Entries, e => e.Message.Contains("AudioSampleProvider.consumeSampleFramesNativeFunction"));
                    }
                    finally
                    {
                        Debug.unityLogger.logHandler = prev;
                    }
                }
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }
    }
}
