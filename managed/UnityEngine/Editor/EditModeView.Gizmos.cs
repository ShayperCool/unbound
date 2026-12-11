using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

namespace Unbound.Runtime
{
    internal static partial class EditModeView
    {
        internal enum GizmoHandle
        {
            None = 0,
            AxisX = 1,
            AxisY = 2,
            AxisZ = 3,
            PlaneXY = 4,
            PlaneXZ = 5,
            PlaneYZ = 6,
            Center = 7,
        }

        struct DragTargetState
        {
            internal Transform Transform;
            internal Vector3 StartPos;
            internal Quaternion StartRot;
            internal Vector3 StartScale;
            internal Vector3 StartLocalPos;
            internal Quaternion StartLocalRot;
            internal Vector3 StartLocalScale;
            internal Vector3 FinalPos;
            internal Quaternion FinalRot;
            internal Vector3 FinalScale;
        }

        const float GizmoScreenHeightFraction = 0.16f;
        const float GizmoPickThresholdPx = 14f;
        const float AxisDeadZoneFraction = 0.14f;
        const float MinAxisScreenLengthPxSq = 64f; // 8 px minimum projected length
        const float PlaneHandleMin = 0.22f;
        const float PlaneHandleMax = 0.48f;
        const int RingSegments = 48;

        static readonly Color s_GizmoRed = new Color(0.95f, 0.22f, 0.22f, 1.0f);
        static readonly Color s_GizmoGreen = new Color(0.22f, 0.85f, 0.28f, 1.0f);
        static readonly Color s_GizmoBlue = new Color(0.24f, 0.50f, 0.98f, 1.0f);
        static readonly Color s_GizmoYellow = new Color(1.0f, 0.92f, 0.15f, 1.0f);
        static readonly Color s_GizmoCenter = new Color(0.86f, 0.86f, 0.90f, 1.0f);
        static readonly Color s_GizmoPlaneXY = new Color(0.24f, 0.50f, 0.98f, 0.36f);
        static readonly Color s_GizmoPlaneXZ = new Color(0.22f, 0.85f, 0.28f, 0.36f);
        static readonly Color s_GizmoPlaneYZ = new Color(0.95f, 0.22f, 0.22f, 0.36f);
        static readonly Color s_GizmoPlaneHighlight = new Color(1.0f, 0.92f, 0.15f, 0.58f);

        static readonly Quaternion s_RotToX = Quaternion.Euler(0f, 0f, -90f);
        static readonly Quaternion s_RotToY = Quaternion.identity;
        static readonly Quaternion s_RotToZ = Quaternion.Euler(90f, 0f, 0f);
        // Plane meshes live in XY by default (normal +Z).
        static readonly Quaternion s_PlaneXYRot = Quaternion.identity;
        static readonly Quaternion s_PlaneXZRot = Quaternion.Euler(90f, 0f, 0f);
        static readonly Quaternion s_PlaneYZRot = Quaternion.Euler(0f, -90f, 0f);
        // Torus mesh lies in XY plane (normal +Z).
        static readonly Quaternion s_RingXRot = Quaternion.Euler(0f, 90f, 0f);
        static readonly Quaternion s_RingYRot = Quaternion.Euler(90f, 0f, 0f);
        static readonly Quaternion s_RingZRot = Quaternion.identity;

        static readonly float[] s_RingCos = BuildRingTable(cos: true);
        static readonly float[] s_RingSin = BuildRingTable(cos: false);

        static Mesh s_ShaftMesh;
        static Mesh s_ConeMesh;
        static Mesh s_CubeTipMesh;
        static Mesh s_CenterCubeMesh;
        static Mesh s_PlaneQuadMesh;
        static Mesh s_PlaneBorderMesh;
        static Mesh s_TorusRingMesh;

        static GizmoHandle s_HoverHandle = GizmoHandle.None;
        static GizmoHandle s_ActiveHandle = GizmoHandle.None;
        static Tool s_DragTool = Tool.None;
        static Vector3 s_DragOrigin;
        static Quaternion s_DragBasis = Quaternion.identity;
        static Vector3 s_DragAxis;
        static Vector3 s_DragPlaneNormal;
        static float s_DragStartParam;
        static Vector3 s_DragStartPlaneHit;
        static Vector3 s_DragStartRingDir;
        static bool s_DragUsePlaneAngle;
        static Vector2 s_DragStartMousePos;
        static float s_DragStartGizmoSize = 1f;
        static bool s_DragModified;

        static readonly List<DragTargetState> s_DragTargets = new List<DragTargetState>(8);

        internal static GizmoHandle HoverHandle => s_HoverHandle;
        internal static GizmoHandle ActiveHandle => s_ActiveHandle;
        internal static bool IsDraggingGizmo => s_ActiveHandle != GizmoHandle.None;

        static float[] BuildRingTable(bool cos)
        {
            var table = new float[RingSegments + 1];
            for (int i = 0; i <= RingSegments; i++)
            {
                float a = (i % RingSegments) * (Mathf.PI * 2f / RingSegments);
                table[i] = cos ? Mathf.Cos(a) : Mathf.Sin(a);
            }
            return table;
        }

        internal static bool TryGetGizmoFrame(out GameObject active, out Tool tool, out Vector3 origin, out Quaternion basis)
        {
            active = Selection.activeGameObject;
            tool = Tools.current;
            origin = Vector3.zero;
            basis = Quaternion.identity;
            if (!s_ShowGizmos || active == null || active.m_Destroyed) return false;
            if (tool != Tool.Move && tool != Tool.Rotate && tool != Tool.Scale) return false;

            origin = active.transform.position;
            // Scale tool always operates along local axes (localScale).
            bool useLocal = tool == Tool.Scale || Tools.pivotRotation == PivotRotation.Local;
            basis = useLocal ? active.transform.rotation : Quaternion.identity;
            return true;
        }

