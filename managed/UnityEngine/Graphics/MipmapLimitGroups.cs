using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text.Json;
using Unbound.Runtime;

namespace UnityEngine
{
    public enum TextureMipmapLimitBiasMode
    {
        OffsetGlobalLimit = 0,
        OverrideGlobalLimit = 1,
    }

    public unsafe partial struct MipmapLimitDescriptor
    {
        public bool useMipmapLimit { get; }
        public string groupName { get; }

        public MipmapLimitDescriptor(bool useMipmapLimit, string groupName)
        {
            this.useMipmapLimit = useMipmapLimit;
            this.groupName = groupName;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    public unsafe partial struct TextureMipmapLimitSettings
    {
        public TextureMipmapLimitBiasMode limitBiasMode { get; set; }
        public int limitBias { get; set; }
    }

    /// <summary>
    /// Project-wide texture mipmap limit groups stored in QualitySettings (matches the Unity
    /// 6000.0.71f1 Editor, tests/projects/mipmaplimitgroups).
    /// </summary>
    public unsafe static partial class TextureMipmapLimitGroups
    {
        public static void CreateGroup(string groupName)
        {
            if (!Compat.MipmapLimitGroupsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextureMipmapLimitGroups.CreateGroup");
                return;
            }
            QualitySettings.Internal_CreateTextureMipmapLimitGroup(groupName);
        }

        public static void RemoveGroup(string groupName)
        {
            if (!Compat.MipmapLimitGroupsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextureMipmapLimitGroups.RemoveGroup");
                return;
            }
            QualitySettings.Internal_RemoveTextureMipmapLimitGroup(groupName);
        }

        public static string[] GetGroups()
        {
            if (!Compat.MipmapLimitGroupsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextureMipmapLimitGroups.GetGroups");
                return Array.Empty<string>();
            }
            return QualitySettings.Internal_GetTextureMipmapLimitGroups();
        }

        public static bool HasGroup(string groupName)
        {
            if (!Compat.MipmapLimitGroupsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.TextureMipmapLimitGroups.HasGroup");
                return false;
            }
            return QualitySettings.Internal_HasTextureMipmapLimitGroup(groupName);
        }
    }

    public sealed partial class QualitySettings
    {
        static readonly List<string> s_MipmapLimitGroupNames = new List<string>();
        static readonly List<List<TextureMipmapLimitSettings>> s_LevelMipmapLimitSettings = new List<List<TextureMipmapLimitSettings>>();

        internal static bool HasAnyMipmapLimitGroups => s_MipmapLimitGroupNames.Count > 0;

        static void EnsureLevelMipmapLimitStorage()
        {
            int levelCount = Math.Max(s_Names.Length, s_LevelSettings?.Count ?? 0);
            if (levelCount < 1) levelCount = 1;
            while (s_LevelMipmapLimitSettings.Count < levelCount)
                s_LevelMipmapLimitSettings.Add(new List<TextureMipmapLimitSettings>());
            for (int l = 0; l < s_LevelMipmapLimitSettings.Count; l++)
            {
                var list = s_LevelMipmapLimitSettings[l];
                while (list.Count < s_MipmapLimitGroupNames.Count)
                    list.Add(default);
            }
        }

        internal static void Internal_SetTextureMipmapLimitGroupNames(List<string> names)
        {
            s_MipmapLimitGroupNames.Clear();
            s_LevelMipmapLimitSettings.Clear();
            if (names != null)
            {
                for (int i = 0; i < names.Count; i++)
                {
                    if (!string.IsNullOrEmpty(names[i]) && !s_MipmapLimitGroupNames.Contains(names[i]))
                        s_MipmapLimitGroupNames.Add(names[i]);
                }
            }
            int levelCount = Math.Max(s_Names.Length, s_LevelSettings?.Count ?? 0);
            if (levelCount < 1) levelCount = 1;
            for (int l = 0; l < levelCount; l++)
            {
                var list = new List<TextureMipmapLimitSettings>(s_MipmapLimitGroupNames.Count);
                if (s_LevelSettings != null && l < s_LevelSettings.Count && s_LevelSettings[l] != null
                    && s_LevelSettings[l].TryGetValue("textureMipmapLimitSettings", out var arr)
                    && arr.ValueKind == JsonValueKind.Array)
                {
                    foreach (var item in arr.EnumerateArray())
                    {
                        int mode = item.TryGetProperty("limitBiasMode", out var m) && m.ValueKind == JsonValueKind.Number ? m.GetInt32() : 0;
                        int bias = item.TryGetProperty("limitBias", out var b) && b.ValueKind == JsonValueKind.Number ? b.GetInt32() : 0;
                        list.Add(new TextureMipmapLimitSettings
                        {
                            limitBiasMode = (TextureMipmapLimitBiasMode)mode,
                            limitBias = bias,
                        });
                    }
                }
                while (list.Count < s_MipmapLimitGroupNames.Count)
                    list.Add(default);
                s_LevelMipmapLimitSettings.Add(list);
            }
        }

        internal static void Internal_CreateTextureMipmapLimitGroup(string groupName)
        {
            if (groupName == null)
                throw new ArgumentNullException(nameof(groupName));
            if (groupName.Length == 0)
                throw new ArgumentException("Mipmap limit group name cannot be empty.", nameof(groupName));
            if (s_MipmapLimitGroupNames.Contains(groupName))
                throw new ArgumentException($"A mipmap limit group with name '{groupName}' already exists.", nameof(groupName));
            s_MipmapLimitGroupNames.Add(groupName);
            EnsureLevelMipmapLimitStorage();
            Texture.LoadPendingImportedMipmapLimitGroups();
            Texture.ResyncGroupedTextures(groupName);
        }

        internal static void Internal_RemoveTextureMipmapLimitGroup(string groupName)
        {
            if (groupName == null)
                throw new ArgumentNullException(nameof(groupName));
            int idx = groupName.Length == 0 ? -1 : s_MipmapLimitGroupNames.IndexOf(groupName);
            if (idx < 0)
                throw new ArgumentException($"Mipmap limit group '{groupName}' does not exist.", nameof(groupName));
            s_MipmapLimitGroupNames.RemoveAt(idx);
            for (int l = 0; l < s_LevelMipmapLimitSettings.Count; l++)
            {
                if (idx < s_LevelMipmapLimitSettings[l].Count)
                    s_LevelMipmapLimitSettings[l].RemoveAt(idx);
            }
            Texture.ResyncGroupedTextures(groupName);
        }

        internal static string[] Internal_GetTextureMipmapLimitGroups() =>
            s_MipmapLimitGroupNames.Count == 0 ? Array.Empty<string>() : s_MipmapLimitGroupNames.ToArray();

        internal static bool Internal_HasTextureMipmapLimitGroup(string groupName)
        {
            if (groupName == null)
                throw new ArgumentNullException(nameof(groupName));
            return groupName.Length > 0 && s_MipmapLimitGroupNames.Contains(groupName);
        }

        public static TextureMipmapLimitSettings GetTextureMipmapLimitSettings(string groupName)
        {
            if (!Compat.MipmapLimitGroupsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.QualitySettings.GetTextureMipmapLimitSettings");
                return default;
            }
            int idx = string.IsNullOrEmpty(groupName) ? -1 : s_MipmapLimitGroupNames.IndexOf(groupName);
            if (idx < 0)
                throw new ArgumentException($"Mipmap limit group '{groupName}' does not exist.", nameof(groupName));
            EnsureLevelMipmapLimitStorage();
            int level = Math.Clamp(s_Level, 0, s_LevelMipmapLimitSettings.Count - 1);
            return s_LevelMipmapLimitSettings[level][idx];
        }

        public static void SetTextureMipmapLimitSettings(string groupName, TextureMipmapLimitSettings textureMipmapLimitSettings)
        {
            if (!Compat.MipmapLimitGroupsMeasured)
            {
                Stubs.NotImplemented("UnityEngine.QualitySettings.SetTextureMipmapLimitSettings");
                return;
            }
            int idx = string.IsNullOrEmpty(groupName) ? -1 : s_MipmapLimitGroupNames.IndexOf(groupName);
            if (idx < 0)
                throw new ArgumentException($"Mipmap limit group '{groupName}' does not exist.", nameof(groupName));
            EnsureLevelMipmapLimitStorage();
            int level = Math.Clamp(s_Level, 0, s_LevelMipmapLimitSettings.Count - 1);
            var existing = s_LevelMipmapLimitSettings[level][idx];
            if (existing.limitBiasMode == textureMipmapLimitSettings.limitBiasMode && existing.limitBias == textureMipmapLimitSettings.limitBias)
                return;
            s_LevelMipmapLimitSettings[level][idx] = textureMipmapLimitSettings;
            Texture.ResyncGroupedTextures(groupName);
        }

        internal static int CalculateMipmapLimit(int globalLimit, in TextureMipmapLimitSettings settings)
        {
            int baseLimit = settings.limitBiasMode == TextureMipmapLimitBiasMode.OverrideGlobalLimit ? 0 : globalLimit;
            int total = baseLimit + settings.limitBias;
            return total > 0 ? total : 0;
        }

        internal static int ResolveMipmapLimitForGroup(string groupName, int globalLimit)
        {
            if (!Compat.MipmapLimitGroupsMeasured || string.IsNullOrEmpty(groupName))
                return globalLimit;
            int idx = s_MipmapLimitGroupNames.IndexOf(groupName);
            if (idx < 0) return globalLimit;
            EnsureLevelMipmapLimitStorage();
            int level = Math.Clamp(s_Level, 0, s_LevelMipmapLimitSettings.Count - 1);
            return CalculateMipmapLimit(globalLimit, s_LevelMipmapLimitSettings[level][idx]);
        }

        internal static void ResetMipmapLimitGroupsForTests()
        {
            s_MipmapLimitGroupNames.Clear();
            s_LevelMipmapLimitSettings.Clear();
            Texture.ResyncGroupedTextures(null);
        }
    }
}
