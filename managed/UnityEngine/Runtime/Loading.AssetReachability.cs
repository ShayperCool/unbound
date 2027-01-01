using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;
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
            const BindingFlags InstanceFields = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
            const BindingFlags StaticFields = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

            // Visit thresholds before promoting a type from the lightweight reflection walker to a
            // compiled zero-boxing DynamicMethod. Compiling a DynamicMethod costs ~0.4-0.5 ms of JIT
            // time, so cold/medium types stay on the reflection path while truly hot types and
            // struct arrays promote to zero-boxing compiled walkers.
            internal const int JitPromotionThreshold = 256;
            internal const int ValueArrayElementPromotionThreshold = 64;

            static readonly ConcurrentDictionary<Type, FieldInfo[]> s_Fields = new ConcurrentDictionary<Type, FieldInfo[]>();
            static readonly ConcurrentDictionary<Type, FieldInfo[]> s_UnityObjectFields = new ConcurrentDictionary<Type, FieldInfo[]>();
            static readonly ConcurrentDictionary<Type, FieldInfo[]> s_TextAssetFields = new ConcurrentDictionary<Type, FieldInfo[]>();
            static readonly ConcurrentDictionary<Type, bool> s_MayHoldReferences = new ConcurrentDictionary<Type, bool>();
            static readonly ConcurrentDictionary<Type, bool> s_MayReachUnityObject = new ConcurrentDictionary<Type, bool>();
            static readonly ConcurrentDictionary<Type, bool> s_MayReachTextAsset = new ConcurrentDictionary<Type, bool>();
            static readonly ConcurrentDictionary<Assembly, FieldInfo[]> s_Statics = new ConcurrentDictionary<Assembly, FieldInfo[]>();
            static readonly ConcurrentDictionary<Assembly, FieldInfo[]> s_TextAssetStatics = new ConcurrentDictionary<Assembly, FieldInfo[]>();
            static FieldInfo[] s_EngineRootFields;

            // Fast non-collectible tables for default-ALC types (99%+ of visits) plus ephemeron
            // tables for collectible ALCs so domain reloads unload cleanly without pinning types.
            static readonly ConcurrentDictionary<Type, WalkerEntry> s_FastWalkers = new ConcurrentDictionary<Type, WalkerEntry>();
            static readonly ConcurrentDictionary<Type, WalkerEntry> s_FastUnityObjectWalkers = new ConcurrentDictionary<Type, WalkerEntry>();
            static readonly ConcurrentDictionary<Type, WalkerEntry> s_FastTextAssetWalkers = new ConcurrentDictionary<Type, WalkerEntry>();
            static readonly ConditionalWeakTable<Type, WalkerEntry> s_Walkers = new ConditionalWeakTable<Type, WalkerEntry>();
            static readonly ConditionalWeakTable<Type, WalkerEntry> s_UnityObjectWalkers = new ConditionalWeakTable<Type, WalkerEntry>();
            static readonly ConditionalWeakTable<Type, WalkerEntry> s_TextAssetWalkers = new ConditionalWeakTable<Type, WalkerEntry>();
            static readonly object s_StaticsClearLock = new object();
            static int s_CacheEpoch;
            static readonly MethodInfo s_WalkRefListMethod = typeof(Reachability).GetMethod(nameof(WalkRefList), BindingFlags.Static | BindingFlags.NonPublic);
            static readonly MethodInfo s_GetHashSetComparerMethod = typeof(Reachability).GetMethod(nameof(GetHashSetComparer), BindingFlags.Static | BindingFlags.NonPublic);
            static readonly MethodInfo s_GetDictionaryComparerMethod = typeof(Reachability).GetMethod(nameof(GetDictionaryComparer), BindingFlags.Static | BindingFlags.NonPublic);
            static readonly Func<object, WalkContext, bool> s_ArrayWalker = static (obj, ctx) =>
            {
                foreach (var item in (Array)obj)
                    if (item != null && ctx.Visit(item)) return true;
                return false;
            };
            static readonly Func<object, WalkContext, bool> s_MaterialUnityWalker = static (obj, ctx) =>
            {
                var mat = (Material)obj;
                var singleTagShader = mat.ReachabilitySingleTagShader;
                if (singleTagShader != null && ctx.Visit(singleTagShader)) return true;
                if (!mat.HasReachabilityState) return false;
                var shader = mat.ReachabilityShader;
                if (shader != null && ctx.Visit(shader)) return true;
                var parent = mat.ReachabilityParent;
                if (parent != null && ctx.Visit(parent)) return true;
                var sheetShader = mat.ReachabilitySheetShader;
                if (sheetShader != null && ctx.Visit(sheetShader)) return true;
                var profilerSource = mat.ReachabilityProfilerBlockSource;
                if (profilerSource != null && ctx.Visit(profilerSource)) return true;
                var clipVariant = mat.ReachabilityCanvasClipVariant;
                if (clipVariant != null && ctx.Visit(clipVariant)) return true;
                var textures = mat.m_Textures;
                if (textures != null && textures.Count > 0)
                {
                    foreach (var slot in textures.Values)
                    {
                        var tex = slot?.Texture;
                        if (tex != null && ctx.Visit(tex)) return true;
                    }
                }
                var spare = mat.ReachabilitySpareSlots;
                if (spare != null)
                {
                    for (int i = 0; i < spare.Count; i++)
                    {
                        var tex = spare[i]?.Texture;
                        if (tex != null && ctx.Visit(tex)) return true;
                    }
                }
                return false;
            };
            static readonly Func<object, WalkContext, bool> s_GameObjectWalker = static (obj, ctx) =>
            {
                var go = (GameObject)obj;
                var tr = go.m_Transform;
                if (tr != null && ctx.Visit(tr)) return true;
                var canvas = go.m_Canvas;
                if (canvas != null && ctx.Visit(canvas)) return true;
                var comps = go.m_Components;
                if (comps != null)
                {
                    var span = System.Runtime.InteropServices.CollectionsMarshal.AsSpan(comps);
                    for (int i = 0; i < span.Length; i++)
                    {
                        var c = span[i];
                        if (c != null && ctx.Visit(c)) return true;
                    }
                }
                return false;
            };
            static readonly Func<object, WalkContext, bool> s_TransformWalker = static (obj, ctx) =>
            {
                var tr = (Transform)obj;
                var go = tr.m_GameObject;
                if (go != null && ctx.Visit(go)) return true;
                var parent = tr.m_Parent;
                if (parent != null && ctx.Visit(parent)) return true;
                var children = tr.m_Children;
                if (children != null)
                {
                    var span = System.Runtime.InteropServices.CollectionsMarshal.AsSpan(children);
                    for (int i = 0; i < span.Length; i++)
                    {
                        var child = span[i];
                        if (child != null && ctx.Visit(child)) return true;
                    }
                }
                return false;
            };
            static readonly Func<object, WalkContext, bool> s_RectTransformWalker = static (obj, ctx) =>
            {
                var rt = (RectTransform)obj;
                var go = rt.m_GameObject;
                if (go != null && ctx.Visit(go)) return true;
                var parent = rt.m_Parent;
                if (parent != null && ctx.Visit(parent)) return true;
                var driven = rt.m_DrivenBy;
                if (driven != null && ctx.Visit(driven)) return true;
                var children = rt.m_Children;
                if (children != null)
                {
                    var span = System.Runtime.InteropServices.CollectionsMarshal.AsSpan(children);
                    for (int i = 0; i < span.Length; i++)
                    {
                        var child = span[i];
                        if (child != null && ctx.Visit(child)) return true;
                    }
                }
                return false;
            };
            static readonly MethodInfo s_VisitMethod = typeof(WalkContext).GetMethod(nameof(WalkContext.Visit), BindingFlags.Instance | BindingFlags.NonPublic);
            static Stack<(object Value, WalkerEntry Entry)> s_PendingPool;

            internal static int s_CompiledWalkers;

            internal static bool IsCompiledForUnityObject(Type type) =>
                (s_FastUnityObjectWalkers.TryGetValue(type, out var fast) && fast.Compiled != null)
                || (s_UnityObjectWalkers.TryGetValue(type, out var entry) && entry.Compiled != null);

            static bool WalkRefList<T>(object obj, WalkContext ctx) where T : class
            {
                var span = System.Runtime.InteropServices.CollectionsMarshal.AsSpan((List<T>)obj);
                for (int i = 0; i < span.Length; i++)
                {
                    var item = span[i];
                    if (item != null && ctx.Visit(item)) return true;
                }
                return false;
            }

            static object GetHashSetComparer<T>(object obj) => ((HashSet<T>)obj).Comparer;

            static object GetDictionaryComparer<TKey, TValue>(object obj) => ((Dictionary<TKey, TValue>)obj).Comparer;

            enum WalkMode : byte
            {
                All,
                TextAssets,
                RefTargets,
                DomainContext,
            }

            enum WalkPrune : byte
            {
                None,
                UnityObject,
                TextAsset,
            }

            sealed class WalkerEntry
            {
                internal static readonly WalkerEntry NoOp = new WalkerEntry { IsNoOp = true };
                internal static readonly WalkerEntry RefArray = new WalkerEntry { IsArray = true, IsRefArray = true };

                internal bool IsNoOp;
                internal bool IsArray;
                internal bool IsRefArray;
                internal bool IsSzValueArray;
                internal Type Type;
                internal WalkPrune Prune;
                internal FieldInfo[] Fields;
                internal int Hits;
                internal Func<object, WalkContext, bool> Compiled;
                internal Func<object, object> PureComparerGetter;
            }

            sealed class WalkContext
            {
                internal WalkMode Mode;
                internal HashSet<object> Seen;
                internal Stack<(object Value, WalkerEntry Entry)> Pending;
                internal HashSet<Object> Targets;
                internal int Remaining;
                internal System.Runtime.Loader.AssemblyLoadContext OldContext;
                Type m_LastType;
                WalkerEntry m_LastEntry;

                [MethodImpl(MethodImplOptions.AggressiveInlining)]
                WalkerEntry EntryFor(Type type, WalkPrune prune)
                {
                    if (ReferenceEquals(type, m_LastType)) return m_LastEntry;
                    var entry = WalkerEntryFor(type, prune);
                    m_LastType = type;
                    m_LastEntry = entry;
                    return entry;
                }

                internal bool Visit(object value)
                {
                    if (value is null || value is string || value is Pointer)
                        return false;
                    switch (Mode)
                    {
                        case WalkMode.All:
                        {
                            if (value is MemberInfo || value is Assembly || value is Module)
                                return false;
                            var valueType = value.GetType();
                            if (value is Object)
                            {
                                // Every reachable UnityEngine.Object must be recorded in Seen even
                                // when it has no outgoing UnityEngine.Object-reaching fields.
                                if (Seen.Add(value))
                                {
                                    var objEntry = EntryFor(valueType, WalkPrune.UnityObject);
                                    if (!objEntry.IsNoOp) Pending.Push((value, objEntry));
                                }
                                return false;
                            }
                            var entry = EntryFor(valueType, WalkPrune.UnityObject);
                            if (entry.IsNoOp) return false;
                            var cmpGetter = entry.PureComparerGetter;
                            if (cmpGetter != null)
                            {
                                var cmp = cmpGetter(value);
                                if (cmp == null)
                                    return false;
                                return Visit(cmp);
                            }
                            if (Seen.Add(value)) Pending.Push((value, entry));
                            return false;
                        }
                        case WalkMode.TextAssets:
                        {
                            if (value is MemberInfo || value is Assembly || value is Module)
                                return false;
                            if (value is Object obj && Targets.Contains(obj))
                            {
                                if (Seen.Add(obj) && --Remaining == 0) return true;
                                return false;
                            }
                            var entry = EntryFor(value.GetType(), WalkPrune.TextAsset);
                            if (entry.IsNoOp) return false;
                            var cmpGetter = entry.PureComparerGetter;
                            if (cmpGetter != null)
                            {
                                var cmp = cmpGetter(value);
                                if (cmp == null)
                                    return false;
                                return Visit(cmp);
                            }
                            if (Seen.Add(value)) Pending.Push((value, entry));
                            return false;
                        }
                        case WalkMode.RefTargets:
                        {
                            if (value is MemberInfo || value is Assembly || value is Module)
                                return false;
                            if (value is Object refObj)
                            {
                                if (Targets.Contains(refObj)) return true;
                                if (!refObj.IsPersistentAsset && Seen.Add(refObj))
                                {
                                    var objEntry = EntryFor(refObj.GetType(), WalkPrune.UnityObject);
                                    if (!objEntry.IsNoOp) Pending.Push((refObj, objEntry));
                                }
                                return false;
                            }
                            var entry = EntryFor(value.GetType(), WalkPrune.UnityObject);
                            if (entry.IsNoOp) return false;
                            var cmpGetter = entry.PureComparerGetter;
                            if (cmpGetter != null)
                            {
                                var cmp = cmpGetter(value);
                                if (cmp == null)
                                    return false;
                                return Visit(cmp);
                            }
                            if (Seen.Add(value)) Pending.Push((value, entry));
                            return false;
                        }
                        default: // WalkMode.DomainContext
                        {
                            if (value is Type t) return GameDomain.BelongsTo(t, OldContext);
                            if (value is Assembly asm) return ReferenceEquals(System.Runtime.Loader.AssemblyLoadContext.GetLoadContext(asm), OldContext);
                            if (value is Module mod) return ReferenceEquals(System.Runtime.Loader.AssemblyLoadContext.GetLoadContext(mod.Assembly), OldContext);
                            if (value is MemberInfo member) return member.DeclaringType != null && GameDomain.BelongsTo(member.DeclaringType, OldContext);
                            if (value is Delegate del) return GameDomain.BelongsTo(del, OldContext);
                            var valueType = value.GetType();
                            if (GameDomain.BelongsTo(valueType, OldContext)) return true;
                            if (value is Object refObj)
                            {
                                if (!refObj.IsPersistentAsset && Seen.Add(refObj))
                                {
                                    var objEntry = EntryFor(valueType, WalkPrune.None);
                                    if (!objEntry.IsNoOp) Pending.Push((refObj, objEntry));
                                }
                                return false;
                            }
                            var entry = EntryFor(valueType, WalkPrune.None);
                            if (entry.IsNoOp) return false;
                            if (Seen.Add(value)) Pending.Push((value, entry));
                            return false;
                        }
                    }
                }
            }

            static Stack<(object Value, WalkerEntry Entry)> RentPending() =>
                Interlocked.Exchange(ref s_PendingPool, null) ?? new Stack<(object, WalkerEntry)>(128);

            static void ReturnPending(Stack<(object Value, WalkerEntry Entry)> pending, int seenCount)
            {
                pending.Clear();
                if (seenCount <= 8192)
                    Interlocked.Exchange(ref s_PendingPool, pending);
            }

            internal static void ClearCaches()
            {
                lock (s_StaticsClearLock)
                {
                    Interlocked.Increment(ref s_CacheEpoch);
                    s_Statics.Clear();
                    s_TextAssetStatics.Clear();
                }
                s_Fields.Clear();
                s_UnityObjectFields.Clear();
                s_TextAssetFields.Clear();
                s_MayHoldReferences.Clear();
                s_MayReachUnityObject.Clear();
                s_MayReachTextAsset.Clear();
                s_EngineRootFields = null;
                s_FastWalkers.Clear();
                s_FastUnityObjectWalkers.Clear();
                s_FastTextAssetWalkers.Clear();
                s_Walkers.Clear();
                s_UnityObjectWalkers.Clear();
                s_TextAssetWalkers.Clear();
                Interlocked.Exchange(ref s_PendingPool, null);
                Volatile.Write(ref s_PrewarmQueued, 0);
            }

            static int s_PrewarmQueued;

            /// <summary>Warms <see cref="UnityObjectStaticsOf"/> for currently loaded assemblies
            /// off the main thread after startup so the first <see cref="Resources.UnloadUnusedAssets"/>
            /// does not stall scanning hundreds of assemblies synchronously.</summary>
            internal static void PrewarmAssemblyStaticsAsync()
            {
                if (Interlocked.Exchange(ref s_PrewarmQueued, 1) != 0) return;
                int epoch = Volatile.Read(ref s_CacheEpoch);
                ThreadPool.UnsafeQueueUserWorkItem(static state =>
                {
                    int expectedEpoch = (int)state;
                    try
                    {
                        var assemblies = AppDomain.CurrentDomain.GetAssemblies();
                        for (int i = 0; i < assemblies.Length; i++)
                        {
                            if (Volatile.Read(ref s_CacheEpoch) != expectedEpoch) return;
                            var asm = assemblies[i];
                            if (!GameDomain.IsStaleCollectible(asm) && !s_Statics.ContainsKey(asm))
                                UnityObjectStaticsOf(asm, expectedEpoch);
                        }
                    }
                    catch (Exception) { }
                }, epoch);
            }

            /// <summary>The engine classes whose statics hold active scene/graphics/settings/preload
            /// state, all of it a root: RenderSettings, LightmapSettings, Shader, GraphicsSettings,
            /// RenderPipelineManager, QualitySettings, Cursor, GUIStyle, VFXManager, and
            /// PreloadedAssets.</summary>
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
                typeof(PreloadedAssets),
            };

            static FieldInfo[] EngineRootFields()
            {
                if (s_EngineRootFields != null) return s_EngineRootFields;
                var fields = new List<FieldInfo>();
                foreach (var type in EngineRoots)
                    foreach (var field in type.GetFields(StaticFields))
                        if (!field.IsLiteral && MayReachUnityObject(field.FieldType)) fields.Add(field);
                return s_EngineRootFields = fields.ToArray();
            }

            internal static int s_WalkCount;

            internal static HashSet<object> Walk()
            {
                Interlocked.Increment(ref s_WalkCount);
                return WalkCore(null);
            }

            internal static HashSet<object> WalkTargets(HashSet<Object> targets) => WalkCore(targets);

            static bool DrainPending(WalkContext ctx)
            {
                var pending = ctx.Pending;
                while (pending.Count > 0)
                {
                    var (value, entry) = pending.Pop();
                    if (entry.IsRefArray)
                    {
                        var objArray = (object[])value;
                        for (int i = 0; i < objArray.Length; i++)
                        {
                            var elem = objArray[i];
                            if (elem != null && ctx.Visit(elem)) return true;
                        }
                        continue;
                    }
                    var compiled = entry.Compiled;
                    if (compiled != null)
                    {
                        if (compiled(value, ctx)) return true;
                        continue;
                    }
                    if (WalkColdOrPromote(entry, value, ctx)) return true;
                }
                return false;
            }

            static bool WalkColdOrPromote(WalkerEntry entry, object value, WalkContext ctx)
            {
                if (entry.IsSzValueArray)
                {
                    var arr = (Array)value;
                    int len = arr.Length;
                    if (len == 0) return false;
                    int hits = entry.Hits + len;
                    entry.Hits = hits;
                    if (hits >= ValueArrayElementPromotionThreshold && RuntimeFeature.IsDynamicCodeSupported)
                    {
                        var walker = BuildSzValueArrayWalker(entry.Type, entry.Prune) ?? s_ArrayWalker;
                        entry.Compiled = walker;
                        return walker(value, ctx);
                    }
                    for (int i = 0; i < len; i++)
                    {
                        var item = arr.GetValue(i);
                        if (item != null && ctx.Visit(item)) return true;
                    }
                    return false;
                }

                int visits = ++entry.Hits;
                if (visits >= JitPromotionThreshold && RuntimeFeature.IsDynamicCodeSupported && !entry.Type.IsByRefLike)
                {
                    var walker = BuildObjectWalker(entry.Type, entry.Prune) ?? MakeReflectionWalker(entry.Fields);
                    entry.Compiled = walker;
                    return walker(value, ctx);
                }

                var fields = entry.Fields;
                for (int i = 0; i < fields.Length; i++)
                {
                    object item;
                    try { item = fields[i].GetValue(value); }
                    catch (Exception) { continue; }
                    if (item != null && ctx.Visit(item)) return true;
                }
                return false;
            }

            static void WarmAssemblyStatics(Assembly[] assemblies)
            {
                if (Environment.ProcessorCount <= 1) return;
                List<Assembly> uncached = null;
                for (int i = 0; i < assemblies.Length; i++)
                {
                    var asm = assemblies[i];
                    if (GameDomain.IsStaleCollectible(asm) || s_Statics.ContainsKey(asm)) continue;
                    uncached ??= new List<Assembly>(assemblies.Length);
                    uncached.Add(asm);
                }
                if (uncached != null && uncached.Count >= 4)
                    Parallel.For(0, uncached.Count, i => UnityObjectStaticsOf(uncached[i]));
            }

            static HashSet<object> WalkCore(HashSet<Object> targets)
            {
                bool pruneForTextAssets = targets != null;
                var allObjects = ObjectRegistry.All(typeof(Object));
                int initialCapacity = pruneForTextAssets ? 32 : Math.Max(256, allObjects.Count + (allObjects.Count >> 1));
                var seen = new HashSet<object>(initialCapacity, ReferenceEqualityComparer.Instance);
                var pending = RentPending();
                var ctx = new WalkContext
                {
                    Mode = pruneForTextAssets ? WalkMode.TextAssets : WalkMode.All,
                    Seen = seen,
                    Pending = pending,
                    Targets = targets,
                    Remaining = targets?.Count ?? 0,
                };
                try
                {
                    for (int i = 0; i < allObjects.Count; i++)
                    {
                        var obj = allObjects[i];
                        if ((!obj.IsPersistentAsset || (obj.HideFlagsNoThrow & HideFlags.DontUnloadUnusedAsset) != 0) && ctx.Visit(obj))
                            return seen;
                    }
                    var assemblies = AppDomain.CurrentDomain.GetAssemblies();
                    WarmAssemblyStatics(assemblies);
                    for (int ai = 0; ai < assemblies.Length; ai++)
                    {
                        var assembly = assemblies[ai];
                        if (GameDomain.IsStaleCollectible(assembly)) continue;
                        var statics = pruneForTextAssets ? TextAssetStaticsOf(assembly) : UnityObjectStaticsOf(assembly);
                        for (int i = 0; i < statics.Length; i++)
                        {
                            object value;
                            try { value = statics[i].GetValue(null); }
                            catch (Exception) { continue; }
                            if (value != null && ctx.Visit(value)) return seen;
                        }
                    }
                    var engineFields = EngineRootFields();
                    for (int i = 0; i < engineFields.Length; i++)
                    {
                        if (pruneForTextAssets && !MayReachTextAsset(engineFields[i].FieldType)) continue;
                        object value;
                        try { value = engineFields[i].GetValue(null); }
                        catch (Exception) { continue; }
                        if (value != null && ctx.Visit(value)) return seen;
                    }
                    DrainPending(ctx);
                    return seen;
                }
                finally
                {
                    ReturnPending(pending, seen.Count);
                }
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
                var pending = RentPending();
                try
                {
                    for (int i = 0; i < roots.Count; i++)
                    {
                        var obj = roots[i];
                        if (obj is not null && seen.Add(obj))
                        {
                            var entry = WalkerEntryFor(obj.GetType(), WalkPrune.UnityObject);
                            if (!entry.IsNoOp) pending.Push((obj, entry));
                        }
                    }
                    var ctx = new WalkContext
                    {
                        Mode = WalkMode.RefTargets,
                        Seen = seen,
                        Pending = pending,
                        Targets = targets,
                    };
                    return DrainPending(ctx);
                }
                finally
                {
                    ReturnPending(pending, seen.Count);
                }
            }

            /// <summary>Whether any object in <paramref name="roots"/> transitively holds a direct
            /// reference to a type, member, assembly, delegate, or object belonging to
            /// <paramref name="oldContext"/> (stopping at other persistent pure-engine
            /// <see cref="Object"/> boundaries).</summary>
            internal static bool ObjectsHoldDomainReference(IReadOnlyList<Object> roots, System.Runtime.Loader.AssemblyLoadContext oldContext)
            {
                if (roots == null || roots.Count == 0 || oldContext == null) return false;
                var seen = new HashSet<object>(ReferenceEqualityComparer.Instance);
                var pending = RentPending();
                try
                {
                    for (int i = 0; i < roots.Count; i++)
                    {
                        var obj = roots[i];
                        if (obj is null) continue;
                        var objType = obj.GetType();
                        if (GameDomain.BelongsTo(objType, oldContext)) return true;
                        if (seen.Add(obj))
                        {
                            var entry = WalkerEntryFor(objType, WalkPrune.None);
                            if (!entry.IsNoOp) pending.Push((obj, entry));
                        }
                    }
                    var ctx = new WalkContext
                    {
                        Mode = WalkMode.DomainContext,
                        Seen = seen,
                        Pending = pending,
                        OldContext = oldContext,
                    };
                    return DrainPending(ctx);
                }
                finally
                {
                    ReturnPending(pending, seen.Count);
                }
            }

            static ConcurrentDictionary<Type, WalkerEntry> FastTableFor(WalkPrune prune) => prune switch
            {
                WalkPrune.UnityObject => s_FastUnityObjectWalkers,
                WalkPrune.TextAsset => s_FastTextAssetWalkers,
                _ => s_FastWalkers,
            };

            static ConditionalWeakTable<Type, WalkerEntry> TableFor(WalkPrune prune) => prune switch
            {
                WalkPrune.UnityObject => s_UnityObjectWalkers,
                WalkPrune.TextAsset => s_TextAssetWalkers,
                _ => s_Walkers,
            };

            static WalkerEntry WalkerEntryFor(Type type, WalkPrune prune)
            {
                if (!type.IsCollectible)
                {
                    var fast = FastTableFor(prune);
                    if (fast.TryGetValue(type, out var cachedFast)) return cachedFast;
                    var createdFast = CreateWalkerEntry(type, prune);
                    fast[type] = createdFast;
                    return createdFast;
                }
                var table = TableFor(prune);
                if (table.TryGetValue(type, out var cached)) return cached;
                var created = CreateWalkerEntry(type, prune);
                table.AddOrUpdate(type, created);
                return created;
            }

            static WalkerEntry CreateWalkerEntry(Type type, WalkPrune prune)
            {
                if (type.IsArray)
                {
                    var elemType = type.GetElementType();
                    if (!MayReach(elemType, prune)) return WalkerEntry.NoOp;
                    if (type.IsSZArray && elemType != null)
                    {
                        if (!elemType.IsValueType) return WalkerEntry.RefArray;
                        if (!elemType.IsByRefLike)
                        {
                            var elemFields = FieldsOf(elemType, prune);
                            if (elemFields.Length == 0) return WalkerEntry.NoOp;
                            return new WalkerEntry
                            {
                                Type = type,
                                Prune = prune,
                                IsArray = true,
                                IsSzValueArray = true,
                                Fields = elemFields,
                            };
                        }
                    }
                    return new WalkerEntry
                    {
                        Type = type,
                        Prune = prune,
                        IsArray = true,
                        Compiled = s_ArrayWalker,
                    };
                }

                if (prune != WalkPrune.None)
                {
                    // Exact-type zero-JIT walkers for the hottest engine and BCL container types.
                    // Subclasses (including user subclasses of Material, List<T>, HashSet<T>, or
                    // Dictionary<K,V>) fall through to full field inspection.
                    if (type == typeof(Material))
                    {
                        if (prune == WalkPrune.TextAsset) return WalkerEntry.NoOp;
                        return new WalkerEntry { Type = type, Prune = prune, Compiled = s_MaterialUnityWalker };
                    }
                    if (type == typeof(GameObject))
                        return new WalkerEntry { Type = type, Prune = prune, Compiled = s_GameObjectWalker };
                    if (type == typeof(Transform))
                        return new WalkerEntry { Type = type, Prune = prune, Compiled = s_TransformWalker };
                    if (type == typeof(RectTransform))
                        return new WalkerEntry { Type = type, Prune = prune, Compiled = s_RectTransformWalker };

                    if (type.IsGenericType)
                    {
                        var def = type.GetGenericTypeDefinition();
                        if (def == typeof(List<>))
                        {
                            var elemType = type.GetGenericArguments()[0];
                            if (!MayReach(elemType, prune)) return WalkerEntry.NoOp;
                            if (!elemType.IsValueType)
                            {
                                var del = (Func<object, WalkContext, bool>)s_WalkRefListMethod
                                    .MakeGenericMethod(elemType)
                                    .CreateDelegate(typeof(Func<object, WalkContext, bool>));
                                return new WalkerEntry { Type = type, Prune = prune, Compiled = del };
                            }
                        }
                        else if (def == typeof(HashSet<>))
                        {
                            var elemType = type.GetGenericArguments()[0];
                            if (!MayReach(elemType, prune))
                            {
                                var getter = (Func<object, object>)s_GetHashSetComparerMethod
                                    .MakeGenericMethod(elemType)
                                    .CreateDelegate(typeof(Func<object, object>));
                                return new WalkerEntry { Type = type, Prune = prune, PureComparerGetter = getter };
                            }
                        }
                        else if (def == typeof(Dictionary<,>))
                        {
                            var args = type.GetGenericArguments();
                            if (!MayReach(args[0], prune) && !MayReach(args[1], prune))
                            {
                                var getter = (Func<object, object>)s_GetDictionaryComparerMethod
                                    .MakeGenericMethod(args[0], args[1])
                                    .CreateDelegate(typeof(Func<object, object>));
                                return new WalkerEntry { Type = type, Prune = prune, PureComparerGetter = getter };
                            }
                        }
                    }
                }

                if (!MayReach(type, prune)) return WalkerEntry.NoOp;
                var fields = FieldsOf(type, prune);
                if (fields.Length == 0) return WalkerEntry.NoOp;
                return new WalkerEntry
                {
                    Type = type,
                    Prune = prune,
                    Fields = fields,
                };
            }

            static Func<object, WalkContext, bool> MakeReflectionWalker(FieldInfo[] fields) =>
                (obj, ctx) =>
                {
                    for (int i = 0; i < fields.Length; i++)
                    {
                        object item;
                        try { item = fields[i].GetValue(obj); }
                        catch (Exception) { continue; }
                        if (item != null && ctx.Visit(item)) return true;
                    }
                    return false;
                };

            static Func<object, WalkContext, bool> BuildSzValueArrayWalker(Type type, WalkPrune prune)
            {
                var elemType = type.GetElementType();
                try
                {
                    var dm = new DynamicMethod(
                        "UnboundWalkArr_" + elemType.Name,
                        typeof(bool),
                        new[] { typeof(object), typeof(WalkContext) },
                        restrictedSkipVisibility: true);
                    var il = dm.GetILGenerator();
                    var arrLocal = il.DeclareLocal(type);
                    var lenLocal = il.DeclareLocal(typeof(int));
                    var idxLocal = il.DeclareLocal(typeof(int));
                    var tmpObj = il.DeclareLocal(typeof(object));
                    var loopHead = il.DefineLabel();
                    var loopCond = il.DefineLabel();
                    var exitTrue = il.DefineLabel();

                    il.Emit(OpCodes.Ldarg_0);
                    il.Emit(OpCodes.Castclass, type);
                    il.Emit(OpCodes.Stloc, arrLocal);
                    il.Emit(OpCodes.Ldloc, arrLocal);
                    il.Emit(OpCodes.Ldlen);
                    il.Emit(OpCodes.Conv_I4);
                    il.Emit(OpCodes.Stloc, lenLocal);
                    il.Emit(OpCodes.Ldc_I4_0);
                    il.Emit(OpCodes.Stloc, idxLocal);
                    il.Emit(OpCodes.Br, loopCond);

                    il.MarkLabel(loopHead);
                    EmitWalkFields(
                        il,
                        elemType,
                        g => { g.Emit(OpCodes.Ldloc, arrLocal); g.Emit(OpCodes.Ldloc, idxLocal); g.Emit(OpCodes.Ldelema, elemType); },
                        prune,
                        inlineDepth: 0,
                        tmpObj,
                        exitTrue);
                    il.Emit(OpCodes.Ldloc, idxLocal);
                    il.Emit(OpCodes.Ldc_I4_1);
                    il.Emit(OpCodes.Add);
                    il.Emit(OpCodes.Stloc, idxLocal);

                    il.MarkLabel(loopCond);
                    il.Emit(OpCodes.Ldloc, idxLocal);
                    il.Emit(OpCodes.Ldloc, lenLocal);
                    il.Emit(OpCodes.Blt, loopHead);

                    il.Emit(OpCodes.Ldc_I4_0);
                    il.Emit(OpCodes.Ret);

                    il.MarkLabel(exitTrue);
                    il.Emit(OpCodes.Ldc_I4_1);
                    il.Emit(OpCodes.Ret);

                    Interlocked.Increment(ref s_CompiledWalkers);
                    return (Func<object, WalkContext, bool>)dm.CreateDelegate(typeof(Func<object, WalkContext, bool>));
                }
                catch
                {
                    return null;
                }
            }

            static Func<object, WalkContext, bool> BuildObjectWalker(Type type, WalkPrune prune)
            {
                try
                {
                    var dm = new DynamicMethod(
                        "UnboundWalk_" + type.Name,
                        typeof(bool),
                        new[] { typeof(object), typeof(WalkContext) },
                        restrictedSkipVisibility: true);
                    var il = dm.GetILGenerator();
                    var tmpObj = il.DeclareLocal(typeof(object));
                    var exitTrue = il.DefineLabel();
                    Action<ILGenerator> loadTarget;
                    if (type.IsValueType)
                    {
                        loadTarget = g => { g.Emit(OpCodes.Ldarg_0); g.Emit(OpCodes.Unbox, type); };
                    }
                    else
                    {
                        var typedLocal = il.DeclareLocal(type);
                        il.Emit(OpCodes.Ldarg_0);
                        il.Emit(OpCodes.Castclass, type);
                        il.Emit(OpCodes.Stloc, typedLocal);
                        loadTarget = g => g.Emit(OpCodes.Ldloc, typedLocal);
                    }
                    EmitWalkFields(il, type, loadTarget, prune, inlineDepth: 0, tmpObj, exitTrue);
                    il.Emit(OpCodes.Ldc_I4_0);
                    il.Emit(OpCodes.Ret);
                    il.MarkLabel(exitTrue);
                    il.Emit(OpCodes.Ldc_I4_1);
                    il.Emit(OpCodes.Ret);
                    Interlocked.Increment(ref s_CompiledWalkers);
                    return (Func<object, WalkContext, bool>)dm.CreateDelegate(typeof(Func<object, WalkContext, bool>));
                }
                catch
                {
                    return null;
                }
            }

            static void EmitWalkFields(
                ILGenerator il,
                Type type,
                Action<ILGenerator> loadOwner,
                WalkPrune prune,
                int inlineDepth,
                LocalBuilder tmpObj,
                Label exitTrue)
            {
                var fields = FieldsOf(type, prune);
                for (int i = 0; i < fields.Length; i++)
                {
                    var field = fields[i];
                    var fieldType = field.FieldType;
                    if (fieldType.IsValueType)
                    {
                        if (fieldType.IsByRefLike) continue;
                        if (inlineDepth < 16)
                        {
                            var capturedField = field;
                            EmitWalkFields(
                                il,
                                fieldType,
                                g => { loadOwner(g); g.Emit(OpCodes.Ldflda, capturedField); },
                                prune,
                                inlineDepth + 1,
                                tmpObj,
                                exitTrue);
                        }
                        else
                        {
                            loadOwner(il);
                            il.Emit(OpCodes.Ldfld, field);
                            il.Emit(OpCodes.Box, fieldType);
                            il.Emit(OpCodes.Stloc, tmpObj);
                            il.Emit(OpCodes.Ldarg_1);
                            il.Emit(OpCodes.Ldloc, tmpObj);
                            il.Emit(OpCodes.Call, s_VisitMethod);
                            il.Emit(OpCodes.Brtrue, exitTrue);
                        }
                    }
                    else
                    {
                        var skipNull = il.DefineLabel();
                        loadOwner(il);
                        il.Emit(OpCodes.Ldfld, field);
                        il.Emit(OpCodes.Stloc, tmpObj);
                        il.Emit(OpCodes.Ldloc, tmpObj);
                        il.Emit(OpCodes.Brfalse_S, skipNull);
                        il.Emit(OpCodes.Ldarg_1);
                        il.Emit(OpCodes.Ldloc, tmpObj);
                        il.Emit(OpCodes.Call, s_VisitMethod);
                        il.Emit(OpCodes.Brtrue, exitTrue);
                        il.MarkLabel(skipNull);
                    }
                }
            }

            static bool MayReach(Type type, WalkPrune prune) => prune switch
            {
                WalkPrune.UnityObject => MayReachUnityObject(type),
                WalkPrune.TextAsset => MayReachTextAsset(type),
                _ => MayHoldReferences(type),
            };

            static FieldInfo[] FieldsOf(Type type, WalkPrune prune) => prune switch
            {
                WalkPrune.UnityObject => FieldsOfForUnityObject(type),
                WalkPrune.TextAsset => FieldsOfForTextAsset(type),
                _ => FieldsOfAll(type),
            };

            /// <summary>The instance fields of a type and its bases that may hold references.</summary>
            static FieldInfo[] FieldsOfAll(Type type)
            {
                if (s_Fields.TryGetValue(type, out var cached)) return cached;
                var fields = new List<FieldInfo>();
                for (var t = type; t != null; t = t.BaseType)
                    foreach (var field in t.GetFields(InstanceFields))
                        if (MayHoldReferences(field.FieldType)) fields.Add(field);
                return s_Fields[type] = fields.Count == 0 ? Array.Empty<FieldInfo>() : fields.ToArray();
            }

            /// <summary>The instance fields of a concrete runtime type and its bases whose static type
            /// can transitively reach a <see cref="Object"/>.</summary>
            static FieldInfo[] FieldsOfForUnityObject(Type type)
            {
                if (s_UnityObjectFields.TryGetValue(type, out var cached)) return cached;
                // Exact AnimationCurve instances only hold a private readonly List<Keyframe>
                // (never reassigned and never holding UnityEngine.Object); subclasses still walk
                // any additional fields they declare.
                if (type == typeof(AnimationCurve))
                    return s_UnityObjectFields[type] = Array.Empty<FieldInfo>();
                var fields = new List<FieldInfo>();
                for (var t = type; t != null; t = t.BaseType)
                {
                    if (t == typeof(AnimationCurve)) continue;
                    foreach (var field in t.GetFields(InstanceFields))
                        if (MayReachUnityObject(field.FieldType)) fields.Add(field);
                }
                return s_UnityObjectFields[type] = fields.Count == 0 ? Array.Empty<FieldInfo>() : fields.ToArray();
            }

            /// <summary>The instance fields of a concrete runtime type and its bases whose static type
            /// can transitively reach a <see cref="TextAsset"/>.</summary>
            static FieldInfo[] FieldsOfForTextAsset(Type type)
            {
                if (s_TextAssetFields.TryGetValue(type, out var cached)) return cached;
                if (type == typeof(AnimationCurve))
                    return s_TextAssetFields[type] = Array.Empty<FieldInfo>();
                var fields = new List<FieldInfo>();
                for (var t = type; t != null; t = t.BaseType)
                {
                    if (t == typeof(AnimationCurve)) continue;
                    foreach (var field in t.GetFields(InstanceFields))
                        if (MayReachTextAsset(field.FieldType)) fields.Add(field);
                }
                return s_TextAssetFields[type] = fields.Count == 0 ? Array.Empty<FieldInfo>() : fields.ToArray();
            }

            static bool MayHoldReferences(Type type, HashSet<Type> visiting = null)
            {
                // YNode and YDocument are sealed engine YAML AST types whose payloads are strictly
                // strings, byte[]/string[]/YNode[], and primitives; they never hold UnityEngine.Object
                // or game-domain references.
                if (type == null || type.IsPointer || type.IsFunctionPointer || type.IsByRef || type.IsByRefLike || type.IsPrimitive || type.IsEnum
                    || type == typeof(string) || type == typeof(System.Text.StringBuilder) || type == typeof(Pointer)
                    || type == typeof(YNode) || type == typeof(YDocument)
                    || typeof(MemberInfo).IsAssignableFrom(type)
                    || typeof(Assembly).IsAssignableFrom(type)
                    || typeof(Module).IsAssignableFrom(type))
                    return false;
                if (type.IsArray) return MayHoldReferences(type.GetElementType(), visiting);
                if (!type.IsValueType) return true;
                if (s_MayHoldReferences.TryGetValue(type, out var known)) return known;
                visiting ??= new HashSet<Type>();
                // Cycles through struct-array fields stay conservative.
                if (!visiting.Add(type)) return true;
                bool result = false;
                foreach (var field in type.GetFields(InstanceFields))
                    if (MayHoldReferences(field.FieldType, visiting)) { result = true; break; }
                visiting.Remove(type);
                return s_MayHoldReferences[type] = result;
            }

            /// <summary>Conservative static reachability check: whether a value assignable to
            /// <paramref name="type"/> can be or transitively hold a <see cref="Object"/>.
            /// Returns true for every interface, <see cref="object"/>, <see cref="Delegate"/>, and
            /// non-sealed reference type (since a subclass could add an <see cref="Object"/> field),
            /// and checks the closed field set for structs and sealed classes (returning true on a
            /// recursive type cycle to remain strictly conservative).</summary>
            internal static bool MayReachUnityObject(Type type, HashSet<Type> visiting = null)
            {
                if (!MayHoldReferences(type)) return false;
                if (typeof(Object).IsAssignableFrom(type)) return true;
                if (type.IsArray) return MayReachUnityObject(type.GetElementType(), visiting);
                if (!type.IsValueType && !type.IsSealed) return true;
                if (s_MayReachUnityObject.TryGetValue(type, out var known)) return known;
                visiting ??= new HashSet<Type>();
                // Cycles among sealed types or struct arrays stay conservative.
                if (!visiting.Add(type)) return true;
                bool result = false;
                for (var t = type; t != null && !result; t = t.BaseType)
                {
                    foreach (var field in t.GetFields(InstanceFields))
                    {
                        if (MayReachUnityObject(field.FieldType, visiting))
                        {
                            result = true;
                            break;
                        }
                    }
                }
                visiting.Remove(type);
                return s_MayReachUnityObject[type] = result;
            }

            /// <summary>Conservative static reachability check: whether a value assignable to
            /// <paramref name="type"/> can be or transitively hold a <see cref="TextAsset"/>.
            /// Returns true for every interface, <see cref="object"/>, <see cref="Delegate"/>, and
            /// non-sealed reference type (since a subclass could add a <see cref="TextAsset"/> field),
            /// and checks the closed field set for structs and sealed classes (returning true on a
            /// recursive type cycle to remain strictly conservative).</summary>
            static bool MayReachTextAsset(Type type, HashSet<Type> visiting = null)
            {
                if (!MayHoldReferences(type)) return false;
                if (typeof(TextAsset).IsAssignableFrom(type)) return true;
                if (type.IsArray) return MayReachTextAsset(type.GetElementType(), visiting);
                if (!type.IsValueType && !type.IsSealed) return true;
                if (s_MayReachTextAsset.TryGetValue(type, out var known)) return known;
                visiting ??= new HashSet<Type>();
                // Cycles among sealed types or struct arrays stay conservative.
                if (!visiting.Add(type)) return true;
                bool result = false;
                for (var t = type; t != null && !result; t = t.BaseType)
                {
                    foreach (var field in t.GetFields(InstanceFields))
                    {
                        if (MayReachTextAsset(field.FieldType, visiting))
                        {
                            result = true;
                            break;
                        }
                    }
                }
                visiting.Remove(type);
                return s_MayReachTextAsset[type] = result;
            }

            static FieldInfo[] TextAssetStaticsOf(Assembly assembly)
            {
                if (s_TextAssetStatics.TryGetValue(assembly, out var cached)) return cached;
                var all = UnityObjectStaticsOf(assembly);
                var filtered = new List<FieldInfo>(all.Length);
                for (int i = 0; i < all.Length; i++)
                    if (MayReachTextAsset(all[i].FieldType)) filtered.Add(all[i]);
                return s_TextAssetStatics[assembly] = filtered.Count == 0 ? Array.Empty<FieldInfo>() : filtered.ToArray();
            }

            static FieldInfo[] UnityObjectStaticsOf(Assembly assembly, int expectedEpoch = -1)
            {
                if (s_Statics.TryGetValue(assembly, out var cached)) return cached;
                if (expectedEpoch >= 0 && (Volatile.Read(ref s_CacheEpoch) != expectedEpoch || GameDomain.IsStaleCollectible(assembly)))
                    return Array.Empty<FieldInfo>();
                var fields = new List<FieldInfo>();
                var name = assembly.GetName().Name ?? "";
                bool framework = assembly.IsDynamic || name == "System" || name.StartsWith("System.", StringComparison.Ordinal)
                    || name.StartsWith("Microsoft.", StringComparison.Ordinal) || name.StartsWith("Mono.", StringComparison.Ordinal)
                    || name == "mscorlib" || name == "netstandard";
                if (!framework)
                {
                    Type[] types;
                    try { types = assembly.GetTypes(); }
                    catch (ReflectionTypeLoadException e) { types = e.Types; }
                    catch (Exception) { types = Array.Empty<Type>(); }
                    for (int ti = 0; ti < types.Length; ti++)
                    {
                        if (expectedEpoch >= 0 && Volatile.Read(ref s_CacheEpoch) != expectedEpoch)
                            return Array.Empty<FieldInfo>();
                        var type = types[ti];
                        if (type == null || type.IsEnum || type.ContainsGenericParameters) continue;
                        if (type.BaseType == typeof(MulticastDelegate)) continue;
                        if (type == typeof(AssetDatabaseRuntime) || type == typeof(ObjectRegistry)) continue;
                        var declared = type.GetFields(StaticFields);
                        if (declared.Length == 0) continue;
                        // Filter static fields before querying TypeInitializer so types without any
                        // candidate static fields do not allocate constructor reflection metadata.
                        int firstCandidate = -1;
                        for (int fi = 0; fi < declared.Length; fi++)
                        {
                            var field = declared[fi];
                            if (!field.IsLiteral && MayReachUnityObject(field.FieldType))
                            {
                                firstCandidate = fi;
                                break;
                            }
                        }
                        if (firstCandidate < 0) continue;
                        // Reading a static of a class with class initialization (field initializers
                        // or a static constructor) may run it, before the game first uses the class.
                        if (type.TypeInitializer != null) continue;
                        for (int fi = firstCandidate; fi < declared.Length; fi++)
                        {
                            var field = declared[fi];
                            if (!field.IsLiteral && MayReachUnityObject(field.FieldType)) fields.Add(field);
                        }
                    }
                }
                var result = fields.Count == 0 ? Array.Empty<FieldInfo>() : fields.ToArray();
                if (expectedEpoch >= 0)
                {
                    lock (s_StaticsClearLock)
                    {
                        if (Volatile.Read(ref s_CacheEpoch) != expectedEpoch || GameDomain.IsStaleCollectible(assembly))
                            return result;
                        s_Statics[assembly] = result;
                        return result;
                    }
                }
                return s_Statics[assembly] = result;
            }
        }
    }
}
