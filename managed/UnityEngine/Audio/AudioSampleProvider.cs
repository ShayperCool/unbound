using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;

namespace UnityEngine.Experimental.Audio
{
    /// <summary>
    /// Thread-safe interleaved float ring buffer providing audio sample frames from a media source
    /// (such as <see cref="UnityEngine.Video.VideoPlayer"/> in
    /// <see cref="UnityEngine.Video.VideoAudioOutputMode.APIOnly"/> mode). Matches the Unity
    /// 6000.0.71f1 Editor (tests/projects/videoaudioapi).
    /// </summary>
    public unsafe partial class AudioSampleProvider : IDisposable
    {
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        public unsafe delegate uint ConsumeSampleFramesNativeFunction(uint providerId, IntPtr interleavedSampleFrames, uint sampleFrameCount);
        public unsafe delegate void SampleFramesHandler(AudioSampleProvider provider, uint sampleFrameCount);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        public unsafe delegate void SampleFramesEventNativeFunction(IntPtr userData, uint providerId, uint sampleFrameCount);

        sealed class ProviderState
        {
            internal readonly object Lock = new object();
            internal readonly uint Id;
            internal readonly ushort ChannelCount;
            internal readonly uint SampleRate;
            internal readonly float[] Ring;
            internal readonly uint CapacityFrames;
            internal long ReadPos;
            internal long WritePos;
            internal uint FreeLowThreshold;
            internal uint TriggeredLowThreshold;
            internal bool EnableAvailableEvents;
            internal bool EnableSilencePadding;
            internal bool InputEnabled = true;
            internal bool OutputEnabled = true;
            internal float Speed = 1f;
            internal bool Removed;
            internal AudioSampleProvider ScriptingWrapper;
            internal SampleFramesEventNativeFunction AvailableNativeHandler;
            internal IntPtr AvailableNativeUserData;
            internal SampleFramesEventNativeFunction OverflowNativeHandler;
            internal IntPtr OverflowNativeUserData;

            internal ProviderState(uint id, ushort channelCount, uint sampleRate)
            {
                Id = id;
                ChannelCount = channelCount;
                SampleRate = sampleRate;
                CapacityFrames = channelCount > 0 ? sampleRate : 0u;
                Ring = CapacityFrames > 0 ? new float[(long)CapacityFrames * channelCount] : Array.Empty<float>();
            }
        }

        static readonly object s_RegistryLock = new object();
        static readonly Dictionary<uint, ProviderState> s_Providers = new Dictionary<uint, ProviderState>();
        static uint s_NextId;
        static readonly ConsumeSampleFramesNativeFunction s_ConsumeNative = ConsumeSampleFramesNative;

        readonly object m_EventLock = new object();
        SampleFramesHandler m_SampleFramesAvailable;
        SampleFramesHandler m_SampleFramesOverflow;

        AudioSampleProvider(uint providerId, Object ownerObj, ushort trackIndex, ushort channelCount, uint sampleRate)
        {
            id = providerId;
            owner = ownerObj;
            this.trackIndex = trackIndex;
            this.channelCount = channelCount;
            this.sampleRate = sampleRate;
        }

        ~AudioSampleProvider()
        {
            Dispose(false);
        }

        internal static uint CreateProviderInternal(ushort channelCount, uint sampleRate)
        {
            lock (s_RegistryLock)
            {
                uint id;
                do
                {
                    id = ++s_NextId;
                    if (id == 0) id = ++s_NextId;
                }
                while (s_Providers.ContainsKey(id));
                s_Providers[id] = new ProviderState(id, channelCount, sampleRate);
                return id;
            }
        }

        internal static AudioSampleProvider Lookup(uint providerId, Object ownerObj, ushort trackIndex)
        {
            var state = FindState(providerId);
            if (state == null) return null;
            lock (state.Lock)
            {
                if (state.Removed) return null;
                if (state.ScriptingWrapper != null) return state.ScriptingWrapper;
                var provider = new AudioSampleProvider(providerId, ownerObj, trackIndex, state.ChannelCount, state.SampleRate);
                state.ScriptingWrapper = provider;
                return provider;
            }
        }

        internal static AudioSampleProvider Create(ushort channelCount, uint sampleRate)
        {
            uint id = CreateProviderInternal(channelCount, sampleRate);
            return Lookup(id, null, 0);
        }

        public void Dispose()
        {
            Dispose(true);
            GC.SuppressFinalize(this);
        }

