using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>Marker for an asset's shared backing state container so reload wrappers alias the
    /// same state and <see cref="AssetDatabaseRuntime.SwapContent"/> /
    /// <see cref="AssetDatabaseRuntime.RemapReferences"/> operate on its fields in place.</summary>
    internal interface ISharedAssetState { }

    /// <summary>The objects of one loaded file (scene, prefab or asset), by file id. References inside
    /// the file resolve here, others go to the asset database.</summary>
    internal sealed class LoadedFile : IReferenceResolver
    {
        internal string Path;
        internal string Guid;
        internal readonly Dictionary<long, Object> Objects = new Dictionary<long, Object>();
        /// <summary>Fallback lookup `(prefabInstanceFileId, sourceObjectFileId) -> Object` for
        /// flattened prefab objects whose assigned `doc.FileId` differs from
        /// `(source ^ prefab) &amp; long.MaxValue` (stripped scene documents or collision-remapped IDs),
        /// so `LightingDataAsset` bindings still resolve them.</summary>
        internal Dictionary<(long Prefab, long Source), Object> PrefabSourceObjects;
        /// <summary>File IDs and runtime types of individual ScriptableObjects unloaded from this
        /// shared file via Resources.UnloadAsset, reloaded on demand without disturbing live siblings.</summary>
        internal Dictionary<long, Type> UnloadedObjects;
        /// <summary>File IDs of domain-assembly sub-assets evicted across a domain reload while
        /// keeping this file's pure-engine main object and pure-engine siblings resident. Stores
        /// only numeric file IDs (never old-domain types or instances); reloaded lazily on demand
        /// if a caller later requests one of these sub-assets or loads all assets at path.</summary>
        internal HashSet<long> DomainEvictedSubAssets;
        /// <summary>File ID of <see cref="MainObject"/>, kept when a shared-file main ScriptableObject
        /// is unloaded individually so later loads restore <see cref="MainObject"/>.</summary>
        internal long MainFileId;
        /// <summary>Objects of the source file that are no part of what it imports to (a Visual
        /// Effect Graph's resource and models): references find them, asset listings do not.</summary>
        internal HashSet<Object> SourceObjects;
        /// <summary>A managed plug-in the game domain did not load: which scripts it has is not known.</summary>
        internal bool ScriptsUnknown;
        internal readonly List<GameObject> Roots = new List<GameObject>();
        // Scene hierarchy queries use the serialized root list; activation orders the scripts itself
        // (SceneLoader.ActivateRoots).
        internal IReadOnlyList<GameObject> SceneRoots;
        internal Object MainObject;
        /// <summary>A ScriptedImporter's objects: their file ids are derived (ScriptedImports.Import),
        /// no document of the file holds them; a reference no object answers to is empty.</summary>
        internal bool UnknownFileIds;
        /// <summary>True when only standalone sub-assets (<c>Mesh</c>, <c>Material</c>, or
        /// self-contained <c>AnimationClip</c>) of an imported model were loaded selectively;
        /// accessing the model's hierarchy (<c>GameObject</c>/components, <c>Avatar</c>,
        /// <c>LoadMain</c>, <c>LoadAll</c>) upgrades this file in place while preserving existing
        /// sub-asset identities.</summary>
        internal bool HasDeferredModelHierarchy;
        /// <summary>Lightweight root <c>GameObject</c> stub for a standalone-player <c>.prefab</c>
        /// whose full hierarchy is deferred until first instantiation or component/hierarchy
        /// inspection (<see cref="GameObject.EnsurePrefabHydrated"/>).</summary>
        internal GameObject DeferredPrefabRoot;
        /// <summary>What the import's postprocessors changed, for the native expansion (a model or
        /// prefab whose import they change: UnityEditor.HierarchyPostprocessing).</summary>
        internal string PostprocessAnswer;

        public Object Resolve(ObjectRef reference, Type expected)
        {
            if (reference.IsNull) return null;
            if (reference.IsLocal || string.Equals(reference.Guid, Guid, StringComparison.OrdinalIgnoreCase))
            {
                if (!Objects.TryGetValue(reference.FileId, out var local))
                {
                    if (DeferredPrefabRoot != null)
                    {
                        DeferredPrefabRoot.EnsurePrefabHydrated();
                        if (Objects.TryGetValue(reference.FileId, out local))
                        {
                            if (local is { m_Destroyed: true }) MissingScripts.Reached(local);
                            return local;
                        }
                    }
                    if (HasDeferredModelHierarchy)
                        return AssetDatabaseRuntime.ResolveDeferredModelObject(this, reference.FileId, expected);
                    if (UnloadedObjects != null && UnloadedObjects.ContainsKey(reference.FileId))
                        return AssetDatabaseRuntime.ReloadUnloadedObject(this, reference.FileId);
                    if (DomainEvictedSubAssets != null && DomainEvictedSubAssets.Contains(reference.FileId))
                    {
                        AssetDatabaseRuntime.ReloadDomainEvictedSubAssets(this);
                        if (Objects.TryGetValue(reference.FileId, out local))
                        {
                            if (local is { m_Destroyed: true }) MissingScripts.Reached(local);
                            return local;
                        }
                    }
                    if (Guid != null && Guid.StartsWith("bundle:", StringComparison.Ordinal))
                    {
                        local = BundleFiles.Load(Guid, reference.FileId);
                        if (local != null) Objects[reference.FileId] = local;
                        return local;
                    }
                    return null;
                }
                // Reached through its own file's reference, a missing script's object counts as
                // loaded: a later load by itself does not say so (tests/projects/missingscripts
                // 08.linked). Such objects are placeholders that compare equal to null.
                if (local is { m_Destroyed: true }) MissingScripts.Reached(local);
                return local;
            }
            return AssetDatabaseRuntime.Load(reference.Guid, reference.FileId, expected);
        }
    }

    /// <summary>Engine classes by Unity class id, for the objects serialized data names.</summary>
    internal static partial class EngineTypes
    {
        static readonly Dictionary<int, Type> s_ByClassId = new Dictionary<int, Type>();
        static readonly HashSet<int> s_Warned = new HashSet<int>();

        internal const int GameObjectId = 1;
        internal const int TransformId = 4;
        internal const int RectTransformId = 224;
        internal const int MonoBehaviourId = 114;
        internal const int PrefabInstanceId = 1001;

        internal static void Register(int classId, Type type) => s_ByClassId[classId] = type;

        internal static void RegisterClassIdOf(Type type, int classId) => s_ClassIdOf[type] = classId;

        static void RegisterPair(int classId, Type type)
        {
            s_ByClassId[classId] = type;
            s_ClassIdOf.TryAdd(type, classId);
        }

        static partial void RegisterCoreAssemblyTypes(ref bool handled);

        internal static void RegisterAssembly(System.Reflection.Assembly assembly)
        {
            if (assembly == null) return;
            foreach (var type in assembly.GetTypes())
            {
                foreach (ClassIdAttribute attribute in type.GetCustomAttributes(typeof(ClassIdAttribute), false))
                {
                    s_ByClassId[attribute.Id] = type;
                    s_ClassIdOf.TryAdd(type, attribute.Id);
                }
            }
        }

        /// <summary>The class ids that have an engine class.</summary>
        internal static IEnumerable<int> RegisteredIds => s_ByClassId.Keys;

        /// <param name="warn">Warn once per class when it has no engine class (the loader warns
        /// through <see cref="ClassCoverage.Note"/> instead, naming the file).</param>
        internal static Type ForClassId(int classId, string typeName, bool warn = true)
        {
            if (s_ByClassId.TryGetValue(classId, out var type)) return type;
            if (!warn) return null;
            lock (s_Warned)
            {
                if (s_Warned.Add(classId))
                    Debug.LogWarning($"Unbound: {typeName} (class {classId}) is not supported yet; such objects are skipped.");
            }
            return null;
        }

        /// <summary>The Editor's MonoScript class: its engine class here derives from TextAsset
        /// without one of its own (MonoScript documents are not read as objects).</summary>
        internal const int MonoScriptId = 115;

        /// <summary>The engine class a managed type stands for, which an object's class must equal
        /// for a lookup by type and class (Resources.GetBuiltinResource): the type's own class id,
        /// MonoBehaviour (114) for MonoBehaviour and ScriptableObject and their script classes,
        /// MonoScript (115); -1 for a type without one (Object, abstract bases without a class).</summary>
        internal static int EngineClassIdOf(Type type)
        {
            if (typeof(MonoBehaviour).IsAssignableFrom(type) || typeof(ScriptableObject).IsAssignableFrom(type)) return MonoBehaviourId;
            return s_ClassIdOf.TryGetValue(type, out var id) ? id : -1;
        }

        /// <summary>Engine type → its class id (the first of several, as SpriteAtlas's).</summary>
        static readonly Dictionary<Type, int> s_ClassIdOf = new Dictionary<Type, int>();

        static EngineTypes()
        {
            Register(TransformId, typeof(Transform));
            Register(RectTransformId, typeof(RectTransform));
            s_ClassIdOf[typeof(GameObject)] = GameObjectId;
            s_ClassIdOf[typeof(Transform)] = TransformId;
            s_ClassIdOf[typeof(RectTransform)] = RectTransformId;
            bool handled = false;
            RegisterCoreAssemblyTypes(ref handled);
            if (!handled)
                RegisterAssembly(typeof(Object).Assembly);
        }
    }

    /// <summary>Marks an engine class with the Unity class id its serialized documents carry.</summary>
    [AttributeUsage(AttributeTargets.Class, AllowMultiple = true, Inherited = false)]
    internal sealed class ClassIdAttribute : Attribute
    {
        internal readonly int Id;
        internal ClassIdAttribute(int id) { Id = id; }
    }

    /// <summary>Objects that are not components and read their own serialized data.</summary>
    internal interface ISerializedAsset
    {
        void ReadSerialized(YNode body, IReferenceResolver resolver);
    }

    /// <summary>
    /// Objects whose script cannot be found. The Unity 6000.0.71f1 Editor (tests/projects/
    /// missingscripts) says "The referenced script (Unknown) on this Behaviour is missing!" for
    /// each such component of a prefab it loads, and for an asset object of such a script the first
    /// time it is loaded by itself (AssetDatabase.LoadAssetAtPath, LoadAllAssetsAtPath,
    /// Resources.Load): that load gives null in its place. Reached only through a reference, or in
    /// a scene Play mode loads, it says nothing.
    /// </summary>
    internal static class MissingScripts
    {
        internal const string UnknownMessage = "The referenced script (Unknown) on this Behaviour is missing!";
        /// <summary>What a load says for an asset object whose script reference is empty.</summary>
        internal const string EmptyMessage = "The referenced script on this Behaviour (Game Object '<null>') is missing!";
        static readonly HashSet<string> s_Reported = new HashSet<string>();

        sealed class Pending
        {
            internal bool Said;
            internal string Message;
        }

        /// <summary>Asset objects of a missing script, what a load says for each, and whether one did yet.</summary>
        static readonly System.Runtime.CompilerServices.ConditionalWeakTable<Object, Pending> s_Objects =
            new System.Runtime.CompilerServices.ConditionalWeakTable<Object, Pending>();

        internal static void WarnUnknown() => Debug.LogWarning(UnknownMessage);

        /// <summary>Whether a script's GUID names no asset of the project (nor a built-in one): the
        /// case the Editor's messages are measured for. Unknown when the native side is not up.</summary>
        internal static bool NamesNoAsset(string guid)
        {
            if (string.IsNullOrEmpty(guid) || !Native.IsReady) return false;
            // Unity's built-in resources (0000000000000000?000000000000000): the script exists.
            if (guid.StartsWith("0000000000000000", StringComparison.Ordinal)) return false;
            return !AssetDatabaseRuntime.TryInfo(guid, out var info) || string.IsNullOrEmpty(info?.Path);
        }

        internal static void Mark(Object placeholder, string message = UnknownMessage) =>
            s_Objects.AddOrUpdate(placeholder, new Pending { Message = message });

        internal static bool IsMissing(Object o) => (object)o != null && s_Objects.TryGetValue(o, out _);

        /// <summary>Reached through a reference of its own file: said as loaded, silently.</summary>
        internal static void Reached(Object o)
        {
            if ((object)o != null && s_Objects.TryGetValue(o, out var pending)) pending.Said = true;
        }

        /// <summary>An object a load hands out by itself: an asset object of a missing script is
        /// said once and given as null.</summary>
        internal static Object Loaded(Object o)
        {
            if ((object)o == null || !s_Objects.TryGetValue(o, out var pending)) return o;
            if (!pending.Said)
            {
                pending.Said = true;
                Debug.LogWarning(pending.Message);
            }
            return null;
        }

        /// <summary>The Editor's own classes Unbound does not load: named once. False for any
        /// other script.</summary>
        internal static bool ReportEditorOnly(ObjectRef script, YDocument doc)
        {
            var editorClass = EngineScripts.EditorOnlyClass(script.Guid, script.FileId);
            if (editorClass == null) return false;
            lock (s_Reported)
            {
                if (!s_Reported.Add($"{script.Guid}:{script.FileId}")) return true;
            }
            Debug.LogWarning($"Unbound does not load the Editor's {editorClass} ({doc.TypeName} {doc.FileId}{AssetDatabaseRuntime.DescribeGuid(script.Guid)}): " +
                             "its data is not read.");
            return true;
        }

        /// <summary>Loads whose message is unmeasured: the script named once.</summary>
        internal static void Report(ObjectRef script, YDocument doc)
        {
            var key = $"{script.Guid}:{script.FileId}";
            lock (s_Reported)
            {
                if (!s_Reported.Add(key)) return;
            }
            Debug.LogWarning($"The referenced script (guid {script.Guid}, fileID {script.FileId}) on this Behaviour is missing! " +
                             $"({doc.TypeName} {doc.FileId}{AssetDatabaseRuntime.DescribeGuid(script.Guid)})");
        }
    }
}