        internal static float ComputeGizmoWorldSize(Camera cam, Vector3 origin)
        {
            if (cam == null || cam.m_Destroyed) return 1f;
            if (cam.orthographic)
                return Mathf.Max(0.02f, cam.orthographicSize * 0.30f);

            float depth = Vector3.Dot(origin - cam.transform.position, cam.transform.forward);
            if (depth <= cam.nearClipPlane * 0.5f) return 0f;
            float halfFovRad = Mathf.Deg2Rad * Mathf.Clamp(cam.fieldOfView, 5f, 170f) * 0.5f;
            float worldHeight = 2f * depth * Mathf.Tan(halfFovRad);
            return Mathf.Max(0.02f, worldHeight * GizmoScreenHeightFraction);
        }

        static void DrawTransformGizmoOverlay(Camera camera)
        {
            if (!TryGetGizmoFrame(out _, out var tool, out var origin, out var basis))
                return;

            float size = ComputeGizmoWorldSize(camera, origin);
            if (size <= 0f) return;

            EnsureTransformGizmoMeshes();

            // Clear depth so the 3D transform gizmo always renders cleanly on top of scene geometry
            // while still self-occluding its own arrows/rings accurately.
            GfxStream.Clear((byte)(GfxStream.ClearDepth | GfxStream.ClearStencil), Color.black);

            var scaleVec = new Vector3(size, size, size);
            GizmoHandle highlighted = s_ActiveHandle != GizmoHandle.None ? s_ActiveHandle : s_HoverHandle;

            if (tool == Tool.Move)
            {
                DrawAxisArrow(origin, basis, s_RotToX, scaleVec, highlighted == GizmoHandle.AxisX ? s_GizmoYellow : s_GizmoRed);
                DrawAxisArrow(origin, basis, s_RotToY, scaleVec, highlighted == GizmoHandle.AxisY ? s_GizmoYellow : s_GizmoGreen);
                DrawAxisArrow(origin, basis, s_RotToZ, scaleVec, highlighted == GizmoHandle.AxisZ ? s_GizmoYellow : s_GizmoBlue);

                DrawPlaneHandle(origin, basis, s_PlaneXYRot, scaleVec,
                    highlighted == GizmoHandle.PlaneXY ? s_GizmoPlaneHighlight : s_GizmoPlaneXY,
                    highlighted == GizmoHandle.PlaneXY ? s_GizmoYellow : s_GizmoBlue);
                DrawPlaneHandle(origin, basis, s_PlaneXZRot, scaleVec,
                    highlighted == GizmoHandle.PlaneXZ ? s_GizmoPlaneHighlight : s_GizmoPlaneXZ,
                    highlighted == GizmoHandle.PlaneXZ ? s_GizmoYellow : s_GizmoGreen);
                DrawPlaneHandle(origin, basis, s_PlaneYZRot, scaleVec,
                    highlighted == GizmoHandle.PlaneYZ ? s_GizmoPlaneHighlight : s_GizmoPlaneYZ,
                    highlighted == GizmoHandle.PlaneYZ ? s_GizmoYellow : s_GizmoRed);
            }
            else if (tool == Tool.Rotate)
            {
                Gizmos.DrawEditorSolidMesh(s_TorusRingMesh, Matrix4x4.TRS(origin, basis * s_RingXRot, scaleVec),
                    highlighted == GizmoHandle.AxisX ? s_GizmoYellow : s_GizmoRed, lit: false);
                Gizmos.DrawEditorSolidMesh(s_TorusRingMesh, Matrix4x4.TRS(origin, basis * s_RingYRot, scaleVec),
                    highlighted == GizmoHandle.AxisY ? s_GizmoYellow : s_GizmoGreen, lit: false);
                Gizmos.DrawEditorSolidMesh(s_TorusRingMesh, Matrix4x4.TRS(origin, basis * s_RingZRot, scaleVec),
                    highlighted == GizmoHandle.AxisZ ? s_GizmoYellow : s_GizmoBlue, lit: false);
            }
            else if (tool == Tool.Scale)
            {
                DrawScaleAxis(origin, basis, s_RotToX, scaleVec, highlighted == GizmoHandle.AxisX ? s_GizmoYellow : s_GizmoRed);
                DrawScaleAxis(origin, basis, s_RotToY, scaleVec, highlighted == GizmoHandle.AxisY ? s_GizmoYellow : s_GizmoGreen);
                DrawScaleAxis(origin, basis, s_RotToZ, scaleVec, highlighted == GizmoHandle.AxisZ ? s_GizmoYellow : s_GizmoBlue);

                Gizmos.DrawEditorSolidMesh(s_CenterCubeMesh, Matrix4x4.TRS(origin, basis, scaleVec),
                    highlighted == GizmoHandle.Center ? s_GizmoYellow : s_GizmoCenter, lit: true);
            }
        }

        static void DrawAxisArrow(Vector3 origin, Quaternion basis, Quaternion axisRot, Vector3 scaleVec, Color color)
        {
            var m = Matrix4x4.TRS(origin, basis * axisRot, scaleVec);
            Gizmos.DrawEditorSolidMesh(s_ShaftMesh, m, color, lit: false);
            Gizmos.DrawEditorSolidMesh(s_ConeMesh, m, color, lit: true);
        }

