using System;
using System.IO;
using Unbound.Runtime;
using Unity.Profiling;
using UnityEngine;

namespace Unity.Profiling.Memory
{
    [Flags]
    public enum CaptureFlags : uint
    {
        ManagedObjects = 1U,
        NativeObjects = 2U,
        NativeAllocations = 4U,
        NativeAllocationSites = 8U,
        NativeStackTraces = 16U,
    }

    public partial class MemorySnapshotMetadata
    {
        string m_Description;
        byte[] m_Data;

        public string Description
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("Unity.Profiling.Memory.MemorySnapshotMetadata.Description");
                    return default;
                }
                return m_Description;
            }
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            set
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("Unity.Profiling.Memory.MemorySnapshotMetadata.Description");
                    return;
                }
                m_Description = value;
            }
        }

        internal byte[] Data
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("Unity.Profiling.Memory.MemorySnapshotMetadata.Data");
                    return default;
                }
                return m_Data;
            }
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            set
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("Unity.Profiling.Memory.MemorySnapshotMetadata.Data");
                    return;
                }
                m_Data = value;
            }
        }
    }

    public static partial class MemoryProfiler
    {
        public static event Action<MemorySnapshotMetadata> CreatingMetadata;

        internal static void ClearDomainState()
        {
            CreatingMetadata = null;
        }

        [Unbound.Stub]
        public static void TakeSnapshot(
            string path,
            Action<string, bool> finishCallback,
            CaptureFlags captureFlags = CaptureFlags.ManagedObjects | CaptureFlags.NativeObjects)
        {
            TakeSnapshot(path, finishCallback, null, captureFlags);
        }

        [Unbound.Stub]
        public static void TakeSnapshot(
            string path,
            Action<string, bool> finishCallback,
            Action<string, bool, DebugScreenCapture> screenshotCallback,
            CaptureFlags captureFlags = CaptureFlags.ManagedObjects | CaptureFlags.NativeObjects)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("Unity.Profiling.Memory.MemoryProfiler.TakeSnapshot");
                return;
            }
            if (string.IsNullOrEmpty(path))
            {
                Debug.LogError("Provided MemorySnapshot file path is empty, aborting snapshot operation.");
                finishCallback?.Invoke(path ?? string.Empty, false);
                return;
            }
            Stubs.NotImplemented("Unity.Profiling.Memory.MemoryProfiler.TakeSnapshot");
        }

        [Unbound.Stub]
        public static void TakeTempSnapshot(
            Action<string, bool> finishCallback,
            CaptureFlags captureFlags = CaptureFlags.ManagedObjects | CaptureFlags.NativeObjects)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("Unity.Profiling.Memory.MemoryProfiler.TakeTempSnapshot");
                return;
            }
            string[] parts = (Application.dataPath ?? string.Empty).Split('/');
            string projectName = parts.Length >= 2 ? parts[parts.Length - 2] : "temp";
            string path = Application.temporaryCachePath + "/" + projectName + ".snap";
            TakeSnapshot(path, finishCallback, captureFlags);
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal static int WriteIntToByteArray(byte[] array, int offset, int value)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("Unity.Profiling.Memory.MemoryProfiler.WriteIntToByteArray");
                return default;
            }
            array[offset] = (byte)value;
            array[offset + 1] = (byte)(value >> 8);
            array[offset + 2] = (byte)(value >> 16);
            array[offset + 3] = (byte)(value >> 24);
            return offset + 4;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal static int WriteStringToByteArray(byte[] array, int offset, string value)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("Unity.Profiling.Memory.MemoryProfiler.WriteStringToByteArray");
                return default;
            }
            int length = value.Length;
            for (int i = 0; i < length; i++)
            {
                char c = value[i];
                array[offset++] = (byte)c;
                array[offset++] = (byte)(c >> 8);
            }
            return offset;
        }
    }
}
