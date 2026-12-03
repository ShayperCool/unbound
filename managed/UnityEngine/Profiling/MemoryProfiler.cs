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
        public string Description { get; set; }

        internal byte[] Data { get; set; }
    }

    public static partial class MemoryProfiler
    {
        public static event Action<MemorySnapshotMetadata> CreatingMetadata;

        internal static void ClearDomainState()
        {
            CreatingMetadata = null;
        }

        public static void TakeSnapshot(
            string path,
            Action<string, bool> finishCallback,
            CaptureFlags captureFlags = CaptureFlags.ManagedObjects | CaptureFlags.NativeObjects)
        {
            TakeSnapshot(path, finishCallback, null, captureFlags);
        }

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
                Debug.LogError("Snapshot path cannot be empty.");
                finishCallback?.Invoke(path ?? string.Empty, false);
                return;
            }
            Stubs.NotImplemented("Unity.Profiling.Memory.MemoryProfiler.TakeSnapshot");
            finishCallback?.Invoke(path, false);
        }

        public static void TakeTempSnapshot(
            Action<string, bool> finishCallback,
            CaptureFlags captureFlags = CaptureFlags.ManagedObjects | CaptureFlags.NativeObjects)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("Unity.Profiling.Memory.MemoryProfiler.TakeTempSnapshot");
                return;
            }
            string path = Path.Combine(Application.temporaryCachePath ?? string.Empty, "temp.snap");
            Stubs.NotImplemented("Unity.Profiling.Memory.MemoryProfiler.TakeTempSnapshot");
            finishCallback?.Invoke(path, false);
        }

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