        static void DrawScaleAxis(Vector3 origin, Quaternion basis, Quaternion axisRot, Vector3 scaleVec, Color color)
        {
            var m = Matrix4x4.TRS(origin, basis * axisRot, scaleVec);
            Gizmos.DrawEditorSolidMesh(s_ShaftMesh, m, color, lit: false);
            Gizmos.DrawEditorSolidMesh(s_CubeTipMesh, m, color, lit: true);
        }

        static void DrawPlaneHandle(Vector3 origin, Quaternion basis, Quaternion planeRot, Vector3 scaleVec, Color fill, Color border)
        {
            var m = Matrix4x4.TRS(origin, basis * planeRot, scaleVec);
            Gizmos.DrawEditorSolidMesh(s_PlaneQuadMesh, m, fill, lit: false);
            Gizmos.DrawEditorWireMesh(s_PlaneBorderMesh, m, border);
        }

        // ── Pure Gizmo Math Helpers (unit-tested) ────────────────────────────────────────────

        internal static float DistancePointToSegment2D(Vector2 p, Vector2 a, Vector2 b)
        {
            Vector2 ab = b - a;
            float lenSq = ab.sqrMagnitude;
            if (lenSq < 1e-8f) return (p - a).magnitude;
            float t = Mathf.Clamp01(Vector2.Dot(p - a, ab) / lenSq);
            Vector2 closest = a + ab * t;
            return (p - closest).magnitude;
        }

        /// <summary>Computes the parameter <paramref name="param"/> along the 3D line
        /// <c>axisOrigin + param * axisDir</c> closest to <paramref name="ray"/>.</summary>
        internal static bool ComputeAxisRayParam(Ray ray, Vector3 axisOrigin, Vector3 axisDir, out float param)
        {
            param = 0f;
            float dirSq = axisDir.sqrMagnitude;
            if (dirSq < 1e-8f) return false;
            Vector3 v = axisDir / Mathf.Sqrt(dirSq);
            Vector3 u = ray.direction.normalized;
            Vector3 w0 = ray.origin - axisOrigin;

            float b = Vector3.Dot(u, v);
            float denom = 1f - b * b;
            if (denom < 1e-4f) return false;

            float d = Vector3.Dot(u, w0);
            float e = Vector3.Dot(v, w0);
            float t = (e - b * d) / denom;
            if (!float.IsFinite(t)) return false;

            param = t;
            return true;
        }

        internal static bool IntersectRayPlane(Ray ray, Vector3 planeOrigin, Vector3 planeNormal, out Vector3 hitPoint)
        {
            hitPoint = Vector3.zero;
            float denom = Vector3.Dot(ray.direction, planeNormal);
            if (Mathf.Abs(denom) < 1e-5f) return false;
            float t = Vector3.Dot(planeOrigin - ray.origin, planeNormal) / denom;
            if (!float.IsFinite(t) || t < 0f) return false;
            hitPoint = ray.origin + ray.direction * t;
            return true;
        }

        internal static bool ComputeRotateDeltaAngle(Ray ray, Vector3 origin, Vector3 axis, Vector3 startDir, out float angleDeg)
        {
            angleDeg = 0f;
            if (!IntersectRayPlane(ray, origin, axis, out var hit)) return false;
            Vector3 cur = hit - origin;
            if (cur.sqrMagnitude < 1e-6f) return false;
            cur.Normalize();
            angleDeg = Vector3.SignedAngle(startDir, cur, axis);
            return float.IsFinite(angleDeg);
        }

        internal static float ComputeScaleComponent(float startScale, float deltaNormalized)
        {
            if (Mathf.Abs(startScale) > 1e-4f)
                return startScale * (1f + deltaNormalized);
            return startScale + deltaNormalized;
        }

        // ── Gizmo Hit Testing ────────────────────────────────────────────────────────────────

        internal static GizmoHandle HitTestGizmo(Camera cam, Vector2 mousePos)
        {
            if (cam == null || cam.m_Destroyed || !IsFinite(mousePos)) return GizmoHandle.None;
            if (!TryGetGizmoFrame(out _, out var tool, out var origin, out var basis))
                return GizmoHandle.None;

            float size = ComputeGizmoWorldSize(cam, origin);
            if (size <= 0f) return GizmoHandle.None;

            Vector3 axisX = basis * Vector3.right;
            Vector3 axisY = basis * Vector3.up;
            Vector3 axisZ = basis * Vector3.forward;

            if (tool == Tool.Move)
            {
                var ray = cam.ScreenPointToRay(new Vector3(mousePos.x, mousePos.y, 0f));
                // Check planar squares first (small interior hit targets).
                GizmoHandle planeHit = HitTestMovePlanes(ray, origin, axisX, axisY, axisZ, size);
                if (planeHit != GizmoHandle.None) return planeHit;
                return HitTestAxesScreen(cam, mousePos, origin, axisX, axisY, axisZ, size * 1.05f);
            }

            if (tool == Tool.Rotate)
                return HitTestRotateRingsScreen(cam, mousePos, origin, axisX, axisY, axisZ, size);

            if (tool == Tool.Scale)
            {
                Vector3 centerSp = cam.WorldToScreenPoint(origin);
                if (centerSp.z > 0f && (mousePos - new Vector2(centerSp.x, centerSp.y)).magnitude <= GizmoPickThresholdPx)
                    return GizmoHandle.Center;
                return HitTestAxesScreen(cam, mousePos, origin, axisX, axisY, axisZ, size);
            }

            return GizmoHandle.None;
        }

