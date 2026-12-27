using System;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using System.Threading;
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
            static readonly Dictionary<Type, FieldInfo[]> s_Fields = new Dictionary<Type, FieldInfo[]>();
            static readonly Dictionary<Type, FieldInfo[]> s_TextAssetFields = new Dictionary<Type, FieldInfo[]>();
            static readonly Dictionary<Type, bool> s_MayHoldReferences = new Dictionary<Type, bool>();
            static readonly Dictionary<Type, bool> s_MayReachTextAsset = new Dictionary<Type, bool>();
            static readonly Dictionary<Assembly, FieldInfo[]> s_Statics = new Dictionary<Assembly, FieldInfo[]>();
            static readonly Dictionary<Assembly, FieldInfo[]> s_TextAssetStatics = new Dictionary<Assembly, FieldInfo[]>();
            static FieldInfo[] s_EngineRootFields;

            // Ephemeron tables for compiled zero-boxing graph walkers so collectible ALCs unload cleanly.
            static readonly ConditionalWeakTable<Type, Func<object, WalkContext, bool>> s_Walkers =
                new ConditionalWeakTable<Type, Func<object, WalkContext, bool>>();
            static readonly ConditionalWeakTable<Type, Func<object, WalkContext, bool>> s_TextAssetWalkers =
                new ConditionalWeakTable<Type, Func<object, WalkContext, bool>>();
            static readonly Func<object, WalkContext, bool> s_NoOp = static (_, _) => false;
            static readonly MethodInfo s_VisitMethod = typeof(WalkContext).GetMethod(nameof(WalkContext.Visit), BindingFlags.Instance | BindingFlags.NonPublic);
            static Stack<object> s_PendingPool;

            enum WalkMode : byte
            {
                All,
                TextAssets,
                RefTargets,
                DomainContext,
            }

            sealed class WalkContext
            {
                internal WalkMode Mode;
                internal HashSet<object> Seen;
                internal Stack<object> Pending;
                internal HashSet<Object> Targets;
                internal int Remaining;
                internal System.Runtime.Loader.AssemblyLoadContext OldContext;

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
                            if (valueType.IsArray)
                            {
                                if (!MayHoldReferences(valueType.GetElementType()))
                                    return false;
                                if (Seen.Add(value)) Pending.Push(value);
                                return false;
                            }
                            if (valueType.IsValueType && !MayHoldReferences(valueType))
                                return false;
                            if (Seen.Add(value) && !ReferenceEquals(WalkerFor(valueType, pruneForTextAssets: false), s_NoOp))
                                Pending.Push(value);
                            return false;
                        }
                        case WalkMode.TextAssets:
                        {
                            if (value is MemberInfo || value is Assembly || value is Module)
                                return false;
                            var valueType = value.GetType();
                            if (valueType.IsArray)
                            {
                                if (!MayReachTextAsset(valueType.GetElementType()))
                                    return false;
                            }
                            else
                            {
                                if (value is Object obj && Targets.Contains(obj))
                                {
                                    if (Seen.Add(obj) && --Remaining == 0) return true;
                                    return false;
                                }
                                if (ReferenceEquals(WalkerFor(valueType, pruneForTextAssets: true), s_NoOp))
                                    return false;
                            }
                            if (Seen.Add(value)) Pending.Push(value);
                            return false;
                        }
                        case WalkMode.RefTargets:
                        {
                            if (value is MemberInfo || value is Assembly || value is Module)
                                return false;
                            if (value is Object refObj)
                            {
                                if (Targets.Contains(refObj)) return true;
                                if (!refObj.IsPersistentAsset && Seen.Add(refObj)
                                    && !ReferenceEquals(WalkerFor(refObj.GetType(), pruneForTextAssets: false), s_NoOp))
                                    Pending.Push(refObj);
                                return false;
                            }
                            var valueType = value.GetType();
                            if (valueType.IsArray)
                            {
                                if (!MayHoldReferences(valueType.GetElementType()))
                                    return false;
                                if (Seen.Add(value)) Pending.Push(value);
                                return false;
                            }
                            if (valueType.IsValueType && !MayHoldReferences(valueType))
                                return false;
                            if (Seen.Add(value) && !ReferenceEquals(WalkerFor(valueType, pruneForTextAssets: false), s_NoOp))
                                Pending.Push(value);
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
                                if (!refObj.IsPersistentAsset && Seen.Add(refObj)
                                    && !ReferenceEquals(WalkerFor(valueType, pruneForTextAssets: false), s_NoOp))
                                    Pending.Push(refObj);
                                return false;
                            }
                            if (valueType.IsArray)
                            {
                                if (!MayHoldReferences(valueType.GetElementType()))
                                    return false;
                                if (Seen.Add(value)) Pending.Push(value);
                                return false;
                            }
                            if (valueType.IsValueType && !MayHoldReferences(valueType))
                                return false;
                            if (Seen.Add(value) && !ReferenceEquals(WalkerFor(valueType, pruneForTextAssets: false), s_NoOp))
                                Pending.Push(value);
                            return false;
                        }
                    }
                }
            }

            static Stack<object> RentPending() =>
                Interlocked.Exchange(ref s_PendingPool, null) ?? new Stack<object>(128);

            static void ReturnPending(Stack<object> pending, int seenCount)
            {
                pending.Clear();
                if (seenCount <= 8192)
                    Interlocked.Exchange(ref s_PendingPool, pending);
            }

            internal static void ClearCaches()
            {
                s_Fields.Clear();
                s_TextAssetFields.Clear();
                s_MayHoldReferences.Clear();
                s_MayReachTextAsset.Clear();
                s_Statics.Clear();
                s_TextAssetStatics.Clear();
                s_EngineRootFields = null;
                s_Walkers.Clear();
                s_TextAssetWalkers.Clear();
                Interlocked.Exchange(ref s_PendingPool, null);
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

            static FieldInfo[] EngineRootFields()
            {
                if (s_EngineRootFields != null) return s_EngineRootFields;
                var fields = new List<FieldInfo>();
                foreach (var type in EngineRoots)
                    foreach (var field in type.GetFields(StaticFields))
                        if (!field.IsLiteral && MayHoldReferences(field.FieldType)) fields.Add(field);
                return s_EngineRootFields = fields.ToArray();
            }

            internal static int s_WalkCount;

            internal static HashSet<object> Walk()
            {
                Interlocked.Increment(ref s_WalkCount);
                return WalkCore(null);
            }

            internal static HashSet<object> WalkTargets(HashSet<Object> targets) => WalkCore(targets);

            static bool DrainPending(WalkContext ctx, bool pruneForTextAssets)
            {
                var pending = ctx.Pending;
                while (pending.Count > 0)
                {
                    var value = pending.Pop();
                    if (value is object[] objArray)
                    {
                        for (int i = 0; i < objArray.Length; i++)
                        {
                            var elem = objArray[i];
                            if (elem != null && ctx.Visit(elem)) return true;
                        }
                        continue;
                    }
                    var walker = WalkerFor(value.GetType(), pruneForTextAssets);
                    if (walker(value, ctx)) return true;
                }
                return false;
            }

            static HashSet<object> WalkCore(HashSet<Object> targets)
            {
                bool pruneForTextAssets = targets != null;
                var allObjects = ObjectRegistry.All(typeof(Object));
                int initialCapacity = pruneForTextAssets ? 32 : Math.Max(256, allObjects.Count * 2);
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
                    foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
                    {
                        if (GameDomain.IsStaleCollectible(assembly)) continue;
                        var statics = pruneForTextAssets ? TextAssetStaticsOf(assembly) : StaticsOf(assembly);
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
                    DrainPending(ctx, pruneForTextAssets);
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
                        if (obj is not null && seen.Add(obj)) pending.Push(obj);
                    }
                    var ctx = new WalkContext
                    {
                        Mode = WalkMode.RefTargets,
                        Seen = seen,
                        Pending = pending,
                        Targets = targets,
                    };
                    return DrainPending(ctx, pruneForTextAssets: false);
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
                        if (GameDomain.BelongsTo(obj.GetType(), oldContext)) return true;
                        if (seen.Add(obj)) pending.Push(obj);
                    }
                    var ctx = new WalkContext
                    {
                        Mode = WalkMode.DomainContext,
                        Seen = seen,
                        Pending = pending,
                        OldContext = oldContext,
                    };
                    return DrainPending(ctx, pruneForTextAssets: false);
                }
                finally
                {
                    ReturnPending(pending, seen.Count);
                }
            }

            static Func<object, WalkContext, bool> WalkerFor(Type type, bool pruneForTextAssets)
            {
                var table = pruneForTextAssets ? s_TextAssetWalkers : s_Walkers;
                if (table.TryGetValue(type, out var cached)) return cached;
                var built = BuildWalker(type, pruneForTextAssets);
                table.AddOrUpdate(type, built);
                return built;
            }

            static Func<object, WalkContext, bool> BuildWalker(Type type, bool pruneForTextAssets)
            {
                if (type.IsArray)
                {
                    var elemType = type.GetElementType();
                    bool keep = pruneForTextAssets ? MayReachTextAsset(elemType) : MayHoldReferences(elemType);
                    if (!keep) return s_NoOp;
                    if (RuntimeFeature.IsDynamicCodeSupported && type.IsSZArray && elemType != null && elemType.IsValueType && !elemType.IsByRefLike)
                    {
                        var elemFields = pruneForTextAssets ? FieldsOfForTextAsset(elemType) : FieldsOf(elemType);
                        if (elemFields.Length == 0) return s_NoOp;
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
                                pruneForTextAssets,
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

                            return (Func<object, WalkContext, bool>)dm.CreateDelegate(typeof(Func<object, WalkContext, bool>));
                        }
                        catch { }
                    }
                    return static (obj, ctx) =>
                    {
                        foreach (var item in (Array)obj)
                            if (item != null && ctx.Visit(item)) return true;
                        return false;
                    };
                }

                var fields = pruneForTextAssets ? FieldsOfForTextAsset(type) : FieldsOf(type);
                if (fields.Length == 0) return s_NoOp;

                if (RuntimeFeature.IsDynamicCodeSupported && !type.IsByRefLike)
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
                        EmitWalkFields(il, type, loadTarget, pruneForTextAssets, inlineDepth: 0, tmpObj, exitTrue);
                        il.Emit(OpCodes.Ldc_I4_0);
                        il.Emit(OpCodes.Ret);
                        il.MarkLabel(exitTrue);
                        il.Emit(OpCodes.Ldc_I4_1);
                        il.Emit(OpCodes.Ret);
                        return (Func<object, WalkContext, bool>)dm.CreateDelegate(typeof(Func<object, WalkContext, bool>));
                    }
                    catch { }
                }

                return (obj, ctx) =>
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
            }

            static void EmitWalkFields(
                ILGenerator il,
                Type type,
                Action<ILGenerator> loadOwner,
                bool pruneForTextAssets,
                int inlineDepth,
                LocalBuilder tmpObj,
                Label exitTrue)
            {
                var fields = pruneForTextAssets ? FieldsOfForTextAsset(type) : FieldsOf(type);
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
                                pruneForTextAssets,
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

            /// <summary>The instance fields of a type and its bases that may hold references.</summary>
            static FieldInfo[] FieldsOf(Type type)
            {
                if (s_Fields.TryGetValue(type, out var cached)) return cached;
                var fields = new List<FieldInfo>();
                for (var t = type; t != null; t = t.BaseType)
                    foreach (var field in t.GetFields(InstanceFields))
                        if (MayHoldReferences(field.FieldType)) fields.Add(field);
                return s_Fields[type] = fields.ToArray();
            }

            /// <summary>The instance fields of a concrete runtime type and its bases whose static type
            /// can transitively reach a <see cref="TextAsset"/>.</summary>
            static FieldInfo[] FieldsOfForTextAsset(Type type)
            {
                if (s_TextAssetFields.TryGetValue(type, out var cached)) return cached;
                var fields = new List<FieldInfo>();
                for (var t = type; t != null; t = t.BaseType)
                    foreach (var field in t.GetFields(InstanceFields))
                        if (MayReachTextAsset(field.FieldType)) fields.Add(field);
                return s_TextAssetFields[type] = fields.ToArray();
            }

            static bool MayHoldReferences(Type type)
            {
                if (type == null || type.IsPointer || type.IsFunctionPointer || type.IsByRef || type.IsByRefLike || type.IsPrimitive || type.IsEnum
                    || type == typeof(string) || type == typeof(System.Text.StringBuilder) || type == typeof(Pointer)
                    || typeof(MemberInfo).IsAssignableFrom(type)
                    || typeof(Assembly).IsAssignableFrom(type)
                    || typeof(Module).IsAssignableFrom(type))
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

            static FieldInfo[] TextAssetStaticsOf(Assembly assembly)
            {
                if (s_TextAssetStatics.TryGetValue(assembly, out var cached)) return cached;
                var all = StaticsOf(assembly);
                var filtered = new List<FieldInfo>(all.Length);
                for (int i = 0; i < all.Length; i++)
                    if (MayReachTextAsset(all[i].FieldType)) filtered.Add(all[i]);
                return s_TextAssetStatics[assembly] = filtered.ToArray();
            }

            static FieldInfo[] StaticsOf(Assembly assembly)
            {
                if (s_Statics.TryGetValue(assembly, out var cached)) return cached;
                var fields = new List<FieldInfo>();
                var name = assembly.GetName().Name ?? "";
                bool framework = assembly.IsDynamic || name == "System" || name.StartsWith("System.", StringComparison.Ordinal)
                    || name.StartsWith("Microsoft.", StringComparison.Ordinal) || name == "mscorlib" || name == "netstandard";
                if (!framework)
                {
                    Type[] types;
                    try { types = assembly.GetTypes(); }
                    catch (ReflectionTypeLoadException e) { types = e.Types; }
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
