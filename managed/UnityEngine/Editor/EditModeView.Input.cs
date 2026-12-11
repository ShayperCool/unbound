using System;
using UnityEditor;
using UnityEngine;

namespace Unbound.Runtime
{
    internal static partial class EditModeView
    {
        enum ViewportDragMode
        {
            None = 0,
            FlyLook = 1,
            Orbit = 2,
            Pan = 3,
            Gizmo = 4,
            PendingClick = 5,
        }

        const float LookSensitivityDegPerPx = 0.25f;
        const float OrbitSensitivityDegPerPx = 0.30f;
        const float BaseFlySpeed = 6f;
        const float BoostFlyMultiplier = 3f;
        const float ClickTolerancePxSq = 25f; // 5 px drag threshold
        const float DefaultPivotDistance = 11.18034f;

        static ViewportDragMode s_DragMode = ViewportDragMode.None;
        static int s_PanMouseButton = -1;
        static Vector2 s_LastMousePos;
        static bool s_HasLastMousePos;
        static Vector2 s_ClickDownPos;
        static bool s_ClickToggleMulti;

        internal static void CancelInteraction()
        {
            if (s_DragMode == ViewportDragMode.Gizmo)
                EndGizmoDrag();
            else
                CancelGizmoDrag();
            s_DragMode = ViewportDragMode.None;
            s_PanMouseButton = -1;
            s_HasLastMousePos = false;
            s_HoverHandle = GizmoHandle.None;
        }

        static bool IsFinite(Vector2 v) => float.IsFinite(v.x) && float.IsFinite(v.y);
        static bool IsFinite(Vector3 v) => float.IsFinite(v.x) && float.IsFinite(v.y) && float.IsFinite(v.z);

        // ── Pure Camera Math Helpers (unit-tested) ───────────────────────────────────────────

        internal static void ComputeFlyStep(
            Vector3 position,
            float yaw,
            float pitch,
            Vector2 mouseDelta,
            Vector3 moveAxes,
            bool boost,
            float dt,
            float pivotDistance,
            out Vector3 newPos,
            out float newYaw,
            out float newPitch,
            out Quaternion newRot)
        {
            if (!IsFinite(mouseDelta)) mouseDelta = Vector2.zero;
            if (!IsFinite(moveAxes)) moveAxes = Vector3.zero;
            if (!float.IsFinite(dt) || dt < 0f) dt = 0f;
            if (!float.IsFinite(pivotDistance) || pivotDistance < 0f) pivotDistance = DefaultPivotDistance;
            if (!float.IsFinite(yaw)) yaw = 0f;
            if (!float.IsFinite(pitch)) pitch = 0f;

            newYaw = yaw + mouseDelta.x * LookSensitivityDegPerPx;
            newPitch = Mathf.Clamp(pitch - mouseDelta.y * LookSensitivityDegPerPx, -89f, 89f);
            newRot = Quaternion.Euler(newPitch, newYaw, 0f);

            if (moveAxes.sqrMagnitude > 1e-6f && dt > 0f)
            {
                Vector3 fwd = newRot * Vector3.forward;
                Vector3 right = newRot * Vector3.right;
                Vector3 move = right * moveAxes.x + Vector3.up * moveAxes.y + fwd * moveAxes.z;
                if (move.sqrMagnitude > 1f) move.Normalize();
                float speed = Mathf.Clamp(Mathf.Max(BaseFlySpeed, pivotDistance * 0.5f), BaseFlySpeed, 30f);
                if (boost) speed *= BoostFlyMultiplier;
                newPos = position + move * (speed * dt);
            }
            else
            {
                newPos = position;
            }
        }