        void Dispose(bool disposing)
        {
            uint currentId = id;
            if (currentId == 0) return;
            id = 0;
            lock (m_EventLock)
            {
                m_SampleFramesAvailable = null;
                m_SampleFramesOverflow = null;
            }
            var state = FindState(currentId);
            if (state != null)
            {
                lock (state.Lock)
                {
                    if (ReferenceEquals(state.ScriptingWrapper, this))
                        state.ScriptingWrapper = null;
                }
            }
            if (owner == null)
                InternalRemove(currentId);
        }

        internal static void InternalRemove(uint providerId)
        {
            if (providerId == 0) return;
            ProviderState state;
            lock (s_RegistryLock)
            {
                if (!s_Providers.TryGetValue(providerId, out state)) return;
                s_Providers.Remove(providerId);
            }
            lock (state.Lock)
            {
                state.Removed = true;
                state.ScriptingWrapper = null;
                state.AvailableNativeHandler = null;
                state.OverflowNativeHandler = null;
            }
        }

        internal static bool InternalIsValid(uint providerId) => FindState(providerId) != null;

        static ProviderState FindState(uint providerId)
        {
            if (providerId == 0) return null;
            lock (s_RegistryLock)
                return s_Providers.TryGetValue(providerId, out var state) && !state.Removed ? state : null;
        }

        public uint id { get; private set; }
        public ushort trackIndex { get; private set; }
        public Object owner { get; private set; }
        public bool valid => InternalIsValid(id);
        public ushort channelCount { get; private set; }
        public uint sampleRate { get; private set; }

        public uint maxSampleFrameCount
        {
            get
            {
                var state = FindState(id);
                return state != null ? state.CapacityFrames : 0u;
            }
        }

        public uint availableSampleFrameCount
        {
            get
            {
                var state = FindState(id);
                if (state == null || state.ChannelCount == 0) return 0u;
                lock (state.Lock)
                    return (uint)((state.WritePos - state.ReadPos) / state.ChannelCount);
            }
        }

        public uint freeSampleFrameCount
        {
            get
            {
                var state = FindState(id);
                if (state == null || state.ChannelCount == 0) return 0u;
                lock (state.Lock)
                    return (uint)((state.Ring.Length - (state.WritePos - state.ReadPos)) / state.ChannelCount);
            }
        }

        public uint freeSampleFrameCountLowThreshold
        {
            get
            {
                var state = FindState(id);
                if (state == null) return 0u;
                lock (state.Lock) return state.FreeLowThreshold;
            }
            set
            {
                var state = FindState(id);
                if (state == null) return;
                bool fire = false;
                uint avail = 0;
                SampleFramesEventNativeFunction availNative = null;
                IntPtr availUserData = IntPtr.Zero;
                bool fireManaged = false;
                AudioSampleProvider wrapper = null;
                lock (state.Lock)
                {
                    state.FreeLowThreshold = value;
                    if (!state.Removed && state.OutputEnabled && state.ChannelCount > 0)
                    {
                        uint freeNow = (uint)((state.Ring.Length - (state.WritePos - state.ReadPos)) / state.ChannelCount);
                        if (freeNow <= value && value > state.TriggeredLowThreshold)
                        {
                            state.TriggeredLowThreshold = value;
                            avail = (uint)((state.WritePos - state.ReadPos) / state.ChannelCount);
                            fire = true;
                            availNative = state.AvailableNativeHandler;
                            availUserData = state.AvailableNativeUserData;
                            fireManaged = state.EnableAvailableEvents;
                            wrapper = state.ScriptingWrapper;
                        }
                    }
                }
                if (fire) InvokeAvailableHandlers(id, avail, availNative, availUserData, fireManaged, wrapper);
            }
        }

        public bool enableSampleFramesAvailableEvents
        {
            get
            {
                var state = FindState(id);
                if (state == null) return false;
                lock (state.Lock) return state.EnableAvailableEvents;
            }
            set
            {
                var state = FindState(id);
                if (state == null) return;
                bool fire = false;
                uint avail = 0;
                AudioSampleProvider wrapper = null;
                lock (state.Lock)
                {
                    bool wasEnabled = state.EnableAvailableEvents;
                    state.EnableAvailableEvents = value;
                    if (!wasEnabled && value && !state.Removed && state.OutputEnabled && state.ChannelCount > 0)
                    {
                        uint freeNow = (uint)((state.Ring.Length - (state.WritePos - state.ReadPos)) / state.ChannelCount);
                        if (freeNow <= state.FreeLowThreshold)
                        {
                            state.TriggeredLowThreshold = state.FreeLowThreshold;
                            avail = (uint)((state.WritePos - state.ReadPos) / state.ChannelCount);
                            fire = true;
                            wrapper = state.ScriptingWrapper;
                        }
                    }
                }
                if (fire && wrapper != null)
                    wrapper.GetAvailableHandler()?.Invoke(wrapper, avail);
            }
        }