        static GizmoHandle HitTestMovePlanes(Ray ray, Vector3 origin, Vector3 ax, Vector3 ay, Vector3 az, float size)
        {
            float bestT = float.PositiveInfinity;
            GizmoHandle best = GizmoHandle.None;
            float minB = PlaneHandleMin * size;
            float maxB = PlaneHandleMax * size;

            void Test(Vector3 normal, Vector3 uAxis, Vector3 vAxis, GizmoHandle handle)
            {
                if (!IntersectRayPlane(ray, origin, normal, out var hit)) return;
                Vector3 rel = hit - origin;
                float u = Vector3.Dot(rel, uAxis);
                float v = Vector3.Dot(rel, vAxis);
                if (u >= minB && u <= maxB && v >= minB && v <= maxB)
                {
                    float dist = (hit - ray.origin).sqrMagnitude;
                    if (dist < bestT) { bestT = dist; best = handle; }
                }
            }

            Test(az, ax, ay, GizmoHandle.PlaneXY);
            Test(ay, ax, az, GizmoHandle.PlaneXZ);
            Test(ax, ay, az, GizmoHandle.PlaneYZ);
            return best;
        }

        static GizmoHandle HitTestAxesScreen(Camera cam, Vector2 mousePos, Vector3 origin, Vector3 ax, Vector3 ay, Vector3 az, float length)
        {
            var view = cam.worldToCameraMatrix;
            var vp = cam.projectionMatrix * view;
            var rect = cam.pixelRect;

            float bestDist = GizmoPickThresholdPx;
            GizmoHandle best = GizmoHandle.None;
            float startOffset = length * AxisDeadZoneFraction;

            void Test(Vector3 axis, GizmoHandle handle)
            {
                if (!TryProjectToScreen(view, vp, rect, origin + axis * startOffset, out var pStart)) return;
                if (!TryProjectToScreen(view, vp, rect, origin + axis * length, out var pEnd)) return;
                if ((pEnd - pStart).sqrMagnitude < MinAxisScreenLengthPxSq) return;
                float d = DistancePointToSegment2D(mousePos, pStart, pEnd);
                if (d < bestDist)
                {
                    bestDist = d;
                    best = handle;
                }
            }

            Test(ax, GizmoHandle.AxisX);
            Test(ay, GizmoHandle.AxisY);
            Test(az, GizmoHandle.AxisZ);
            return best;
        }

        static GizmoHandle HitTestRotateRingsScreen(Camera cam, Vector2 mousePos, Vector3 origin, Vector3 ax, Vector3 ay, Vector3 az, float radius)
        {
            var view = cam.worldToCameraMatrix;
            var vp = cam.projectionMatrix * view;
            var rect = cam.pixelRect;

            float bestDist = GizmoPickThresholdPx;
            GizmoHandle best = GizmoHandle.None;

            void TestRing(Vector3 uAxis, Vector3 vAxis, GizmoHandle handle)
            {
                Vector3 prevW = origin + uAxis * radius;
                bool prevValid = TryProjectToScreen(view, vp, rect, prevW, out var prevSp);
                for (int i = 1; i <= RingSegments; i++)
                {
                    Vector3 curW = origin + (uAxis * s_RingCos[i] + vAxis * s_RingSin[i]) * radius;
                    bool curValid = TryProjectToScreen(view, vp, rect, curW, out var curSp);
                    if (prevValid && curValid)
                    {
                        float d = DistancePointToSegment2D(mousePos, prevSp, curSp);
                        if (d < bestDist)
                        {
                            bestDist = d;
                            best = handle;
                        }
                    }
                    prevSp = curSp;
                    prevValid = curValid;
                }
            }

            TestRing(ay, az, GizmoHandle.AxisX);
            TestRing(ax, az, GizmoHandle.AxisY);
            TestRing(ax, ay, GizmoHandle.AxisZ);
            return best;
        }

        static bool TryProjectToScreen(in Matrix4x4 view, in Matrix4x4 vp, in Rect pixelRect, Vector3 worldPos, out Vector2 screenPos)
        {
            float depth = -(view.m20 * worldPos.x + view.m21 * worldPos.y + view.m22 * worldPos.z + view.m23);
            if (depth <= 0f)
            {
                screenPos = default;
                return false;
            }
            float cw = vp.m30 * worldPos.x + vp.m31 * worldPos.y + vp.m32 * worldPos.z + vp.m33;
            if (Mathf.Approximately(cw, 0f))
            {
                screenPos = new Vector2(pixelRect.x + 0.5f * pixelRect.width, pixelRect.y + 0.5f * pixelRect.height);
                return true;
            }
            float cx = vp.m00 * worldPos.x + vp.m01 * worldPos.y + vp.m02 * worldPos.z + vp.m03;
            float cy = vp.m10 * worldPos.x + vp.m11 * worldPos.y + vp.m12 * worldPos.z + vp.m13;
            float vx = (cx / cw) * 0.5f + 0.5f;
            float vy = (cy / cw) * 0.5f + 0.5f;
            screenPos = new Vector2(pixelRect.x + vx * pixelRect.width, pixelRect.y + vy * pixelRect.height);
            return IsFinite(screenPos);
        }

        // ── Gizmo Drag Lifecycle & Grouped Undo ──────────────────────────────────────────────

