#pragma warning disable CS0618 // Obsolete EditorUtility wrappers intentionally delegate to obsolete PrefabUtility/EditorUtility APIs.
using System;
using Unbound.Runtime;
using UnityEngine;
using Object = UnityEngine.Object;

namespace UnityEditor
{
    /// <summary>
    /// Resolves the active Play-mode UI tint from <see cref="PrefColor"/> <c>"Playmode tint"</c>
    /// (default <c>(0.8, 0.8, 0.8, 1)</c> in Play mode, <see cref="Color.white"/> in Edit mode),
    /// matching Unity 6000.0.71f1 (<c>tests/projects/editorutilsprogram</c>).
    /// </summary>
    [InitializeOnLoad]
    internal static partial class PlayModeTintResolver
    {
        const string k_PlayModeTintPrefKey = "Playmode tint";
        static PrefColor s_PlayModeTintPref = new PrefColor(k_PlayModeTintPrefKey, 0.8f, 0.8f, 0.8f, 1f);
        static Color s_ActiveTint = Color.white;
        static bool s_Subscribed;
        static Action<Color> s_ActivePlayModeTintChanged;

        static void EnsureSubscribed()
        {
            if (s_Subscribed || !Compat.EditorUtilsProgramMeasured) return;
            s_Subscribed = true;
            s_ActiveTint = ComputeTint();
            EditorApplication.playModeStateChanged += OnPlayModeStateChanged;
            EditorPrefs.onValueWasUpdated += OnEditorPrefChanged;
        }

        public static Color activePlayModeTint
        {
            get
            {
                if (!Compat.EditorUtilsProgramMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.PlayModeTintResolver.activePlayModeTint");
                    return default;
                }
                EnsureSubscribed();
                return s_ActiveTint;
            }
            private set
            {
                if (s_ActiveTint != value)
                {
                    s_ActiveTint = value;
                    s_ActivePlayModeTintChanged?.Invoke(value);
                }
            }
        }

        public static event Action<Color> activePlayModeTintChanged
        {
            add
            {
                if (!Compat.EditorUtilsProgramMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.PlayModeTintResolver.activePlayModeTintChanged");
                    return;
                }
                EnsureSubscribed();
                s_ActivePlayModeTintChanged += value;
            }
            remove
            {
                if (!Compat.EditorUtilsProgramMeasured) return;
                s_ActivePlayModeTintChanged -= value;
            }
        }

        static void OnPlayModeStateChanged(PlayModeStateChange state)
        {
            Color newTint = state switch
            {
                PlayModeStateChange.ExitingEditMode => s_PlayModeTintPref.Color,
                PlayModeStateChange.EnteredPlayMode => s_PlayModeTintPref.Color,
                _ => Color.white,
            };
            activePlayModeTint = newTint;
        }

        static void OnEditorPrefChanged(string key)
        {
            if (key == k_PlayModeTintPrefKey)
                activePlayModeTint = ComputeTint();
        }

        static Color ComputeTint() =>
            EditorApplication.isPlayingOrWillChangePlaymode ? s_PlayModeTintPref.Color : Color.white;

        internal static void ResetForTests()
        {
            s_PlayModeTintPref = new PrefColor(k_PlayModeTintPrefKey, 0.8f, 0.8f, 0.8f, 1f);
            s_ActiveTint = ComputeTint();
        }
    }

    /// <summary>
    /// Additional <see cref="EditorUtility"/> helpers measured on Unity 6000.0.71f1
    /// (<c>tests/projects/editorutilsprogram</c>): asset/prefab wrappers, inspector visibility,
    /// batch-mode auto-refresh state, and active play-mode tint.
    /// </summary>
    public partial class EditorUtility
    {
        public static Color activePlayModeTint
        {
            get
            {
                if (!Compat.EditorUtilsProgramMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.EditorUtility.activePlayModeTint");
                    return default;
                }
                return PlayModeTintResolver.activePlayModeTint;
            }
        }

