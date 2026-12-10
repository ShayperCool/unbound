using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    internal static partial class EditModeView
    {
        internal readonly struct PickHit : IComparable<PickHit>
        {
            internal readonly GameObject GameObject;
            internal readonly float Distance;
            internal readonly Vector3 WorldPoint;
            internal readonly bool ExactMeshHit;

            internal PickHit(GameObject gameObject, float distance, Vector3 worldPoint, bool exactMeshHit)
            {
                GameObject = gameObject;
                Distance = distance;
                WorldPoint = worldPoint;
                ExactMeshHit = exactMeshHit;
            }

            public int CompareTo(PickHit other)
            {
                int cmp = Distance.CompareTo(other.Distance);
                if (cmp != 0) return cmp;
                int a = GameObject != null ? GameObject.GetInstanceID() : 0;
                int b = other.GameObject != null ? other.GameObject.GetInstanceID() : 0;
                return a.CompareTo(b);
            }
        }

        const float PickCyclePixelToleranceSq = 16f; // 4 px radius
        static readonly List<PickHit> s_PickHits = new List<PickHit>(32);
        static readonly Dictionary<int, int> s_PickIndexById = new Dictionary<int, int>(32);
        static readonly List<Object> s_MultiSelectScratch = new List<Object>(16);
        static Vector2 s_LastPickScreenPos;
        static bool s_HasLastPickScreenPos;

        /// <summary>Double-sided Möller–Trumbore ray-triangle intersection, safe on degenerate
        /// triangles and NaN inputs.</summary>
        internal static bool RaycastTriangle(Ray ray, Vector3 v0, Vector3 v1, Vector3 v2, out float t)
        {
            t = 0f;
            Vector3 e1 = v1 - v0;
            Vector3 e2 = v2 - v0;
            Vector3 pvec = Vector3.Cross(ray.direction, e2);
            float det = Vector3.Dot(e1, pvec);
            if (!float.IsFinite(det) || Mathf.Abs(det) < 1e-8f)
                return false;

            float invDet = 1f / det;
            Vector3 tvec = ray.origin - v0;
            float u = Vector3.Dot(tvec, pvec) * invDet;
            if (u < -1e-5f || u > 1f + 1e-5f)
                return false;

            Vector3 qvec = Vector3.Cross(tvec, e1);
            float v = Vector3.Dot(ray.direction, qvec) * invDet;
            if (v < -1e-5f || u + v > 1f + 1e-5f)
                return false;

            float hitT = Vector3.Dot(e2, qvec) * invDet;
            if (!float.IsFinite(hitT) || hitT < 0f)
                return false;

            t = hitT;
            return true;
        }

        /// <summary>Exact local-space raycast against all triangle/quad submeshes of a mesh with
        /// local AABB broadphase. Zero heap allocations.</summary>
        internal static bool TryRaycastMeshLocal(Ray localRay, Mesh mesh, out float bestLocalT)
        {
            bestLocalT = float.PositiveInfinity;
            if (mesh == null || mesh.m_Destroyed) return false;
            var verts = mesh.m_Vertices;
            if (verts == null || verts.Length < 3) return false;

            // Local AABB broadphase.
            var localBounds = mesh.bounds;
            if (!localBounds.Contains(localRay.origin) && !localBounds.IntersectRay(localRay, out _))
                return false;

            bool hitAny = false;
            var subMeshes = mesh.m_SubMeshes;
            for (int si = 0; si < subMeshes.Count; si++)
            {
                var sub = subMeshes[si];
                if (sub == null) continue;
                var indices = sub.Indices;
                if (indices == null || indices.Length == 0) continue;
                int baseV = sub.BaseVertex;

                if (sub.Topology == MeshTopology.Triangles)
                {
                    int limit = indices.Length - 2;
                    for (int i = 0; i < limit; i += 3)
                    {
                        int i0 = indices[i] + baseV;
                        int i1 = indices[i + 1] + baseV;
                        int i2 = indices[i + 2] + baseV;
                        if ((uint)i0 >= (uint)verts.Length || (uint)i1 >= (uint)verts.Length || (uint)i2 >= (uint)verts.Length)
                            continue;
                        if (RaycastTriangle(localRay, verts[i0], verts[i1], verts[i2], out float t) && t < bestLocalT)
                        {
                            bestLocalT = t;
                            hitAny = true;
                        }
                    }
                }
                else if (sub.Topology == MeshTopology.Quads)
                {
                    int limit = indices.Length - 3;
                    for (int i = 0; i < limit; i += 4)
                    {
                        int i0 = indices[i] + baseV;
                        int i1 = indices[i + 1] + baseV;
                        int i2 = indices[i + 2] + baseV;
                        int i3 = indices[i + 3] + baseV;
                        if ((uint)i0 >= (uint)verts.Length || (uint)i1 >= (uint)verts.Length
                            || (uint)i2 >= (uint)verts.Length || (uint)i3 >= (uint)verts.Length)
                            continue;
                        if (RaycastTriangle(localRay, verts[i0], verts[i1], verts[i2], out float t0) && t0 < bestLocalT)
                        {
                            bestLocalT = t0;
                            hitAny = true;
                        }
                        if (RaycastTriangle(localRay, verts[i0], verts[i2], verts[i3], out float t1) && t1 < bestLocalT)
                        {
                            bestLocalT = t1;
                            hitAny = true;
                        }
                    }
                }
            }
            return hitAny;
        }

        static bool HasPickableTriangles(Mesh mesh)
        {
            if (mesh == null || mesh.m_Destroyed || !mesh.isReadable) return false;
            var verts = mesh.m_Vertices;
            if (verts == null || verts.Length < 3) return false;
            var subMeshes = mesh.m_SubMeshes;
            for (int i = 0; i < subMeshes.Count; i++)
            {
                var sub = subMeshes[i];
                if (sub != null && sub.Indices != null && sub.Indices.Length >= 3
                    && (sub.Topology == MeshTopology.Triangles || sub.Topology == MeshTopology.Quads))
                    return true;
            }
            return false;
        }

        internal static int PickAll(Ray worldRay, List<PickHit> results)
        {
            results.Clear();
            s_PickIndexById.Clear();

            var scenes = SceneRegistry.Loaded;
            for (int si = 0; si < scenes.Count; si++)
            {
                var scene = scenes[si];
                if (scene == null || !scene.IsLoaded || SceneRegistry.IsDontDestroyOnLoad(scene)) continue;
                var roots = scene.Roots;
                for (int ri = 0; ri < roots.Count; ri++)
                {
                    var root = roots[ri];
                    if (root == null || root.m_Destroyed) continue;
                    CollectPickHits(root.m_Transform, worldRay, results);
                }
            }

            results.Sort();
            return results.Count;
        }

        static void CollectPickHits(Transform t, Ray worldRay, List<PickHit> results)
        {
            var go = t.m_GameObject;
            if (go == null || go.m_Destroyed || !go.m_IsActive) return;
            if ((go.hideFlags & HideFlags.HideAndDontSave) == HideFlags.HideAndDontSave) return;

            bool hasMeshRenderer = false;
            var components = go.m_Components;
            for (int i = 0; i < components.Count; i++)
            {
                var c = components[i];
                if (c == null || c.m_Destroyed) continue;

                if (c is MeshRenderer mr && mr.enabled)
                {
                    hasMeshRenderer = true;
                    TryPickMeshRenderer(go, mr, worldRay, results);
                }
                else if (c is SkinnedMeshRenderer smr && smr.enabled)
                {
                    hasMeshRenderer = true;
                    TryPickSkinnedMeshRenderer(go, smr, worldRay, results);
                }
                else if (c is SpriteRenderer sr && sr.enabled)
                {
                    TryPickBounds(go, sr.bounds, worldRay, exact: false, results);
                }
            }

            // Collider fallback for invisible trigger/volume objects or objects without a mesh renderer.
            if (!hasMeshRenderer)
            {
                for (int i = 0; i < components.Count; i++)
                {
                    var c = components[i];
                    if (c is Collider col && !col.m_Destroyed && col.enabled)
                        TryPickBounds(go, ComputeColliderBounds(col), worldRay, exact: false, results);
                }
            }

            var children = t.m_Children;
            for (int i = 0; i < children.Count; i++)
                CollectPickHits(children[i], worldRay, results);
        }

        static void TryPickMeshRenderer(GameObject go, MeshRenderer mr, Ray worldRay, List<PickHit> results)
        {
            var worldBounds = mr.bounds;
            if (!worldBounds.Contains(worldRay.origin) && !worldBounds.IntersectRay(worldRay, out _))
                return;

            var mf = go.GetComponent<MeshFilter>();
            var mesh = mf != null && !mf.m_Destroyed ? mf.sharedMesh : null;
            if (HasPickableTriangles(mesh))
            {
                var l2w = go.transform.localToWorldMatrix;
                if (Mathf.Abs(l2w.determinant) > 1e-12f)
                {
                    var w2l = go.transform.worldToLocalMatrix;
                    Vector3 localOrigin = w2l.MultiplyPoint3x4(worldRay.origin);
                    Vector3 localDir = w2l.MultiplyVector(worldRay.direction);
                    if (localDir.sqrMagnitude > 1e-12f)
                    {
                        var localRay = new Ray(localOrigin, localDir.normalized);
                        if (TryRaycastMeshLocal(localRay, mesh, out float localT))
                        {
                            Vector3 localHit = localRay.GetPoint(localT);
                            Vector3 worldHit = l2w.MultiplyPoint3x4(localHit);
                            float worldDist = Vector3.Dot(worldHit - worldRay.origin, worldRay.direction);
                            if (worldDist >= 0f && float.IsFinite(worldDist))
                                RecordPickHit(go, worldDist, worldHit, exact: true, results);
                        }
                        // Readable mesh with triangles: do not fall back to AABB on miss.
                        return;
                    }
                }
            }

            TryPickBounds(go, worldBounds, worldRay, exact: false, results);
        }

        static void TryPickSkinnedMeshRenderer(GameObject go, SkinnedMeshRenderer smr, Ray worldRay, List<PickHit> results)
        {
            var worldBounds = smr.bounds;
            if (!worldBounds.Contains(worldRay.origin) && !worldBounds.IntersectRay(worldRay, out _))
                return;

            var mesh = smr.sharedMesh;
            bool hasBones = smr.bones != null && smr.bones.Length > 0;
            if (!hasBones && HasPickableTriangles(mesh))
            {
                var l2w = go.transform.localToWorldMatrix;
                if (Mathf.Abs(l2w.determinant) > 1e-12f)
                {
                    var w2l = go.transform.worldToLocalMatrix;
                    Vector3 localOrigin = w2l.MultiplyPoint3x4(worldRay.origin);
                    Vector3 localDir = w2l.MultiplyVector(worldRay.direction);
                    if (localDir.sqrMagnitude > 1e-12f)
                    {
                        var localRay = new Ray(localOrigin, localDir.normalized);
                        if (TryRaycastMeshLocal(localRay, mesh, out float localT))
                        {
                            Vector3 worldHit = l2w.MultiplyPoint3x4(localRay.GetPoint(localT));
                            float worldDist = Vector3.Dot(worldHit - worldRay.origin, worldRay.direction);
                            if (worldDist >= 0f && float.IsFinite(worldDist))
                                RecordPickHit(go, worldDist, worldHit, exact: true, results);
                        }
                        return;
                    }
                }
            }

            TryPickBounds(go, worldBounds, worldRay, exact: false, results);
        }

        static void TryPickBounds(GameObject go, Bounds bounds, Ray worldRay, bool exact, List<PickHit> results)
        {
            if (bounds.size.sqrMagnitude <= 1e-12f) return;
            if (bounds.Contains(worldRay.origin))
            {
                RecordPickHit(go, 0f, worldRay.origin, exact, results);
                return;
            }
            if (bounds.IntersectRay(worldRay, out float dist) && dist >= 0f && float.IsFinite(dist))
                RecordPickHit(go, dist, worldRay.GetPoint(dist), exact, results);
        }

        static void RecordPickHit(GameObject go, float dist, Vector3 worldPoint, bool exact, List<PickHit> results)
        {
            int id = go.GetInstanceID();
            var hit = new PickHit(go, dist, worldPoint, exact);
            if (s_PickIndexById.TryGetValue(id, out int existingIdx))
            {
                if (dist < results[existingIdx].Distance)
                    results[existingIdx] = hit;
            }
            else
            {
                s_PickIndexById[id] = results.Count;
                results.Add(hit);
            }
        }

        /// <summary>Picks scene objects under <paramref name="screenPos"/> (bottom-left screen pixels),
        /// supporting overlapping-hit cycling on repeated clicks, Shift/Cmd multi-select toggling,
        /// and empty-background deselection.</summary>
        internal static GameObject PickAndSelect(Camera cam, Vector2 screenPos, bool toggleMultiSelect)
        {
            if (cam == null || cam.m_Destroyed) return null;
            var ray = cam.ScreenPointToRay(new Vector3(screenPos.x, screenPos.y, 0f));
            PickAll(ray, s_PickHits);

            if (s_PickHits.Count == 0)
            {
                s_HasLastPickScreenPos = false;
                if (!toggleMultiSelect)
                    Selection.objects = Array.Empty<Object>();
                return null;
            }

            if (toggleMultiSelect)
            {
                s_HasLastPickScreenPos = false;
                var picked = s_PickHits[0].GameObject;
                ToggleSelectionObject(picked);
                UpdatePivotFromSelection();
                return Selection.activeGameObject;
            }

            GameObject chosen = s_PickHits[0].GameObject;
            bool sameSpot = s_HasLastPickScreenPos
                && (screenPos - s_LastPickScreenPos).sqrMagnitude <= PickCyclePixelToleranceSq;
            if (sameSpot && s_PickHits.Count > 1)
            {
                var currentActive = Selection.activeGameObject;
                if (currentActive != null && !currentActive.m_Destroyed)
                {
                    for (int i = 0; i < s_PickHits.Count; i++)
                    {
                        if (ReferenceEquals(s_PickHits[i].GameObject, currentActive))
                        {
                            chosen = s_PickHits[(i + 1) % s_PickHits.Count].GameObject;
                            break;
                        }
                    }
                }
            }

            s_LastPickScreenPos = screenPos;
            s_HasLastPickScreenPos = true;
            Selection.activeGameObject = chosen;
            UpdatePivotFromSelection();
            return chosen;
        }

        static void ToggleSelectionObject(GameObject target)
        {
            if (target == null || target.m_Destroyed) return;
            s_MultiSelectScratch.Clear();
            var ids = Selection.CurrentIdsSpan;
            bool removed = false;
            int targetId = target.GetInstanceID();
            for (int i = 0; i < ids.Length; i++)
            {
                int id = ids[i];
                if (id == targetId)
                {
                    removed = true;
                    continue;
                }
                var obj = ObjectRegistry.FindById(id);
                if (obj != null && !obj.m_Destroyed)
                    s_MultiSelectScratch.Add(obj);
            }
            if (!removed)
                s_MultiSelectScratch.Insert(0, target);

            if (s_MultiSelectScratch.Count == 0)
            {
                Selection.objects = Array.Empty<Object>();
                return;
            }

            // Selection.objects uses index 0 as the active object while keeping all entries selected.
            Selection.objects = s_MultiSelectScratch.ToArray();
        }
    }
}
