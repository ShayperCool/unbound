using System;
using static UnityEngine.Tests.AllocationMeasurement;
using System.Threading;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public unsafe class AudioCallbackAllocationTests
    {
        sealed class Filter : MonoBehaviour
        {
            internal int Calls;
            void OnAudioFilterRead(float[] data, int channels) { Calls++; data[0] += 0.125f; }
        }

        sealed class LogCapture : ILogHandler
        {
            internal Exception Exception;
            public void LogException(Exception exception, Object context) { Exception = exception; }
            public void LogFormat(LogType logType, Object context, string format, params object[] args) { }
        }

        [Fact]
        public void UnfilteredVoiceAllocatesNothingAndClearsOnlyItsOwnCallbacks()
        {
            const ulong key = 900003;
            var source = new GameObject("source");
            try
            {
                var filter = source.AddComponent<Filter>();
                filter.enabled = false;
                Assert.False(AudioFilters.Update(key, source));
                EmptyAllocationContext();
                long before = GC.GetAllocatedBytesForCurrentThread();
                bool active = false;
                for (int i = 0; i < 256; i++) active |= AudioFilters.Update(key, source);
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                Assert.False(active);
                Assert.Equal(0, allocated);

                filter.enabled = true;
                Assert.True(AudioFilters.Update(key, source));
                Assert.True(AudioFilters.Update(key + 1, source));
                Assert.False(AudioFilters.Update(key, null));
                float sample = 0;
                AudioFilters.Dispatch(AudioCallbackKind.SourceFilter, key, &sample, 1, 1, 0);
                Assert.Equal(0, filter.Calls);
                AudioFilters.Dispatch(AudioCallbackKind.SourceFilter, key + 1, &sample, 1, 1, 0);
                Assert.Equal(1, filter.Calls);
                filter.enabled = false;
                Assert.False(AudioFilters.Update(key + 1, source));
                AudioFilters.Dispatch(AudioCallbackKind.SourceFilter, key + 1, &sample, 1, 1, 0);
                Assert.Equal(1, filter.Calls);
            }
            finally
            {
                AudioFilters.Forget(key);
                AudioFilters.Forget(key + 1);
                Object.DestroyImmediate(source);
            }
        }

        [Fact]
        public void PreparationFailureReportsNoSuccessAndCanBeRetried()
        {
            const ulong token = 900002;
            var previousAllocator = AudioFilters.AllocateRenderBuffer;
            var previousLog = Debug.unityLogger.logHandler;
            var capture = new LogCapture();
            try
            {
                Debug.unityLogger.logHandler = capture;
                AudioFilters.AllocateRenderBuffer = _ => throw new OutOfMemoryException("Injected callback allocation failure");
                delegate* unmanaged<int, ulong, float*, int, int, long, void> callback = &AudioFilters.Invoke;
                float ready = 0;
                callback(AudioCallbackKind.PrepareRenderBuffer, token, &ready, 2048, 1, 0);
                Assert.Equal(0, ready);
                Assert.IsType<OutOfMemoryException>(capture.Exception);
                AudioFilters.AllocateRenderBuffer = previousAllocator;
                callback(AudioCallbackKind.PrepareRenderBuffer, token, &ready, 2048, 1, 0);
                Assert.Equal(1, ready);
            }
            finally
            {
                AudioFilters.AllocateRenderBuffer = previousAllocator;
                Debug.unityLogger.logHandler = previousLog;
                AudioFilters.Dispatch(AudioCallbackKind.ReleaseRenderBuffers, token, null, 0, 0, 0);
            }
        }

        [Fact]
        public void PreparedClosingBuffersAllocateNothingOnFirstAndRepeatedWorkerRenders()
        {
            const ulong token = 900001;
            var source = new GameObject("source");
            var listener = new GameObject("listener");
            var sourceFilter = source.AddComponent<Filter>();
            var listenerFilter = listener.AddComponent<Filter>();
            AudioFilters.Update(9, source);
            AudioFilters.Update(AudioFilters.ListenerKey, listener);
            try
            {
                var samples = new float[2048];
                for (int reset = 0; reset < 3; reset++)
                {
                    AudioFilters.Dispatch(AudioCallbackKind.PrepareRenderBuffer, token, null, 2048, 1, 0);
                    AudioFilters.Dispatch(AudioCallbackKind.PrepareRenderBuffer, token, null, 512, 1, 0);
                    long allocated = -1;
                    Exception failure = null;
                    var worker = new Thread(() =>
                    {
                        try
                        {
                            AudioFilters.Dispatch(AudioCallbackKind.RenderBufferScope, token, null, 0, 0, 1);
                            fixed (float* data = samples)
                            {
                                EmptyAllocationContext();
                                long before = GC.GetAllocatedBytesForCurrentThread();
                                for (int i = 0; i < 10; i++)
                                {
                                    AudioFilters.Dispatch(AudioCallbackKind.SourceFilter, 9, data, 1024, 2, 0);
                                    AudioFilters.Dispatch(AudioCallbackKind.ListenerFilter, 0, data, 256, 2, 0);
                                }
                                allocated = GC.GetAllocatedBytesForCurrentThread() - before;
                            }
                        }
                        catch (Exception error) { failure = error; }
                        finally { AudioFilters.Dispatch(AudioCallbackKind.RenderBufferScope, token, null, 0, 0, 0); }
                    });
                    worker.Start(); worker.Join();
                    Assert.Null(failure);
                    Assert.Equal(0, allocated);
                    Assert.Equal((reset + 1) * 10, sourceFilter.Calls);
                    Assert.Equal((reset + 1) * 10, listenerFilter.Calls);
                    AudioFilters.Dispatch(AudioCallbackKind.ReleaseRenderBuffers, token, null, 0, 0, 0);
                }
                Assert.Equal(7.5f, samples[0]);
            }
            finally
            {
                AudioFilters.Dispatch(AudioCallbackKind.ReleaseRenderBuffers, token, null, 0, 0, 0);
                AudioFilters.Update(9, null);
                AudioFilters.Update(AudioFilters.ListenerKey, null);
                Object.DestroyImmediate(source); Object.DestroyImmediate(listener);
            }
        }
    }
}
