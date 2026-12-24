using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class AssetDatabaseRuntime
    {
        /// <summary>
        /// The objects the engine can see in use, for UnloadUnusedAssets: everything reachable,
        /// through the fields of objects (any accessibility; arrays and collections through their
        /// storage), from every live object that is not an asset (the objects of loaded scenes,
        /// DontDestroyOnLoad ones, objects made at run time), from every object flagged
        /// DontUnloadUnusedAsset, from static fields of non-framework assemblies, and from the
        /// engine's own holders of scene state (<see cref="EngineRoots"/>).
        /// <para>Statics of a class with class initialization (static field initializers or a
        /// static constructor) are not read: reading one may run that initialization before the
        /// game first uses the class, capturing the wrong state or failing for good. The engine's
        /// scene-state holders are explicit roots instead.</para>
        /// Not seen: the stack and handles (as in Unity), statics of generic classes, and statics of
        /// classes with class initialization (Unbound's choice, unlike Unity's "Static variables
        /// are also examined"); assets held only there count as unused, which
        /// <see cref="UnloadUnused"/> makes safe by never reverting or destroying what it unloads.
        /// The asset database's own tables are not roots.
        /// </summary>
        internal static class Reachability
        {
            const System.Reflection.BindingFlags InstanceFields = System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly;
            const System.Reflection.BindingFlags StaticFields = System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.DeclaredOnly;
            static readonly Dictionary<Type, System.Reflection.FieldInfo[]> s_Fields = new Dictionary<Type, System.Reflection.FieldInfo[]>();
            static readonly Dictionary<Type, System.Reflection.FieldInfo[]> s_TextAssetFields = new Dictionary<Type, System.Reflection.FieldInfo[]>();
            static readonly Dictionary<Type, bool> s_MayHoldReferences = new Dictionary<Type, bool>();
            static readonly Dictionary<Type, bool> s_MayReachTextAsset = new Dictionary<Type, bool>();
            static readonly Dictionary<System.Reflection.Assembly, System.Reflection.FieldInfo[]> s_Statics = new Dictionary<System.Reflection.Assembly, System.Reflection.FieldInfo[]>();
            static readonly Dictionary<System.Reflection.Assembly, System.Reflection.FieldInfo[]> s_TextAssetStatics = new Dictionary<System.Reflection.Assembly, System.Reflection.FieldInfo[]>();
            static System.Reflection.FieldInfo[] s_EngineRootFields;

            internal static void ClearCaches()
            {
                s_Fields.Clear();
                s_TextAssetFields.Clear();
                s_MayHoldReferences.Clear();
                s_MayReachTextAsset.Clear();
                s_Statics.Clear();
                s_TextAssetStatics.Clear();
                s_EngineRootFields = null;
            }

            /// <summary>The engine classes whose statics hold active scene/graphics/settings state,
            /// all of it a root: RenderSettings, LightmapSettings, Shader, GraphicsSettings,
            /// QualitySettings, Cursor, GUIStyle, and VFXManager.</summary>
            internal static readonly Type[] EngineRoots =
            {
                typeof(RenderSettings),
                typeof(LightmapSettings),
                typeof(Shader),
                typeof(UnityEngine.Rendering.GraphicsSettings),
                typeof(UnityEngine.Rendering.RenderPipelineManager),
                typeof(QualitySettings),
                typeof(Cursor),
                typeof(GUIStyle),
                typeof(UnityEngine.VFX.VFXManager),
            };

            static System.Reflection.FieldInfo[] EngineRootFields()
            {
                if (s_EngineRootFields != null) return s_EngineRootFields;
                var fields = new List<System.Reflection.FieldInfo>();
                foreach (var type in EngineRoots)
                    foreach (var field in type.GetFields(StaticFields))
                        if (!field.IsLiteral && MayHoldReferences(field.FieldType)) fields.Add(field);
                return s_EngineRootFields = fields.ToArray();
            }

            internal static HashSet<object> Walk() => WalkCore(null);

            internal static HashSet<object> WalkTargets(HashSet<Object> targets) => WalkCore(targets);

            static HashSet<object> WalkCore(HashSet<Object> targets)
            {
                bool pruneForTextAssets = targets != null;
                int remaining = targets?.Count ?? 0;
                var seen = new HashSet<object>(ReferenceEqualityComparer.Instance);
                var pending = new Stack<object>();

                bool Push(object value)
                {
                    if (value == null || value is string || value is System.Reflection.MemberInfo || value is System.Reflection.Assembly || value is System.Reflection.Module || value is System.Reflection.Pointer)
                        return false;
                    var valueType = value.GetType();
                    if (valueType.IsArray)
                    {
                        var elemType = valueType.GetElementType();
                        if (pruneForTextAssets ? !MayReachTextAsset(elemType) : !MayHoldReferences(elemType))
                            return false;
                    }
                    else if (pruneForTextAssets)
                    {
                        if (value is Object obj && targets.Contains(obj))
                        {
                            if (seen.Add(obj) && --remaining == 0) return true;
                            return false;
                        }
                        if (FieldsOfForTextAsset(valueType).Length == 0)
                            return false;
                    }
                    else if (valueType.IsValueType && !MayHoldReferences(valueType))
                    {
                        return false;
                    }
                    if (seen.Add(value)) pending.Push(value);
                    return false;
                }

                foreach (var obj in ObjectRegistry.All(typeof(Object)))
                    if ((!obj.IsPersistentAsset || (obj.HideFlagsNoThrow & HideFlags.DontUnloadUnusedAsset) != 0) && Push(obj))
                        return seen;
                foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
                {
                    if (GameDomain.IsStaleCollectible(assembly)) continue;
                    var statics = pruneForTextAssets ? TextAssetStaticsOf(assembly) : StaticsOf(assembly);
                    for (int i = 0; i < statics.Length; i++)
                    {
                        object value;
                        try { value = statics[i].GetValue(null); }
                        catch (Exception) { continue; }
                        if (Push(value)) return seen;
                    }
                }
                var engineFields = EngineRootFields();
                for (int i = 0; i < engineFields.Length; i++)
                {
                    if (pruneForTextAssets && !MayReachTextAsset(engineFields[i].FieldType)) continue;
                    object value;
                    try { value = engineFields[i].GetValue(null); }
                    catch (Exception) { continue; }
                    if (Push(value)) return seen;
                }
                while (pending.Count > 0)
                {
                    var value = pending.Pop();
                    if (value is object[] objArray)
                    {
                        for (int i = 0; i < objArray.Length; i++)
                            if (Push(objArray[i])) return seen;
                        continue;
                    }
                    if (value is Array array)
                    {
                        var elemType = array.GetType().GetElementType();
                        if (pruneForTextAssets ? MayReachTextAsset(elemType) : MayHoldReferences(elemType))
                            foreach (var item in array)
                                if (Push(item)) return seen;
                        continue;
                    }
                    var fields = pruneForTextAssets ? FieldsOfForTextAsset(value.GetType()) : FieldsOf(value.GetType());
                    for (int i = 0; i < fields.Length; i++)
                    {
                        object item;
                        try { item = fields[i].GetValue(value); }
                        catch (Exception) { continue; }
                        if (Push(item)) return seen;
                    }
                }
                return seen;
            }

            /// <summary>Whether any object in <paramref name="file"/> references any object in
            /// <paramref name="targets"/> (walking through non-<see cref="Object"/> containers such
            /// as arrays, lists, dictionaries, and helper structs, as well as unpersisted
            /// <see cref="Object"/> intermediates, and stopping at other persistent
            /// <see cref="Object"/> boundaries).</summary>
            internal static bool FileReferencesAny(LoadedFile file, HashSet<Object> targets)
            {
                if (file == null || targets == null || targets.Count == 0) return false;
                var roots = new List<Object>(file.Objects.Count + 1);
                foreach (var obj in file.Objects.Values)
                    if (obj is not null) roots.Add(obj);
                if (file.MainObject is not null) roots.Add(file.MainObject);
                return ObjectsReferenceAny(roots, targets);
            }

            /// <summary>Whether any object in <paramref name="roots"/> references any object in
            /// <paramref name="targets"/> (walking through non-<see cref="Object"/> containers such
            /// as arrays, lists, dictionaries, and helper structs, as well as unpersisted
            /// <see cref="Object"/> intermediates, and stopping at other persistent
            /// <see cref="Object"/> boundaries).</summary>
            internal static bool ObjectsReferenceAny(IReadOnlyList<Object> roots, HashSet<Object> targets)
            {
                if (roots == null || roots.Count == 0 || targets == null || targets.Count == 0) return false;
                var seen = new HashSet<object>(ReferenceEqualityComparer.Instance);
                var pending = new Stack<object>();
                for (int i = 0; i < roots.Count; i++)
                {
                    var obj = roots[i];
                    if (obj is not null && seen.Add(obj)) pending.Push(obj);
                }

                bool CheckOrPush(object value)
                {
                    if (value is null || value is string || value is System.Reflection.MemberInfo || value is System.Reflection.Assembly || value is System.Reflection.Module || value is System.Reflection.Pointer)
                        return false;
                    if (value is Object refObj)
                    {
                        if (targets.Contains(refObj)) return true;
                        if (!refObj.IsPersistentAsset && seen.Add(refObj)) pending.Push(refObj);
                        return false;
                    }
                    var valueType = value.GetType();
                    if (valueType.IsArray && !MayHoldReferences(valueType.GetElementType())) return false;
                    if (valueType.IsValueType && !MayHoldReferences(valueType)) return false;
                    if (seen.Add(value)) pending.Push(value);
                    return false;
                }

                while (pending.Count > 0)
                {
                    var value = pending.Pop();
                    if (value is object[] objArray)
                    {
                        for (int i = 0; i < objArray.Length; i++)
                            if (CheckOrPush(objArray[i])) return true;
                        continue;
                    }
                    if (value is Array array)
                    {
                        if (MayHoldReferences(array.GetType().GetElementType()))
                            foreach (var item in array)
                                if (CheckOrPush(item)) return true;
                        continue;
                    }
                    var fields = FieldsOf(value.GetType());
                    for (int i = 0; i < fields.Length; i++)
                    {
                        object item;
                        try { item = fields[i].GetValue(value); }
                        catch (Exception) { continue; }
                        if (CheckOrPush(item)) return true;
                    }
                }
                return false;
            }

            /// <summary>Whether any object in <paramref name="roots"/> transitively holds a direct
            /// reference to a type, member, assembly, delegate, or object belonging to
            /// <paramref name="oldContext"/> (stopping at other persistent pure-engine
            /// <see cref="Object"/> boundaries).</summary>
            internal static bool ObjectsHoldDomainReference(IReadOnlyList<Object> roots, System.Runtime.Loader.AssemblyLoadContext oldContext)
            {
                if (roots == null || roots.Count == 0 || oldContext == null) return false;
                var seen = new HashSet<object>(ReferenceEqualityComparer.Instance);
                var pending = new Stack<object>();
                for (int i = 0; i < roots.Count; i++)
                {
                    var obj = roots[i];
                    if (obj is null) continue;
                    if (GameDomain.BelongsTo(obj.GetType(), oldContext)) return true;
                    if (seen.Add(obj)) pending.Push(obj);
                }

                bool CheckOrPush(object value)
                {
                    if (value is null || value is string || value is System.Reflection.Pointer) return false;
                    if (value is Type t) return GameDomain.BelongsTo(t, oldContext);
                    if (value is System.Reflection.Assembly asm) return ReferenceEquals(System.Runtime.Loader.AssemblyLoadContext.GetLoadContext(asm), oldContext);
                    if (value is System.Reflection.Module mod) return ReferenceEquals(System.Runtime.Loader.AssemblyLoadContext.GetLoadContext(mod.Assembly), oldContext);
                    if (value is System.Reflection.MemberInfo member) return member.DeclaringType != null && GameDomain.BelongsTo(member.DeclaringType, oldContext);
                    if (value is Delegate del) return GameDomain.BelongsTo(del, oldContext);
                    var valueType = value.GetType();
                    if (GameDomain.BelongsTo(valueType, oldContext)) return true;
                    if (value is Object refObj)
                    {
                        if (!refObj.IsPersistentAsset && seen.Add(refObj)) pending.Push(refObj);
                        return false;
                    }
                    if (valueType.IsArray && !MayHoldReferences(valueType.GetElementType())) return false;
                    if (valueType.IsValueType && !MayHoldReferences(valueType)) return false;
                    if (seen.Add(value)) pending.Push(value);
                    return false;
                }

                while (pending.Count > 0)
                {
                    var value = pending.Pop();
                    if (value is object[] objArray)
                    {
                        for (int i = 0; i < objArray.Length; i++)
                            if (CheckOrPush(objArray[i])) return true;
                        continue;
                    }
                    if (value is Array array)
                    {
                        if (MayHoldReferences(array.GetType().GetElementType()))
                            foreach (var item in array)
                                if (CheckOrPush(item)) return true;
                        continue;
                    }
                    var fields = FieldsOf(value.GetType());
                    for (int i = 0; i < fields.Length; i++)
                    {
                        object item;
                        try { item = fields[i].GetValue(value); }
                        catch (Exception) { continue; }
                        if (CheckOrPush(item)) return true;
                    }
                }
                return false;
            }

            /// <summary>The instance fields of a type and its bases that may hold references.</summary>
            static System.Reflection.FieldInfo[] FieldsOf(Type type)
            {
                if (s_Fields.TryGetValue(type, out var cached)) return cached;
                var fields = new List<System.Reflection.FieldInfo>();
                for (var t = type; t != null; t = t.BaseType)
                    foreach (var field in t.GetFields(InstanceFields))
                        if (MayHoldReferences(field.FieldType)) fields.Add(field);
                return s_Fields[type] = fields.ToArray();
            }

            /// <summary>The instance fields of a concrete runtime type and its bases whose static type
            /// can transitively reach a <see cref="TextAsset"/>.</summary>
            static System.Reflection.FieldInfo[] FieldsOfForTextAsset(Type type)
            {
                if (s_TextAssetFields.TryGetValue(type, out var cached)) return cached;
                var fields = new List<System.Reflection.FieldInfo>();
                for (var t = type; t != null; t = t.BaseType)
                    foreach (var field in t.GetFields(InstanceFields))
                        if (MayReachTextAsset(field.FieldType)) fields.Add(field);
                return s_TextAssetFields[type] = fields.ToArray();
            }

            static bool MayHoldReferences(Type type)
            {
                if (type == null || type.IsPointer || type.IsFunctionPointer || type.IsByRef || type.IsPrimitive || type.IsEnum
                    || type == typeof(string) || type == typeof(System.Text.StringBuilder) || type == typeof(System.Reflection.Pointer)
                    || typeof(System.Reflection.MemberInfo).IsAssignableFrom(type)
                    || typeof(System.Reflection.Assembly).IsAssignableFrom(type)
                    || typeof(System.Reflection.Module).IsAssignableFrom(type))
                    return false;
                if (type.IsArray) return MayHoldReferences(type.GetElementType());
                if (!type.IsValueType) return true;
                if (s_MayHoldReferences.TryGetValue(type, out var known)) return known;
                // Mark true while recursing so cycles through struct-array fields stay conservative.
                s_MayHoldReferences[type] = true;
                bool result = false;
                foreach (var field in type.GetFields(InstanceFields))
                    if (MayHoldReferences(field.FieldType)) { result = true; break; }
                return s_MayHoldReferences[type] = result;
            }

            /// <summary>Conservative static reachability check: whether a value assignable to
            /// <paramref name="type"/> can be or transitively hold a <see cref="TextAsset"/>.
            /// Returns true for every interface, <see cref="object"/>, <see cref="Delegate"/>, and
            /// non-sealed reference type (since a subclass could add a <see cref="TextAsset"/> field),
            /// and checks the closed field set for structs and sealed classes (returning true on a
            /// recursive type cycle to remain strictly conservative).</summary>
            static bool MayReachTextAsset(Type type)
            {
                if (!MayHoldReferences(type)) return false;
                if (typeof(TextAsset).IsAssignableFrom(type)) return true;
                if (type.IsArray) return MayReachTextAsset(type.GetElementType());
                if (!type.IsValueType && !type.IsSealed) return true;
                if (s_MayReachTextAsset.TryGetValue(type, out var known)) return known;
                // Mark true while recursing so cycles among sealed types stay conservative.
                s_MayReachTextAsset[type] = true;
                bool result = false;
                for (var t = type; t != null && !result; t = t.BaseType)
                {
                    foreach (var field in t.GetFields(InstanceFields))
                    {
                        if (MayReachTextAsset(field.FieldType))
                        {
                            result = true;
                            break;
                        }
                    }
                }
                return s_MayReachTextAsset[type] = result;
            }

            static System.Reflection.FieldInfo[] TextAssetStaticsOf(System.Reflection.Assembly assembly)
            {
                if (s_TextAssetStatics.TryGetValue(assembly, out var cached)) return cached;
                var all = StaticsOf(assembly);
                var filtered = new List<System.Reflection.FieldInfo>(all.Length);
                for (int i = 0; i < all.Length; i++)
                    if (MayReachTextAsset(all[i].FieldType)) filtered.Add(all[i]);
                return s_TextAssetStatics[assembly] = filtered.ToArray();
            }

            static System.Reflection.FieldInfo[] StaticsOf(System.Reflection.Assembly assembly)
            {
                if (s_Statics.TryGetValue(assembly, out var cached)) return cached;
                var fields = new List<System.Reflection.FieldInfo>();
                var name = assembly.GetName().Name ?? "";
                bool framework = assembly.IsDynamic || name == "System" || name.StartsWith("System.", StringComparison.Ordinal)
                    || name.StartsWith("Microsoft.", StringComparison.Ordinal) || name == "mscorlib" || name == "netstandard";
                if (!framework)
                {
                    Type[] types;
                    try { types = assembly.GetTypes(); }
                    catch (System.Reflection.ReflectionTypeLoadException e) { types = e.Types; }
                    catch (Exception) { types = Array.Empty<Type>(); }
                    foreach (var type in types)
                    {
                        // Reading a static of a class with class initialization (field initializers
                        // or a static constructor) may run it, before the game first uses the class.
                        if (type == null || type.ContainsGenericParameters || type.TypeInitializer != null) continue;
                        if (type == typeof(AssetDatabaseRuntime) || type == typeof(ObjectRegistry)) continue;
                        foreach (var field in type.GetFields(StaticFields))
                            if (!field.IsLiteral && MayHoldReferences(field.FieldType)) fields.Add(field);
                    }
                }
                return s_Statics[assembly] = fields.ToArray();
            }
        }
    }
}
