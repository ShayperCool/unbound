using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Verifies zero-copy GraphicsBuffer/ComputeBuffer SetData (0 B/call managed allocations,
    /// range/type/blittability validation, LockBufferForWrite mirror coherence) and lazy
    /// AudioClip PCM hydration + UnloadAudioData / streaming memory release.
    /// </summary>
    [Collection("RenderProtocol")]
    public sealed class BuffersAndAudioMemoryTests : IDisposable
    {
        readonly VirtualAudioBackend m_Audio = new VirtualAudioBackend();
        readonly List<Object> m_Objects = new List<Object>();
        readonly GraphicsDeviceProfile m_SavedProfile = GraphicsDeviceProfile.Current;

        public BuffersAndAudioMemoryTests()
        {
            AudioBackend.Use(m_Audio);
            AudioClip.ResetStreamTokensForTests();
            GraphicsDeviceProfile.Select("Metal");
            GfxStream.Flush();
        }

        public void Dispose()
        {
            foreach (var obj in m_Objects)
                if (obj != null) Object.DestroyImmediate(obj, true);
            m_Objects.Clear();
            AudioClip.ResetStreamTokensForTests();
            AudioBackend.Use(null);
            GraphicsDeviceProfile.Select(m_SavedProfile.Type.ToString());
            GfxStream.Flush();
        }

        enum SampleEnum : int { A = 1, B = 2 }

        struct BlittablePair
        {
            public float X;
            public int Y;
        }

        struct NonBlittableWithRef
        {
            public string Label;
            public int Value;
        }

        struct NonBlittableWithBool
        {
            public bool Flag;
            public int Value;
        }

        [StructLayout(LayoutKind.Sequential)]
        struct MarshaledSizeMismatch
        {
            [MarshalAs(UnmanagedType.I8)]
            public byte Value;
        }

        [Fact]
        public void GraphicsBufferAndComputeBufferSetDataAllocateZeroBytesPerCall()
        {
            const int count = 16;
            const int iterations = 10_000;

            using var gbMat = new GraphicsBuffer(GraphicsBuffer.Target.Structured, count, 64);
            using var gbVec = new GraphicsBuffer(GraphicsBuffer.Target.Structured, count, 16);
            using var cbMat = new ComputeBuffer(count, 64);
            using var cbVec = new ComputeBuffer(count, 16);
            var nativeMat = new NativeArray<Matrix4x4>(count, Allocator.Temp);
            try
            {
                var arrMat = new Matrix4x4[count];
                var listVec = new List<Vector4>(count);
                for (int i = 0; i < count; i++)
                {
                    var m = Matrix4x4.Translate(new Vector3(i, i * 2, i * 3));
                    nativeMat[i] = m;
                    arrMat[i] = m;
                    listVec.Add(new Vector4(i, i + 1, i + 2, i + 3));
                }

                // Warm up caches and GfxStream growth buffer so the stream does not resize during measurement.
                for (int i = 0; i < 4; i++)
                {
                    gbMat.SetData(nativeMat);
                    gbMat.SetData(arrMat);
                    gbVec.SetData(listVec);
                    cbMat.SetData(nativeMat);
                    cbMat.SetData(arrMat);
                    cbVec.SetData(listVec);
                    GfxStream.Flush();
                }

                long Measure(Action step)
                {
                    GfxStream.Flush();
                    long before = GC.GetAllocatedBytesForCurrentThread();
                    for (int i = 0; i < iterations; i++)
                    {
                        step();
                        if ((i & 31) == 31) GfxStream.Flush();
                    }
                    long after = GC.GetAllocatedBytesForCurrentThread();
                    GfxStream.Flush();
                    return after - before;
                }

                Assert.Equal(0L, Measure(() => gbMat.SetData(nativeMat)));
                Assert.Equal(0L, Measure(() => gbMat.SetData(arrMat)));
                Assert.Equal(0L, Measure(() => gbVec.SetData(listVec)));
                Assert.Equal(0L, Measure(() => cbMat.SetData(nativeMat)));
                Assert.Equal(0L, Measure(() => cbMat.SetData(arrMat)));
                Assert.Equal(0L, Measure(() => cbVec.SetData(listVec)));
            }
            finally
            {
                nativeMat.Dispose();
            }
        }

        [Fact]
        public void SetDataWritesExactBytesForArrayListAndNativeArrayWithOffsets()
        {
            // Vertex buffer supports LockBufferForWrite, which populates Mirror and keeps it updated on every Write().
            using var gb = new GraphicsBuffer(GraphicsBuffer.Target.Vertex, GraphicsBuffer.UsageFlags.LockBufferForWrite, 8, sizeof(int));
            var initial = gb.LockBufferForWrite<int>(0, 8);
            for (int i = 0; i < 8; i++) initial[i] = 0;
            gb.UnlockBufferAfterWrite<int>(8);

            // Array sub-range write: [10, 20, 30] -> buffer indices [1..4)
            gb.SetData(new[] { 99, 10, 20, 30, 88 }, managedBufferStartIndex: 1, graphicsBufferStartIndex: 1, count: 3);
            // List<T> sub-range write: [40, 50] -> buffer indices [4..6)
            var list = new List<int> { -1, 40, 50, -2 };
            gb.SetData(list, managedBufferStartIndex: 1, graphicsBufferStartIndex: 4, count: 2);
            // NativeArray<T> sub-range write: [60, 70] -> buffer indices [6..8)
            using var native = new NativeArray<int>(new[] { -3, 60, 70 }, Allocator.Temp);
            gb.SetData(native, nativeBufferStartIndex: 1, graphicsBufferStartIndex: 6, count: 2);

            var readback = gb.LockBufferForWrite<int>(0, 8);
            Assert.Equal(new[] { 0, 10, 20, 30, 40, 50, 60, 70 }, readback.ToArray());
            gb.UnlockBufferAfterWrite<int>(0);

            // Zero-count write succeeds without corrupting contents.
            gb.SetData(list, 0, 0, 0);
            gb.SetData(native, 0, 0, 0);
            gb.SetData(Array.Empty<int>(), 0, 0, 0);
            var afterZero = gb.LockBufferForWrite<int>(0, 8);
            Assert.Equal(new[] { 0, 10, 20, 30, 40, 50, 60, 70 }, afterZero.ToArray());
            gb.UnlockBufferAfterWrite<int>(0);
        }

        [Fact]
        public void SetDataSupportsPrimitivesStructsEnumsAndMultiDimensionalArraysAndValidatesErrors()
        {
            using var gb = new GraphicsBuffer(GraphicsBuffer.Target.Vertex, GraphicsBuffer.UsageFlags.LockBufferForWrite, 8, 8);
            // Blittable struct, bool[], char[], enum[], 2D array
            gb.SetData(new[] { new BlittablePair { X = 1.5f, Y = 7 } }, 0, 0, 1);
            gb.SetData(new[] { true, false, true, true }, 0, 0, 4);
            gb.SetData(new[] { 'A', 'B' }, 0, 0, 2);
            gb.SetData(new[] { SampleEnum.A, SampleEnum.B }, 0, 0, 2);
            gb.SetData(new float[2, 2] { { 1f, 2f }, { 3f, 4f } }, 0, 0, 4);

            // Null checks
            Assert.Throws<ArgumentNullException>(() => gb.SetData((Array)null));
            Assert.Throws<ArgumentNullException>(() => gb.SetData((List<int>)null));

            // Non-blittable checks
            Assert.Throws<ArgumentException>(() => gb.SetData(new[] { "nope" }));
            Assert.Throws<ArgumentException>(() => gb.SetData(new[] { new NonBlittableWithRef { Label = "x", Value = 1 } }));
            Assert.Throws<ArgumentException>(() => gb.SetData(new List<NonBlittableWithRef> { new NonBlittableWithRef { Label = "x", Value = 1 } }));
            Assert.Throws<ArgumentException>(() => gb.SetData(new[] { new NonBlittableWithBool { Flag = true, Value = 1 } }));
            Assert.Throws<ArgumentException>(() => gb.SetData(new List<NonBlittableWithBool> { new NonBlittableWithBool { Flag = true, Value = 1 } }));
            // Struct whose Marshal.SizeOf (8) disagrees with managed array stride (1) must be rejected.
            Assert.Throws<ArgumentException>(() => gb.SetData(new[] { new MarshaledSizeMismatch { Value = 1 } }));
            Assert.Throws<ArgumentException>(() => gb.SetData(new List<MarshaledSizeMismatch> { new MarshaledSizeMismatch { Value = 1 } }));
            Assert.Throws<ArgumentException>(() => gb.GetData(new[] { new MarshaledSizeMismatch { Value = 1 } }));

            // Bounds and overflow checks
            var ints = new int[4];
            Assert.Throws<ArgumentOutOfRangeException>(() => gb.SetData(ints, -1, 0, 1));
            Assert.Throws<ArgumentOutOfRangeException>(() => gb.SetData(ints, 0, -1, 1));
            Assert.Throws<ArgumentOutOfRangeException>(() => gb.SetData(ints, 0, 0, -1));
            Assert.Throws<ArgumentOutOfRangeException>(() => gb.SetData(ints, 2, 0, 3));
            Assert.Throws<ArgumentOutOfRangeException>(() => gb.SetData(ints, int.MaxValue, 0, 1));
            Assert.Throws<ArgumentException>(() => gb.SetData(new int[17], 0, 0, 17));
        }

        [Fact]
        public void AudioClipPreloadAndLazyDecodeAndUnloadAudioDataFreePcmMemory()
        {
            var pcmA = new float[48_000 * 2];
            for (int i = 0; i < pcmA.Length; i++) pcmA[i] = (i % 97) * 0.01f;
            var pcmB = new float[24_000];
            for (int i = 0; i < pcmB.Length; i++) pcmB[i] = 0.25f;

            m_Audio.Assets["nopreload"] = (new AudioClipInfo
            {
                Frames = 48_000,
                Channels = 2,
                Frequency = 48_000,
                LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                Preload = 0,
            }, pcmA);
            m_Audio.Assets["preloaded"] = (new AudioClipInfo
            {
                Frames = 24_000,
                Channels = 1,
                Frequency = 48_000,
                LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                Preload = 1,
            }, pcmB);

            var noPreload = AudioClip.FromImport("nopreload", "NoPreload");
            var preloaded = AudioClip.FromImport("preloaded", "Preloaded");
            m_Objects.Add(noPreload);
            m_Objects.Add(preloaded);

            // Metadata is immediately valid while 0 bytes of PCM are resident in RAM.
            Assert.Equal(48_000, noPreload.samples);
            Assert.Equal(2, noPreload.channels);
            Assert.Equal(48_000, noPreload.frequency);
            Assert.Equal(1.0f, noPreload.length, 4);
            Assert.False(noPreload.preloadAudioData);
            Assert.Equal(AudioDataLoadState.Unloaded, noPreload.loadState);
            Assert.Equal(0L, m_Audio.ClipSampleBytes(noPreload.m_Handle));

            Assert.True(preloaded.preloadAudioData);
            Assert.Equal(AudioDataLoadState.Loaded, preloaded.loadState);
            Assert.Equal(0L, m_Audio.ClipSampleBytes(preloaded.m_Handle));
            Assert.Equal(0L, m_Audio.TotalClipSampleBytes());

            // Explicit LoadAudioData hydrates PCM; UnloadAudioData frees it back to 0.
            Assert.True(noPreload.LoadAudioData());
            Assert.Equal(AudioDataLoadState.Loaded, noPreload.loadState);
            Assert.Equal((long)pcmA.Length * sizeof(float), m_Audio.ClipSampleBytes(noPreload.m_Handle));

            var read = new float[8];
            Assert.True(noPreload.GetData(read, 0));
            Assert.Equal(pcmA[0], read[0]);
            Assert.Equal(pcmA[7], read[7]);

            Assert.True(noPreload.UnloadAudioData());
            Assert.Equal(AudioDataLoadState.Unloaded, noPreload.loadState);
            Assert.Equal(0L, m_Audio.ClipSampleBytes(noPreload.m_Handle));

            // Playing a lazily preloaded clip hydrates on demand; UnloadAudioData preserves active
            // playback until Stop and frees PCM once stopped.
            var go = new GameObject("Player");
            m_Objects.Add(go);
            var source = go.AddComponent<AudioSource>();
            source.clip = preloaded;
            source.Play();
            Assert.Equal((long)pcmB.Length * sizeof(float), m_Audio.ClipSampleBytes(preloaded.m_Handle));
            Assert.True(source.isPlaying);

            Assert.True(preloaded.UnloadAudioData());
            Assert.Equal(AudioDataLoadState.Unloaded, preloaded.loadState);
            Assert.Equal((long)pcmB.Length * sizeof(float), m_Audio.ClipSampleBytes(preloaded.m_Handle));

            source.Stop();
            Assert.True(preloaded.UnloadAudioData());
            Assert.Equal(0L, m_Audio.ClipSampleBytes(preloaded.m_Handle));
        }

        [Fact]
        public void StreamingAudioClipHydratesOnPlayAndReleasesPcmOnStop()
        {
            var pcm = new float[48_000 * 2];
            Array.Fill(pcm, 0.5f);
            m_Audio.Assets["stream"] = (new AudioClipInfo
            {
                Frames = 48_000,
                Channels = 2,
                Frequency = 48_000,
                LoadType = (int)AudioClipLoadType.Streaming,
                Preload = 1,
            }, pcm);

            var clip = AudioClip.FromImport("stream", "StreamClip");
            m_Objects.Add(clip);
            Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));

            var go = new GameObject("Streamer");
            m_Objects.Add(go);
            var source = go.AddComponent<AudioSource>();
            source.clip = clip;
            source.Play();
            Assert.Equal((long)pcm.Length * sizeof(float), m_Audio.ClipSampleBytes(clip.m_Handle));

            source.Stop();
            if (Compat.StreamingClipBufferLifetimeMeasured)
            {
                Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
                Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));
            }
            else
            {
                Assert.True(clip.UnloadAudioData());
                Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));
            }

            // Natural completion fires ReleaseStreamBufferForToken (deferred unload drained after Frame).
            source.Play();
            Assert.Equal((long)pcm.Length * sizeof(float), m_Audio.ClipSampleBytes(clip.m_Handle));
            m_Audio.AdvanceClock(1.5);
            AudioSystem.Update();
            if (Compat.StreamingClipBufferLifetimeMeasured)
            {
                Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
                Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));
            }
        }

        [Fact]
        public void AudioClipSetDataPreservesEditsAcrossPlayAndReloadsOriginalAfterUnload()
        {
            var original = new[] { 0.1f, 0.2f, 0.3f, 0.4f };
            m_Audio.Assets["editable"] = (new AudioClipInfo
            {
                Frames = 4,
                Channels = 1,
                Frequency = 44_100,
                LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                Preload = 0,
            }, original);

            var clip = AudioClip.FromImport("editable", "Editable");
            m_Objects.Add(clip);
            Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));

            // SetData hydrates and applies edits (ReadOnlySpan<float> path too).
            ReadOnlySpan<float> patch = stackalloc float[] { 0.9f, -0.9f };
            Assert.True(clip.SetData(patch, 1));
            Assert.Equal(16L, m_Audio.ClipSampleBytes(clip.m_Handle));

            // Playing does not clobber SetData edits.
            var go = new GameObject("EditorSrc");
            m_Objects.Add(go);
            var src = go.AddComponent<AudioSource>();
            src.clip = clip;
            src.Play();
            src.Stop();

            var read = new float[4];
            Assert.True(clip.GetData(read, 0));
            Assert.Equal(new[] { 0.1f, 0.9f, -0.9f, 0.4f }, read);

            // Unloading frees PCM; subsequent GetData reloads clean asset samples.
            Assert.True(clip.UnloadAudioData());
            Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));
            Assert.True(clip.GetData(read, 0));
            Assert.Equal(original, read);
        }

        [Fact]
        public void AudioClipLoadInBackgroundHydratesWhenBackgroundLoadCompletes()
        {
            var pcm = new float[1024];
            Array.Fill(pcm, 0.3f);
            m_Audio.Assets["bg"] = (new AudioClipInfo
            {
                Frames = 1024,
                Channels = 1,
                Frequency = 48_000,
                LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                Preload = 0,
                LoadInBackground = 1,
            }, pcm);

            var clip = AudioClip.FromImport("bg", "BgClip");
            m_Objects.Add(clip);
            Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));

            Assert.True(clip.LoadAudioData());
            Assert.Equal(AudioDataLoadState.Loading, clip.loadState);
            Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));

            AudioSystem.Update();
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            Assert.Equal((long)pcm.Length * sizeof(float), m_Audio.ClipSampleBytes(clip.m_Handle));
        }

        [Fact]
        public void AudioClipLoadInBackgroundPollsReadinessWithoutBlockingMainThread()
        {
            var pcm = new float[2048];
            Array.Fill(pcm, 0.25f);
            m_Audio.Assets["bg-async"] = (new AudioClipInfo
            {
                Frames = 2048,
                Channels = 1,
                Frequency = 48_000,
                LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                Preload = 0,
                LoadInBackground = 1,
            }, pcm);

            bool ready = false;
            m_Audio.IsClipDataReadyOverride = _ => ready;
            try
            {
                var clip = AudioClip.FromImport("bg-async", "BgAsyncClip");
                m_Objects.Add(clip);
                int loadCallsBefore = m_Audio.LoadClipDataCalls;
                int prefetchCallsBefore = m_Audio.PrefetchCalls;

                Assert.True(clip.LoadAudioData());
                Assert.Equal(AudioDataLoadState.Loading, clip.loadState);
                Assert.Equal(prefetchCallsBefore + 1, m_Audio.PrefetchCalls);
                Assert.Equal(loadCallsBefore, m_Audio.LoadClipDataCalls);

                // While background decode is still in flight, AudioSystem.Update() must NOT
                // block on LoadClipData or transition the clip to Loaded prematurely.
                AudioSystem.Update();
                AudioSystem.Update();
                Assert.Equal(AudioDataLoadState.Loading, clip.loadState);
                Assert.Equal(loadCallsBefore, m_Audio.LoadClipDataCalls);
                Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));

                // Control: once native reports ready == true, the next Update() completes the load.
                ready = true;
                AudioSystem.Update();
                Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
                Assert.Equal(loadCallsBefore + 1, m_Audio.LoadClipDataCalls);
                Assert.Equal((long)pcm.Length * sizeof(float), m_Audio.ClipSampleBytes(clip.m_Handle));
            }
            finally
            {
                m_Audio.IsClipDataReadyOverride = null;
            }
        }

        [Fact]
        public void NativeAudioBackendIsClipDataReadyParsesNativeRpcReply()
        {
            var prevOverride = Native.CallOverride;
            try
            {
                var backend = new NativeAudioBackend();
                Native.CallOverride = (method, _) => method == "audio-clip-ready" ? "{\"ready\":false}" : "{}";
                Assert.False(backend.IsClipDataReady(42));

                Native.CallOverride = (method, _) => method == "audio-clip-ready" ? "{\"ready\":true}" : "{}";
                Assert.True(backend.IsClipDataReady(42));

                // Backwards-compatibility control: empty or missing field defaults to ready.
                Native.CallOverride = (_, _) => "";
                Assert.True(backend.IsClipDataReady(42));
            }
            finally
            {
                Native.CallOverride = prevOverride;
            }
        }

        [Fact]
        public void StreamCompletionQueuedBeforeAudioSystemUpdateStillUnloadsPcm()
        {
            var cfg = AudioSettings.GetConfiguration();
            cfg.speakerMode = AudioSpeakerMode.Prologic;
            Assert.True(AudioSettings.Reset(cfg));

            var pcm = new float[36_000 * 4];
            Array.Fill(pcm, 0.25f);
            m_Audio.Assets["pre-update-stream"] = (new AudioClipInfo
            {
                Frames = 36_000,
                Channels = 4,
                Frequency = 48_000,
                LoadType = (int)AudioClipLoadType.CompressedInMemory,
                CompressionFormat = (int)AudioCompressionFormat.Vorbis,
                Preload = 1,
            }, pcm);

            var clip = AudioClip.FromImport("pre-update-stream", "PreUpdateStream");
            m_Objects.Add(clip);
            var go = new GameObject("PreUpdateStreamer");
            m_Objects.Add(go);
            var source = go.AddComponent<AudioSource>();
            source.clip = clip;
            source.spatialBlend = 0f;
            source.Play();
            Assert.Equal((long)pcm.Length * sizeof(float), m_Audio.ClipSampleBytes(clip.m_Handle));

            // Updating spatialBlend on a 4ch Prologic stream triggers UpdateSource rejection ->
            // ReleaseStreamBufferForToken BEFORE AudioSystem.Update() runs; Update() must flush
            // rather than discard s_PendingUnloads.
            source.spatialBlend = 1f;
            source.Flush();
            if (Compat.StreamingClipBufferLifetimeMeasured)
            {
                Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
                Assert.Equal((long)pcm.Length * sizeof(float), m_Audio.ClipSampleBytes(clip.m_Handle));
            }
            AudioSystem.Update();
            if (Compat.StreamingClipBufferLifetimeMeasured)
                Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));
        }

        [Fact]
        public void DestroyingSharedLoadStatusOwnerPreservesActiveStatusCountForLivingClone()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var original = new[] { 0.1f, 0.2f, 0.3f, 0.4f };
            m_Audio.Assets["shared-owner"] = (new AudioClipInfo
            {
                Frames = 4,
                Channels = 1,
                Frequency = 44_100,
                LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                Preload = 0,
            }, original);

            var source = AudioClip.FromImport("shared-owner", "SharedOwner");
            m_Objects.Add(source);
            // Make an independent non-persistent clone while source is unloaded so ownerClone owns its own ClipLoadStatus.
            var ownerClone = Object.Instantiate(source);
            m_Objects.Add(ownerClone);

            Assert.True(ownerClone.LoadAudioData());
            // Cloning a loaded clip shares ownerClone's ClipLoadStatus with sharedClone.
            var sharedClone = Object.Instantiate(ownerClone);
            m_Objects.Add(sharedClone);
            Assert.True(sharedClone.SetData(new[] { 0.8f, 0.9f }, 0));

            // Destroy ownerClone (the actual owner of the shared ClipLoadStatus) while sharedClone is still alive.
            Object.DestroyImmediate(ownerClone);

            // Unloading the unrelated source must NOT unload native PCM while sharedClone still holds the shared status.
            Assert.True(source.UnloadAudioData());
            Assert.Equal(16L, m_Audio.ClipSampleBytes(sharedClone.m_Handle));
            var read = new float[2];
            Assert.True(sharedClone.GetData(read, 0));
            Assert.Equal(new[] { 0.8f, 0.9f }, read);

            // Once sharedClone is also destroyed, ActiveLoadedStatuses drops to 0 and UnloadAudioData frees PCM.
            Object.DestroyImmediate(sharedClone);
            Assert.True(source.UnloadAudioData());
            Assert.Equal(0L, m_Audio.ClipSampleBytes(source.m_Handle));
        }

        [Fact]
        public void AudioClipGetDataAndSetDataWorkUnderUnmeasuredReleaseWithoutPreload()
        {
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var pcm = new[] { 0.25f, 0.5f, 0.75f, 1.0f };
                m_Audio.Assets["unmeasured"] = (new AudioClipInfo
                {
                    Frames = 4,
                    Channels = 1,
                    Frequency = 44_100,
                    LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                    Preload = 0,
                }, pcm);

                var clip = AudioClip.FromImport("unmeasured", "Unmeasured");
                m_Objects.Add(clip);
                Assert.Equal(0L, m_Audio.ClipSampleBytes(clip.m_Handle));

                var read = new float[4];
                Assert.True(clip.GetData(read, 0));
                Assert.Equal(pcm, read);
                Assert.Equal(16L, m_Audio.ClipSampleBytes(clip.m_Handle));
            }
        }
    }
}
