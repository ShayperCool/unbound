using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;

namespace UnityEditor
{
    /// <summary>Values kept for the editor session (in memory: a play session is the session).
    /// On Unity 6000.0 (tests/projects/editordialogstags rest sessionstate.*), null keys alias the
    /// empty-string key, each value type has its own store, null strings coerce to empty strings,
    /// and null int arrays store an empty array.</summary>
    public partial class SessionState
    {
        static readonly Dictionary<string, object> s_Values = new Dictionary<string, object>();
        static readonly Dictionary<string, bool> s_Bools = new Dictionary<string, bool>();
        static readonly Dictionary<string, float> s_Floats = new Dictionary<string, float>();
        static readonly Dictionary<string, int> s_Ints = new Dictionary<string, int>();
        static readonly Dictionary<string, string> s_Strings = new Dictionary<string, string>();
        static readonly Dictionary<string, Vector3> s_Vector3s = new Dictionary<string, Vector3>();
        static readonly Dictionary<string, int[]> s_IntArrays = new Dictionary<string, int[]>();

        static T GetLegacy<T>(string key, T defaultValue) => key != null && s_Values.TryGetValue(key, out var v) && v is T t ? t : defaultValue;
        static void SetLegacy(string key, object value) { if (key != null) s_Values[key] = value; }
        static void EraseLegacy(string key) { if (key != null) s_Values.Remove(key); }

        static T GetTyped<T>(Dictionary<string, T> store, string key, T defaultValue) =>
            store.TryGetValue(key ?? "", out var v) ? v : defaultValue;
        static void SetTyped<T>(Dictionary<string, T> store, string key, T value) =>
            store[key ?? ""] = value;
        static void EraseTyped<T>(Dictionary<string, T> store, string key) =>
            store.Remove(key ?? "");

        public static void SetBool(string key, bool value) { if (Compat.EditorDialogsTagsMeasured) SetTyped(s_Bools, key, value); else SetLegacy(key, value); }
        public static bool GetBool(string key, bool defaultValue) => Compat.EditorDialogsTagsMeasured ? GetTyped(s_Bools, key, defaultValue) : GetLegacy(key, defaultValue);
        public static void EraseBool(string key) { if (Compat.EditorDialogsTagsMeasured) EraseTyped(s_Bools, key); else EraseLegacy(key); }
        public static void SetFloat(string key, float value) { if (Compat.EditorDialogsTagsMeasured) SetTyped(s_Floats, key, value); else SetLegacy(key, value); }
        public static float GetFloat(string key, float defaultValue) => Compat.EditorDialogsTagsMeasured ? GetTyped(s_Floats, key, defaultValue) : GetLegacy(key, defaultValue);
        public static void EraseFloat(string key) { if (Compat.EditorDialogsTagsMeasured) EraseTyped(s_Floats, key); else EraseLegacy(key); }
        public static void SetInt(string key, int value) { if (Compat.EditorDialogsTagsMeasured) SetTyped(s_Ints, key, value); else SetLegacy(key, value); }
        public static int GetInt(string key, int defaultValue) => Compat.EditorDialogsTagsMeasured ? GetTyped(s_Ints, key, defaultValue) : GetLegacy(key, defaultValue);
        public static void EraseInt(string key) { if (Compat.EditorDialogsTagsMeasured) EraseTyped(s_Ints, key); else EraseLegacy(key); }
        public static void SetString(string key, string value) { if (Compat.EditorDialogsTagsMeasured) SetTyped(s_Strings, key, value ?? ""); else SetLegacy(key, value); }
        public static string GetString(string key, string defaultValue) => Compat.EditorDialogsTagsMeasured ? GetTyped(s_Strings, key, defaultValue ?? "") : GetLegacy(key, defaultValue);
        public static void EraseString(string key) { if (Compat.EditorDialogsTagsMeasured) EraseTyped(s_Strings, key); else EraseLegacy(key); }
        public static void SetVector3(string key, Vector3 value) { if (Compat.EditorDialogsTagsMeasured) SetTyped(s_Vector3s, key, value); else SetLegacy(key, value); }
        public static Vector3 GetVector3(string key, Vector3 defaultValue) => Compat.EditorDialogsTagsMeasured ? GetTyped(s_Vector3s, key, defaultValue) : GetLegacy(key, defaultValue);
        public static void EraseVector3(string key) { if (Compat.EditorDialogsTagsMeasured) EraseTyped(s_Vector3s, key); else EraseLegacy(key); }
        public static void EraseIntArray(string key) { if (Compat.EditorDialogsTagsMeasured) EraseTyped(s_IntArrays, key); else EraseLegacy(key); }
        public static void SetIntArray(string key, int[] value)
        {
            if (Compat.EditorDialogsTagsMeasured)
                SetTyped(s_IntArrays, key, value == null ? Array.Empty<int>() : (int[])value.Clone());
            else
                SetLegacy(key, value);
        }
        public static int[] GetIntArray(string key, int[] defaultValue)
        {
            if (Compat.EditorDialogsTagsMeasured)
                return s_IntArrays.TryGetValue(key ?? "", out var v) ? (int[])v.Clone() : defaultValue;
            return GetLegacy(key, defaultValue);
        }
    }
}
