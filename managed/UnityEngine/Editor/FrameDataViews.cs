using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unbound.Runtime.Profiling;
using Unity.Collections;
using Unity.Profiling;
using Unity.Profiling.Editor;
using Unity.Profiling.LowLevel;
using UnityEditor.Profiling;
using UnityEngine;
using UnityEngine.Profiling;

namespace Unity.Profiling.Editor
{
    internal enum ProfilingSessionMetaDataEntry
    {
        Version = 0,
        RuntimeSessionId = 1,
        RuntimePlatform = 2,
        GraphicsDeviceType = 3,
        TotalPhysicalMemory = 4,
        TotalGraphicsMemory = 5,
        ScriptingBackend = 6,
        TimeSinceStartup = 7,
        FrameCountSinceStartup = 8,
        UnityVersion = 9,
        ProductName = 10,
    }
}

namespace UnityEditor.Profiling
{
    [StructLayout(LayoutKind.Sequential)]
    public partial struct ProfilerCategoryInfo
    {
        ushort m_Id;
        ushort m_Flags;
        Color32 m_Color;
        IntPtr m_Name;

        public ushort id
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Profiling.ProfilerCategoryInfo.id");
                    return default;
                }
                return m_Id;
            }
        }

        public Color32 color
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Profiling.ProfilerCategoryInfo.color");
                    return default;
                }
                return m_Color;
            }
        }

        public string name
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Profiling.ProfilerCategoryInfo.name");
                    return default;
                }
                return m_Name == IntPtr.Zero ? null : Marshal.PtrToStringUTF8(m_Name);
            }
        }

        public ProfilerCategoryFlags flags
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Profiling.ProfilerCategoryInfo.flags");
                    return default;
                }
                return (ProfilerCategoryFlags)m_Flags;
            }
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    public unsafe abstract partial class FrameDataView : IDisposable
    {
        protected IntPtr m_Ptr;

        public const int invalidMarkerId = -1;
        public const int invalidThreadIndex = -1;
        public const ulong invalidThreadId = 0UL;
        internal const int invalidOrCurrentFrameIndex = -1;

        protected FrameDataView()
        {
            if (!Compat.ProfilerViewMeasured)
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.ctor");
        }

        ~FrameDataView()
        {
            Dispose(false);
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void Dispose()
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.Dispose");
                return;
            }
            Dispose(true);
            GC.SuppressFinalize(this);
        }

        void Dispose(bool disposing)
        {
            m_Ptr = IntPtr.Zero;
        }

        protected void ThrowIfInvalid()
        {
            if (m_Ptr == IntPtr.Zero)
                throw new NullReferenceException("FrameDataView is invalid or has been disposed.");
        }

        public bool valid
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.valid");
                    return default;
                }
                return m_Ptr != IntPtr.Zero;
            }
        }

        public int frameIndex
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameIndex"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameIndex");
                return default;
            }
        }

        public int threadIndex
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.threadIndex"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.threadIndex");
                return default;
            }
        }

        public string threadGroupName
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.threadGroupName"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.threadGroupName");
                return default;
            }
        }

        public string threadName
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.threadName"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.threadName");
                return default;
            }
        }

        public ulong threadId
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.threadId"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.threadId");
                return default;
            }
        }

        public double frameStartTimeMs
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameStartTimeMs"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameStartTimeMs");
                return default;
            }
        }

        public ulong frameStartTimeNs
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameStartTimeNs"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameStartTimeNs");
                return default;
            }
        }

        public float frameTimeMs
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameTimeMs"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameTimeMs");
                return default;
            }
        }

        public ulong frameTimeNs
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameTimeNs"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameTimeNs");
                return default;
            }
        }

        public float frameGpuTimeMs
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameGpuTimeMs"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameGpuTimeMs");
                return default;
            }
        }

        public ulong frameGpuTimeNs
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameGpuTimeNs"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameGpuTimeNs");
                return default;
            }
        }

        public float frameFps
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameFps"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.frameFps");
                return default;
            }
        }

        public int sampleCount
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.sampleCount"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.sampleCount");
                return default;
            }
        }

        public int maxDepth
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.maxDepth"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.maxDepth");
                return default;
            }
        }

        internal uint runtimeSessionId
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.runtimeSessionId"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.runtimeSessionId");
                return default;
            }
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public ushort GetMarkerCategoryIndex(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerCategoryIndex"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerCategoryIndex");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public MarkerFlags GetMarkerFlags(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerFlags"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerFlags");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string GetMarkerName(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerName"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerName");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public MarkerMetadataInfo[] GetMarkerMetadataInfo(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerMetadataInfo"); return Array.Empty<MarkerMetadataInfo>(); }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerMetadataInfo");
            return Array.Empty<MarkerMetadataInfo>();
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetMarkerId(string markerName)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerId"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerId");
            return invalidMarkerId;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetMarkers(List<MarkerInfo> markerInfoList)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkers"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkers");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public ProfilerCategoryInfo GetCategoryInfo(ushort id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCategoryInfo"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCategoryInfo");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetAllCategories(List<ProfilerCategoryInfo> categoryInfoList)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetAllCategories"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetAllCategories");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal static Color32 GetMarkerCategoryColor(ushort category)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetMarkerCategoryColor");
                return default;
            }
            var cat = ProfilerCore.CategoryOf(category);
            if (cat == null)
                throw new IndexOutOfRangeException($"Category index {category} is out of range.");
            return cat.Color;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public NativeArray<T> GetFrameMetaData<T>(Guid id, int tag) where T : struct => GetFrameMetaData<T>(id, tag, 0);

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public NativeArray<T> GetFrameMetaData<T>(Guid id, int tag, int index) where T : struct
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetFrameMetaData"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetFrameMetaData");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetFrameMetaDataCount(Guid id, int tag)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetFrameMetaDataCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetFrameMetaDataCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public NativeArray<T> GetSessionMetaData<T>(Guid id, int tag) where T : struct => GetSessionMetaData<T>(id, tag, 0);

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public NativeArray<T> GetSessionMetaData<T>(Guid id, int tag, int index) where T : struct
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetSessionMetaData"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetSessionMetaData");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetSessionMetaDataCount(Guid id, int tag)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetSessionMetaDataCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetSessionMetaDataCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal T GetProfilingSessionMetaData<T>(ProfilingSessionMetaDataEntry entry) where T : unmanaged
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetProfilingSessionMetaData"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetProfilingSessionMetaData");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal string GetProfilingSessionMetaDataString(ProfilingSessionMetaDataEntry entry)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetProfilingSessionMetaDataString"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetProfilingSessionMetaDataString");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public MethodInfo ResolveMethodInfo(ulong addr)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.ResolveMethodInfo"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.ResolveMethodInfo");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void* GetCounterValuePtr(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValuePtr"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValuePtr");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public bool HasCounterValue(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.HasCounterValue"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.HasCounterValue");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetCounterValueAsInt(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValueAsInt"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValueAsInt");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public long GetCounterValueAsLong(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValueAsLong"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValueAsLong");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public float GetCounterValueAsFloat(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValueAsFloat"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValueAsFloat");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public double GetCounterValueAsDouble(int markerId)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValueAsDouble"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetCounterValueAsDouble");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public bool GetUnityObjectInfo(int instanceId, out UnityObjectInfo info)
        {
            info = default;
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetUnityObjectInfo"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetUnityObjectInfo");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public bool GetUnityObjectNativeTypeInfo(int nativeTypeIndex, out UnityObjectNativeTypeInfo info)
        {
            info = default;
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetUnityObjectNativeTypeInfo"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetUnityObjectNativeTypeInfo");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetUnityObjectNativeTypeInfoCount()
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetUnityObjectNativeTypeInfoCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetUnityObjectNativeTypeInfoCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public bool GetGfxResourceInfo(ulong gfxResourceId, out GfxResourceInfo info)
        {
            info = default;
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetGfxResourceInfo"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GetGfxResourceInfo");
            return default;
        }

        public partial struct MarkerMetadataInfo
        {
            public ProfilerMarkerDataType type;
            public ProfilerMarkerDataUnit unit;
            public string name;
        }

        public partial struct MarkerInfo
        {
            public int id;
            public ushort category;
            public MarkerFlags flags;
            public string name;
            public MarkerMetadataInfo[] metadataInfo;
        }

        internal partial struct Data
        {
            public IntPtr ptr;
            public int size;
        }

        public partial struct MethodInfo
        {
            public string methodName;
            public string sourceFileName;
            public uint sourceFileLine;
        }

        [StructLayout(LayoutKind.Sequential)]
        public partial struct UnityObjectInfo
        {
            string m_Name;
            int m_NativeTypeIndex;
            int m_RelatedGameObjectInstanceId;
            ulong m_AllocationRootId;

            public string name
            {
                [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
                get
                {
                    if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.UnityObjectInfo.name"); return default; }
                    return m_Name;
                }
            }

            public int nativeTypeIndex
            {
                [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
                get
                {
                    if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.UnityObjectInfo.nativeTypeIndex"); return default; }
                    return m_NativeTypeIndex;
                }
            }

            public int relatedGameObjectInstanceId
            {
                [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
                get
                {
                    if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.UnityObjectInfo.relatedGameObjectInstanceId"); return default; }
                    return m_RelatedGameObjectInstanceId;
                }
            }

            public ulong allocationRootId
            {
                [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
                get
                {
                    if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.UnityObjectInfo.allocationRootId"); return default; }
                    return m_AllocationRootId;
                }
            }
        }

        [StructLayout(LayoutKind.Sequential)]
        public partial struct UnityObjectNativeTypeInfo
        {
            string m_Name;
            int m_BaseNativeTypeIndex;

            public string name
            {
                [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
                get
                {
                    if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.UnityObjectNativeTypeInfo.name"); return default; }
                    return m_Name;
                }
            }

            public int baseNativeTypeIndex
            {
                [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
                get
                {
                    if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.UnityObjectNativeTypeInfo.baseNativeTypeIndex"); return default; }
                    return m_BaseNativeTypeIndex;
                }
            }
        }

        [StructLayout(LayoutKind.Sequential)]
        public partial struct GfxResourceInfo
        {
            ulong m_RelatedAllocationRootId;
            int m_RelatedInstanceId;

            public ulong relatedAllocationRootId
            {
                [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
                get
                {
                    if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GfxResourceInfo.relatedAllocationRootId"); return default; }
                    return m_RelatedAllocationRootId;
                }
            }

            public int relatedInstanceId
            {
                [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
                get
                {
                    if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.FrameDataView.GfxResourceInfo.relatedInstanceId"); return default; }
                    return m_RelatedInstanceId;
                }
            }
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    public unsafe partial class RawFrameDataView : FrameDataView
    {
        public const int invalidSampleIndex = -1;

        internal RawFrameDataView(int frameIndex, int threadIndex)
        {
            if (!Compat.ProfilerViewMeasured)
                Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.ctor");
            m_Ptr = IntPtr.Zero;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public double GetSampleStartTimeMs(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleStartTimeMs"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleStartTimeMs");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public ulong GetSampleStartTimeNs(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleStartTimeNs"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleStartTimeNs");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public float GetSampleTimeMs(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleTimeMs"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleTimeMs");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public ulong GetSampleTimeNs(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleTimeNs"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleTimeNs");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetSampleMarkerId(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMarkerId"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMarkerId");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public MarkerFlags GetSampleFlags(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleFlags"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleFlags");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public ushort GetSampleCategoryIndex(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleCategoryIndex"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleCategoryIndex");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string GetSampleName(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleName"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleName");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetSampleChildrenCount(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleChildrenCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleChildrenCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetSampleChildrenCountRecursive(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleChildrenCountRecursive"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleChildrenCountRecursive");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetSampleMetadataCount(int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal ProfilerMarkerDataType GetSampleMetadataType(int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataType"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataType");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string GetSampleMetadataAsString(int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsString"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsString");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetSampleMetadataAsInt(int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsInt"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsInt");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public long GetSampleMetadataAsLong(int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsLong"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsLong");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public float GetSampleMetadataAsFloat(int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsFloat"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsFloat");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public double GetSampleMetadataAsDouble(int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsDouble"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsDouble");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public Span<T> GetSampleMetadataAsSpan<T>(int sampleIndex, int metadataIndex) where T : unmanaged
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsSpan"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleMetadataAsSpan");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetSampleCallstack(int sampleIndex, List<ulong> outCallstack)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleCallstack"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleCallstack");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetSampleFlowEvents(int sampleIndex, List<FlowEvent> outFlowEvents)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleFlowEvents"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSampleFlowEvents");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetFlowEvents(List<FlowEvent> outFlowEvents)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetFlowEvents"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetFlowEvents");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal void GetSamplesStartedInPreviousFrame(List<int> outSampleIndexList)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSamplesStartedInPreviousFrame"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSamplesStartedInPreviousFrame");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal void GetSamplesContinuedInNextFrame(List<int> outSampleIndexList)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSamplesContinuedInNextFrame"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetSamplesContinuedInNextFrame");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public override bool Equals(object obj)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.Equals");
                return default;
            }
            if (obj == null || GetType() != obj.GetType())
                return false;
            return m_Ptr == ((RawFrameDataView)obj).m_Ptr;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public override int GetHashCode()
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Profiling.RawFrameDataView.GetHashCode");
                return default;
            }
            return m_Ptr.GetHashCode();
        }

        public partial struct FlowEvent
        {
            public int ParentSampleIndex;
            public uint FlowId;
            public ProfilerFlowEventType FlowEventType;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    public unsafe partial class HierarchyFrameDataView : FrameDataView
    {
        public const int invalidSampleId = -1;
        public const int columnDontSort = -1;
        public const int columnName = 0;
        public const int columnTotalPercent = 1;
        public const int columnSelfPercent = 2;
        public const int columnCalls = 3;
        public const int columnGcMemory = 4;
        public const int columnTotalTime = 5;
        public const int columnSelfTime = 6;
        internal const int columnDrawCalls = 7;
        internal const int columnTotalGpuTime = 8;
        internal const int columnSelfGpuTime = 9;
        internal const int columnTotalGpuPercent = 10;
        internal const int columnSelfGpuPercent = 11;
        public const int columnWarningCount = 12;
        public const int columnObjectName = 13;
        public const int columnStartTime = 14;

        [Flags]
        public enum ViewModes
        {
            Default = 0,
            MergeSamplesWithTheSameName = 1,
            HideEditorOnlySamples = 2,
            InvertHierarchy = 4,
        }

        internal HierarchyFrameDataView(int frameIndex, int threadIndex, ViewModes viewMode, int sortColumn, bool sortAscending)
        {
            if (!Compat.ProfilerViewMeasured)
                Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.ctor");
            m_Ptr = IntPtr.Zero;
        }

        public ViewModes viewMode
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.viewMode"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.viewMode");
                return default;
            }
        }

        public int sortColumn
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.sortColumn"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.sortColumn");
                return default;
            }
        }

        public bool sortColumnAscending
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.sortColumnAscending"); return default; }
                ThrowIfInvalid();
                Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.sortColumnAscending");
                return default;
            }
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetRootItemID()
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetRootItemID"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetRootItemID");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetItemMarkerID(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMarkerID"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMarkerID");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public MarkerFlags GetItemMarkerFlags(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMarkerFlags"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMarkerFlags");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public ushort GetItemCategoryIndex(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemCategoryIndex"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemCategoryIndex");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetItemDepth(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemDepth"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemDepth");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public bool HasItemChildren(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.HasItemChildren"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.HasItemChildren");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal int GetItemChildrenCount(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemChildrenCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemChildrenCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemChildren(int id, List<int> outChildren)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemChildren"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemChildren");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemAncestors(int id, List<int> outAncestors)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemAncestors"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemAncestors");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemDescendantsThatHaveChildren(int id, List<int> outChildren)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemDescendantsThatHaveChildren"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemDescendantsThatHaveChildren");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string GetItemName(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemName"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemName");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetItemInstanceID(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemInstanceID"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemInstanceID");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string GetItemColumnData(int id, int column)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemColumnData"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemColumnData");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public float GetItemColumnDataAsSingle(int id, int column)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemColumnDataAsSingle"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemColumnDataAsSingle");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public float GetItemColumnDataAsFloat(int id, int column) => GetItemColumnDataAsSingle(id, column);

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public double GetItemColumnDataAsDouble(int id, int column)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemColumnDataAsDouble"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemColumnDataAsDouble");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetItemMetadataCount(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMetadataCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMetadataCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string GetItemMetadata(int id, int index)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMetadata"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMetadata");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public float GetItemMetadataAsFloat(int id, int index)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMetadataAsFloat"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMetadataAsFloat");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public long GetItemMetadataAsLong(int id, int index)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMetadataAsLong"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMetadataAsLong");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetItemMergedSamplesMetadataCount(int id, int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesMetadataCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesMetadataCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string GetItemMergedSamplesMetadata(int id, int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesMetadata"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesMetadata");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public float GetItemMergedSamplesMetadataAsFloat(int id, int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesMetadataAsFloat"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesMetadataAsFloat");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public long GetItemMergedSamplesMetadataAsLong(int id, int sampleIndex, int metadataIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesMetadataAsLong"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesMetadataAsLong");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal string GetItemTooltip(int id, int column)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemTooltip"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemTooltip");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string ResolveItemCallstack(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.ResolveItemCallstack"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.ResolveItemCallstack");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemCallstack(int id, List<ulong> outCallstack)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemCallstack"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemCallstack");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public int GetItemMergedSamplesCount(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesCount"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesCount");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemRawFrameDataViewIndices(int id, List<int> outSampleIndices)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemRawFrameDataViewIndices"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemRawFrameDataViewIndices");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public bool ItemContainsRawFrameDataViewIndex(int id, int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.ItemContainsRawFrameDataViewIndex"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.ItemContainsRawFrameDataViewIndex");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemMergedSamplesColumnData(int id, int column, List<string> outStrings)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesColumnData"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesColumnData");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemMergedSamplesColumnDataAsFloats(int id, int column, List<float> outValues)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesColumnDataAsFloats"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesColumnDataAsFloats");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemMergedSamplesColumnDataAsDoubles(int id, int column, List<double> outValues)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesColumnDataAsDoubles"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesColumnDataAsDoubles");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemMergedSamplesInstanceID(int id, List<int> outInstanceIds)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesInstanceID"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSamplesInstanceID");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemMergedSampleCallstack(int id, int sampleIndex, List<ulong> outCallstack)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSampleCallstack"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMergedSampleCallstack");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string ResolveItemMergedSampleCallstack(int id, int sampleIndex)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.ResolveItemMergedSampleCallstack"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.ResolveItemMergedSampleCallstack");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void GetItemMarkerIDPath(int id, List<int> outFullIdPath)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMarkerIDPath"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemMarkerIDPath");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public string GetItemPath(int id)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemPath"); return default; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetItemPath");
            return default;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public void Sort(int sortColumn, bool sortAscending)
        {
            if (!Compat.ProfilerViewMeasured) { Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.Sort"); return; }
            ThrowIfInvalid();
            Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.Sort");
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public override bool Equals(object obj)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.Equals");
                return default;
            }
            if (obj == null || GetType() != obj.GetType())
                return false;
            return m_Ptr == ((HierarchyFrameDataView)obj).m_Ptr;
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public override int GetHashCode()
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Profiling.HierarchyFrameDataView.GetHashCode");
                return default;
            }
            return m_Ptr.GetHashCode();
        }
    }

    public sealed partial class ProfilerTimeSampleSelection
    {
        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal int GetThreadIndex(int frameIndex)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Profiling.ProfilerTimeSampleSelection.GetThreadIndex");
                return default;
            }
            return GetThreadIndex(frameIndex, threadGroupName, threadName, threadId);
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        internal static int GetThreadIndex(int frameIndex, string threadGroupName, string threadName, ulong threadId)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Profiling.ProfilerTimeSampleSelection.GetThreadIndex");
                return default;
            }
            return FrameDataView.invalidThreadIndex;
        }
    }
}

