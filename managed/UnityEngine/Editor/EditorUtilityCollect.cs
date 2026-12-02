using System;
using System.Collections;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Video;
using Object = UnityEngine.Object;

namespace UnityEditor
{
    public partial class EditorUtility
    {
        const int MaxCollectNesting = 10;

        /// <summary>
        /// Collects every object referenced in the hierarchy of <paramref name="roots"/>: for each
        /// <see cref="GameObject"/> or <see cref="Component"/> root, collects its <see cref="GameObject"/>,
        /// all attached components, and all descendant <see cref="GameObject"/>s (including inactive
        /// children) and their components; non-hierarchy objects are returned directly. Null and
        /// destroyed entries are skipped and results are deduplicated (matches Unity 6000.0.71f1,
        /// <c>tests/projects/collecthierarchydeps</c> <c>hierarchy.*</c>).
        /// </summary>
        [Unbound.ImplementedIn(Compat.CollectHierarchyDepsFamily)]
        public static Object[] CollectDeepHierarchy(Object[] roots)
        {
            if (!Compat.CollectHierarchyDepsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.CollectDeepHierarchy");
                return Array.Empty<Object>();
            }
            if (roots == null || roots.Length == 0) return Array.Empty<Object>();
            var seen = new HashSet<Object>(ReferenceEqualityComparer.Instance);
            var result = new List<Object>();
            CollectDeepHierarchyCore(roots, seen, result);
            return result.ToArray();
        }

        /// <summary>
        /// Collects the hierarchy of <paramref name="roots"/> plus all transitive persistent asset
        /// dependencies referenced by those objects (serialized fields on scripts, materials, shaders'
        /// non-modifiable textures and <c>Fallback</c> chains, sprites' textures and secondary textures,
        /// and built-in component references). Throws <see cref="NullReferenceException"/> when
        /// <paramref name="roots"/> is null; skips non-persistent/runtime reference targets (matches
        /// Unity 6000.0.71f1, <c>tests/projects/collecthierarchydeps</c> <c>deps.*</c>).
        /// </summary>
        [Unbound.ImplementedIn(Compat.CollectHierarchyDepsFamily)]
        public static Object[] CollectDependencies(Object[] roots)
        {
            if (!Compat.CollectHierarchyDepsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.CollectDependencies");
                return Array.Empty<Object>();
            }
            if (roots == null) throw new NullReferenceException("Array is null");
            if (roots.Length == 0) return Array.Empty<Object>();

            var seen = new HashSet<Object>(ReferenceEqualityComparer.Instance);
            var result = new List<Object>();
            CollectDeepHierarchyCore(roots, seen, result);

            var queue = new Queue<Object>(result.Count);
            for (int i = 0; i < result.Count; i++)
                queue.Enqueue(result[i]);

            var managedRefPath = new List<object>();

            void Enqueue(Object dep)
            {
                if (dep == null) return;
                if (!IsPersistentDependency(dep)) return;
                if (seen.Add(dep))
                {
                    result.Add(dep);
                    queue.Enqueue(dep);
                }
            }

            while (queue.Count > 0)
                CollectDirectDependencies(queue.Dequeue(), Enqueue, managedRefPath);

            return result.ToArray();
        }

        static bool IsPersistentDependency(Object obj) =>
            obj.IsPersistentAsset || AssetDatabaseRuntime.IsBuiltin(obj);

        static void CollectDeepHierarchyCore(Object[] roots, HashSet<Object> seen, List<Object> result)
        {
            for (int i = 0; i < roots.Length; i++)
            {
                var root = roots[i];
                if (root == null) continue;
                if (root is Component component)
                {
                    var owner = component.m_GameObject;
                    if (owner != null) CollectGameObjectHierarchy(owner, seen, result);
                    else if (seen.Add(component)) result.Add(component);
                }
                else if (root is GameObject go)
                {
                    CollectGameObjectHierarchy(go, seen, result);
                }
                else if (seen.Add(root))
                {
                    result.Add(root);
                }
            }
        }

        static void CollectGameObjectHierarchy(GameObject go, HashSet<Object> seen, List<Object> result)
        {
            if (go == null || !seen.Add(go)) return;
            result.Add(go);
            for (int i = 0; i < go.m_Components.Count; i++)
            {
                var component = go.m_Components[i];
                if (component != null && seen.Add(component))
                    result.Add(component);
            }
            var transform = go.m_Transform;
            if (transform == null) return;
            for (int i = 0; i < transform.m_Children.Count; i++)
            {
                var child = transform.m_Children[i];
                if (child != null && child.m_GameObject != null)
                    CollectGameObjectHierarchy(child.m_GameObject, seen, result);
            }
        }