        internal static bool BeginGizmoDrag(Camera cam, Vector2 mousePos, GizmoHandle handle)
        {
            if (handle == GizmoHandle.None || cam == null || cam.m_Destroyed || !IsFinite(mousePos)) return false;
            if (!TryGetGizmoFrame(out var active, out var tool, out var origin, out var basis))
                return false;

            float size = ComputeGizmoWorldSize(cam, origin);
            if (size <= 0f) return false;

            CollectDragTargets(active);
            if (s_DragTargets.Count == 0) return false;

            var ray = cam.ScreenPointToRay(new Vector3(mousePos.x, mousePos.y, 0f));
            Vector3 ax = basis * Vector3.right;
            Vector3 ay = basis * Vector3.up;
            Vector3 az = basis * Vector3.forward;

            s_ActiveHandle = handle;
            s_DragTool = tool;
            s_DragOrigin = origin;
            s_DragBasis = basis;
            s_DragStartMousePos = mousePos;
            s_DragStartGizmoSize = size;
            s_DragModified = false;
            s_DragUsePlaneAngle = false;

            if (tool == Tool.Move)
            {
                if (handle is GizmoHandle.AxisX or GizmoHandle.AxisY or GizmoHandle.AxisZ)
                {
                    s_DragAxis = handle == GizmoHandle.AxisX ? ax : handle == GizmoHandle.AxisY ? ay : az;
                    if (!ComputeAxisRayParam(ray, origin, s_DragAxis, out s_DragStartParam))
                    {
                        CancelGizmoDrag();
                        return false;
                    }
                }
                else
                {
                    s_DragPlaneNormal = handle == GizmoHandle.PlaneXY ? az : handle == GizmoHandle.PlaneXZ ? ay : ax;
                    if (!IntersectRayPlane(ray, origin, s_DragPlaneNormal, out s_DragStartPlaneHit))
                    {
                        CancelGizmoDrag();
                        return false;
                    }
                }
            }
            else if (tool == Tool.Rotate)
            {
                s_DragAxis = handle == GizmoHandle.AxisX ? ax : handle == GizmoHandle.AxisY ? ay : az;
                if (Mathf.Abs(Vector3.Dot(ray.direction, s_DragAxis)) >= 0.08f
                    && IntersectRayPlane(ray, origin, s_DragAxis, out var hit)
                    && (hit - origin).sqrMagnitude > 1e-6f)
                {
                    s_DragStartRingDir = (hit - origin).normalized;
                    s_DragUsePlaneAngle = true;
                }
            }
            else if (tool == Tool.Scale)
            {
                if (handle is GizmoHandle.AxisX or GizmoHandle.AxisY or GizmoHandle.AxisZ)
                {
                    s_DragAxis = handle == GizmoHandle.AxisX ? ax : handle == GizmoHandle.AxisY ? ay : az;
                    if (!ComputeAxisRayParam(ray, origin, s_DragAxis, out s_DragStartParam))
                    {
                        CancelGizmoDrag();
                        return false;
                    }
                }
            }

            return true;
        }

        static void CollectDragTargets(GameObject active)
        {
            s_DragTargets.Clear();
            var ids = Selection.CurrentIdsSpan;
            for (int i = 0; i < ids.Length; i++)
            {
                if (ObjectRegistry.FindById(ids[i]) is GameObject go && !go.m_Destroyed)
                {
                    // Skip if an ancestor is also selected so parent+child don't double-translate.
                    if (HasSelectedAncestor(go.transform)) continue;
                    var t = go.transform;
                    s_DragTargets.Add(new DragTargetState
                    {
                        Transform = t,
                        StartPos = t.position,
                        StartRot = t.rotation,
                        StartScale = t.localScale,
                        StartLocalPos = t.localPosition,
                        StartLocalRot = t.localRotation,
                        StartLocalScale = t.localScale,
                        FinalPos = t.position,
                        FinalRot = t.rotation,
                        FinalScale = t.localScale,
                    });
                }
            }
            if (s_DragTargets.Count == 0 && active != null && !active.m_Destroyed)
            {
                var t = active.transform;
                s_DragTargets.Add(new DragTargetState
                {
                    Transform = t,
                    StartPos = t.position,
                    StartRot = t.rotation,
                    StartScale = t.localScale,
                    StartLocalPos = t.localPosition,
                    StartLocalRot = t.localRotation,
                    StartLocalScale = t.localScale,
                    FinalPos = t.position,
                    FinalRot = t.rotation,
                    FinalScale = t.localScale,
                });
            }
        }

        static bool HasSelectedAncestor(Transform t)
        {
            for (var p = t.parent; p != null; p = p.parent)
            {
                if (p.gameObject != null && Selection.Contains(p.gameObject))
                    return true;
            }
            return false;
        }

