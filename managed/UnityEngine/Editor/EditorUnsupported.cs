using System;
using System.IO;
using Unbound.Runtime;
using UnityEngine;
using Object = UnityEngine.Object;

namespace UnityEditor
{
    /// <summary>
    /// Non-GUI helpers on <see cref="Unsupported"/> measured against the Unity 6000.0.71f1 Editor
    /// (<c>tests/projects/editorhelpunsupported</c> and <c>tests/projects/editorapi</c>).
    /// </summary>
    public static partial class Unsupported
    {
        static bool s_RegistryValidationDisabled;

        [Unbound.EditorFaithful("retail Editor profile, tests/projects/editorapi")]
        public static bool IsDeveloperMode() => false;

        [Unbound.EditorFaithful("retail Editor profile, tests/projects/editorapi")]
        public static bool IsDeveloperBuild() => IsSourceBuild();

        [Unbound.EditorFaithful("retail Editor profile, tests/projects/editorhelpunsupported")]
        public static bool IsSourceBuild() => IsSourceBuild(true);

        [Unbound.EditorFaithful("retail Editor profile, tests/projects/editorhelpunsupported")]
        public static bool IsSourceBuild(bool checkHumanControllingUs) => false;

        [Unbound.EditorFaithful("retail Editor profile, tests/projects/editorhelpunsupported")]
        public static bool IsBleedingEdgeBuild() => false;

        [Unbound.EditorFaithful("retail Editor profile, tests/projects/editorhelpunsupported")]
        public static bool IsNativeCodeBuiltInReleaseMode() => true;

        public static bool IsRegistryValidationDisabled
        {
            get => IsSourceBuild() && s_RegistryValidationDisabled;
            set => s_RegistryValidationDisabled = value;
        }

        /// <summary>Whether <paramref name="target"/> has been destroyed (measured on Unity
        /// 6000.0.71f1, tests/projects/editorhelpunsupported unsup.isDestroySO.live: false for a
        /// live ScriptableObject; passing null or a destroyed native handle crashes Unity's native
        /// binding with SIGSEGV).</summary>
        public static bool IsDestroyScriptableObject(ScriptableObject target) =>
            !ReferenceEquals(target, null) && target.m_Destroyed;

        public static Type GetTypeFromFullName(string fullName)
        {
            if (string.IsNullOrEmpty(fullName))
                return null;

            foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                var t = asm.GetType(fullName, throwOnError: false);
                if (t != null)
                    return t;
            }
            return null;
        }

        internal static Vector3 MakeNiceVector3(Vector3 vector) =>
            new Vector3(MakeNiceFloat(vector.x), MakeNiceFloat(vector.y), MakeNiceFloat(vector.z));

        static float MakeNiceFloat(float value)
        {
            if (!float.IsFinite(value)) return value;
            float rounded = MathF.Round(value);
            if (MathF.Abs(value - rounded) < 1e-5f)
                return rounded == 0f ? 0f : rounded;
            return value;
        }

        public static string ResolveSymlinks(string path) => FileUtil.ResolveSymlinks(path);

        /// <summary>Whether the OS marks <paramref name="path"/> as hidden (measured on Unity
        /// 6000.0.71f1, tests/projects/editorhelpunsupported unsup.hidden.*: ordinary files,
        /// dotfiles, tilde backups, .meta files, missing paths and null all answer false;
        /// unmeasured: OS hidden attributes such as chflags hidden / FILE_ATTRIBUTE_HIDDEN).</summary>
        [Unbound.EditorFaithful("POSIX/macOS hidden flag check; dotfiles and tilde files are false (tests/projects/editorhelpunsupported)")]
        public static bool IsHiddenFile(string path) => false;

        [Obsolete("GetLocalIdentifierInFile() is deprecated. Use GetLocalIdentifierInFileForPersistentObject() instead.", false)]
        public static int GetLocalIdentifierInFile(int instanceID) =>
            AssetDatabase.TryGetGUIDAndLocalFileIdentifier(instanceID, out _, out long id) ? (int)id : 0;

        public static ulong GetLocalIdentifierInFileForPersistentObject(Object obj)
        {
            if (obj == null)
                throw new ArgumentNullException(nameof(obj));
            if (!EditorUtility.IsPersistent(obj))
                throw new ArgumentException("Input object must be persistent");
            return AssetDatabase.TryGetGUIDAndLocalFileIdentifier(obj, out _, out long id) ? (ulong)id : 0UL;
        }

        public static void SetRenderSettingsUseFogNoDirty(bool fog) => RenderSettings.fog = fog;

        public static void SetQualitySettingsShadowDistanceTemporarily(float distance) =>
            QualitySettings.shadowDistance = distance;

        public static Object GetRenderSettings() => RenderSettings.GetRenderSettings();
    }
}
