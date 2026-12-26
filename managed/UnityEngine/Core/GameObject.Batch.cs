using System;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine.SceneManagement;

namespace UnityEngine
{
    /// <summary>The batch calls by instance id (tests/projects/coreapis).</summary>
    [global::UnityEngine.@ExcludeFromPresetAttribute] public sealed partial class GameObject
    {
        public static void SetGameObjectsActive(NativeArray<int> instanceIDs, bool active)
        {
            if (!instanceIDs.IsCreated)
                throw new ArgumentException("NativeArray is uninitialized", nameof(instanceIDs));
            if (instanceIDs.Length == 0) return;
            SetGameObjectsActive(instanceIDs.AsReadOnlySpan(), active);
        }

        /// <summary>SetActive on each object in order, its messages before the next one's. Ids of
        /// no live GameObject (0, unknown, destroyed, a component's) are skipped without an error.
        /// Empty inputs return without a main-thread check; non-empty inputs enforce the main thread
        /// on Unity 6000.0 (tests/projects/batchgoops).</summary>
        public static void SetGameObjectsActive(ReadOnlySpan<int> instanceIDs, bool active)
        {
            if (instanceIDs.Length == 0) return;
            if (Compat.ActivationOrderMeasured) MainThreadCheck.Check("SetGameObjectsActive");
            for (int i = 0; i < instanceIDs.Length; i++)
                if (ObjectRegistry.FindById(instanceIDs[i]) is GameObject go)
                    go.SetActive(active);
        }

        /// <summary>Copies of a GameObject named <c>&lt;name&gt;(Clone)</c>, at the root of the
        /// destination scene (else the active one) with the original's local pose. Each copy wakes
        /// (Awake, OnEnable through its hierarchy) before its ids are written and before the next
        /// copy is made. A source id of no live GameObject makes nothing and writes 0 ids, without
        /// an error. On Unity 6000.0 (tests/projects/batchgoops), an explicit loaded destination
        /// scene is resolved once while a default or unloaded scene resolves the current creation
        /// scene per copy, and non-zero counts enforce the main thread.</summary>
        public static void InstantiateGameObjects(int sourceInstanceID, int count, NativeArray<int> newInstanceIDs, NativeArray<int> newTransformInstanceIDs, Scene destinationScene = default)
        {
            if (!newInstanceIDs.IsCreated)
                throw new ArgumentException("NativeArray is uninitialized", nameof(newInstanceIDs));
            if (!newTransformInstanceIDs.IsCreated)
                throw new ArgumentException("NativeArray is uninitialized", nameof(newTransformInstanceIDs));
            if (count == 0) return;
            if (count != newInstanceIDs.Length || count != newTransformInstanceIDs.Length)
                throw new ArgumentException("Size mismatch! Both arrays must already be the size of count.");
            if (Compat.ActivationOrderMeasured) MainThreadCheck.Check("InstantiateGameObjects");

            var source = ObjectRegistry.FindById(sourceInstanceID) as GameObject;
            if (source == null)
            {
                for (int i = 0; i < count; i++)
                {
                    newInstanceIDs[i] = 0;
                    newTransformInstanceIDs[i] = 0;
                }
                return;
            }

            bool hasFixedScene;
            SceneHandle fixedScene;
            if (Compat.ActivationOrderMeasured)
            {
                if (destinationScene.Data is SceneData explicitData && explicitData.IsLoaded)
                {
                    hasFixedScene = true;
                    fixedScene = explicitData.Handle;
                }
                else
                {
                    hasFixedScene = false;
                    fixedScene = default;
                }
            }
            else
            {
                hasFixedScene = true;
                fixedScene = Instantiation.TargetScene(null, destinationScene);
            }

            for (int i = 0; i < count; i++)
            {
                if (source.m_Destroyed)
                {
                    newInstanceIDs[i] = 0;
                    newTransformInstanceIDs[i] = 0;
                    continue;
                }
                var scene = hasFixedScene ? fixedScene : SceneRegistry.DefaultCreationScene().Handle;
                var clone = Instantiation.Prepare(source, source, scene, "(Clone)", initNativeHierarchy: true, pooled: true, captureSourceWorldPose: false);
                try
                {
                    Instantiation.Place(clone, null, scene, false, false, null, null);
                    Instantiation.Activate(clone);
                    newInstanceIDs[i] = clone.RootGo.GetInstanceID();
                    newTransformInstanceIDs[i] = clone.Root.GetInstanceID();
                }
                finally
                {
                    clone.ReleasePooled();
                }
            }
        }
    }
}