        public bool enableSilencePadding
        {
            get
            {
                var state = FindState(id);
                if (state == null) return false;
                lock (state.Lock) return state.EnableSilencePadding;
            }
            set
            {
                var state = FindState(id);
                if (state == null) return;
                lock (state.Lock) state.EnableSilencePadding = value;
            }
        }

        public static ConsumeSampleFramesNativeFunction consumeSampleFramesNativeFunction
        {
            get
            {
                if (!Unbound.Runtime.Compat.VideoAudioApiOnlyMeasured)
                {
                    Unbound.Runtime.Stubs.NotImplemented("UnityEngine.Experimental.Audio.AudioSampleProvider.consumeSampleFramesNativeFunction");
                    return null;
                }
                return s_ConsumeNative;
            }
        }

        SampleFramesHandler GetAvailableHandler()
        {
            lock (m_EventLock) return m_SampleFramesAvailable;
        }

        SampleFramesHandler GetOverflowHandler()
        {
            lock (m_EventLock) return m_SampleFramesOverflow;
        }

        static void InvokeAvailableHandlers(
            uint providerId,
            uint availableFrames,
            SampleFramesEventNativeFunction availNative,
            IntPtr availUserData,
            bool fireManaged,
            AudioSampleProvider wrapper)
        {
            availNative?.Invoke(availUserData, providerId, availableFrames);
            if (fireManaged && wrapper != null)
                wrapper.GetAvailableHandler()?.Invoke(wrapper, availableFrames);
        }

        public event SampleFramesHandler sampleFramesAvailable
        {
            add
            {
                lock (m_EventLock) m_SampleFramesAvailable += value;
                var state = FindState(id);
                if (state != null)
                {
                    lock (state.Lock)
                    {
                        if (!state.Removed && state.ScriptingWrapper == null) state.ScriptingWrapper = this;
                    }
                }
            }
            remove
            {
                lock (m_EventLock) m_SampleFramesAvailable -= value;
            }
        }

        public event SampleFramesHandler sampleFramesOverflow
        {
            add
            {
                lock (m_EventLock) m_SampleFramesOverflow += value;
                var state = FindState(id);
                if (state != null)
                {
                    lock (state.Lock)
                    {
                        if (!state.Removed && state.ScriptingWrapper == null) state.ScriptingWrapper = this;
                    }
                }
            }
            remove
            {
                lock (m_EventLock) m_SampleFramesOverflow -= value;
            }
        }

        public void SetSampleFramesAvailableNativeHandler(SampleFramesEventNativeFunction handler, IntPtr userData)
        {
            var state = FindState(id);
            if (state == null) return;
            lock (state.Lock)
            {
                state.AvailableNativeHandler = handler;
                state.AvailableNativeUserData = userData;
            }
        }

        public void ClearSampleFramesAvailableNativeHandler()
        {
            var state = FindState(id);
            if (state == null) return;
            lock (state.Lock)
            {
                state.AvailableNativeHandler = null;
                state.AvailableNativeUserData = IntPtr.Zero;
            }
        }

        public void SetSampleFramesOverflowNativeHandler(SampleFramesEventNativeFunction handler, IntPtr userData)
        {
            var state = FindState(id);
            if (state == null) return;
            lock (state.Lock)
            {
                state.OverflowNativeHandler = handler;
                state.OverflowNativeUserData = userData;
            }
        }

        public void ClearSampleFramesOverflowNativeHandler()
        {
            var state = FindState(id);
            if (state == null) return;
            lock (state.Lock)
            {
                state.OverflowNativeHandler = null;
                state.OverflowNativeUserData = IntPtr.Zero;
            }
        }

        public uint ConsumeSampleFrames(NativeArray<float> sampleFrames)
        {
            if (channelCount == 0 || sampleFrames.Length == 0) return 0u;
            uint frameCount = (uint)(sampleFrames.Length / channelCount);
            if (frameCount == 0) return 0u;
            return ConsumeSampleFramesNative(id, (IntPtr)NativeArrayUnsafeUtility.GetUnsafePtr(sampleFrames), frameCount);
        }

