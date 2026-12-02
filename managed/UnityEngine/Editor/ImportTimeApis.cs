using System;
using System.Collections;
using System.Collections.Generic;

namespace UnityEditor
{
    /// <summary>Array helpers (matches Unity's Editor/Mono/ArrayUtility.cs and the Unity 6000.0.71f1
    /// Editor, tests/projects/editorutils array.*).</summary>
    public static partial class ArrayUtility
    {
        public static void Add<T>(ref T[] array, T item)
        {
            Array.Resize(ref array, array.Length + 1);
            array[array.Length - 1] = item;
        }

        public static bool ArrayEquals<T>(T[] lhs, T[] rhs)
        {
            if (lhs == null || rhs == null)
                return lhs == rhs;
            if (lhs.Length != rhs.Length)
                return false;
            for (int i = 0; i < lhs.Length; i++)
            {
                if (!lhs[i].Equals(rhs[i]))
                    return false;
            }
            return true;
        }

        public static bool ArrayReferenceEquals<T>(T[] lhs, T[] rhs)
        {
            if (lhs == null || rhs == null)
                return lhs == rhs;
            if (lhs.Length != rhs.Length)
                return false;
            for (int i = 0; i < lhs.Length; i++)
            {
                if (!object.ReferenceEquals(lhs[i], rhs[i]))
                    return false;
            }
            return true;
        }

        public static void AddRange<T>(ref T[] array, T[] items)
        {
            int size = array.Length;
            Array.Resize(ref array, array.Length + items.Length);
            for (int i = 0; i < items.Length; i++)
                array[size + i] = items[i];
        }

        public static void Insert<T>(ref T[] array, int index, T item)
        {
            ArrayList a = new ArrayList();
            a.AddRange(array);
            a.Insert(index, item);
            array = a.ToArray(typeof(T)) as T[];
        }

        public static void Remove<T>(ref T[] array, T item)
        {
            List<T> newList = new List<T>(array);
            newList.Remove(item);
            array = newList.ToArray();
        }

        public static List<T> FindAll<T>(T[] array, Predicate<T> match)
        {
            List<T> list = new List<T>(array);
            return list.FindAll(match);
        }

        public static T Find<T>(T[] array, Predicate<T> match)
        {
            List<T> list = new List<T>(array);
            return list.Find(match);
        }

        public static int FindIndex<T>(T[] array, Predicate<T> match)
        {
            List<T> list = new List<T>(array);
            return list.FindIndex(match);
        }

        public static int IndexOf<T>(T[] array, T value)
        {
            List<T> list = new List<T>(array);
            return list.IndexOf(value);
        }

        public static int LastIndexOf<T>(T[] array, T value)
        {
            List<T> list = new List<T>(array);
            return list.LastIndexOf(value);
        }

        public static void RemoveAt<T>(ref T[] array, int index)
        {
            List<T> list = new List<T>(array);
            list.RemoveAt(index);
            array = list.ToArray();
        }

        public static bool Contains<T>(T[] array, T item)
        {
            List<T> list = new List<T>(array);
            return list.Contains(item);
        }

        public static void Clear<T>(ref T[] array)
        {
            Array.Clear(array, 0, array.Length);
            Array.Resize(ref array, 0);
        }
    }

    /// <summary>A font file's importer. Its settings are not read yet (they say so when used); an
    /// importer is made for every font the project imports.</summary>
    public sealed partial class TrueTypeFontImporter : AssetImporter
    {
        public TrueTypeFontImporter() { }
    }

    /// <summary>A compute shader's importer, made for every compute shader the project imports.</summary>
    public sealed partial class ComputeShaderImporter : AssetImporter
    {
        public ComputeShaderImporter() { }
    }
}

namespace UnityEditor.Presets
{
    /// <summary>The project's preset settings (ProjectSettings/PresetManager.asset): read as an
    /// object when the project loads. On the measured release family v2 <c>m_DefaultPresets</c> and
    /// legacy v1 <c>m_DefaultList</c> (<c>type</c> + <c>defaultPresets</c>) default presets are
    /// applied to new imports and objects; unrecognized v1 entries and unmeasured release families
    /// report loudly.</summary>
    internal partial class PresetManager : UnityEditorInternal.ProjectSettingsBase
    {
        public PresetManager() { }

        internal const string DefaultPresetsNotice = "PresetManager default presets";

        /// <summary>The settings file was read: on the measured release family v2
        /// <c>m_DefaultPresets</c> and legacy v1 <c>m_DefaultList</c> (<c>type</c> +
        /// <c>defaultPresets</c>) are applied to new imports and objects without rewriting the
        /// file on disk; unrecognized legacy v1 entries and any default presets on unmeasured
        /// release families keep the notice.</summary>
        internal static void Loaded(Unbound.Runtime.YText body)
        {
            var v2 = body?.Get("m_DefaultPresets");
            var v1 = body?.Get("m_DefaultList");
            bool hasV2 = HasEntries(v2);
            bool hasV1 = HasEntries(v1);
            if (!Unbound.Runtime.Compat.EditorTitlebarMeasured ? (hasV2 || hasV1) : (!hasV2 && hasV1 && HasUnrecognizedV1Entry(v1)))
                Unbound.Runtime.Stubs.Ignored(DefaultPresetsNotice, "are not applied to new imports or objects yet");
        }

        internal static bool HasEntries(Unbound.Runtime.YText list) => list != null && (list.Keys.Count > 0 || list.Items.Count > 0);

        static bool HasUnrecognizedV1Entry(Unbound.Runtime.YText list)
        {
            if (list == null) return false;
            if (list.Items.Count == 0 && list.Keys.Count > 0) return true;
            for (int i = 0; i < list.Items.Count; i++)
                if (list.Items[i]?.Get("defaultPresets") == null)
                    return true;
            return false;
        }
    }
}