        internal static void UpdateGizmoDrag(Camera cam, Vector2 mousePos)
        {
            if (s_ActiveHandle == GizmoHandle.None || cam == null || cam.m_Destroyed || !IsFinite(mousePos)) return;
            if (s_DragTargets.Count == 0) { CancelGizmoDrag(); return; }

            var ray = cam.ScreenPointToRay(new Vector3(mousePos.x, mousePos.y, 0f));

            if (s_DragTool == Tool.Move)
            {
                Vector3 delta = Vector3.zero;
                if (s_ActiveHandle is GizmoHandle.AxisX or GizmoHandle.AxisY or GizmoHandle.AxisZ)
                {
                    if (!ComputeAxisRayParam(ray, s_DragOrigin, s_DragAxis, out float curParam)) return;
                    delta = s_DragAxis * (curParam - s_DragStartParam);
                }
                else
                {
                    if (!IntersectRayPlane(ray, s_DragOrigin, s_DragPlaneNormal, out var curHit)) return;
                    delta = curHit - s_DragStartPlaneHit;
                }
                if (!IsFinite(delta)) return;
                if (delta.sqrMagnitude > 1e-10f) s_DragModified = true;
                for (int i = 0; i < s_DragTargets.Count; i++)
                {
                    var st = s_DragTargets[i];
                    if (st.Transform == null || st.Transform.m_Destroyed) continue;
                    st.FinalPos = st.StartPos + delta;
                    st.Transform.position = st.FinalPos;
                    s_DragTargets[i] = st;
                }
            }
            else if (s_DragTool == Tool.Rotate)
            {
                float angleDeg;
                if (s_DragUsePlaneAngle)
                {
                    if (!ComputeRotateDeltaAngle(ray, s_DragOrigin, s_DragAxis, s_DragStartRingDir, out angleDeg))
                        return;
                }
                else
                {
                    angleDeg = (mousePos.x - s_DragStartMousePos.x) * 0.5f;
                }

                if (!float.IsFinite(angleDeg)) return;
                if (Mathf.Abs(angleDeg) > 1e-4f) s_DragModified = true;
                Quaternion deltaRot = Quaternion.AngleAxis(angleDeg, s_DragAxis);
                for (int i = 0; i < s_DragTargets.Count; i++)
                {
                    var st = s_DragTargets[i];
                    if (st.Transform == null || st.Transform.m_Destroyed) continue;
                    st.FinalRot = deltaRot * st.StartRot;
                    st.Transform.rotation = st.FinalRot;
                    if (s_DragTargets.Count > 1)
                    {
                        st.FinalPos = s_DragOrigin + deltaRot * (st.StartPos - s_DragOrigin);
                        st.Transform.position = st.FinalPos;
                    }
                    s_DragTargets[i] = st;
                }
            }
            else if (s_DragTool == Tool.Scale)
            {
                if (s_ActiveHandle == GizmoHandle.Center)
                {
                    float normDelta = (mousePos.x - s_DragStartMousePos.x) * 0.01f;
                    if (!float.IsFinite(normDelta)) return;
                    if (Mathf.Abs(normDelta) > 1e-4f) s_DragModified = true;
                    for (int i = 0; i < s_DragTargets.Count; i++)
                    {
                        var st = s_DragTargets[i];
                        if (st.Transform == null || st.Transform.m_Destroyed) continue;
                        Vector3 s = st.StartScale;
                        s.x = ComputeScaleComponent(s.x, normDelta);
                        s.y = ComputeScaleComponent(s.y, normDelta);
                        s.z = ComputeScaleComponent(s.z, normDelta);
                        if (!IsFinite(s)) continue;
                        st.FinalScale = s;
                        st.Transform.localScale = st.FinalScale;
                        s_DragTargets[i] = st;
                    }
                }
                else
                {
                    if (!ComputeAxisRayParam(ray, s_DragOrigin, s_DragAxis, out float curParam)) return;
                    float normDelta = (curParam - s_DragStartParam) / Mathf.Max(0.05f, s_DragStartGizmoSize);
                    if (!float.IsFinite(normDelta)) return;
                    if (Mathf.Abs(normDelta) > 1e-4f) s_DragModified = true;
                    for (int i = 0; i < s_DragTargets.Count; i++)
                    {
                        var st = s_DragTargets[i];
                        if (st.Transform == null || st.Transform.m_Destroyed) continue;
                        Vector3 s = st.StartScale;
                        if (s_ActiveHandle == GizmoHandle.AxisX) s.x = ComputeScaleComponent(s.x, normDelta);
                        else if (s_ActiveHandle == GizmoHandle.AxisY) s.y = ComputeScaleComponent(s.y, normDelta);
                        else if (s_ActiveHandle == GizmoHandle.AxisZ) s.z = ComputeScaleComponent(s.z, normDelta);
                        if (!IsFinite(s)) continue;
                        st.FinalScale = s;
                        st.Transform.localScale = st.FinalScale;
                        s_DragTargets[i] = st;
                    }
                }
            }
        }

        internal static void EndGizmoDrag()
        {
            if (s_ActiveHandle == GizmoHandle.None) return;

            if (s_DragModified && s_DragTargets.Count > 0)
            {
                string undoName = s_DragTool switch
                {
                    Tool.Move => "Move",
                    Tool.Rotate => "Rotate",
                    Tool.Scale => "Scale",
                    _ => "Transform",
                };

                bool multiTarget = s_DragTargets.Count > 1;
                // Temporarily restore start local state so a single grouped Undo record captures the
                // exact pre-drag state without injecting world->local drift on zero/skewed parents.
                for (int i = 0; i < s_DragTargets.Count; i++)
                {
                    var st = s_DragTargets[i];
                    if (st.Transform == null || st.Transform.m_Destroyed) continue;
                    if (s_DragTool == Tool.Move)
                    {
                        st.Transform.localPosition = st.StartLocalPos;
                    }
                    else if (s_DragTool == Tool.Rotate)
                    {
                        st.Transform.localRotation = st.StartLocalRot;
                        if (multiTarget) st.Transform.localPosition = st.StartLocalPos;
                    }
                    else if (s_DragTool == Tool.Scale)
                    {
                        st.Transform.localScale = st.StartLocalScale;
                    }
                }

                Undo.IncrementCurrentGroup();
                int group = Undo.GetCurrentGroup();
                for (int i = 0; i < s_DragTargets.Count; i++)
                {
                    var st = s_DragTargets[i];
                    if (st.Transform == null || st.Transform.m_Destroyed) continue;
                    Undo.RecordObject(st.Transform, undoName);
                }

                for (int i = 0; i < s_DragTargets.Count; i++)
                {
                    var st = s_DragTargets[i];
                    if (st.Transform == null || st.Transform.m_Destroyed) continue;
                    if (s_DragTool == Tool.Move)
                    {
                        st.Transform.position = st.FinalPos;
                    }
                    else if (s_DragTool == Tool.Rotate)
                    {
                        st.Transform.rotation = st.FinalRot;
                        if (multiTarget) st.Transform.position = st.FinalPos;
                    }
                    else if (s_DragTool == Tool.Scale)
                    {
                        st.Transform.localScale = st.FinalScale;
                    }
                    EditorUtility.SetDirty(st.Transform);
                    var go = st.Transform.m_GameObject;
                    if (go != null && !go.m_Destroyed)
                    {
                        var sceneData = SceneRegistry.Get(go.m_Scene);
                        if (sceneData != null && !sceneData.IsPreview && !EditorSession.IsPlaying)
                            EditorSceneManager.MarkSceneDirty(go.scene);
                    }
                }

                Undo.SetCurrentGroupName(undoName);
                Undo.CollapseUndoOperations(group);
                UpdatePivotFromSelection();
            }

            s_ActiveHandle = GizmoHandle.None;
            s_DragTool = Tool.None;
            s_DragModified = false;
            s_DragTargets.Clear();
        }