        internal static void ComputeOrbitStep(
            Vector3 pivot,
            float distance,
            float yaw,
            float pitch,
            Vector2 mouseDelta,
            out Vector3 newPos,
            out float newYaw,
            out float newPitch,
            out Quaternion newRot)
        {
            if (!IsFinite(mouseDelta)) mouseDelta = Vector2.zero;
            if (!float.IsFinite(distance)) distance = DefaultPivotDistance;
            if (!float.IsFinite(yaw)) yaw = 0f;
            if (!float.IsFinite(pitch)) pitch = 0f;

            newYaw = yaw + mouseDelta.x * OrbitSensitivityDegPerPx;
            newPitch = Mathf.Clamp(pitch - mouseDelta.y * OrbitSensitivityDegPerPx, -89f, 89f);
            newRot = Quaternion.Euler(newPitch, newYaw, 0f);
            float dist = Mathf.Clamp(distance, 0.25f, 5000f);
            newPos = pivot - (newRot * Vector3.forward) * dist;
        }

        internal static Vector3 ComputePanDelta(Camera cam, Vector2 mouseDelta, float pivotDistance, float viewportHeight)
        {
            if (cam == null || cam.m_Destroyed || !IsFinite(mouseDelta) || mouseDelta.sqrMagnitude < 1e-10f)
                return Vector3.zero;
            if (!float.IsFinite(pivotDistance)) pivotDistance = DefaultPivotDistance;
            if (!float.IsFinite(viewportHeight)) viewportHeight = 1f;

            float worldHeight = cam.orthographic
                ? 2f * Mathf.Max(0.05f, cam.orthographicSize)
                : 2f * Mathf.Max(0.25f, pivotDistance) * Mathf.Tan(Mathf.Clamp(cam.fieldOfView, 5f, 170f) * 0.5f * Mathf.Deg2Rad);
            float worldPerPixel = worldHeight / Mathf.Max(1f, viewportHeight);
            var t = cam.transform;
            return (-t.right * mouseDelta.x - t.up * mouseDelta.y) * worldPerPixel;
        }

        internal static void ComputeDollyZoom(
            Camera cam,
            Vector3 pivot,
            float pivotDistance,
            float scrollY,
            out Vector3 newPos,
            out float newDistance,
            out float newOrthoSize)
        {
            float safeDist = float.IsFinite(pivotDistance) ? pivotDistance : DefaultPivotDistance;
            newDistance = Mathf.Clamp(safeDist, 0.25f, 5000f);
            newOrthoSize = cam.orthographicSize;
            newPos = cam.transform.position;
            if (!float.IsFinite(scrollY) || Mathf.Abs(scrollY) < 1e-6f) return;

            if (cam.orthographic)
            {
                newOrthoSize = Mathf.Clamp(cam.orthographicSize * Mathf.Pow(0.90f, scrollY), 0.05f, 5000f);
            }
            else
            {
                float factor = Mathf.Pow(0.85f, scrollY);
                newDistance = Mathf.Clamp(newDistance * factor, 0.25f, 5000f);
                newPos = pivot - cam.transform.forward * newDistance;
            }
        }

        // ── Per-Frame Interactive Edit Input Processing (Edit mode only, zero allocs) ────────