        static void CollectDirectDependencies(Object obj, Action<Object> enqueue, List<object> managedRefPath)
        {
            if (obj is GameObject go)
            {
                for (int i = 0; i < go.m_Components.Count; i++)
                    enqueue(go.m_Components[i]);
                var transform = go.m_Transform;
                if (transform != null)
                {
                    for (int i = 0; i < transform.m_Children.Count; i++)
                    {
                        var child = transform.m_Children[i];
                        if (child != null) enqueue(child.m_GameObject);
                    }
                }
                return;
            }

            if (obj is Transform tr)
            {
                for (int i = 0; i < tr.m_Children.Count; i++)
                {
                    var child = tr.m_Children[i];
                    if (child != null)
                    {
                        enqueue(child);
                        enqueue(child.m_GameObject);
                    }
                }
                return;
            }

            if (obj is MonoBehaviour || obj is ScriptableObject)
            {
                enqueue(MonoScript.FromType(obj.GetType()));
                WalkObjectFields(obj, obj.GetType(), false, enqueue, managedRefPath, 0);
                return;
            }

            if (obj is Material mat)
            {
                enqueue(mat.shader);
                enqueue(mat.parent);
                foreach (var slot in mat.m_Textures.Values)
                    enqueue(slot.Texture);
                return;
            }

            if (obj is Shader shader)
            {
                shader.ImportedTextures();
                foreach (var tex in shader.m_NonModifiableTextures.Values)
                    enqueue(tex);
                string fallback = shader.m_Fallback;
                if (!shader.m_FallbackParsed
                    && string.IsNullOrEmpty(fallback)
                    && ShaderPassInfo.Of(shader) is { Found: true } passInfo
                    && string.Equals(passInfo.DrawnShader, shader.SourceName, StringComparison.Ordinal))
                {
                    fallback = passInfo.Fallback;
                }
                if (!string.IsNullOrEmpty(fallback))
                {
                    var fbShader = Shader.Find(fallback);
                    if (fbShader == null && !fallback.StartsWith("Legacy Shaders/", StringComparison.Ordinal))
                        fbShader = Shader.Find("Legacy Shaders/" + fallback);
                    enqueue(fbShader);
                }
                return;
            }

            if (obj is Sprite sprite)
            {
                enqueue(sprite.texture);
                enqueue(sprite.associatedAlphaSplitTexture);
                for (int i = 0, n = sprite.GetSecondaryTextureCount(); i < n; i++)
                    enqueue(sprite.GetSecondaryTexture(i));
                return;
            }

            if (obj is MeshFilter meshFilter)
            {
                enqueue(meshFilter.m_Mesh);
                return;
            }

            if (obj is Renderer renderer)
            {
                var materials = renderer.m_Materials;
                if (materials != null)
                    for (int i = 0; i < materials.Length; i++)
                        enqueue(materials[i]);
                enqueue(renderer.probeAnchor);
                if (renderer is SpriteRenderer spriteRenderer)
                    enqueue(spriteRenderer.sprite);
                else if (renderer is SkinnedMeshRenderer skinned)
                {
                    enqueue(skinned.m_Mesh);
                    enqueue(skinned.rootBone);
                    var bones = skinned.bones;
                    if (bones != null)
                        for (int i = 0; i < bones.Length; i++)
                            enqueue(bones[i]);
                }
                else if (renderer is ParticleSystemRenderer psr)
                {
                    for (int i = 0; i < psr.m_Meshes.Count; i++)
                        enqueue(psr.m_Meshes[i]);
                }
                return;
            }

            if (obj is SpriteMask spriteMask)
            {
                enqueue(spriteMask.m_Sprite);
                return;
            }

            if (obj is Collider collider)
            {
                enqueue(collider.m_Material);
                if (collider is MeshCollider meshCollider)
                    enqueue(meshCollider.m_Mesh);
                return;
            }

            if (obj is Collider2D collider2D)
            {
                enqueue(collider2D.m_Material);
                return;
            }

            if (obj is Rigidbody2D rb2D)
            {
                enqueue(rb2D.m_Material);
                return;
            }

            if (obj is AudioSource audio)
            {
                enqueue(audio.m_Clip);
                enqueue(audio.outputAudioMixerGroup);
                return;
            }

            if (obj is Animator animator)
            {
                enqueue(animator.m_Controller);
                enqueue(animator.m_Avatar);
                return;
            }

            if (obj is Animation legacyAnimation)
            {
                enqueue(legacyAnimation.clip);
                foreach (AnimationState state in legacyAnimation)
                    if (state != null) enqueue(state.clip);
                return;
            }

            if (obj is RuntimeAnimatorController rac)
            {
                var clips = rac.animationClips;
                if (clips != null)
                    for (int i = 0; i < clips.Length; i++)
                        enqueue(clips[i]);
                if (rac is AnimatorOverrideController aoc)
                    enqueue(aoc.runtimeAnimatorController);
                return;
            }

            if (obj is Camera camera)
            {
                enqueue(camera.targetTexture);
                return;
            }

            if (obj is Light light)
            {
                enqueue(light.cookie);
                enqueue(light.flare);
                return;
            }

            if (obj is Flare flare)
            {
                enqueue(flare.m_FlareTexture);
                return;
            }

            if (obj is Font font)
            {
                enqueue(font.m_Material);
                return;
            }

            if (obj is TextMesh textMesh)
            {
                enqueue(textMesh.m_Font);
                return;
            }

            if (obj is VideoPlayer videoPlayer)
            {
                enqueue(videoPlayer.clip);
                enqueue(videoPlayer.targetTexture);
                return;
            }

            if (obj is Terrain terrain)
            {
                enqueue(terrain.terrainData);
                enqueue(terrain.materialTemplate);
                return;
            }

            if (obj is LODGroup lodGroup)
            {
                var lods = lodGroup.GetLODs();
                if (lods != null)
                {
                    for (int i = 0; i < lods.Length; i++)
                    {
                        var renderers = lods[i].renderers;
                        if (renderers != null)
                            for (int j = 0; j < renderers.Length; j++)
                                enqueue(renderers[j]);
                    }
                }
            }
        }