        internal static void CancelGizmoDrag()
        {
            s_ActiveHandle = GizmoHandle.None;
            s_HoverHandle = GizmoHandle.None;
            s_DragTool = Tool.None;
            s_DragModified = false;
            s_DragTargets.Clear();
        }

        // ── Procedural Cached Gizmo Meshes (built once, zero per-frame allocations) ─────────

        static void EnsureTransformGizmoMeshes()
        {
            if (s_ShaftMesh == null || s_ShaftMesh.m_Destroyed)
                s_ShaftMesh = BuildCylinderY(radius: 0.026f, y0: 0f, y1: 0.80f, segments: 12);
            if (s_ConeMesh == null || s_ConeMesh.m_Destroyed)
                s_ConeMesh = BuildConeY(radius: 0.085f, y0: 0.78f, y1: 1.05f, segments: 14);
            if (s_CubeTipMesh == null || s_CubeTipMesh.m_Destroyed)
                s_CubeTipMesh = BuildBox(new Vector3(0f, 0.90f, 0f), new Vector3(0.14f, 0.14f, 0.14f));
            if (s_CenterCubeMesh == null || s_CenterCubeMesh.m_Destroyed)
                s_CenterCubeMesh = BuildBox(Vector3.zero, new Vector3(0.18f, 0.18f, 0.18f));
            if (s_PlaneQuadMesh == null || s_PlaneQuadMesh.m_Destroyed)
                s_PlaneQuadMesh = BuildDoubleSidedQuadXY(PlaneHandleMin, PlaneHandleMax);
            if (s_PlaneBorderMesh == null || s_PlaneBorderMesh.m_Destroyed)
                s_PlaneBorderMesh = BuildQuadBorderXY(PlaneHandleMin, PlaneHandleMax);
            if (s_TorusRingMesh == null || s_TorusRingMesh.m_Destroyed)
                s_TorusRingMesh = BuildTorusXY(majorRadius: 1.0f, minorRadius: 0.024f, majorSegs: RingSegments, minorSegs: 6);
        }

        static Mesh BuildCylinderY(float radius, float y0, float y1, int segments)
        {
            var verts = new Vector3[segments * 2];
            var norms = new Vector3[segments * 2];
            var tris = new int[segments * 6];
            for (int i = 0; i < segments; i++)
            {
                float a = i * (Mathf.PI * 2f / segments);
                float c = Mathf.Cos(a), s = Mathf.Sin(a);
                var n = new Vector3(c, 0f, s);
                verts[i * 2] = new Vector3(c * radius, y0, s * radius);
                verts[i * 2 + 1] = new Vector3(c * radius, y1, s * radius);
                norms[i * 2] = n;
                norms[i * 2 + 1] = n;

                int next = (i + 1) % segments;
                int ti = i * 6;
                tris[ti] = i * 2;
                tris[ti + 1] = i * 2 + 1;
                tris[ti + 2] = next * 2 + 1;
                tris[ti + 3] = i * 2;
                tris[ti + 4] = next * 2 + 1;
                tris[ti + 5] = next * 2;
            }
            var mesh = new Mesh { hideFlags = HideFlags.HideAndDontSave, vertices = verts, normals = norms, triangles = tris };
            mesh.UpdateBounds();
            return mesh;
        }

        static Mesh BuildConeY(float radius, float y0, float y1, int segments)
        {
            // Side vertices + base cap.
            var verts = new List<Vector3>(segments * 3 + 2);
            var norms = new List<Vector3>(segments * 3 + 2);
            var tris = new List<int>(segments * 6);

            float slopeY = radius / Mathf.Max(1e-4f, y1 - y0);
            for (int i = 0; i < segments; i++)
            {
                float a0 = i * (Mathf.PI * 2f / segments);
                float a1 = (i + 1) * (Mathf.PI * 2f / segments);
                float am = (a0 + a1) * 0.5f;
                var n0 = new Vector3(Mathf.Cos(a0), slopeY, Mathf.Sin(a0)).normalized;
                var n1 = new Vector3(Mathf.Cos(a1), slopeY, Mathf.Sin(a1)).normalized;
                var nm = new Vector3(Mathf.Cos(am), slopeY, Mathf.Sin(am)).normalized;

                int idx = verts.Count;
                verts.Add(new Vector3(0f, y1, 0f)); norms.Add(nm);
                verts.Add(new Vector3(Mathf.Cos(a1) * radius, y0, Mathf.Sin(a1) * radius)); norms.Add(n1);
                verts.Add(new Vector3(Mathf.Cos(a0) * radius, y0, Mathf.Sin(a0) * radius)); norms.Add(n0);
                tris.Add(idx); tris.Add(idx + 1); tris.Add(idx + 2);
            }

            int baseCenter = verts.Count;
            verts.Add(new Vector3(0f, y0, 0f));
            norms.Add(Vector3.down);
            for (int i = 0; i < segments; i++)
            {
                float a = i * (Mathf.PI * 2f / segments);
                verts.Add(new Vector3(Mathf.Cos(a) * radius, y0, Mathf.Sin(a) * radius));
                norms.Add(Vector3.down);
            }
            for (int i = 0; i < segments; i++)
            {
                int next = (i + 1) % segments;
                tris.Add(baseCenter);
                tris.Add(baseCenter + 1 + i);
                tris.Add(baseCenter + 1 + next);
            }

            var mesh = new Mesh { hideFlags = HideFlags.HideAndDontSave, vertices = verts.ToArray(), normals = norms.ToArray(), triangles = tris.ToArray() };
            mesh.UpdateBounds();
            return mesh;
        }

