using System;
using System.Collections.Generic;
using System.IO;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>
    /// Owns the interactive Edit-mode viewport camera, world-space grid, lightweight selection/scene
    /// gizmos, live Edit-mode rendering, and on-demand PNG screenshot capture for <c>unbound edit</c>.
    /// The camera object uses <see cref="HideFlags.HideAndDontSave"/> in
    /// <see cref="SceneRegistry.Detached"/> so it never appears in scene hierarchies, never gets
    /// saved into scene files, and never interferes with Play-mode cameras.
    /// </summary>
    internal static partial class EditModeView
    {
        static GameObject s_CameraObject;
        static Camera s_Camera;
        static bool s_ShowGrid = true;
        static bool s_ShowGizmos = true;
        static bool s_RenderingEditCamera;

        static Vector3 s_Pivot = Vector3.zero;
        static float s_PivotDistance = 11.18034f;
        static float s_Yaw;
        static float s_Pitch = 20f;

        static Mesh s_GridMinor;
        static Mesh s_GridMajor;
        static Mesh s_AxisX;
        static Mesh s_AxisZ;
        static Mesh s_FrustumMesh;

        static readonly Color s_DefaultBackground = new Color(0.19f, 0.22f, 0.27f, 1f);
        static readonly Color s_GridMinorColor = new Color(0.35f, 0.37f, 0.42f, 0.45f);
        static readonly Color s_GridMajorColor = new Color(0.50f, 0.53f, 0.58f, 0.65f);
        static readonly Color s_AxisXColor = new Color(0.85f, 0.25f, 0.25f, 0.90f);
        static readonly Color s_AxisZColor = new Color(0.25f, 0.45f, 0.90f, 0.90f);
        static readonly Color s_SelectionColor = new Color(1.0f, 0.62f, 0.12f, 1.0f);
        static readonly Color s_CameraGizmoColor = new Color(0.85f, 0.90f, 1.0f, 0.85f);
        static readonly Color s_LightGizmoColor = new Color(1.0f, 0.92f, 0.40f, 0.90f);

        // Cached single-element list avoids per-frame allocations during Edit-mode rendering.
        static readonly List<Camera> s_CaptureCameras = new List<Camera>(8);

        internal static bool ShowGrid { get => s_ShowGrid; set => s_ShowGrid = value; }
        internal static bool ShowGizmos { get => s_ShowGizmos; set => s_ShowGizmos = value; }
        internal static bool RenderGameViewInEditMode { get; set; }
        internal static Vector3 Pivot { get => s_Pivot; set => s_Pivot = value; }
        internal static float PivotDistance { get => s_PivotDistance; set => s_PivotDistance = Mathf.Clamp(value, 0.25f, 5000f); }

        internal static bool IsEditorCamera(Camera camera) =>
            camera != null && ReferenceEquals(camera, s_Camera);

        internal static bool IsRenderingEditorCamera(Camera camera) =>
            s_RenderingEditCamera && ReferenceEquals(camera, s_Camera);

        internal static string CurrentToolName() => Tools.current switch
        {
            Tool.View => "view",
            Tool.Move => "move",
            Tool.Rotate => "rotate",
            Tool.Scale => "scale",
            Tool.Rect => "rect",
            Tool.Transform => "transform",
            _ => "move",
        };

        internal static bool SetToolByName(string name)
        {
            if (string.IsNullOrWhiteSpace(name)) return false;
            switch (name.Trim().ToLowerInvariant())
            {
                case "view":
                case "hand":
                    Tools.current = Tool.View;
                    return true;
                case "move":
                case "translate":
                    Tools.current = Tool.Move;
                    return true;
                case "rotate":
                    Tools.current = Tool.Rotate;
                    return true;
                case "scale":
                    Tools.current = Tool.Scale;
                    return true;
                case "rect":
                    Tools.current = Tool.Rect;
                    return true;
                case "transform":
                    Tools.current = Tool.Transform;
                    return true;
                default:
                    return false;
            }
        }

        internal static string CurrentPivotSpaceName() =>
            Tools.pivotRotation == PivotRotation.Global ? "global" : "local";

        internal static bool SetPivotSpaceByName(string name)
        {
            if (string.IsNullOrWhiteSpace(name)) return false;
            switch (name.Trim().ToLowerInvariant())
            {
                case "local":
                    Tools.pivotRotation = PivotRotation.Local;
                    return true;
                case "global":
                case "world":
                    Tools.pivotRotation = PivotRotation.Global;
                    return true;
                default:
                    return false;
            }
        }

        internal static void SyncFromCameraTransform()
        {
            if (s_Camera == null || s_Camera.m_Destroyed) return;
            var t = s_Camera.transform;
            ExtractYawPitch(t.rotation, out s_Yaw, out s_Pitch);
            s_PivotDistance = Mathf.Clamp(s_PivotDistance, 0.25f, 5000f);
            s_Pivot = t.position + t.forward * s_PivotDistance;
        }

        internal static void ExtractYawPitch(Quaternion rot, out float yaw, out float pitch)
        {
            Vector3 fwd = rot * Vector3.forward;
            float horiz = Mathf.Sqrt(fwd.x * fwd.x + fwd.z * fwd.z);
            pitch = Mathf.Clamp(-Mathf.Atan2(fwd.y, Mathf.Max(1e-5f, horiz)) * Mathf.Rad2Deg, -89f, 89f);
            yaw = Mathf.Atan2(fwd.x, fwd.z) * Mathf.Rad2Deg;
        }

        internal static void UpdatePivotFromSelection()
        {
            var selected = Selection.activeGameObject;
            if (selected == null || selected.m_Destroyed) return;
            Vector3 center = TryComputeBounds(selected, out var b) ? b.center : selected.transform.position;
            s_Pivot = center;
            if (s_Camera != null && !s_Camera.m_Destroyed)
                s_PivotDistance = Mathf.Clamp(Vector3.Distance(s_Camera.transform.position, s_Pivot), 0.25f, 5000f);
        }

        internal static Camera EnsureCamera()
        {
            if (s_Camera != null && !s_Camera.m_Destroyed && s_CameraObject != null && !s_CameraObject.m_Destroyed)
                return s_Camera;

            s_CameraObject = new GameObject("__UnboundEditCamera");
            s_CameraObject.hideFlags = HideFlags.HideAndDontSave;
            SceneRegistry.MoveToScene(s_CameraObject, SceneRegistry.Detached);
            s_Camera = s_CameraObject.AddComponent<Camera>();
            s_Camera.hideFlags = HideFlags.HideAndDontSave;
            // Disabled so Camera.allCameras / Camera.main / Play-mode rendering never pick it up.
            s_Camera.enabled = false;
            s_Camera.clearFlags = CameraClearFlags.Skybox;
            s_Camera.backgroundColor = s_DefaultBackground;
            s_Camera.fieldOfView = 60f;
            s_Camera.orthographic = false;
            s_Camera.orthographicSize = 5f;
            s_Camera.nearClipPlane = 0.1f;
            s_Camera.farClipPlane = 1000f;
            s_CameraObject.transform.position = new Vector3(0f, 5f, -10f);
            s_CameraObject.transform.rotation = Quaternion.Euler(20f, 0f, 0f);
            s_Pivot = Vector3.zero;
            s_PivotDistance = Vector3.Distance(s_CameraObject.transform.position, s_Pivot);
            ExtractYawPitch(s_CameraObject.transform.rotation, out s_Yaw, out s_Pitch);
            return s_Camera;
        }

        internal static void RenderFrame()
        {
            if (!Native.IsReady) return;
            if (RenderGameViewInEditMode)
            {
                try { FrameBuilder.RenderEditGameView(); }
                catch (Exception e) { Debug.LogException(e); }
                return;
            }
            var cam = EnsureCamera();
            bool prev = s_RenderingEditCamera;
            s_RenderingEditCamera = true;
            try { FrameBuilder.RenderEditView(cam); }
            catch (Exception e) { Debug.LogException(e); }
            finally { s_RenderingEditCamera = prev; }
        }

        internal static void DrawOverlay(Camera camera)
        {
            if (s_ShowGrid) DrawGrid();
            if (s_ShowGizmos)
            {
                DrawGizmos();
                DrawTransformGizmoOverlay(camera);
            }
        }

        static void DrawGrid()
        {
            EnsureGridMeshes();
            Gizmos.DrawEditorWireMesh(s_GridMinor, Matrix4x4.identity, s_GridMinorColor);
            Gizmos.DrawEditorWireMesh(s_GridMajor, Matrix4x4.identity, s_GridMajorColor);
            Gizmos.DrawEditorWireMesh(s_AxisX, Matrix4x4.identity, s_AxisXColor);
            Gizmos.DrawEditorWireMesh(s_AxisZ, Matrix4x4.identity, s_AxisZColor);
        }

        static void DrawGizmos()
        {
            // Selection wireframe bounding box(es) for all selected GameObjects (zero allocations).
            var ids = Selection.CurrentIdsSpan;
            bool drewAnySelected = false;
            for (int i = 0; i < ids.Length; i++)
            {
                if (ObjectRegistry.FindById(ids[i]) is GameObject sel && !sel.m_Destroyed)
                {
                    DrawSelectionBounds(sel);
                    drewAnySelected = true;
                }
            }
            if (!drewAnySelected)
            {
                var active = Selection.activeGameObject;
                if (active != null && !active.m_Destroyed)
                    DrawSelectionBounds(active);
            }

            // Lightweight camera frustum and light markers for scene objects.
            EnsureFrustumMesh();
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
                    DrawHierarchyGizmos(root.m_Transform);
                }
            }
        }

        static void DrawSelectionBounds(GameObject selected)
        {
            if (TryComputeBounds(selected, out var bounds))
            {
                var size = bounds.size;
                if (size.sqrMagnitude < 1e-6f) size = new Vector3(0.5f, 0.5f, 0.5f);
                Gizmos.DrawEditorWireCube(bounds.center, size, s_SelectionColor);
            }
            else
            {
                Gizmos.DrawEditorWireCube(selected.transform.position, new Vector3(0.5f, 0.5f, 0.5f), s_SelectionColor);
            }
        }

        static void DrawHierarchyGizmos(Transform t)
        {
            var go = t.m_GameObject;
            if (go == null || go.m_Destroyed || !go.m_IsActive) return;
            for (int i = 0; i < go.m_Components.Count; i++)
            {
                var c = go.m_Components[i];
                if (c == null || c.m_Destroyed) continue;
                if (c is Camera cam && !ReferenceEquals(cam, s_Camera))
                {
                    var model = Matrix4x4.TRS(t.position, t.rotation, Vector3.one);
                    Gizmos.DrawEditorWireMesh(s_FrustumMesh, model, s_CameraGizmoColor);
                }
                else if (c is Light light)
                {
                    var pos = t.position;
                    Gizmos.DrawEditorWireCube(pos, new Vector3(0.3f, 0.3f, 0.3f), s_LightGizmoColor);
                    if (light.type == LightType.Directional || light.type == LightType.Spot)
                        Gizmos.DrawEditorLine(pos, pos + t.forward * 1.5f, s_LightGizmoColor);
                }
            }
            for (int i = 0; i < t.m_Children.Count; i++)
                DrawHierarchyGizmos(t.m_Children[i]);
        }

        static void EnsureGridMeshes()
        {
            if (s_GridMinor != null && !s_GridMinor.m_Destroyed) return;
            const int halfExtent = 20;
            var minorVerts = new List<Vector3>();
            var majorVerts = new List<Vector3>();
            for (int i = -halfExtent; i <= halfExtent; i++)
            {
                if (i == 0) continue;
                var list = (i % 5 == 0) ? majorVerts : minorVerts;
                list.Add(new Vector3(i, 0f, -halfExtent));
                list.Add(new Vector3(i, 0f, halfExtent));
                list.Add(new Vector3(-halfExtent, 0f, i));
                list.Add(new Vector3(halfExtent, 0f, i));
            }
            s_GridMinor = BuildLineMesh(minorVerts);
            s_GridMajor = BuildLineMesh(majorVerts);
            s_AxisX = BuildLineMesh(new List<Vector3> { new Vector3(-halfExtent, 0f, 0f), new Vector3(halfExtent, 0f, 0f) });
            s_AxisZ = BuildLineMesh(new List<Vector3> { new Vector3(0f, 0f, -halfExtent), new Vector3(0f, 0f, halfExtent) });
        }

        static void EnsureFrustumMesh()
        {
            if (s_FrustumMesh != null && !s_FrustumMesh.m_Destroyed) return;
            float n = 0.25f, f = 1.25f, hn = 0.12f, hf = 0.6f, wn = 0.18f, wf = 0.9f;
            var n0 = new Vector3(-wn, -hn, n);
            var n1 = new Vector3(wn, -hn, n);
            var n2 = new Vector3(wn, hn, n);
            var n3 = new Vector3(-wn, hn, n);
            var f0 = new Vector3(-wf, -hf, f);
            var f1 = new Vector3(wf, -hf, f);
            var f2 = new Vector3(wf, hf, f);
            var f3 = new Vector3(-wf, hf, f);
            var verts = new List<Vector3>
            {
                n0, n1, n1, n2, n2, n3, n3, n0,
                f0, f1, f1, f2, f2, f3, f3, f0,
                n0, f0, n1, f1, n2, f2, n3, f3,
            };
            s_FrustumMesh = BuildLineMesh(verts);
        }

        static Mesh BuildLineMesh(List<Vector3> verts)
        {
            var mesh = new Mesh { hideFlags = HideFlags.HideAndDontSave };
            mesh.vertices = verts.ToArray();
            var indices = new int[verts.Count];
            for (int i = 0; i < indices.Length; i++) indices[i] = i;
            mesh.SetIndices(indices, MeshTopology.Lines, 0);
            mesh.UpdateBounds();
            return mesh;
        }

        internal static bool TryComputeBounds(GameObject root, out Bounds bounds) =>
            TryComputeBounds(root, includeChildren: true, includeRenderers: true, includeColliders: true,
                includeInactive: true, out bounds, out _);

        internal static bool TryComputeBounds(
            GameObject root,
            bool includeChildren,
            bool includeRenderers,
            bool includeColliders,
            bool includeInactive,
            out Bounds bounds,
            out int sourceCount)
        {
            bounds = default;
            sourceCount = 0;
            if (root == null || root.m_Destroyed) return false;
            if (!includeInactive && !root.activeInHierarchy) return false;
            bool hasBounds = false;
            AccumulateBounds(root.m_Transform, includeChildren, includeRenderers, includeColliders, includeInactive,
                ref bounds, ref hasBounds, ref sourceCount);
            return hasBounds;
        }

        internal static Bounds ComputeColliderBounds(Collider col)
        {
            if (col == null || col.m_Destroyed) return default;
            var local = col.LocalBounds();
            if (local.size.sqrMagnitude <= 1e-12f)
                return col.bounds;
            var m = col.transform.localToWorldMatrix;
            var center = m.MultiplyPoint3x4(local.center);
            var e = local.extents;
            var extents = new Vector3(
                Mathf.Abs(m.m00) * e.x + Mathf.Abs(m.m01) * e.y + Mathf.Abs(m.m02) * e.z,
                Mathf.Abs(m.m10) * e.x + Mathf.Abs(m.m11) * e.y + Mathf.Abs(m.m12) * e.z,
                Mathf.Abs(m.m20) * e.x + Mathf.Abs(m.m21) * e.y + Mathf.Abs(m.m22) * e.z);
            return new Bounds(center, extents * 2f);
        }

        static void AccumulateBounds(
            Transform t,
            bool includeChildren,
            bool includeRenderers,
            bool includeColliders,
            bool includeInactive,
            ref Bounds bounds,
            ref bool hasBounds,
            ref int sourceCount)
        {
            var go = t.m_GameObject;
            if (go == null || go.m_Destroyed) return;
            if (!includeInactive && !go.m_IsActive) return;

            for (int i = 0; i < go.m_Components.Count; i++)
            {
                var c = go.m_Components[i];
                if (c == null || c.m_Destroyed) continue;
                Bounds b;
                if (includeRenderers && c is Renderer r && (includeInactive || r.enabled))
                {
                    b = r.bounds;
                }
                else if (includeColliders && c is Collider col && (includeInactive || col.enabled))
                {
                    b = ComputeColliderBounds(col);
                }
                else if (includeColliders && c is Collider2D col2d && (includeInactive || col2d.enabled))
                {
                    b = col2d.bounds;
                }
                else
                {
                    continue;
                }
                if (!IsFinite(b.center) || !IsFinite(b.size)) continue;
                if (!hasBounds) { bounds = b; hasBounds = true; }
                else bounds.Encapsulate(b);
                sourceCount++;
            }

            if (includeChildren)
            {
                for (int i = 0; i < t.m_Children.Count; i++)
                    AccumulateBounds(t.m_Children[i], includeChildren, includeRenderers, includeColliders, includeInactive,
                        ref bounds, ref hasBounds, ref sourceCount);
            }
        }

        internal static void Focus(GameObject target, Vector3? point, float? distance, Vector3? eulerAngles)
        {
            var cam = EnsureCamera();
            Vector3 center;
            float radius = 1f;
            if (target != null && !target.m_Destroyed)
            {
                if (TryComputeBounds(target, out var bounds))
                {
                    center = bounds.center;
                    radius = Mathf.Max(0.5f, bounds.extents.magnitude);
                }
                else
                {
                    center = target.transform.position;
                }
            }
            else if (point.HasValue)
            {
                center = point.Value;
            }
            else
            {
                center = Vector3.zero;
            }

            Quaternion rot = eulerAngles.HasValue
                ? Quaternion.Euler(eulerAngles.Value)
                : cam.transform.rotation;
            float dist;
            if (distance.HasValue && distance.Value > 0f)
            {
                dist = distance.Value;
            }
            else if (cam.orthographic)
            {
                cam.orthographicSize = Mathf.Max(0.5f, radius * 1.25f);
                dist = Mathf.Max(5f, radius * 3f);
            }
            else
            {
                float halfFovRad = Mathf.Deg2Rad * Mathf.Clamp(cam.fieldOfView, 5f, 170f) * 0.5f;
                dist = Mathf.Max(1.5f, (radius * 1.35f) / Mathf.Sin(halfFovRad));
            }
            cam.transform.rotation = rot;
            cam.transform.position = center - (rot * Vector3.forward) * dist;
            s_Pivot = center;
            s_PivotDistance = Mathf.Clamp(dist, 0.25f, 5000f);
            ExtractYawPitch(rot, out s_Yaw, out s_Pitch);
        }

        /// <summary>Captures a PNG screenshot from <c>editor_camera</c>, <c>game_view</c>, or a
        /// specific scene camera at the requested resolution.</summary>
        internal static byte[] CaptureScreenshotPng(
            string source,
            Camera explicitCamera,
            int width,
            int height,
            string savePath,
            out string resolvedSource,
            out string error)
        {
            error = null;
            resolvedSource = string.IsNullOrEmpty(source) ? "editor_camera" : source;
            if (!Native.IsReady)
            {
                error = "Graphics runtime is not ready.";
                return null;
            }
            width = Math.Clamp(width > 0 ? width : Math.Max(Screen.width, 640), 16, 4096);
            height = Math.Clamp(height > 0 ? height : Math.Max(Screen.height, 360), 16, 4096);

            s_CaptureCameras.Clear();
            bool drawOverlayCanvases = false;
            bool isEditorCam = false;
            switch (resolvedSource)
            {
                case "editor_camera":
                    s_CaptureCameras.Add(EnsureCamera());
                    isEditorCam = true;
                    break;
                case "game_view":
                {
                    var active = Camera.CollectActive();
                    for (int i = 0; i < active.Count; i++)
                    {
                        var c = active[i];
                        if (c != null && !c.RendersOffscreen && c.targetDisplay == 0)
                            s_CaptureCameras.Add(c);
                    }
                    s_CaptureCameras.Sort((a, b) => a.depth.CompareTo(b.depth));
                    drawOverlayCanvases = true;
                    break;
                }
                case "camera":
                    if (explicitCamera == null || explicitCamera.m_Destroyed)
                    {
                        error = "Requested camera was not found or has been destroyed.";
                        return null;
                    }
                    s_CaptureCameras.Add(explicitCamera);
                    break;
                default:
                    error = $"Unknown screenshot source '{resolvedSource}'. Expected 'editor_camera', 'game_view', or 'camera'.";
                    return null;
            }

            var rt = RenderTexture.GetTemporary(width, height, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            bool prevEdit = s_RenderingEditCamera;
            if (isEditorCam) s_RenderingEditCamera = true;
            try
            {
                FrameBuilder.RenderCamerasToTarget(s_CaptureCameras, rt, drawOverlayCanvases);
                var rgba = Native.ReadPixels(rt.EnsureCreated(), 0, 0, width, height, false);
                if (rgba == null || rgba.Length != width * height * 4)
                {
                    error = "GPU readback returned no pixel data (is the GPU backend initialized?).";
                    return null;
                }
                var tex = new Texture2D(width, height, TextureFormat.RGBA32, mipChain: false, linear: true);
                try
                {
                    tex.LoadRawTextureData(rgba);
                    var png = tex.EncodeToPNG();
                    if (png == null || png.Length == 0)
                    {
                        error = "Failed to encode screenshot to PNG.";
                        return null;
                    }
                    if (!string.IsNullOrEmpty(savePath))
                    {
                        var full = Path.GetFullPath(savePath);
                        var dir = Path.GetDirectoryName(full);
                        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
                        File.WriteAllBytes(full, png);
                    }
                    return png;
                }
                finally
                {
                    Object.DestroyImmediate(tex);
                }
            }
            finally
            {
                s_RenderingEditCamera = prevEdit;
                s_CaptureCameras.Clear();
                RenderTexture.ReleaseTemporary(rt);
            }
        }
    }
}