        internal uint QueueSampleFrames(NativeArray<float> sampleFrames)
        {
            if (channelCount == 0 || sampleFrames.Length == 0) return 0u;
            uint frameCount = (uint)(sampleFrames.Length / channelCount);
            if (frameCount == 0) return 0u;
            return QueueSampleFramesInternal(id, (float*)NativeArrayUnsafeUtility.GetUnsafeReadOnlyPtr(sampleFrames), frameCount);
        }

        internal static uint QueueSampleFramesInternal(uint providerId, ReadOnlySpan<float> interleavedSamples, uint sampleFrameCount)
        {
            if (sampleFrameCount == 0 || interleavedSamples.Length == 0) return 0u;
            fixed (float* ptr = interleavedSamples)
                return QueueSampleFramesInternal(providerId, ptr, sampleFrameCount);
        }

        internal static uint QueueSampleFramesInternal(uint providerId, float* interleavedSamples, uint sampleFrameCount)
        {
            if (interleavedSamples == null || sampleFrameCount == 0) return 0u;
            var state = FindState(providerId);
            if (state == null || state.ChannelCount == 0 || state.Ring.Length == 0) return 0u;

            uint writtenFrames;
            uint droppedFrames;
            bool fireAvailable = false;
            uint availableForEvent = 0;
            SampleFramesEventNativeFunction availNative = null;
            IntPtr availUserData = IntPtr.Zero;
            SampleFramesEventNativeFunction overflowNative = null;
            IntPtr overflowUserData = IntPtr.Zero;
            AudioSampleProvider wrapper = null;
            bool fireManagedAvailable = false;

            lock (state.Lock)
            {
                if (state.Removed || !state.InputEnabled) return 0u;
                int ch = state.ChannelCount;
                int cap = state.Ring.Length;
                long used = state.WritePos - state.ReadPos;
                long freeSamples = cap - used;
                uint freeBefore = (uint)(freeSamples / ch);
                writtenFrames = Math.Min(sampleFrameCount, freeBefore);
                long writeSamples = (long)writtenFrames * ch;

                if (writeSamples > 0)
                {
                    int writeIdx = (int)(state.WritePos % cap);
                    int firstPart = (int)Math.Min(writeSamples, cap - writeIdx);
                    new ReadOnlySpan<float>(interleavedSamples, firstPart).CopyTo(state.Ring.AsSpan(writeIdx, firstPart));
                    int secondPart = (int)writeSamples - firstPart;
                    if (secondPart > 0)
                        new ReadOnlySpan<float>(interleavedSamples + firstPart, secondPart).CopyTo(state.Ring.AsSpan(0, secondPart));
                    state.WritePos += writeSamples;
                }

                uint freeAfter = freeBefore - writtenFrames;
                uint threshold = state.FreeLowThreshold;
                if (state.OutputEnabled &&
                    ((freeBefore > threshold && freeAfter <= threshold) ||
                     (freeBefore <= threshold && freeAfter <= threshold && threshold > state.TriggeredLowThreshold)))
                {
                    state.TriggeredLowThreshold = threshold;
                    fireAvailable = true;
                    availableForEvent = (uint)((state.WritePos - state.ReadPos) / ch);
                    availNative = state.AvailableNativeHandler;
                    availUserData = state.AvailableNativeUserData;
                    fireManagedAvailable = state.EnableAvailableEvents;
                    wrapper = state.ScriptingWrapper;
                }

                droppedFrames = sampleFrameCount - writtenFrames;
                if (droppedFrames > 0)
                {
                    overflowNative = state.OverflowNativeHandler;
                    overflowUserData = state.OverflowNativeUserData;
                    if (wrapper == null) wrapper = state.ScriptingWrapper;
                }
            }

            if (fireAvailable)
                InvokeAvailableHandlers(providerId, availableForEvent, availNative, availUserData, fireManagedAvailable, wrapper);

            if (droppedFrames > 0)
            {
                overflowNative?.Invoke(overflowUserData, providerId, droppedFrames);
                if (wrapper != null)
                    wrapper.GetOverflowHandler()?.Invoke(wrapper, droppedFrames);
                Debug.LogWarning($"AudioSampleProvider buffer overflow. {droppedFrames} sample frames discarded.");
            }

            return writtenFrames;
        }

