using System;
using Unbound.Runtime;
using UnityEditor.EditorTools;
using UnityEngine;

namespace UnityEditor
{
    /// <summary>
    /// Lazy-loading <see cref="EditorPrefs"/>-backed boolean value (matches Unity 6000.0.71f1,
    /// <c>tests/projects/editorsnapmenu</c> <c>saved.bool.*</c>).
    /// </summary>
    internal partial class SavedBool
    {
        bool m_Value;
        readonly string m_Name;
        bool m_Loaded;

        public SavedBool(string name, bool value)
        {
            m_Name = name;
            m_Loaded = false;
            m_Value = value;
        }

        void Load()
        {
            if (m_Loaded) return;
            m_Loaded = true;
            m_Value = EditorPrefs.GetBool(m_Name, m_Value);
        }

        public bool value
        {
            get
            {
                Load();
                return m_Value;
            }
            set
            {
                Load();
                if (m_Value == value) return;
                m_Value = value;
                EditorPrefs.SetBool(m_Name, value);
            }
        }

        public static implicit operator bool(SavedBool s) => s.value;
    }

    /// <summary>
    /// Lazy-loading <see cref="EditorPrefs"/>-backed float value (matches Unity 6000.0.71f1,
    /// <c>tests/projects/editorsnapmenu</c> <c>saved.float.*</c>).
    /// </summary>
    internal partial class SavedFloat
    {
        float m_Value;
        readonly string m_Name;
        bool m_Loaded;

        public SavedFloat(string name, float value)
        {
            m_Name = name;
            m_Loaded = false;
            m_Value = value;
        }

        void Load()
        {
            if (m_Loaded) return;
            m_Loaded = true;
            m_Value = EditorPrefs.GetFloat(m_Name, m_Value);
        }

        public float value
        {
            get
            {
                Load();
                return m_Value;
            }
            set
            {
                Load();
                if (m_Value == value) return;
                m_Value = value;
                EditorPrefs.SetFloat(m_Name, value);
            }
        }

        public static implicit operator float(SavedFloat s) => s.value;
    }

    /// <summary>
    /// Lazy-loading <see cref="EditorPrefs"/>-backed integer value (matches Unity 6000.0.71f1,
    /// <c>tests/projects/editorsnapmenu</c> <c>saved.int.*</c>).
    /// </summary>
    internal partial class SavedInt
    {
        int m_Value;
        readonly string m_Name;
        bool m_Loaded;

        public SavedInt(string name, int value)
        {
            m_Name = name;
            m_Loaded = false;
            m_Value = value;
        }

        void Load()
        {
            if (m_Loaded) return;
            m_Loaded = true;
            m_Value = EditorPrefs.GetInt(m_Name, m_Value);
        }

        public int value
        {
            get
            {
                Load();
                return m_Value;
            }
            set
            {
                Load();
                if (m_Value == value) return;
                m_Value = value;
                EditorPrefs.SetInt(m_Name, value);
            }
        }

        public static implicit operator int(SavedInt s) => s.value;
    }

    [Serializable]
    internal partial class SnapSettings
    {
        public const bool defaultGridSnapEnabled = true;
        public const float defaultRotation = 15f;
        public const float defaultScale = 1f;

        [SerializeField]
        bool m_SnapToGrid = defaultGridSnapEnabled;

        [SerializeField]
        float m_Rotation = defaultRotation;

        [SerializeField]
        float m_Scale = defaultScale;

        public SnapSettings() { }

        public bool snapToGrid
        {
            get => m_SnapToGrid;
            set => m_SnapToGrid = value;
        }

        public float rotation
        {
            get => m_Rotation;
            set => m_Rotation = value;
        }

        public float scale
        {
            get => m_Scale;
            set => m_Scale = value;
        }
    }

