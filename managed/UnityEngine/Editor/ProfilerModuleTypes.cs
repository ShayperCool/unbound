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
            if (localizationResourceType != null && typeof(IResource).IsAssignableFrom(localizationResourceType))
            {
                var resource = (IResource)Activator.CreateInstance(localizationResourceType);
                DisplayName = resource?.GetLocalizedString(displayNameKey) ?? displayNameKey;
            }
            else
            {
                DisplayName = displayNameKey;
            }
        }

        public string DisplayName { get; }
        public string IconPath { get; set; }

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
        [SerializeField] long m_FrameIndex;
        [SerializeField] string m_ThreadGroupName;
        [SerializeField] string m_ThreadName;
        [SerializeField] ulong m_ThreadId;
        [SerializeField] string m_SampleDisplayName;
        [SerializeField] string m_LegacyMarkerPath;
        [SerializeField] string[] m_MarkerNamePath = Array.Empty<string>();
        [SerializeField] int[] m_MarkerIdPath = Array.Empty<int>();
        [SerializeField] int m_MarkerPathDepth;
        [SerializeField] int[] m_RawSampleIndices = Array.Empty<int>();

        [NonSerialized]
        internal bool frameIndexIsSafe;

        public ProfilerTimeSampleSelection(long frameIndex, string threadGroupName, string threadName, ulong threadId, int rawSampleIndex, string sampleName = null)
        {
            m_FrameIndex = frameIndex;
            m_ThreadGroupName = threadGroupName;
            m_ThreadName = threadName;
            m_ThreadId = threadId;
            m_RawSampleIndices = new[] { rawSampleIndex };
            m_SampleDisplayName = sampleName;
        }

        public ProfilerTimeSampleSelection(long frameIndex, string threadGroupName, string threadName, ulong threadId, IList<int> rawSampleIndices, string sampleName = null)
        {
            if (rawSampleIndices == null) throw new ArgumentNullException(nameof(rawSampleIndices));
            if (rawSampleIndices.Count == 0) throw new ArgumentException("rawSampleIndices must contain at least one index.", nameof(rawSampleIndices));

            m_FrameIndex = frameIndex;
            m_ThreadGroupName = threadGroupName;
            m_ThreadName = threadName;
            m_ThreadId = threadId;
            m_RawSampleIndices = new int[rawSampleIndices.Count];
            for (int i = 0; i < rawSampleIndices.Count; i++)
                m_RawSampleIndices[i] = rawSampleIndices[i];
            m_SampleDisplayName = sampleName;
        }

        public ProfilerTimeSampleSelection(ProfilerTimeSampleSelection selection)
        {
            if (selection == null) throw new ArgumentNullException(nameof(selection));

            m_FrameIndex = selection.m_FrameIndex;
            frameIndexIsSafe = selection.frameIndexIsSafe;
            m_ThreadGroupName = selection.m_ThreadGroupName;
            m_ThreadName = selection.m_ThreadName;
            m_ThreadId = selection.m_ThreadId;
            m_SampleDisplayName = selection.m_SampleDisplayName;
            m_LegacyMarkerPath = selection.m_LegacyMarkerPath;
            m_MarkerNamePath = (string[])(selection.m_MarkerNamePath?.Clone() ?? Array.Empty<string>());
            m_MarkerIdPath = (int[])(selection.m_MarkerIdPath?.Clone() ?? Array.Empty<int>());
            m_MarkerPathDepth = selection.m_MarkerPathDepth;
            m_RawSampleIndices = (int[])(selection.m_RawSampleIndices?.Clone() ?? Array.Empty<int>());
        }

        public long frameIndex { get => m_FrameIndex; private set => m_FrameIndex = value; }
        internal long safeFrameIndex => frameIndexIsSafe ? m_FrameIndex : -1;
        public string threadGroupName { get => m_ThreadGroupName; private set => m_ThreadGroupName = value; }
        public string threadName { get => m_ThreadName; private set => m_ThreadName = value; }
        public ulong threadId { get => m_ThreadId; private set => m_ThreadId = value; }
        public string sampleDisplayName { get => m_SampleDisplayName; private set => m_SampleDisplayName = value; }
        internal string legacyMarkerPath { get => m_LegacyMarkerPath; private set => m_LegacyMarkerPath = value; }
        public ReadOnlyCollection<string> markerNamePath => Array.AsReadOnly(m_MarkerNamePath ?? Array.Empty<string>());
        internal ReadOnlyCollection<int> markerIdPath => Array.AsReadOnly(m_MarkerIdPath ?? Array.Empty<int>());
        public int markerPathDepth { get => m_MarkerPathDepth; private set => m_MarkerPathDepth = value; }
        public ReadOnlyCollection<int> rawSampleIndices => Array.AsReadOnly(m_RawSampleIndices ?? Array.Empty<int>());
        public int rawSampleIndex => m_RawSampleIndices != null && m_RawSampleIndices.Length > 0 ? m_RawSampleIndices[0] : -1;
    }
}
