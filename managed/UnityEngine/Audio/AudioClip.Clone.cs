using System;
using Unbound.Runtime;

namespace UnityEngine
{
    public sealed partial class AudioClip
    {
        // Imported clips share the decoded resource. A clone of loaded non-streamed data observes
        // its owner's load state; an unloaded/loading source gives the clone its own load status.
        // Runtime PCM data and callbacks are not serialized into a clone.
        sealed class SharedClipData
        {
            internal int References = 1;
            internal int ActiveLoadedStatuses;
            internal bool NativeSamplesLoaded;
            internal string Name;
            internal string Import;
            internal bool NeedsReload;
            internal readonly AudioBackend Backend;
            internal readonly ulong Handle;
            internal ulong ResetEpoch;
            internal SharedClipData(AudioBackend backend, ulong handle, string import = null)
            { Backend = backend; Handle = handle; Import = import; }
        }

        SharedClipData m_SharedData { get => m_State.m_SharedData; set => m_State.m_SharedData = value; }

        internal Object CloneObject()
        {
            if (!Compat.AssetCloneResourcesMeasured)
                throw new NotSupportedException("AudioClip instantiation is measured only for " + Compat.MeasuredFamilies + ".");
            var copy = new AudioClip
            {
                m_Channels = m_Channels,
                m_Frequency = m_Frequency,
                m_PreloadAudioData = m_PreloadAudioData,
                m_Ambisonic = m_Ambisonic,
                m_LoadInBackground = m_LoadInBackground,
                m_IsAsset = true,
            };
            if (m_IsAsset && m_Handle != 0)
            {
                m_SharedData.Name ??= m_Name;
                System.Threading.Interlocked.Increment(ref m_SharedData.References);
                copy.m_SharedData = m_SharedData;
                copy.m_Handle = m_Handle;
                copy.m_Samples = m_Samples;
                copy.m_LoadType = m_LoadType;
                copy.m_CompressionFormat = m_CompressionFormat;
                copy.m_IsTracker = m_IsTracker;
                bool sharesLoadStatus = m_LoadType != AudioClipLoadType.Streaming
                    && (!Compat.StreamingClipBufferLifetimeMeasured || !UsesAssetStreamBuffer);
                if (sharesLoadStatus && loadState == AudioDataLoadState.Loaded)
                {
                    System.Threading.Interlocked.Increment(ref m_LoadStatus.Holders);
                    copy.m_LoadStatus = m_LoadStatus;
                    copy.m_OwnsLoadStatus = false;
                    copy.m_CloneAwaitingLoadRequest = !m_PreloadAudioData;
                }
                copy.InitializePreloadedData();
            }
            return copy;
        }

        string DataName => m_SharedData?.Name ?? m_Name;

        void EnsureSharedData()
        {
            if (m_SharedData == null || !m_SharedData.NeedsReload) return;
            if (m_SharedData.Import == null || !AudioBackend.Current.ImportClip(m_Handle, m_SharedData.Import, out _))
                throw new NotSupportedException("The audio resource cannot be reloaded after its asset was destroyed.");
            m_SharedData.NeedsReload = false;
            m_SharedData.NativeSamplesLoaded = false;
        }
    }
}