    /// <summary>
    /// Scene-view grid and incremental snap settings (matches Unity 6000.0.71f1,
    /// <c>tests/projects/editorsnapmenu</c> <c>ess.*</c>).
    /// </summary>
    public static partial class EditorSnapSettings
    {
        static bool s_SnapEnabled;
        static SnapSettings s_SnapSettings = new SnapSettings();

        static bool Measured(string member)
        {
            if (Compat.EditorSnapMenuMeasured) return true;
            Stubs.NotImplemented("UnityEditor.EditorSnapSettings." + member);
            return false;
        }

        internal static Action<float> rotateChanged;
        internal static Action<float> scaleChanged;

        public static event Action gridSnapEnabledChanged;
        public static event Action snapEnabledChanged;

        internal static bool activeToolGridSnapEnabled
        {
            get
            {
                if (!Measured(nameof(activeToolGridSnapEnabled))) return default;
                if (ToolManager.activeToolType == null) return false;
                if (Tools.pivotRotation != PivotRotation.Global) return false;
                var current = Tools.current;
                return current == Tool.Move || current == Tool.Transform;
            }
        }

        public static bool gridSnapEnabled
        {
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            get => Measured(nameof(gridSnapEnabled)) && s_SnapSettings.snapToGrid;
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            set
            {
                if (!Measured(nameof(gridSnapEnabled))) return;
                s_SnapSettings.snapToGrid = value;
                gridSnapEnabledChanged?.Invoke();
            }
        }

        public static bool snapEnabled
        {
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            get
            {
                if (!Measured(nameof(snapEnabled))) return default;
                return EditorGUI.actionKey ? !s_SnapEnabled : s_SnapEnabled;
            }
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            set
            {
                if (!Measured(nameof(snapEnabled))) return;
                if (snapEnabled != value)
                {
                    s_SnapEnabled = value;
                    snapEnabledChanged?.Invoke();
                }
            }
        }

        public static bool gridSnapActive
        {
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            get => Measured(nameof(gridSnapActive)) && activeToolGridSnapEnabled && gridSnapEnabled && snapEnabled;
        }

        internal static bool vertexSnapActive
        {
            get => Measured(nameof(vertexSnapActive)) && Tools.vertexDragging;
        }

        internal static bool hotkeyActive
        {
            get => Measured(nameof(hotkeyActive)) && EditorGUI.actionKey;
        }

        public static bool incrementalSnapActive
        {
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            get => Measured(nameof(incrementalSnapActive)) && !gridSnapActive && snapEnabled;
        }

        public static Vector3 gridSize
        {
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            get => Measured(nameof(gridSize)) ? GridSettings.size : default;
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            set
            {
                if (!Measured(nameof(gridSize))) return;
                if (GridSettings.size != value)
                    GridSettings.size = value;
            }
        }

        public static Vector3 move
        {
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            get => Measured(nameof(move)) ? gridSize : default;
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            set
            {
                if (!Measured(nameof(move))) return;
                gridSize = value;
            }
        }

        public static float rotate
        {
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            get => Measured(nameof(rotate)) ? s_SnapSettings.rotation : default;
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            set
            {
                if (!Measured(nameof(rotate))) return;
                if (s_SnapSettings.rotation != value)
                {
                    s_SnapSettings.rotation = value;
                    rotateChanged?.Invoke(value);
                }
            }
        }

        public static float scale
        {
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            get => Measured(nameof(scale)) ? s_SnapSettings.scale : default;
            [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
            set
            {
                if (!Measured(nameof(scale))) return;
                if (s_SnapSettings.scale != value)
                {
                    s_SnapSettings.scale = value;
                    scaleChanged?.Invoke(value);
                }
            }
        }

        [Unbound.ImplementedIn(Compat.EditorSnapMenuFamily)]
        public static void ResetSnapSettings()
        {
            if (!Measured(nameof(ResetSnapSettings))) return;
            s_SnapSettings = new SnapSettings();
        }
    }

