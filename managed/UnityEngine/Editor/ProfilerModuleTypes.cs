using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using Unity.Profiling;
using UnityEngine;

namespace Unity.Profiling.Editor
{
    [Serializable]
    public readonly partial struct ProfilerCounterDescriptor
    {
        [SerializeField] readonly string m_Name;
        [SerializeField] readonly string m_CategoryName;

        public ProfilerCounterDescriptor(string name, ProfilerCategory category)
            : this(name, category.Name)
        {
        }

        public ProfilerCounterDescriptor(string name, string categoryName)
        {
            m_Name = name;
            m_CategoryName = categoryName;
        }

        public string Name => m_Name;
        public string CategoryName => m_CategoryName;

        public override string ToString() => $"{m_Name} ({m_CategoryName})";
    }

    public enum ProfilerModuleChartType
    {
        Line = 0,
        StackedTimeArea = 1,
        StackedArea = 2,
    }

    internal static partial class ProfilerModuleChartTypeExtensions
    {
        public static bool IsStackedChartType(this ProfilerModuleChartType chartType) =>
            chartType == ProfilerModuleChartType.StackedTimeArea ||
            chartType == ProfilerModuleChartType.StackedArea;
    }

    [AttributeUsage(AttributeTargets.Class, AllowMultiple = false, Inherited = false)]
    public partial class ProfilerModuleMetadataAttribute : Attribute
    {
        public ProfilerModuleMetadataAttribute(string displayName)
        {
            DisplayName = displayName;
        }

        internal ProfilerModuleMetadataAttribute(string displayNameKey, Type localizationResourceType)
        {
            var resource = Activator.CreateInstance(localizationResourceType) as IResource;
            if (resource == null)
                throw new ArgumentException($"Resource type must implement {nameof(IResource)}.", "resourceType");
            DisplayName = resource.GetLocalizedString(displayNameKey);
        }

        public string DisplayName { get; }
        public string IconPath { get; set; } = "Profiler.Custom";

        internal partial interface IResource
        {
            string GetLocalizedString(string key);
        }
    }
}

namespace UnityEditor.Profiling
{
    [Serializable]
    public sealed partial class ProfilerTimeSampleSelection
    {
        [field: SerializeField]
        public long frameIndex { get; private set; }

        [NonSerialized]
        internal bool frameIndexIsSafe;

        internal long safeFrameIndex => frameIndexIsSafe ? frameIndex : -1;

        [field: SerializeField]
        public string threadGroupName { get; private set; }

        [field: SerializeField]
        public string threadName { get; private set; }

        [field: SerializeField]
        public ulong threadId { get; private set; }

        [field: SerializeField]
        public string sampleDisplayName { get; private set; }

        [field: SerializeField]
        internal string legacyMarkerPath { get; private set; }

        [SerializeField]
        List<string> m_MarkerNamePath;

        public ReadOnlyCollection<string> markerNamePath => m_MarkerNamePath?.AsReadOnly();

        [SerializeField]
        List<int> m_MarkerIdPath;

        internal ReadOnlyCollection<int> markerIdPath => m_MarkerIdPath?.AsReadOnly();

        [field: SerializeField]
        public int markerPathDepth { get; private set; }

        [SerializeField]
        List<int> m_RawSampleIndices;

        public ReadOnlyCollection<int> rawSampleIndices => m_RawSampleIndices?.AsReadOnly();

        public int rawSampleIndex => m_RawSampleIndices != null && m_RawSampleIndices.Count > 0 ? m_RawSampleIndices[0] : -1;

        public ProfilerTimeSampleSelection(long frameIndex, string threadGroupName, string threadName, ulong threadId, int rawSampleIndex, string sampleName = null)
        {
            if (frameIndex < 0)
                throw new ArgumentOutOfRangeException(nameof(frameIndex), "Frame index must be non-negative.");
            if (threadName == null)
                throw new ArgumentNullException(nameof(threadName));
            if (threadName.Length == 0)
                throw new ArgumentException("Thread name cannot be empty.", nameof(threadName));
            if (rawSampleIndex < 0)
                throw new ArgumentOutOfRangeException(nameof(rawSampleIndex), "Sample index must be non-negative.");

            this.frameIndex = frameIndex;
            this.threadGroupName = threadGroupName ?? string.Empty;
            this.threadName = threadName;
            this.threadId = threadId;
            m_RawSampleIndices = new List<int>(1) { rawSampleIndex };
            sampleDisplayName = sampleName;
        }

        public ProfilerTimeSampleSelection(long frameIndex, string threadGroupName, string threadName, ulong threadId, IList<int> rawSampleIndices, string sampleName = null)
        {
            if (frameIndex < 0)
                throw new ArgumentOutOfRangeException(nameof(frameIndex), "Frame index must be non-negative.");
            if (threadName == null)
                throw new ArgumentNullException(nameof(threadName));
            if (threadName.Length == 0)
                throw new ArgumentException("Thread name cannot be empty.", nameof(threadName));
            if (rawSampleIndices == null)
                throw new ArgumentNullException(nameof(rawSampleIndices));
            if (rawSampleIndices.Count == 0)
                throw new ArgumentException("rawSampleIndices must contain at least one index.", nameof(rawSampleIndices));

            var copy = new List<int>(rawSampleIndices.Count);
            for (int i = 0; i < rawSampleIndices.Count; i++)
            {
                int idx = rawSampleIndices[i];
                if (idx < 0)
                    throw new ArgumentOutOfRangeException(nameof(rawSampleIndices), "Sample indices must be non-negative.");
                copy.Add(idx);
            }

            this.frameIndex = frameIndex;
            this.threadGroupName = threadGroupName ?? string.Empty;
            this.threadName = threadName;
            this.threadId = threadId;
            m_RawSampleIndices = copy;
            sampleDisplayName = sampleName;
        }

        public ProfilerTimeSampleSelection(ProfilerTimeSampleSelection selection)
        {
            if (selection == null) throw new ArgumentNullException(nameof(selection));

            frameIndex = selection.frameIndex;
            frameIndexIsSafe = false;
            threadGroupName = selection.threadGroupName;
            threadName = selection.threadName;
            threadId = selection.threadId;
            sampleDisplayName = selection.sampleDisplayName;
            legacyMarkerPath = selection.legacyMarkerPath;
            m_MarkerNamePath = selection.m_MarkerNamePath != null ? new List<string>(selection.m_MarkerNamePath) : null;
            m_MarkerIdPath = selection.m_MarkerIdPath != null ? new List<int>(selection.m_MarkerIdPath) : null;
            if (m_MarkerNamePath != null && m_MarkerIdPath != null && m_MarkerNamePath.Count != m_MarkerIdPath.Count)
                throw new ArgumentException("Marker name path and marker ID path must have the same length.");
            markerPathDepth = m_MarkerNamePath != null ? m_MarkerNamePath.Count : (m_MarkerIdPath != null ? m_MarkerIdPath.Count : 0);
            m_RawSampleIndices = selection.m_RawSampleIndices != null ? new List<int>(selection.m_RawSampleIndices) : null;
        }
    }
}
