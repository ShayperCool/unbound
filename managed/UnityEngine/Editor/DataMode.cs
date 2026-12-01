using System;
using System.Collections.Generic;
using UnityEngine;

namespace UnityEditor
{
    public readonly partial struct DataModeChangeEventArgs
    {
        public readonly DataMode nextDataMode;
        public readonly bool changedThroughUI;

        public DataModeChangeEventArgs(DataMode nextDataMode, bool changedThroughUI)
        {
            this.nextDataMode = nextDataMode;
            this.changedThroughUI = changedThroughUI;
        }
    }

    public partial interface IDataModeController
    {
        DataMode dataMode { get; }
        event Action<DataModeChangeEventArgs> dataModeChanged;
        void UpdateSupportedDataModes(IList<DataMode> supportedDataMode, DataMode preferredDataMode);
        bool TryChangeDataMode(DataMode newDataMode);
    }

    /// <summary>
    /// Tracks an <see cref="EditorWindow"/>'s supported, preferred, and active <see cref="DataMode"/>
    /// (Unity 6000.0 <c>Editor/Mono/DataMode.cs</c>).
    /// </summary>
    [Serializable]
    internal sealed partial class DataModeController : IDataModeController
    {
        static readonly DataMode[] k_DefaultModes = Array.Empty<DataMode>();

        public event Action<DataModeChangeEventArgs> dataModeChanged;

        [SerializeField] DataMode m_DataMode = DataMode.Disabled;
        public DataMode dataMode
        {
            get => m_DataMode;
            private set => m_DataMode = value;
        }

        [SerializeField] DataMode m_PreferredDataMode = DataMode.Disabled;
        public DataMode preferredDataMode
        {
            get => m_PreferredDataMode;
            private set => m_PreferredDataMode = value;
        }

        [SerializeField] DataMode[] m_SupportedDataModes = k_DefaultModes;
        public IList<DataMode> supportedDataModes
        {
            get => m_SupportedDataModes;
            private set
            {
                if (value is DataMode[] array)
                {
                    m_SupportedDataModes = array;
                    return;
                }
                var copy = new DataMode[value.Count];
                for (int i = 0; i < copy.Length; i++)
                    copy[i] = value[i];
                m_SupportedDataModes = copy;
            }
        }

        [SerializeField] internal bool isAutomatic = true;

        readonly List<DataMode> m_DataModeSanitizationCache = new List<DataMode>(3);

        public DataModeController() { }

        public void UpdateSupportedDataModes(IList<DataMode> supported, DataMode preferred)
        {
            if (supported == null)
                throw new ArgumentNullException(nameof(supported));

            SanitizeSupportedDataModesList(supported, m_DataModeSanitizationCache);
            supportedDataModes = m_DataModeSanitizationCache.Count != 0 ? (IList<DataMode>)m_DataModeSanitizationCache : k_DefaultModes;

            preferredDataMode = m_SupportedDataModes.Length switch
            {
                0 => DataMode.Disabled,
                1 => m_SupportedDataModes[0],
                _ => ContainsMode(m_SupportedDataModes, preferred) ? preferred : m_SupportedDataModes[0],
            };

            if (!isAutomatic || dataMode == preferredDataMode)
                return;

            dataMode = preferredDataMode;
            dataModeChanged?.Invoke(new DataModeChangeEventArgs(dataMode, false));
        }

        static void SanitizeSupportedDataModesList(IList<DataMode> originalList, List<DataMode> sanitizedList)
        {
            sanitizedList.Clear();
            for (int i = 0; i < originalList.Count; i++)
            {
                var mode = originalList[i];
                if (mode == DataMode.Disabled || sanitizedList.Contains(mode))
                    continue;
                sanitizedList.Add(mode);
            }
            sanitizedList.Sort();
        }

        static bool ContainsMode(DataMode[] modes, DataMode target)
        {
            for (int i = 0; i < modes.Length; i++)
                if (modes[i] == target) return true;
            return false;
        }

        public bool ShouldDrawDataModesSwitch() =>
            dataMode != DataMode.Disabled && m_SupportedDataModes.Length > 1;

        public bool TryChangeDataMode(DataMode newDataMode)
        {
            if (!isAutomatic || dataMode == newDataMode || !ContainsMode(m_SupportedDataModes, newDataMode))
                return false;

            dataMode = newDataMode;
            dataModeChanged?.Invoke(new DataModeChangeEventArgs(newDataMode, false));
            return true;
        }

        internal void SwitchToAutomatic()
        {
            if (isAutomatic)
                return;

            isAutomatic = true;
            if (dataMode == preferredDataMode)
                return;

            dataMode = preferredDataMode;
            dataModeChanged?.Invoke(new DataModeChangeEventArgs(dataMode, true));
        }

        internal void SwitchToStickyDataMode(DataMode stickyDataMode)
        {
            isAutomatic = false;
            if (dataMode == stickyDataMode)
                return;

            dataMode = ContainsMode(m_SupportedDataModes, stickyDataMode)
                ? stickyDataMode
                : preferredDataMode;

            dataModeChanged?.Invoke(new DataModeChangeEventArgs(dataMode, true));
        }
    }
}
