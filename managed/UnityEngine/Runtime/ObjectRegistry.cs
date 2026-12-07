using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>
    /// Every live engine object by instance id. Loaded assets get positive IDs; the measured scene
    /// loader uses that same allocation for file objects. Newly created objects get negative IDs.
    /// ID allocation does not decide whether an object is a persistent asset.
    /// </summary>
    internal static class ObjectRegistry
    {
        static readonly Dictionary<int, WeakReference<Object>> s_Objects = new Dictionary<int, WeakReference<Object>>();
        static int s_NextRuntimeId = -2;
        static int s_NextAssetId = 2;
        static long s_GameObjectCreationOrder;
        [ThreadStatic] static bool t_RegisterAsAsset;

        internal static int Register(Object obj)
        {
            int id;
            lock (s_Objects)
            {
                if (obj is GameObject go) go.m_CreationOrder = ++s_GameObjectCreationOrder;
                if (t_RegisterAsAsset)
                {
                    id = s_NextAssetId;
                    s_NextAssetId += 2;
                }
                else
                {
                    id = s_NextRuntimeId;
                    s_NextRuntimeId -= 2;
                }
                s_Objects[id] = new WeakReference<Object>(obj);
            }
            return id;
        }

        internal static int ReserveAssetId()
        {
            lock (s_Objects)
            {
                int id = s_NextAssetId;
                s_NextAssetId += 2;
                return id;
            }
        }

        /// <summary>Constructing loaded file objects with positive IDs; asset persistence is separate.</summary>
        internal static AssetIdScope AsAssets() => new AssetIdScope(true);

        /// <summary>Constructing objects with negative (runtime) IDs inside an <see cref="AsAssets"/> scope.</summary>
        internal static AssetIdScope AsRuntime() => new AssetIdScope(false);

        internal readonly struct AssetIdScope : IDisposable
        {
            readonly bool active;
            readonly bool previous;
            internal AssetIdScope(bool value)
            {
                active = true;
                previous = t_RegisterAsAsset;
                t_RegisterAsAsset = value;
            }
            public void Dispose()
            {
                if (active) t_RegisterAsAsset = previous;
            }
        }

        static readonly Dictionary<(string Guid, long FileId, int Type), int> s_MissingByRef = new Dictionary<(string, long, int), int>();
        static readonly Dictionary<int, ObjectRef> s_MissingRefs = new Dictionary<int, ObjectRef>();

        /// <summary>An asset id no object will ever have, the same for every reference to one
        /// missing target (a LazyLoadReference to a deleted asset is set but broken), retaining
        /// the serialized <see cref="ObjectRef"/> so saving preserves external broken references
        /// (matches the Unity 6000.0.71f1 Editor, tests/projects/lazyinstance yamlSave.*).</summary>
        internal static int MissingId(ObjectRef reference)
        {
            var key = (reference.Guid ?? "", reference.FileId, reference.Type);
            lock (s_Objects)
            {
                if (s_MissingByRef.TryGetValue(key, out var id)) return id;
                id = s_NextAssetId;
                s_NextAssetId += 2;
                s_MissingByRef[key] = id;
                s_MissingRefs[id] = reference;
                return id;
            }
        }

        internal static bool TryGetMissingReference(int id, out ObjectRef reference)
        {
            lock (s_Objects) return s_MissingRefs.TryGetValue(id, out reference);
        }

        internal static void ReplaceWrapper(Object obj)
        {
            lock (s_Objects) s_Objects[obj.m_InstanceID] = new WeakReference<Object>(obj);
        }

        internal static void ReassignId(Object obj, int id)
        {
            int oldId = obj.m_InstanceID;
            if (oldId == id) return;
            lock (s_Objects)
            {
                s_Objects.Remove(oldId);
                obj.m_InstanceID = id;
                s_Objects[id] = new WeakReference<Object>(obj);
            }
            if (obj is Transform tr) tr.SyncInstanceIdToNative(id);
            ObjectDispatch.IdReassigned(obj, oldId, id);
        }

        internal static void Unregister(Object obj)
        {
            Gizmos.Untrack(obj);
            lock (s_Objects) s_Objects.Remove(obj.m_InstanceID);
        }

        internal static void UnregisterDomainObjects(System.Runtime.Loader.AssemblyLoadContext oldContext)
        {
            if (oldContext == null) return;
            var toRemove = new List<(int Id, Object Obj)>();
            lock (s_Objects)
            {
                foreach (var pair in s_Objects)
                    if (pair.Value.TryGetTarget(out var obj) && GameDomain.BelongsTo(obj.GetType(), oldContext))
                        toRemove.Add((pair.Key, obj));
                foreach (var (id, _) in toRemove) s_Objects.Remove(id);
            }
            foreach (var (_, obj) in toRemove)
            {
                UnityEditor.EditorUtility.ClearDirty(obj);
                Gizmos.Untrack(obj);
            }
        }

        internal static Object FindById(int id)
        {
            lock (s_Objects)
                return s_Objects.TryGetValue(id, out var weak) && weak.TryGetTarget(out var obj) && !obj.m_Destroyed ? obj : null;
        }

        /// <summary>The objects as the array Unity's native side makes for a query by type: its
        /// elements are of that type (`(Camera[])FindObjectsOfType(typeof(Camera))` works), even
        /// when empty.</summary>
        internal static Object[] TypedArray(Type type, List<Object> objects)
        {
            if (!typeof(Object).IsAssignableFrom(type)) return objects.ToArray();
            var array = (Object[])Array.CreateInstance(type, objects.Count);
            objects.CopyTo(array);
            return array;
        }

        /// <summary>Every live object of a type, assets included (Resources.FindObjectsOfTypeAll).</summary>
        internal static List<Object> All(Type type)
        {
            var result = new List<Object>();
            lock (s_Objects)
            {
                foreach (var weak in s_Objects.Values)
                    if (weak.TryGetTarget(out var obj) && !obj.m_Destroyed && type.IsInstanceOfType(obj))
                        result.Add(obj);
            }
            result.Sort((a, b) => a.m_InstanceID.CompareTo(b.m_InstanceID));
            return result;
        }

        /// <summary>Objects of loaded scenes (and runtime objects that are not assets), without the
        /// ones marked DontSave (as Unity's FindObjectsByType documents).</summary>
        internal static List<Object> FindSceneObjects(Type type, bool includeInactive, bool sorted)
        {
            var result = new List<Object>();
            if (typeof(Component).IsAssignableFrom(type) || type.IsInterface)
            {
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    foreach (var c in go.m_Components)
                    {
                        if (!c.m_Destroyed && type.IsInstanceOfType(c))
                            result.Add(c);
                    }
                }
            }
            else if (type == typeof(GameObject) || type == typeof(Object))
            {
                foreach (var go in SceneRegistry.AllGameObjects(includeInactive))
                {
                    if ((go.HideFlagsNoThrow & HideFlags.DontSave) == HideFlags.DontSave) continue;
                    result.Add(go);
                    if (type == typeof(Object))
                        foreach (var c in go.m_Components)
                            if (!c.m_Destroyed) result.Add(c);
                }
            }
            else
            {
                // ScriptableObjects and other non-scene objects that are loaded.
                foreach (var obj in All(type))
                    if (!(obj is GameObject) && !(obj is Component) && !(Compat.UnloadAssetKindsMeasured && obj.IsAssetUnloaded))
                        result.Add(obj);
            }
            if (sorted) result.Sort((a, b) => a.m_InstanceID.CompareTo(b.m_InstanceID));
            return result;
        }

        internal static Object FindFirstSceneObject(Type type, bool includeInactive)
        {
            var all = FindSceneObjects(type, includeInactive, sorted: false);
            return all.Count > 0 ? all[0] : null;
        }

        /// <summary>Drops entries of collected objects; called on scene unloads.</summary>
        internal static void Compact()
        {
            lock (s_Objects)
            {
                var dead = new List<int>();
                foreach (var pair in s_Objects)
                    if (!pair.Value.TryGetTarget(out _)) dead.Add(pair.Key);
                foreach (var id in dead) s_Objects.Remove(id);
            }
        }
    }
}