        internal static void SetOutputEnabledInternal(uint providerId, bool enabled)
        {
            var state = FindState(providerId);
            if (state == null) return;
            bool fire = false;
            uint avail = 0;
            SampleFramesEventNativeFunction availNative = null;
            IntPtr availUserData = IntPtr.Zero;
            bool fireManaged = false;
            AudioSampleProvider wrapper = null;
            lock (state.Lock)
            {
                bool wasEnabled = state.OutputEnabled;
                state.OutputEnabled = enabled;
                if (!wasEnabled && enabled && !state.Removed && state.ChannelCount > 0)
                {
                    uint freeNow = (uint)((state.Ring.Length - (state.WritePos - state.ReadPos)) / state.ChannelCount);
                    if (freeNow <= state.FreeLowThreshold && state.WritePos > state.ReadPos)
                    {
                        state.TriggeredLowThreshold = state.FreeLowThreshold;
                        avail = (uint)((state.WritePos - state.ReadPos) / state.ChannelCount);
                        fire = true;
                        availNative = state.AvailableNativeHandler;
                        availUserData = state.AvailableNativeUserData;
                        fireManaged = state.EnableAvailableEvents;
                        wrapper = state.ScriptingWrapper;
                    }
                }
            }
            if (fire) InvokeAvailableHandlers(providerId, avail, availNative, availUserData, fireManaged, wrapper);
        }

        internal static uint FreeSampleFrameCountInternal(uint providerId)
        {
            var state = FindState(providerId);
            if (state == null || state.ChannelCount == 0) return 0u;
            lock (state.Lock)
                return (uint)((state.Ring.Length - (state.WritePos - state.ReadPos)) / state.ChannelCount);
        }

        internal static void ClearBufferedFramesInternal(uint providerId)
        {
            var state = FindState(providerId);
            if (state == null) return;
            lock (state.Lock)
            {
                state.ReadPos = 0;
                state.WritePos = 0;
                state.TriggeredLowThreshold = 0;
            }
        }

        internal static void SetSpeedInternal(uint providerId, float speed)
        {
            var state = FindState(providerId);
            if (state == null) return;
            lock (state.Lock) state.Speed = speed;
        }

        internal float GetSpeedInternal()
        {
            var state = FindState(id);
            if (state == null) return 0f;
            lock (state.Lock) return state.Speed;
        }

        static uint ConsumeSampleFramesNative(uint providerId, IntPtr interleavedSampleFrames, uint sampleFrameCount)
        {
            if (interleavedSampleFrames == IntPtr.Zero || sampleFrameCount == 0) return 0u;
            var state = FindState(providerId);
            if (state == null || state.ChannelCount == 0 || state.Ring.Length == 0) return 0u;

            float* dst = (float*)interleavedSampleFrames;
            lock (state.Lock)
            {
                if (state.Removed) return 0u;
                int ch = state.ChannelCount;
                int cap = state.Ring.Length;
                long availSamples = state.WritePos - state.ReadPos;
                if (!state.OutputEnabled || availSamples < ch)
                {
                    if (!state.EnableSilencePadding) return 0u;
                    new Span<float>(dst, checked((int)((long)sampleFrameCount * ch))).Clear();
                    return sampleFrameCount;
                }

                uint availFrames = (uint)(availSamples / ch);
                uint readFrames = Math.Min(sampleFrameCount, availFrames);
                long readSamples = (long)readFrames * ch;
                int readIdx = (int)(state.ReadPos % cap);
                int firstPart = (int)Math.Min(readSamples, cap - readIdx);
                state.Ring.AsSpan(readIdx, firstPart).CopyTo(new Span<float>(dst, firstPart));
                int secondPart = (int)readSamples - firstPart;
                if (secondPart > 0)
                    state.Ring.AsSpan(0, secondPart).CopyTo(new Span<float>(dst + firstPart, secondPart));
                state.ReadPos += readSamples;

                long freeAfterConsume = (cap - (state.WritePos - state.ReadPos)) / ch;
                if (freeAfterConsume > state.FreeLowThreshold)
                    state.TriggeredLowThreshold = 0;

                if (readFrames < sampleFrameCount && state.EnableSilencePadding)
                {
                    int padSamples = checked((int)((long)(sampleFrameCount - readFrames) * ch));
                    new Span<float>(dst + readSamples, padSamples).Clear();
                    return sampleFrameCount;
                }

                return readFrames;
            }
        }
    }

    internal unsafe static partial class AudioSampleProviderExtensionsInternal
    {
        public static float GetSpeed(this AudioSampleProvider provider) =>
            provider != null ? provider.GetSpeedInternal() : 0f;
    }
}