        [Unbound.EditorFaithful("Unbound never auto-refreshes assets on a timer, matching batch-mode Unity 6000.0.71f1 (tests/projects/editorutilsprogram)")]
        internal static bool IsAutoRefreshEnabled()
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.IsAutoRefreshEnabled");
                return default;
            }
            return false;
        }

        [Obsolete("Use AssetDatabase.GetAssetPath", false)]
        public static string GetAssetPath(Object asset)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.GetAssetPath");
                return default;
            }
            return AssetDatabase.GetAssetPath(asset);
        }

        [Obsolete("Use BuildPipeline.BuildAssetBundle instead")]
        public static bool BuildResourceFile(Object[] selection, string pathName)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.BuildResourceFile");
                return default;
            }
            return false;
        }

        [Obsolete("Use UnityEditor.Compilation.AssemblyBuilder instead", true)]
        public static string[] CompileCSharp(string[] scripts, string[] references, string[] defines, string outputAssembly)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.CompileCSharp");
                return Array.Empty<string>();
            }
            throw new NotSupportedException("CompileCSharp is no longer supported. Use UnityEditor.Compilation.AssemblyBuilder instead.");
        }

        [Obsolete("Use EditorUtility.UnloadUnusedAssetsImmediate instead", false)]
        public static void UnloadUnusedAssets()
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.UnloadUnusedAssets");
                return;
            }
            UnloadUnusedAssetsImmediate(true);
        }

        [Obsolete("Use EditorUtility.UnloadUnusedAssetsImmediate instead", false)]
        public static void UnloadUnusedAssetsIgnoreManagedReferences()
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.UnloadUnusedAssetsIgnoreManagedReferences");
                return;
            }
            UnloadUnusedAssetsImmediate(false);
        }

        [Obsolete("Use PrefabUtility.InstantiatePrefab", false)]
        public static Object InstantiatePrefab(Object target)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.InstantiatePrefab");
                return default;
            }
            return PrefabUtility.InstantiatePrefab(target);
        }

        [Obsolete("Use PrefabUtility.SaveAsPrefabAsset with a path instead.", false)]
        public static GameObject ReplacePrefab(GameObject go, Object targetPrefab, ReplacePrefabOptions options)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.ReplacePrefab");
                return default;
            }
            return PrefabUtility.ReplacePrefab(go, targetPrefab, options);
        }

        [Obsolete("Use PrefabUtility.SaveAsPrefabAsset or PrefabUtility.SaveAsPrefabAssetAndConnect with a path instead.", false)]
        public static GameObject ReplacePrefab(GameObject go, Object targetPrefab)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.ReplacePrefab");
                return default;
            }
            return PrefabUtility.ReplacePrefab(go, targetPrefab, ReplacePrefabOptions.Default);
        }

        [Obsolete("This method does nothing. Use PrefabUtility.RevertPrefabInstance.", false)]
        public static bool ReconnectToLastPrefab(GameObject go)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.ReconnectToLastPrefab");
                return default;
            }
            return false;
        }

        [Obsolete("Use PrefabUtility.GetPrefabAssetType and PrefabUtility.GetPrefabInstanceStatus to get the full picture about Prefab types.", false)]
        public static PrefabType GetPrefabType(Object target)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.GetPrefabType");
                return default;
            }
            return PrefabUtility.GetPrefabType(target);
        }

        [Obsolete("Use PrefabUtility.GetCorrespondingObjectFromSource.", false)]
        public static Object GetPrefabParent(Object source)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.GetPrefabParent");
                return default;
            }
            return PrefabUtility.GetCorrespondingObjectFromSource(source);
        }

        [Obsolete("Use PrefabUtility.GetOutermostPrefabInstanceRoot if source is a Prefab instance or source.transform.root.gameObject if source is a Prefab Asset object.", false)]
        public static GameObject FindPrefabRoot(GameObject source)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.FindPrefabRoot");
                return default;
            }
            return PrefabUtility.FindPrefabRoot(source);
        }

        internal static bool IsHiddenInInspector(Editor editor)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.IsHiddenInInspector");
                return default;
            }
            if (!editor || editor.hideInspector)
                return true;

            if (editor.target == null && editor.serializedObject?.FindProperty("m_Script") != null)
                return false;

            if (editor.inspectorMode != InspectorMode.Normal)
                return false;

            return IsHiddenInInspector(editor.target);
        }

        internal static bool IsHiddenInInspector(Object target)
        {
            if (!Compat.EditorUtilsProgramMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.IsHiddenInInspector");
                return default;
            }
            if (!target)
                return true;

            return (target.hideFlags & HideFlags.HideInInspector) == HideFlags.HideInInspector;
        }
    }
}