        static Mesh BuildBox(Vector3 center, Vector3 size)
        {
            Vector3 h = size * 0.5f;
            var verts = new Vector3[24];
            var norms = new Vector3[24];
            var tris = new int[36];
            int vi = 0, ti = 0;

            void Face(Vector3 n, Vector3 u, Vector3 v)
            {
                int b = vi;
                verts[vi] = center + n - u - v; norms[vi++] = n.normalized;
                verts[vi] = center + n + u - v; norms[vi++] = n.normalized;
                verts[vi] = center + n + u + v; norms[vi++] = n.normalized;
                verts[vi] = center + n - u + v; norms[vi++] = n.normalized;
                tris[ti++] = b; tris[ti++] = b + 2; tris[ti++] = b + 1;
                tris[ti++] = b; tris[ti++] = b + 3; tris[ti++] = b + 2;
            }

            Face(new Vector3(h.x, 0, 0), new Vector3(0, 0, h.z), new Vector3(0, h.y, 0));
            Face(new Vector3(-h.x, 0, 0), new Vector3(0, 0, -h.z), new Vector3(0, h.y, 0));
            Face(new Vector3(0, h.y, 0), new Vector3(h.x, 0, 0), new Vector3(0, 0, h.z));
            Face(new Vector3(0, -h.y, 0), new Vector3(h.x, 0, 0), new Vector3(0, 0, -h.z));
            Face(new Vector3(0, 0, h.z), new Vector3(-h.x, 0, 0), new Vector3(0, h.y, 0));
            Face(new Vector3(0, 0, -h.z), new Vector3(h.x, 0, 0), new Vector3(0, h.y, 0));

            var mesh = new Mesh { hideFlags = HideFlags.HideAndDontSave, vertices = verts, normals = norms, triangles = tris };
            mesh.UpdateBounds();
            return mesh;
        }

        static Mesh BuildDoubleSidedQuadXY(float min, float max)
        {
            var verts = new[]
            {
                new Vector3(min, min, 0f), new Vector3(max, min, 0f), new Vector3(max, max, 0f), new Vector3(min, max, 0f),
                new Vector3(min, min, 0f), new Vector3(max, min, 0f), new Vector3(max, max, 0f), new Vector3(min, max, 0f),
            };
            var norms = new[]
            {
                Vector3.forward, Vector3.forward, Vector3.forward, Vector3.forward,
                Vector3.back, Vector3.back, Vector3.back, Vector3.back,
            };
            var tris = new[]
            {
                0, 1, 2, 0, 2, 3,
                4, 6, 5, 4, 7, 6,
            };
            var mesh = new Mesh { hideFlags = HideFlags.HideAndDontSave, vertices = verts, normals = norms, triangles = tris };
            mesh.UpdateBounds();
            return mesh;
        }

        static Mesh BuildQuadBorderXY(float min, float max)
        {
            var p0 = new Vector3(min, min, 0f);
            var p1 = new Vector3(max, min, 0f);
            var p2 = new Vector3(max, max, 0f);
            var p3 = new Vector3(min, max, 0f);
            return BuildLineMesh(new List<Vector3> { p0, p1, p1, p2, p2, p3, p3, p0 });
        }

        static Mesh BuildTorusXY(float majorRadius, float minorRadius, int majorSegs, int minorSegs)
        {
            var verts = new Vector3[majorSegs * minorSegs];
            var norms = new Vector3[majorSegs * minorSegs];
            var tris = new int[majorSegs * minorSegs * 6];

            for (int i = 0; i < majorSegs; i++)
            {
                float u = i * (Mathf.PI * 2f / majorSegs);
                float cu = Mathf.Cos(u), su = Mathf.Sin(u);
                for (int j = 0; j < minorSegs; j++)
                {
                    float v = j * (Mathf.PI * 2f / minorSegs);
                    float cv = Mathf.Cos(v), sv = Mathf.Sin(v);
                    int idx = i * minorSegs + j;
                    float r = majorRadius + minorRadius * cv;
                    verts[idx] = new Vector3(r * cu, r * su, minorRadius * sv);
                    norms[idx] = new Vector3(cv * cu, cv * su, sv);
                }
            }

            int ti = 0;
            for (int i = 0; i < majorSegs; i++)
            {
                int inext = (i + 1) % majorSegs;
                for (int j = 0; j < minorSegs; j++)
                {
                    int jnext = (j + 1) % minorSegs;
                    int a = i * minorSegs + j;
                    int b = inext * minorSegs + j;
                    int c = inext * minorSegs + jnext;
                    int d = i * minorSegs + jnext;
                    tris[ti++] = a; tris[ti++] = b; tris[ti++] = c;
                    tris[ti++] = a; tris[ti++] = c; tris[ti++] = d;
                }
            }

            var mesh = new Mesh { hideFlags = HideFlags.HideAndDontSave, vertices = verts, normals = norms, triangles = tris };
            mesh.UpdateBounds();
            return mesh;
        }
    }
}
