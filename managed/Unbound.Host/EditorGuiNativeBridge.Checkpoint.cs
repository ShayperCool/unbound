using System;
using System.Runtime.InteropServices;
using Unbound.Runtime;

namespace Unbound.Host;

public static unsafe partial class EditorGuiNativeBridge
{
    [StructLayout(LayoutKind.Sequential)]
    public struct NativeCheckpointCaptureMetrics
    {
        public uint RawBytes;
        public uint TablesBytes;
        public uint GlobalsBytes;
        public uint Tier1Bytes;
        public uint Tier2Bytes;
        public int FrameCount;
        public double SimTime;
        public uint SceneCount;
        public uint GameObjectCount;
        public uint ComponentCount;
        public uint Tier2BehaviourCount;
        public uint Tier2FieldCount;
        public uint Tier2StaticFieldCount;
        public uint Tier2ScriptableObjectCount;
        public uint SkippedFieldCount;
        public uint WarningCount;
        public uint _Pad0;
        public double CaptureMs;
        public double Tier1CaptureMs;
        public double Tier2CaptureMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct NativeCheckpointRestoreHeader
    {
        public uint RestoredObjects;
        public uint RecreatedObjects;
        public uint DestroyedObjects;
        public uint Tier1ComponentsRestored;
        public uint Tier2BehavioursRestored;
        public uint Tier2FieldsRestored;
        public uint Tier2StaticFieldsRestored;
        public uint Tier2ScriptableObjectsRestored;
        public uint SkippedFieldsTotal;
        public uint WarningCount;
        public int RestoredFrameCount;
        public int _Pad0;
        public double RestoredSimTime;
        public double DeserializeMs;
        public double Tier1RestoreMs;
        public double Tier2RestoreMs;
        public double TotalManagedRestoreMs;
    }

    static void ExportManagedBytes(byte[] bytes, byte** outPtr, int* outLen)
    {
        if (bytes == null || bytes.Length == 0)
        {
            *outPtr = null;
            *outLen = 0;
            return;
        }
        byte* native = (byte*)NativeMemory.Alloc((nuint)bytes.Length);
        bytes.AsSpan().CopyTo(new Span<byte>(native, bytes.Length));
        *outPtr = native;
        *outLen = bytes.Length;
    }

    /// <summary>
    /// Captures a Two-Tier Semantic PlayMode Checkpoint as a raw binary <c>UBCK</c> buffer plus
    /// fixed-layout <see cref="NativeCheckpointCaptureMetrics"/> (zero JSON across FFI).
    /// </summary>
    [UnmanagedCallersOnly]
    public static int CapturePlayModeCheckpoint(
        uint flags,
        byte** outPtr,
        int* outLen,
        NativeCheckpointCaptureMetrics* outMetrics)
    {
        if (outPtr == null || outLen == null || outMetrics == null) return 1;
        *outPtr = null;
        *outLen = 0;
        *outMetrics = default;
        try
        {
            MainThreadCheck.EnsureRunningOnMainThread();
            byte[] payload = PlayModeCheckpoint.Capture(flags, out var m);
            *outMetrics = new NativeCheckpointCaptureMetrics
            {
                RawBytes = m.RawBytes,
                TablesBytes = m.TablesBytes,
                GlobalsBytes = m.GlobalsBytes,
                Tier1Bytes = m.Tier1Bytes,
                Tier2Bytes = m.Tier2Bytes,
                FrameCount = m.FrameCount,
                SimTime = m.SimTime,
                SceneCount = m.SceneCount,
                GameObjectCount = m.GameObjectCount,
                ComponentCount = m.ComponentCount,
                Tier2BehaviourCount = m.Tier2BehaviourCount,
                Tier2FieldCount = m.Tier2FieldCount,
                Tier2StaticFieldCount = m.Tier2StaticFieldCount,
                Tier2ScriptableObjectCount = m.Tier2ScriptableObjectCount,
                SkippedFieldCount = m.SkippedFieldCount,
                WarningCount = m.WarningCount,
                CaptureMs = m.CaptureMs,
                Tier1CaptureMs = m.Tier1CaptureMs,
                Tier2CaptureMs = m.Tier2CaptureMs,
            };
            ExportManagedBytes(payload, outPtr, outLen);
            return 0;
        }
        catch (Exception ex)
        {
            byte[] err = System.Text.Encoding.UTF8.GetBytes(ex.ToString());
            ExportManagedBytes(err, outPtr, outLen);
            return 2;
        }
    }

    /// <summary>
    /// Restores a Two-Tier Semantic PlayMode Checkpoint from a raw binary <c>UBCK</c> buffer and
    /// returns a typed <see cref="NativeCheckpointRestoreHeader"/> plus binary <c>UBCR</c> fidelity
    /// report (zero JSON across FFI).
    /// </summary>
    [UnmanagedCallersOnly]
    public static int RestorePlayModeCheckpoint(
        byte* dataPtr,
        int dataLen,
        uint flags,
        byte** reportPtr,
        int* reportLen,
        NativeCheckpointRestoreHeader* outHeader)
    {
        if (reportPtr == null || reportLen == null || outHeader == null) return 1;
        *reportPtr = null;
        *reportLen = 0;
        *outHeader = default;
        if (dataPtr == null || dataLen <= 0) return 3;
        try
        {
            MainThreadCheck.EnsureRunningOnMainThread();
            var data = new byte[dataLen];
            new ReadOnlySpan<byte>(dataPtr, dataLen).CopyTo(data);
            var report = PlayModeCheckpoint.Restore(data, flags);
            *outHeader = new NativeCheckpointRestoreHeader
            {
                RestoredObjects = report.RestoredObjects,
                RecreatedObjects = report.RecreatedObjects,
                DestroyedObjects = report.DestroyedObjects,
                Tier1ComponentsRestored = report.Tier1ComponentsRestored,
                Tier2BehavioursRestored = report.Tier2BehavioursRestored,
                Tier2FieldsRestored = report.Tier2FieldsRestored,
                Tier2StaticFieldsRestored = report.Tier2StaticFieldsRestored,
                Tier2ScriptableObjectsRestored = report.Tier2ScriptableObjectsRestored,
                SkippedFieldsTotal = report.SkippedFieldsTotal,
                WarningCount = (uint)report.Warnings.Count,
                RestoredFrameCount = report.RestoredFrameCount,
                RestoredSimTime = report.RestoredSimTime,
                DeserializeMs = report.DeserializeMs,
                Tier1RestoreMs = report.Tier1RestoreMs,
                Tier2RestoreMs = report.Tier2RestoreMs,
                TotalManagedRestoreMs = report.TotalManagedRestoreMs,
            };
            byte[] binReport = report.SerializeBinary();
            ExportManagedBytes(binReport, reportPtr, reportLen);
            return 0;
        }
        catch (Exception ex)
        {
            byte[] err = System.Text.Encoding.UTF8.GetBytes(ex.ToString());
            ExportManagedBytes(err, reportPtr, reportLen);
            return 2;
        }
    }
}