        internal static unsafe void ProcessInput(FrameInput* input)
        {
            if (input == null || EditorSession.IsPlaying || !EditorSession.InteractiveEditMode)
                return;

            var cam = EnsureCamera();
            var camT = cam.transform;
            float dt = (float)(input->FixedStep > 0.0 ? input->FixedStep : input->RealDeltaTime);
            if (!float.IsFinite(dt) || dt < 0f) dt = 0f;
            else if (dt > 0.1f) dt = 0.1f;

            var mousePos = new Vector2(Input.mousePosition.x, Input.mousePosition.y);
            if (!IsFinite(mousePos)) mousePos = s_HasLastMousePos ? s_LastMousePos : Vector2.zero;
            Vector2 mouseDelta = s_HasLastMousePos ? (mousePos - s_LastMousePos) : Vector2.zero;
            s_LastMousePos = mousePos;
            s_HasLastMousePos = true;

            bool lmb = Input.GetMouseButton(0);
            bool lmbDown = Input.GetMouseButtonDown(0);
            bool lmbUp = Input.GetMouseButtonUp(0);
            bool rmb = Input.GetMouseButton(1);
            bool rmbDown = Input.GetMouseButtonDown(1);
            bool rmbUp = Input.GetMouseButtonUp(1);
            bool mmb = Input.GetMouseButton(2);
            bool mmbDown = Input.GetMouseButtonDown(2);
            bool mmbUp = Input.GetMouseButtonUp(2);

            bool alt = Input.GetKey(KeyCode.LeftAlt) || Input.GetKey(KeyCode.RightAlt);
            bool shift = Input.GetKey(KeyCode.LeftShift) || Input.GetKey(KeyCode.RightShift);
            bool cmdOrCtrl = Input.GetKey(KeyCode.LeftControl) || Input.GetKey(KeyCode.RightControl)
                || Input.GetKey(KeyCode.LeftCommand) || Input.GetKey(KeyCode.RightCommand);

            // 1. RMB Fly-look takes priority over tool hotkeys and scene picking.
            if (rmbDown)
            {
                if (s_DragMode == ViewportDragMode.Gizmo) EndGizmoDrag();
                s_DragMode = ViewportDragMode.FlyLook;
                s_HoverHandle = GizmoHandle.None;
                ExtractYawPitch(camT.rotation, out s_Yaw, out s_Pitch);
            }

            if (s_DragMode == ViewportDragMode.FlyLook)
            {
                if (!rmb || rmbUp)
                {
                    s_DragMode = ViewportDragMode.None;
                }
                else
                {
                    float mx = (Input.GetKey(KeyCode.D) ? 1f : 0f) - (Input.GetKey(KeyCode.A) ? 1f : 0f);
                    float my = (Input.GetKey(KeyCode.E) ? 1f : 0f) - (Input.GetKey(KeyCode.Q) ? 1f : 0f);
                    float mz = (Input.GetKey(KeyCode.W) ? 1f : 0f) - (Input.GetKey(KeyCode.S) ? 1f : 0f);
                    ComputeFlyStep(
                        camT.position,
                        s_Yaw,
                        s_Pitch,
                        rmbDown ? Vector2.zero : mouseDelta,
                        new Vector3(mx, my, mz),
                        shift,
                        dt,
                        s_PivotDistance,
                        out var newPos,
                        out s_Yaw,
                        out s_Pitch,
                        out var newRot);
                    camT.rotation = newRot;
                    camT.position = newPos;
                    s_Pivot = newPos + (newRot * Vector3.forward) * s_PivotDistance;
                    return;
                }
            }

            // 2. Scroll wheel dolly / orthographic zoom (when not dragging a gizmo).
            float scrollY = Input.mouseScrollDelta.y;
            if (float.IsFinite(scrollY) && Mathf.Abs(scrollY) > 1e-6f && s_DragMode != ViewportDragMode.Gizmo)
            {
                ComputeDollyZoom(cam, s_Pivot, s_PivotDistance, scrollY, out var zoomPos, out var zoomDist, out var zoomOrtho);
                if (cam.orthographic) cam.orthographicSize = zoomOrtho;
                else
                {
                    s_PivotDistance = zoomDist;
                    camT.position = zoomPos;
                }
            }

            // 3. Edit-mode keyboard shortcuts (only when RMB is NOT held and no gizmo drag is active).
            if (s_DragMode != ViewportDragMode.Gizmo)
            {
                if (cmdOrCtrl)
                {
                    if (Input.GetKeyDown(KeyCode.Z))
                    {
                        if (shift) Undo.PerformRedo();
                        else Undo.PerformUndo();
                    }
                    else if (Input.GetKeyDown(KeyCode.Y))
                    {
                        Undo.PerformRedo();
                    }
                }
                else if (!alt)
                {
                    if (Input.GetKeyDown(KeyCode.Q)) Tools.current = Tool.View;
                    else if (Input.GetKeyDown(KeyCode.W)) Tools.current = Tool.Move;
                    else if (Input.GetKeyDown(KeyCode.E)) Tools.current = Tool.Rotate;
                    else if (Input.GetKeyDown(KeyCode.R)) Tools.current = Tool.Scale;
                    else if (Input.GetKeyDown(KeyCode.X))
                        Tools.pivotRotation = Tools.pivotRotation == PivotRotation.Local ? PivotRotation.Global : PivotRotation.Local;
                    else if (Input.GetKeyDown(KeyCode.F) && Selection.activeGameObject != null)
                        Focus(Selection.activeGameObject, null, null, null);
                }
            }

            // 4. MMB Pan start.
            if (mmbDown)
            {
                if (s_DragMode == ViewportDragMode.Gizmo) EndGizmoDrag();
                s_DragMode = ViewportDragMode.Pan;
                s_PanMouseButton = 2;
                s_HoverHandle = GizmoHandle.None;
            }

            // 5. LMB start: Alt+LMB Orbit, Hand-tool Pan, Gizmo Drag, or Pending Scene Pick.
            if (lmbDown && s_DragMode == ViewportDragMode.None)
            {
                if (alt)
                {
                    s_DragMode = ViewportDragMode.Orbit;
                    s_HoverHandle = GizmoHandle.None;
                    ExtractYawPitch(camT.rotation, out s_Yaw, out s_Pitch);
                    s_PivotDistance = Mathf.Clamp(Vector3.Distance(camT.position, s_Pivot), 0.25f, 5000f);
                }
                else if (Tools.current == Tool.View)
                {
                    s_DragMode = ViewportDragMode.Pan;
                    s_PanMouseButton = 0;
                    s_HoverHandle = GizmoHandle.None;
                }
                else
                {
                    var gizmoHit = HitTestGizmo(cam, mousePos);
                    if (gizmoHit != GizmoHandle.None && BeginGizmoDrag(cam, mousePos, gizmoHit))
                    {
                        s_DragMode = ViewportDragMode.Gizmo;
                        s_HoverHandle = gizmoHit;
                    }
                    else
                    {
                        s_DragMode = ViewportDragMode.PendingClick;
                        s_ClickDownPos = mousePos;
                        s_ClickToggleMulti = shift || cmdOrCtrl;
                    }
                }
            }

            // 6. Active drag continuation / completion.
            switch (s_DragMode)
            {
                case ViewportDragMode.Orbit:
                    if (!lmb || lmbUp)
                    {
                        s_DragMode = ViewportDragMode.None;
                    }
                    else if (!lmbDown && mouseDelta.sqrMagnitude > 0f)
                    {
                        ComputeOrbitStep(s_Pivot, s_PivotDistance, s_Yaw, s_Pitch, mouseDelta,
                            out var orbitPos, out s_Yaw, out s_Pitch, out var orbitRot);
                        camT.rotation = orbitRot;
                        camT.position = orbitPos;
                    }
                    break;

                case ViewportDragMode.Pan:
                {
                    bool held = s_PanMouseButton == 2 ? (mmb && !mmbUp) : (lmb && !lmbUp);
                    bool justPressed = s_PanMouseButton == 2 ? mmbDown : lmbDown;
                    if (!held)
                    {
                        s_DragMode = ViewportDragMode.None;
                        s_PanMouseButton = -1;
                    }
                    else if (!justPressed && mouseDelta.sqrMagnitude > 0f)
                    {
                        float vh = Mathf.Max(1f, cam.pixelRect.height > 0f ? cam.pixelRect.height : Screen.height);
                        Vector3 panDelta = ComputePanDelta(cam, mouseDelta, s_PivotDistance, vh);
                        camT.position += panDelta;
                        s_Pivot += panDelta;
                    }
                    break;
                }

                case ViewportDragMode.Gizmo:
                    if (lmb && !lmbUp)
                    {
                        UpdateGizmoDrag(cam, mousePos);
                    }
                    else
                    {
                        EndGizmoDrag();
                        s_DragMode = ViewportDragMode.None;
                    }
                    break;

                case ViewportDragMode.PendingClick:
                    if (!lmb || lmbUp)
                    {
                        if ((mousePos - s_ClickDownPos).sqrMagnitude <= ClickTolerancePxSq)
                            PickAndSelect(cam, mousePos, s_ClickToggleMulti);
                        s_DragMode = ViewportDragMode.None;
                    }
                    break;

                case ViewportDragMode.None:
                    // Live hover highlight for transform gizmo handles.
                    s_HoverHandle = HitTestGizmo(cam, mousePos);
                    break;
            }
        }
    }
}