    /// <summary>
    /// Persistent Scene-view grid spacing and power-of-two multiplier (matches Unity 6000.0.71f1,
    /// <c>tests/projects/editorsnapmenu</c> <c>grid.*</c>).
    /// </summary>
    internal static partial class GridSettings
    {
        const float k_GridSizeMin = 0f;
        const float k_GridSizeMax = 1024f;
        const int k_DefaultMultiplier = 0;

        public const float defaultGridSize = 1f;

        static SavedFloat s_GridSizeX = new SavedFloat("GridSizeX", defaultGridSize);
        static SavedFloat s_GridSizeY = new SavedFloat("GridSizeY", defaultGridSize);
        static SavedFloat s_GridSizeZ = new SavedFloat("GridSizeZ", defaultGridSize);
        static SavedInt s_GridMultiplier = new SavedInt("GridMultiplier", k_DefaultMultiplier);

        static Vector3 rawSize => new Vector3(s_GridSizeX, s_GridSizeY, s_GridSizeZ);

        internal static event Action<Vector3> sizeChanged;

        internal static bool linked =>
            Mathf.Approximately(size.x, size.y) && Mathf.Approximately(size.x, size.z);

        public static Vector3 size
        {
            get => ApplyMultiplier(rawSize, s_GridMultiplier);
            set
            {
                if (size == value) return;
                ResetSizeMultiplier();
                s_GridSizeX.value = Mathf.Min(k_GridSizeMax, Mathf.Max(k_GridSizeMin, value.x));
                s_GridSizeY.value = Mathf.Min(k_GridSizeMax, Mathf.Max(k_GridSizeMin, value.y));
                s_GridSizeZ.value = Mathf.Min(k_GridSizeMax, Mathf.Max(k_GridSizeMin, value.z));
                sizeChanged?.Invoke(size);
            }
        }

        internal static int sizeMultiplier
        {
            get => s_GridMultiplier.value;
            set
            {
                s_GridMultiplier.value = value;
                sizeChanged?.Invoke(size);
            }
        }

        internal static void ResetSizeMultiplier()
        {
            s_GridMultiplier.value = k_DefaultMultiplier;
        }

        static Vector3 ApplyMultiplier(Vector3 value, int mul)
        {
            if (mul > 0)
            {
                for (int i = 0; i < mul; i++) value *= 2f;
            }
            else if (mul < 0)
            {
                for (int i = 0; i > mul; i--) value /= 2f;
            }
            return value;
        }

        public static void ResetGridSettings()
        {
            size = new Vector3(defaultGridSize, defaultGridSize, defaultGridSize);
        }

        /// <summary>Resets cached <see cref="SavedFloat"/>/<see cref="SavedInt"/> wrappers for test isolation.</summary>
        internal static void ResetPrefCachesForTests()
        {
            s_GridSizeX = new SavedFloat("GridSizeX", defaultGridSize);
            s_GridSizeY = new SavedFloat("GridSizeY", defaultGridSize);
            s_GridSizeZ = new SavedFloat("GridSizeZ", defaultGridSize);
            s_GridMultiplier = new SavedInt("GridMultiplier", k_DefaultMultiplier);
        }
    }

    /// <summary>
    /// Grid snapping delegate hooks and selection snap helper (matches Unity 6000.0.71f1,
    /// <c>tests/projects/editorsnapmenu</c> <c>gridsnap.*</c>).
    /// </summary>
    internal static partial class GridSnapping
    {
        public static Func<Vector3, Vector3> snapPosition;
        public static Func<bool> activeFunc;

        public static bool active => activeFunc != null && activeFunc();

        public static Vector3 Snap(Vector3 position) =>
            snapPosition != null ? snapPosition(position) : position;

        public static void SnapSelectionToGrid(SnapAxis axis = SnapAxis.All)
        {
            var selections = Selection.transforms;
            if (selections != null && selections.Length > 0)
            {
                Undo.RecordObjects(selections, L10n.Tr("Snap to Grid"));
                Handles.SnapToGrid(selections, axis);
            }
        }
    }
}
