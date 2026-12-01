using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace UnityEditor
{
    /// <summary>
    /// GPU object picking and screen-space vertex snapping for <see cref="HandleUtility"/>:
    /// <see cref="PickGameObject"/>, <see cref="PickRectObjects"/>, <see cref="FindNearestVertex"/>,
    /// and <see cref="FindSelectionBaseForPicking"/>.
    /// </summary>
    public sealed partial class HandleUtility
    {
        static readonly int s_SelectionIdProp = Shader.PropertyToID("_SelectionID");
        static readonly List<(Renderer Renderer, int Submesh)> s_PickEntries = new List<(Renderer, int)>();
        static readonly List<Material> s_PickMaterials = new List<Material>();
        static readonly HashSet<GameObject> s_IgnoreSet = new HashSet<GameObject>();
        static readonly HashSet<GameObject> s_FilterSet = new HashSet<GameObject>();
        static readonly HashSet<Transform> s_VertexIgnoreSet = new HashSet<Transform>();
        static readonly HashSet<GameObject> s_RectSeen = new HashSet<GameObject>();
        static readonly List<GameObject> s_RectResults = new List<GameObject>();
        static readonly Plane[] s_FrustumPlanes = new Plane[6];
        static CommandBuffer s_PickCmd;
        static RenderTexture s_PickRT;

        internal static Transform[] ignoreRaySnapObjects;

        static bool VisualMeasured(string member)
        {
            if (Compat.EditorHandlesVisualMeasured) return true;
            Stubs.NotImplemented("UnityEditor.HandleUtility." + member);
            return false;
        }

        /// <summary>Finds the selection-base GameObject for picking: walks up the hierarchy for a
        /// component with <see cref="SelectionBaseAttribute"/>, falling back to the outermost prefab
        /// instance root when present.</summary>
        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        internal static GameObject FindSelectionBaseForPicking(Transform transform)
        {
            if (!VisualMeasured(nameof(FindSelectionBaseForPicking))) return default;
            if (transform == null) return null;
            return FindSelectionBaseForPickingCore(transform.gameObject);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        internal static GameObject FindSelectionBaseForPicking(GameObject go)
        {
            if (!VisualMeasured(nameof(FindSelectionBaseForPicking))) return default;
            if (go == null) return null;
            return FindSelectionBaseForPickingCore(go);
        }

        static GameObject FindSelectionBaseForPickingCore(GameObject go)
        {
            if (go == null) return null;

            Transform prefabBase = null;
            bool isPrefabPart = PrefabUtility.IsPartOfNonAssetPrefabInstance(go);
            if (isPrefabPart)
            {
                GameObject outerRoot = PrefabUtility.GetOutermostPrefabInstanceRoot(go);
                prefabBase = outerRoot != null ? outerRoot.transform : null;

                if (go.transform.parent == null || go.transform.parent.gameObject == null)
                    return null;

                var parentGo = go.transform.parent.gameObject;
                if (PrefabUtility.IsPartOfNonAssetPrefabInstance(parentGo))
                {
                    GameObject parentOuter = PrefabUtility.GetOutermostPrefabInstanceRoot(parentGo);
                    if (prefabBase != (parentOuter != null ? parentOuter.transform : null))
                        return null;
                }
            }

            var sv = SceneVisibilityManager.instance;
            GameObject outerMostSelectableRoot = null;
            GameObject prefabBaseGo = null;

            for (Transform tr = go.transform; tr != null; tr = tr.parent)
            {
                var current = tr.gameObject;
                if (!sv.IsPickingDisabled(current))
                {
                    if (tr == prefabBase && prefabBaseGo == null)
                        prefabBaseGo = current;

                    if (isPrefabPart)
                    {
                        GameObject nestedRoot = PrefabUtility.GetNearestPrefabInstanceRoot(tr);
                        if (nestedRoot != null && tr == nestedRoot.transform)
                            outerMostSelectableRoot = current;
                    }

                    if (HasSelectionBaseAttribute(current))
                        return current;
                }
            }

            return prefabBaseGo ?? outerMostSelectableRoot;
        }

        static readonly List<Component> s_SelectionBaseComponents = new List<Component>();

        static bool HasSelectionBaseAttribute(GameObject go)
        {
            s_SelectionBaseComponents.Clear();
            go.GetComponents(s_SelectionBaseComponents);
            for (int i = 0; i < s_SelectionBaseComponents.Count; i++)
            {
                var comp = s_SelectionBaseComponents[i];
                if (comp == null) continue;
                if (Attribute.IsDefined(comp.GetType(), typeof(SelectionBaseAttribute), inherit: true))
                {
                    s_SelectionBaseComponents.Clear();
                    return true;
                }
            }
            s_SelectionBaseComponents.Clear();
            return false;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject PickGameObject(Vector2 position, out int materialIndex) =>
            PickGameObject(position, false, null, null, out materialIndex);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject PickGameObject(Vector2 position, GameObject[] ignore, out int materialIndex) =>
            PickGameObject(position, false, ignore, null, out materialIndex);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject PickGameObject(Vector2 position, bool selectPrefabRoot) =>
            PickGameObject(position, selectPrefabRoot, null, null, out _);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject PickGameObject(Vector2 position, bool selectPrefabRoot, GameObject[] ignore) =>
            PickGameObject(position, selectPrefabRoot, ignore, null, out _);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject PickGameObject(Vector2 position, bool selectPrefabRoot, GameObject[] ignore, GameObject[] filter) =>
            PickGameObject(position, selectPrefabRoot, ignore, filter, out _);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject PickGameObject(Vector2 position, GameObject[] ignore, GameObject[] selection, out int materialIndex) =>
            PickGameObject(position, false, ignore, selection, out materialIndex);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject PickGameObject(Vector2 position, bool selectPrefabRoot, GameObject[] ignore, GameObject[] filter, out int materialIndex)
        {
            materialIndex = 0;
            if (!VisualMeasured(nameof(PickGameObject))) return null;
            Camera cam = Camera.current;
            if (cam == null) throw new NullReferenceException("Object reference not set to an instance of an object.");
            if (!Native.IsReady) return null;

            Vector2 pixel = GUIPointToScreenPixels(position);
            Rect vp = cam.pixelRect;
            int w = Mathf.Max(1, Mathf.RoundToInt(vp.width));
            int h = Mathf.Max(1, Mathf.RoundToInt(vp.height));
            int px = Mathf.FloorToInt(pixel.x - vp.x);
            int py = Mathf.FloorToInt(pixel.y - vp.y);
            if (px < 0 || py < 0 || px >= w || py >= h) return null;

            if (!RenderPickBuffer(cam, w, h, ignore, filter)) return null;
            byte[] sample = Native.ReadPixels(s_PickRT.EnsureCreated(), px, py, 1, 1, false);
            if (sample == null || sample.Length < 4) return null;

            int id = sample[0] | (sample[1] << 8) | (sample[2] << 16) | (sample[3] << 24);
            if (id <= 0 || id > s_PickEntries.Count) return null;
            var (renderer, submesh) = s_PickEntries[id - 1];
            if (renderer == null) return null;
            GameObject hit = renderer.gameObject;
            if (selectPrefabRoot)
            {
                GameObject pickedRoot = FindSelectionBaseForPickingCore(hit) ?? hit;
                Transform activeTr = Selection.activeTransform;
                GameObject selectionRoot = activeTr != null
                    ? (FindSelectionBaseForPickingCore(activeTr.gameObject) ?? activeTr.gameObject)
                    : null;
                if (pickedRoot == selectionRoot)
                {
                    materialIndex = submesh;
                    return hit;
                }
                materialIndex = 0;
                return pickedRoot;
            }
            materialIndex = submesh;
            return hit;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject[] PickRectObjects(Rect rect) => PickRectObjects(rect, true);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static GameObject[] PickRectObjects(Rect rect, bool selectPrefabRootsOnly)
        {
            if (!VisualMeasured(nameof(PickRectObjects))) return Array.Empty<GameObject>();
            Camera cam = Camera.current;
            if (cam == null) throw new NullReferenceException("Object reference not set to an instance of an object.");

            Rect px = EditorGUIUtility.PointsToPixels(rect);
            float w = Mathf.Max(1f, cam.pixelWidth);
            float h = Mathf.Max(1f, cam.pixelHeight);
            float xMin = Mathf.Min(px.xMin, px.xMax) / w;
            float xMax = Mathf.Max(px.xMin, px.xMax) / w;
            // GUI y goes top-down; viewport y goes bottom-up.
            float yMin = 1f - Mathf.Max(px.yMin, px.yMax) / h;
            float yMax = 1f - Mathf.Min(px.yMin, px.yMax) / h;
            if (xMax <= xMin || yMax <= yMin) return Array.Empty<GameObject>();

            var sv = SceneVisibilityManager.instance;
            s_RectSeen.Clear();
            s_RectResults.Clear();

            void AddPicked(GameObject go)
            {
                if (go == null) return;
                GameObject target = selectPrefabRootsOnly
                    ? (PrefabUtility.GetOutermostPrefabInstanceRoot(go) ?? go)
                    : go;
                if (target != null && s_RectSeen.Add(target)) s_RectResults.Add(target);
            }

            // 1. Renderers (no depth occlusion — matches Unity 6000.0 PickRectObjects).
            foreach (var renderer in RenderRegistry.Renderers)
            {
                if (renderer == null || !renderer.enabled || !renderer.gameObject.activeInHierarchy) continue;
                var go = renderer.gameObject;
                if ((cam.cullingMask & (1 << go.layer)) == 0) continue;
                if (sv.IsPickingDisabled(go) || sv.IsHidden(go)) continue;
                if (RendererIntersectsViewportRect(cam, renderer, xMin, xMax, yMin, yMax))
                    AddPicked(go);
            }

            // 2. Built-in gizmo components (Camera, Light, AudioSource) and RectTransform icons.
            CheckGizmoComponentsInRect<Camera>(cam, sv, xMin, xMax, yMin, yMax, AddPicked);
            CheckGizmoComponentsInRect<Light>(cam, sv, xMin, xMax, yMin, yMax, AddPicked);
            CheckGizmoComponentsInRect<AudioSource>(cam, sv, xMin, xMax, yMin, yMax, AddPicked);

            var array = s_RectResults.ToArray();
            s_RectSeen.Clear();
            s_RectResults.Clear();
            return array;
        }

        static void CheckGizmoComponentsInRect<T>(Camera cam, SceneVisibilityManager sv,
            float xMin, float xMax, float yMin, float yMax, Action<GameObject> add) where T : Component
        {
            var comps = UnityEngine.Object.FindObjectsByType<T>(FindObjectsInactive.Exclude, FindObjectsSortMode.None);
            for (int i = 0; i < comps.Length; i++)
            {
                var c = comps[i];
                if (c == null) continue;
                var go = c.gameObject;
                if (!go.activeInHierarchy) continue;
                if ((cam.cullingMask & (1 << go.layer)) == 0) continue;
                if (sv.IsPickingDisabled(go) || sv.IsHidden(go)) continue;
                Vector3 vp = cam.WorldToViewportPoint(go.transform.position);
                if ((vp.z >= 0f || cam.orthographic) && vp.x >= xMin && vp.x < xMax && vp.y >= yMin && vp.y < yMax)
                    add(go);
            }
        }

        static bool RendererIntersectsViewportRect(Camera cam, Renderer renderer, float xMin, float xMax, float yMin, float yMax)
        {
            Mesh mesh = null;
            if (renderer is MeshRenderer && renderer.TryGetComponent<MeshFilter>(out var mf))
                mesh = mf.sharedMesh;
            else if (renderer is SkinnedMeshRenderer smr)
                mesh = smr.sharedMesh;

            if (mesh != null)
            {
                var verts = mesh.EngineVertices();
                if (verts != null && verts.Length > 0)
                {
                    Matrix4x4 l2w = renderer.transform.localToWorldMatrix;
                    float bMinX = float.PositiveInfinity, bMaxX = float.NegativeInfinity;
                    float bMinY = float.PositiveInfinity, bMaxY = float.NegativeInfinity;
                    bool anyInFront = false;
                    for (int i = 0; i < verts.Length; i++)
                    {
                        Vector3 vp = cam.WorldToViewportPoint(l2w.MultiplyPoint3x4(verts[i]));
                        if (vp.z < 0f && !cam.orthographic) continue;
                        anyInFront = true;
                        if (vp.x >= xMin && vp.x <= xMax && vp.y >= yMin && vp.y <= yMax) return true;
                        if (vp.x < bMinX) bMinX = vp.x;
                        if (vp.x > bMaxX) bMaxX = vp.x;
                        if (vp.y < bMinY) bMinY = vp.y;
                        if (vp.y > bMaxY) bMaxY = vp.y;
                    }
                    return anyInFront && bMaxX >= xMin && bMinX <= xMax && bMaxY >= yMin && bMinY <= yMax;
                }
            }

            Bounds b = renderer.bounds;
            Vector3 c = b.center, e = b.extents;
            float rMinX = float.PositiveInfinity, rMaxX = float.NegativeInfinity;
            float rMinY = float.PositiveInfinity, rMaxY = float.NegativeInfinity;
            bool front = false;
            for (int sx = -1; sx <= 1; sx += 2)
                for (int sy = -1; sy <= 1; sy += 2)
                    for (int sz = -1; sz <= 1; sz += 2)
                    {
                        Vector3 vp = cam.WorldToViewportPoint(new Vector3(c.x + sx * e.x, c.y + sy * e.y, c.z + sz * e.z));
                        if (vp.z < 0f && !cam.orthographic) continue;
                        front = true;
                        if (vp.x < rMinX) rMinX = vp.x;
                        if (vp.x > rMaxX) rMaxX = vp.x;
                        if (vp.y < rMinY) rMinY = vp.y;
                        if (vp.y > rMaxY) rMaxY = vp.y;
                    }
            return front && rMaxX >= xMin && rMinX <= xMax && rMaxY >= yMin && rMinY <= yMax;
        }

        static bool RenderPickBuffer(Camera cam, int width, int height, GameObject[] ignore, GameObject[] filter)
        {
            var shader = BuiltinShaders.Internal("Hidden/OpaqueSelection");
            if (shader == null) return false;

            EnsurePickTargets(width, height);
            s_IgnoreSet.Clear();
            if (ignore != null)
                for (int i = 0; i < ignore.Length; i++)
                    if (ignore[i] != null) s_IgnoreSet.Add(ignore[i]);

            s_FilterSet.Clear();
            if (filter != null)
                for (int i = 0; i < filter.Length; i++)
                    if (filter[i] != null) s_FilterSet.Add(filter[i]);
            bool hasFilter = s_FilterSet.Count > 0;

            s_PickEntries.Clear();
            GeometryUtility.CalculateFrustumPlanes(cam, s_FrustumPlanes);
            var sv = SceneVisibilityManager.instance;

            s_PickCmd ??= new CommandBuffer { name = "HandleUtility.Pick" };
            s_PickCmd.Clear();
            s_PickCmd.SetRenderTarget(s_PickRT);
            s_PickCmd.ClearRenderTarget(true, true, Color.clear);
            s_PickCmd.SetViewport(new Rect(0f, 0f, width, height));
            s_PickCmd.SetViewProjectionMatrices(cam.worldToCameraMatrix, cam.projectionMatrix);

            int nextId = 1;
            foreach (var renderer in RenderRegistry.Renderers)
            {
                if (renderer == null || !renderer.enabled || !renderer.gameObject.activeInHierarchy) continue;
                var go = renderer.gameObject;
                if ((cam.cullingMask & (1 << go.layer)) == 0) continue;
                if (sv.IsPickingDisabled(go) || sv.IsHidden(go)) continue;
                if (s_IgnoreSet.Contains(go)) continue;
                if (hasFilter && !s_FilterSet.Contains(go)) continue;
                Mesh mesh = null;
                if (renderer is MeshRenderer && renderer.TryGetComponent<MeshFilter>(out var mf))
                    mesh = mf.sharedMesh;
                else if (renderer is SkinnedMeshRenderer smr)
                    mesh = smr.sharedMesh;
                else
                {
                    Stubs.Ignored("HandleUtility.PickGameObject." + renderer.GetType().Name,
                        "does not pick " + renderer.GetType().Name + " (only MeshRenderer and SkinnedMeshRenderer are picked)");
                    continue;
                }
                if (mesh == null) continue;
                if (!GeometryUtility.TestPlanesAABB(s_FrustumPlanes, renderer.bounds)) continue;

                int matCount = renderer.sharedMaterials?.Length ?? 0;
                int submeshes = Math.Max(1, Math.Min(mesh.subMeshCount, matCount));
                for (int sub = 0; sub < submeshes; sub++)
                {
                    int id = nextId++;
                    s_PickEntries.Add((renderer, sub));
                    while (s_PickMaterials.Count < id) s_PickMaterials.Add(null);
                    var mat = s_PickMaterials[id - 1];
                    if (mat == null || mat.shader != shader)
                    {
                        if (mat != null) UnityEngine.Object.DestroyImmediate(mat);
                        s_PickMaterials[id - 1] = mat = new Material(shader) { hideFlags = HideFlags.HideAndDontSave };
                    }
                    mat.SetVector(s_SelectionIdProp, EncodeSelectionId(id));
                    s_PickCmd.DrawRenderer(renderer, mat, sub, 0);
                }
            }
            var savedStream = GfxStream.Current;
            try { Graphics.ExecuteCommandBuffer(s_PickCmd); }
            finally { GfxStream.Restore(savedStream); }
            return true;
        }

        static void EnsurePickTargets(int width, int height)
        {
            if (s_PickRT == null || s_PickRT.width != width || s_PickRT.height != height)
            {
                if (s_PickRT != null) { s_PickRT.Release(); UnityEngine.Object.DestroyImmediate(s_PickRT); }
                // Linear RGBA8 UNorm so raw selection ID bytes are never sRGB-encoded.
                s_PickRT = new RenderTexture(width, height, 24, GraphicsFormat.R8G8B8A8_UNorm)
                {
                    name = "HandleUtilityPickRT",
                    hideFlags = HideFlags.HideAndDontSave,
                };
                s_PickRT.Create();
            }
        }

        // ------------------------------------------------------------ FindNearestVertex

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static bool FindNearestVertex(Vector2 guiPoint, out Vector3 vertex, out GameObject gameObject) =>
            FindNearestVertex(guiPoint, null, ignoreRaySnapObjects, out vertex, out gameObject);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static bool FindNearestVertex(Vector2 guiPoint, Transform[] objectsToSearch, out Vector3 vertex, out GameObject gameObject) =>
            FindNearestVertex(guiPoint, objectsToSearch, ignoreRaySnapObjects, out vertex, out gameObject);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static bool FindNearestVertex(Vector2 guiPoint, out Vector3 vertex) =>
            FindNearestVertex(guiPoint, null, ignoreRaySnapObjects, out vertex, out _);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static bool FindNearestVertex(Vector2 guiPoint, Transform[] objectsToSearch, out Vector3 vertex) =>
            FindNearestVertex(guiPoint, objectsToSearch, ignoreRaySnapObjects, out vertex, out _);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static bool FindNearestVertex(Vector2 guiPoint, Transform[] objectsToSearch, Transform[] objectsToIgnore, out Vector3 vertex) =>
            FindNearestVertex(guiPoint, objectsToSearch, objectsToIgnore, out vertex, out _);

        [Unbound.ImplementedIn(Compat.EditorHandlesFamily)]
        public static bool FindNearestVertex(Vector2 guiPoint, Transform[] objectsToSearch, Transform[] objectsToIgnore, out Vector3 vertex, out GameObject gameObject)
        {
            vertex = Vector3.zero;
            gameObject = null;
            if (!VisualMeasured(nameof(FindNearestVertex))) return false;
            Camera cam = Camera.current;
            if (cam == null) throw new NullReferenceException("Object reference not set to an instance of an object.");

            Vector2 screenTarget = EditorGUIUtility.PointsToPixels(guiPoint);
            screenTarget.y = cam.pixelRect.yMax - screenTarget.y;
            s_VertexIgnoreSet.Clear();
            if (objectsToIgnore != null)
                for (int i = 0; i < objectsToIgnore.Length; i++)
                    if (objectsToIgnore[i] != null) s_VertexIgnoreSet.Add(objectsToIgnore[i]);

            float bestDistSq = float.PositiveInfinity;
            Vector3 bestVertex = Vector3.zero;
            GameObject bestGo = null;
            bool found = false;
            var sv = SceneVisibilityManager.instance;
            GeometryUtility.CalculateFrustumPlanes(cam, s_FrustumPlanes);

            void SearchTransform(Transform tr)
            {
                if (tr == null || !tr.gameObject.activeInHierarchy || s_VertexIgnoreSet.Contains(tr)) return;
                if (sv.IsPickingDisabled(tr.gameObject) || sv.IsHidden(tr.gameObject)) return;
                Mesh mesh = null;
                if (tr.TryGetComponent<MeshFilter>(out var mf))
                {
                    if (tr.TryGetComponent<MeshRenderer>(out var mr) && (!mr.enabled || !GeometryUtility.TestPlanesAABB(s_FrustumPlanes, mr.bounds)))
                        return;
                    mesh = mf.sharedMesh;
                }
                else if (tr.TryGetComponent<SkinnedMeshRenderer>(out var smr) && smr.enabled && GeometryUtility.TestPlanesAABB(s_FrustumPlanes, smr.bounds))
                {
                    mesh = smr.sharedMesh;
                }
                if (mesh == null) return;
                var verts = mesh.EngineVertices();
                if (verts == null || verts.Length == 0) return;
                Matrix4x4 l2w = tr.localToWorldMatrix;
                for (int i = 0; i < verts.Length; i++)
                {
                    Vector3 world = l2w.MultiplyPoint3x4(verts[i]);
                    Vector3 sp = cam.WorldToScreenPoint(world);
                    if (sp.z < cam.nearClipPlane || sp.z > cam.farClipPlane) continue;
                    float dx = sp.x - screenTarget.x;
                    float dy = sp.y - screenTarget.y;
                    float d2 = dx * dx + dy * dy;
                    if (d2 < bestDistSq)
                    {
                        bestDistSq = d2;
                        bestVertex = world;
                        bestGo = tr.gameObject;
                        found = true;
                    }
                }
            }

            if (objectsToSearch != null)
            {
                for (int i = 0; i < objectsToSearch.Length; i++)
                    SearchTransform(objectsToSearch[i]);
            }
            else
            {
                foreach (var renderer in RenderRegistry.Renderers)
                {
                    if (renderer == null || !renderer.enabled) continue;
                    if ((cam.cullingMask & (1 << renderer.gameObject.layer)) == 0) continue;
                    SearchTransform(renderer.transform);
                }
            }
            vertex = bestVertex;
            gameObject = bestGo;
            return found;
        }
    }
}