        static void WalkObjectFields(object container, Type declaredType, bool guiStatePayload,
            Action<Object> enqueue, List<object> managedRefPath, int nesting)
        {
            if (container == null || nesting >= MaxCollectNesting) return;
            foreach (var member in SerializationRules.Members(declaredType, guiStatePayload))
            {
                object value;
                try { value = member.Field.GetValue(container); }
                catch (Exception) { continue; }
                WalkSerializedValue(value, member.Field.FieldType, member.Shape, member.ElementType, member.ElementShape,
                    enqueue, managedRefPath, nesting);
            }
        }

        static void WalkSerializedValue(object value, Type declaredType, Shape shape, Type elementType, Shape elementShape,
            Action<Object> enqueue, List<object> managedRefPath, int nesting)
        {
            if (value == null) return;
            switch (shape)
            {
                case Shape.UnityObject:
                    if (value is Object unityObj) enqueue(unityObj);
                    break;
                case Shape.Composite:
                case Shape.GuiStyleState:
                    WalkObjectFields(value, declaredType, shape == Shape.GuiStyleState, enqueue, managedRefPath, nesting + 1);
                    break;
                case Shape.Array:
                case Shape.List:
                    if ((elementShape == Shape.UnityObject || elementShape == Shape.Composite
                        || elementShape == Shape.GuiStyleState || elementShape == Shape.ManagedReference)
                        && value is IList items && nesting < MaxCollectNesting)
                    {
                        for (int i = 0; i < items.Count; i++)
                        {
                            var elem = items[i];
                            if (elem == null) continue;
                            WalkSerializedValue(elem, elementType, elementShape, null, Shape.Unsupported,
                                enqueue, managedRefPath, nesting);
                        }
                    }
                    break;
                case Shape.ManagedReference:
                    if (nesting < MaxCollectNesting && !ContainsRef(managedRefPath, value))
                    {
                        managedRefPath.Add(value);
                        try { WalkObjectFields(value, value.GetType(), false, enqueue, managedRefPath, nesting + 1); }
                        finally { managedRefPath.RemoveAt(managedRefPath.Count - 1); }
                    }
                    break;
            }
        }

        static bool ContainsRef(List<object> path, object value)
        {
            for (int i = 0; i < path.Count; i++)
                if (ReferenceEquals(path[i], value)) return true;
            return false;
        }
    }
}