namespace UnityEditorInternal
{
    public static partial class ProfilerDriver
    {
        public static int firstFrameIndex
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("UnityEditorInternal.ProfilerDriver.firstFrameIndex");
                    return default;
                }
                return -1;
            }
        }

        public static int lastFrameIndex
        {
            [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
            get
            {
                if (!Compat.ProfilerViewMeasured)
                {
                    Stubs.NotImplemented("UnityEditorInternal.ProfilerDriver.lastFrameIndex");
                    return default;
                }
                return -1;
            }
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public static RawFrameDataView GetRawFrameDataView(int frameIndex, int threadIndex)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditorInternal.ProfilerDriver.GetRawFrameDataView");
                return default;
            }
            return new RawFrameDataView(frameIndex, threadIndex);
        }

        [Unbound.ImplementedIn(Compat.ProfilerViewFamily)]
        public static HierarchyFrameDataView GetHierarchyFrameDataView(
            int frameIndex,
            int threadIndex,
            HierarchyFrameDataView.ViewModes viewMode,
            int sortColumn,
            bool sortAscending)
        {
            if (!Compat.ProfilerViewMeasured)
            {
                Stubs.NotImplemented("UnityEditorInternal.ProfilerDriver.GetHierarchyFrameDataView");
                return default;
            }
            return new HierarchyFrameDataView(frameIndex, threadIndex, viewMode, sortColumn, sortAscending);
        }
    }
}
