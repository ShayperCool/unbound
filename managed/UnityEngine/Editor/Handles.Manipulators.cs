using System;
using Unbound.Runtime;
using UnityEditorInternal;
using UnityEngine;

namespace UnityEditor
{
    /// <summary>
    /// Unity 6000.0.71f1 <see cref="Handles"/> 3D manipulator controls (<c>Slider</c>,
    /// <c>Slider2D</c>, <c>FreeMoveHandle</c>, <c>Disc</c>, <c>FreeRotateHandle</c>,
    /// <c>ScaleSlider</c>, <c>ScaleValueHandle</c>, <c>RadiusHandle</c>, <c>Button</c>,
    /// <c>PositionHandle</c>, <c>RotationHandle</c>, <c>ScaleHandle</c>, <c>TransformHandle</c>),
    /// their internal <c>UnityEditorInternal</c> helpers, and <see cref="Handles"/> /
    /// <see cref="HandleUtility"/> color, hover, mesh, and constraint helpers. Measured against
    /// Unity 6000.0.71f1 (<c>tests/projects/handlesmanipulators</c>).
    /// </summary>
    public sealed partial class Handles
    {
        internal static PrefColor constrainProportionsScaleHandleColor = new PrefColor("Scene/Constrain Proportions Scale Handle", 0.3f, 0.3f, 0.3f, 0.5f);
        internal static Color staticColor = new Color(0.5f, 0.5f, 0.5f, 0.0f);
        internal static float staticBlend = 0.6f;
        internal static float backfaceAlphaMultiplier = 0.2f;
        internal static Color s_ColliderHandleColor = new Color(145f, 244f, 139f, 210f) / 255f;
        internal static Color s_ColliderHandleColorDisabled = new Color(84f, 200f, 77f, 140f) / 255f;
        internal static Color s_BoundingBoxHandleColor = new Color(255f, 255f, 255f, 150f) / 255f;

        internal static int s_SliderHash = "SliderHash".GetHashCode();
        internal static int s_Slider2DHash = "Slider2DHash".GetHashCode();
        internal static int s_FreeRotateHandleHash = "FreeRotateHandleHash".GetHashCode();
        internal static int s_RadiusHandleHash = "RadiusHandleHash".GetHashCode();
        internal static int s_xAxisScaleHandleHash = "xAxisScaleHandleHash".GetHashCode();
        internal static int s_yAxisScaleHandleHash = "yAxisScaleHandleHash".GetHashCode();
        internal static int s_zAxisScaleHandleHash = "zAxisScaleHandleHash".GetHashCode();
        internal static int s_ScaleSliderHash = "ScaleSliderHash".GetHashCode();
        internal static int s_ScaleValueHandleHash = "ScaleValueHandleHash".GetHashCode();
        internal static int s_DiscHash = "DiscHash".GetHashCode();
        internal static int s_xRotateHandleHash = "xRotateHandleHash".GetHashCode();
        internal static int s_yRotateHandleHash = "yRotateHandleHash".GetHashCode();
        internal static int s_zRotateHandleHash = "zRotateHandleHash".GetHashCode();
        internal static int s_cameraAxisRotateHandleHash = "cameraAxisRotateHandleHash".GetHashCode();
        internal static int s_xyzRotateHandleHash = "xyzRotateHandleHash".GetHashCode();
        internal static int s_xScaleHandleHash = "xScaleHandleHash".GetHashCode();
        internal static int s_yScaleHandleHash = "yScaleHandleHash".GetHashCode();
        internal static int s_zScaleHandleHash = "zScaleHandleHash".GetHashCode();
        internal static int s_xyzScaleHandleHash = "xyzScaleHandleHash".GetHashCode();

        internal static Color s_HoverIntensity = new Color(1f, 1f, 1f, 1.33f);
        internal static float s_HoverExtraThickness = 1f;
        internal static float s_HoverExtraScale = 1.05f;
        internal const float kCameraViewThreshold = 0.6f;
        internal static Color s_DisabledHandleColor = new Color(0.5f, 0.5f, 0.5f, 0.5f);

        static readonly Vector3[] s_AxisVector = { Vector3.right, Vector3.up, Vector3.forward };
        static readonly Vector3[] s_RadiusNormals =
        {
            Vector3.right, Vector3.up, Vector3.forward,
            -Vector3.right, -Vector3.up, -Vector3.forward,
        };

        static float s_HandleLength;
        static bool s_ProportionalScale;
        static Vector3 s_ScaleHandleStart = Vector3.one;

        static bool ManipMeasured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditor.Handles." + member);
            return false;
        }

        // ------------------------------------------------------------ Properties & Helpers

        internal static Color realHandleColor
        {
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            get => ManipMeasured(nameof(realHandleColor)) ? RealHandleColor : default;
        }

        internal static float handleLength
        {
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            get => ManipMeasured(nameof(handleLength)) ? s_HandleLength : default;
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            set { if (ManipMeasured(nameof(handleLength))) s_HandleLength = value; }
        }

        internal static bool proportionalScale
        {
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            get => ManipMeasured(nameof(proportionalScale)) && s_ProportionalScale;
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            set { if (ManipMeasured(nameof(proportionalScale))) s_ProportionalScale = value; }
        }

        internal static Mesh cubeMesh
        {
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            get
            {
                if (!ManipMeasured(nameof(cubeMesh))) return default;
                EnsureCapMeshes();
                return s_CubeMesh;
            }
        }

        internal static Mesh coneMesh
        {
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            get
            {
                if (!ManipMeasured(nameof(coneMesh))) return default;
                EnsureCapMeshes();
                return s_ConeMesh;
            }
        }

        internal static Mesh cylinderMesh
        {
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            get
            {
                if (!ManipMeasured(nameof(cylinderMesh))) return default;
                EnsureCapMeshes();
                return s_CylinderMesh;
            }
        }

        internal static Mesh sphereMesh
        {
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            get
            {
                if (!ManipMeasured(nameof(sphereMesh))) return default;
                EnsureCapMeshes();
                return s_SphereMesh;
            }
        }

        internal static Mesh quadMesh
        {
            [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
            get
            {
                if (!ManipMeasured(nameof(quadMesh))) return default;
                EnsureCapMeshes();
                return s_QuadMesh;
            }
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Color GetColorByAxis(int axis)
        {
            if (!ManipMeasured(nameof(GetColorByAxis))) return default;
            Color[] colors = { xAxisColor, yAxisColor, zAxisColor };
            return colors[axis];
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Color ToActiveColorSpace(Color color)
        {
            if (!ManipMeasured(nameof(ToActiveColorSpace))) return default;
            return QualitySettings.activeColorSpace == ColorSpace.Linear ? color.linear : color;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static bool IsHovering(int controlID, Event evt)
        {
            if (!ManipMeasured(nameof(IsHovering))) return default;
            return controlID == HandleUtility.nearestControl
                && GUIUtility.hotControl == 0
                && !Tools.viewToolActive
                && evt != null
                && evt.type == EventType.Repaint
                && evt.modifiers == EventModifiers.None
                && EditorWindow.mouseOverWindow is SceneView;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static void SetupHandleColor(int controlID, Event evt, out Color prevColor, out float thickness)
        {
            if (!ManipMeasured(nameof(SetupHandleColor)))
            {
                prevColor = default;
                thickness = default;
                return;
            }
            prevColor = color;
            thickness = lineThickness;
            if (controlID == GUIUtility.hotControl)
                color = selectedColor;
            else if (IsHovering(controlID, evt))
            {
                color = new Color(
                    Mathf.Min(1f, color.r * s_HoverIntensity.r),
                    Mathf.Min(1f, color.g * s_HoverIntensity.g),
                    Mathf.Min(1f, color.b * s_HoverIntensity.b),
                    Mathf.Min(1f, color.a * s_HoverIntensity.a));
                thickness += s_HoverExtraThickness;
            }
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Color GetFadedAxisColor(Color col, float fade, int id)
        {
            if (!ManipMeasured(nameof(GetFadedAxisColor))) return default;
            if (id != 0 && id == GUIUtility.hotControl)
                return col;
            if (fade <= 0f)
                return col;
            return new Color(col.r, col.g, col.b, col.a) * (1f - fade);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static float GetCameraViewLerpForWorldAxis(Vector3 viewVector, Vector3 axis)
        {
            if (!ManipMeasured(nameof(GetCameraViewLerpForWorldAxis))) return default;
            float dot = Mathf.Abs(Vector3.Dot(viewVector, axis));
            float minCos = Mathf.Cos(25f * Mathf.Deg2Rad);
            float maxCos = Mathf.Cos(15f * Mathf.Deg2Rad);
            return Mathf.Clamp01((dot - minCos) / (maxCos - minCos));
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Vector3 GetCameraViewFrom(Vector3 position, Matrix4x4 matrix)
        {
            if (!ManipMeasured(nameof(GetCameraViewFrom))) return default;
            var cam = Camera.current;
            if (cam.orthographic)
                return cam.transform.forward;
            Vector3 worldPos = matrix.MultiplyPoint3x4(position);
            return (worldPos - cam.transform.position).normalized;
        }

        // ------------------------------------------------------------ Button

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static bool Button(int controlID, Vector3 position, Quaternion direction, float size, float pickSize, CapFunction capFunction)
        {
            if (!ManipMeasured(nameof(Button))) return default;
            return UnityEditorInternal.Button.Do(controlID, position, direction, size, pickSize, capFunction);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static bool Button(int controlID, Vector3 position, Quaternion direction, float size, float pickSize, CapFunction capFunction, bool checkMouseProximity)
        {
            if (!ManipMeasured(nameof(Button))) return default;
            return UnityEditorInternal.Button.Do(controlID, position, direction, size, pickSize, capFunction, checkMouseProximity);
        }

        // ------------------------------------------------------------ Slider (1D)

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider(Vector3 position, Vector3 direction)
        {
            if (!ManipMeasured(nameof(Slider))) return default;
            return Slider(position, direction, HandleUtility.GetHandleSize(position), ArrowHandleCap, -1f);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider(Vector3 position, Vector3 direction, float size, CapFunction capFunction, float snap)
        {
            if (!ManipMeasured(nameof(Slider))) return default;
            int id = GUIUtility.GetControlID(s_SliderHash, FocusType.Passive);
            return Slider(id, position, direction, size, capFunction, snap);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider(int controlID, Vector3 position, Vector3 direction, float size, CapFunction capFunction, float snap)
        {
            if (!ManipMeasured(nameof(Slider))) return default;
            return Slider1D.Do(controlID, position, direction, size, capFunction, snap);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider(int controlID, Vector3 position, Vector3 offset, Vector3 direction, float size, CapFunction capFunction, float snap)
        {
            if (!ManipMeasured(nameof(Slider))) return default;
            return Slider1D.Do(controlID, position, offset, direction, direction, size, capFunction, snap);
        }

        // ------------------------------------------------------------ Slider2D

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider2D(int id, Vector3 handlePos, Vector3 offset, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, CapFunction capFunction, Vector2 snap)
        {
            if (!ManipMeasured(nameof(Slider2D))) return default;
            return Slider2D(id, handlePos, offset, handleDir, slideDir1, slideDir2, handleSize, capFunction, snap, false);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider2D(int id, Vector3 handlePos, Vector3 offset, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, CapFunction capFunction, Vector2 snap, bool drawHelper)
        {
            if (!ManipMeasured(nameof(Slider2D))) return default;
            return UnityEditorInternal.Slider2D.Do(id, handlePos, offset, handleDir, slideDir1, slideDir2, handleSize, capFunction, snap, drawHelper);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider2D(Vector3 handlePos, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, CapFunction capFunction, Vector2 snap)
        {
            if (!ManipMeasured(nameof(Slider2D))) return default;
            return Slider2D(handlePos, handleDir, slideDir1, slideDir2, handleSize, capFunction, snap, false);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider2D(Vector3 handlePos, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, CapFunction capFunction, Vector2 snap, bool drawHelper)
        {
            if (!ManipMeasured(nameof(Slider2D))) return default;
            int id = GUIUtility.GetControlID(s_Slider2DHash, FocusType.Passive);
            return UnityEditorInternal.Slider2D.Do(id, handlePos, Vector3.zero, handleDir, slideDir1, slideDir2, handleSize, capFunction, snap, drawHelper);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider2D(int id, Vector3 handlePos, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, CapFunction capFunction, Vector2 snap)
        {
            if (!ManipMeasured(nameof(Slider2D))) return default;
            return Slider2D(id, handlePos, Vector3.zero, handleDir, slideDir1, slideDir2, handleSize, capFunction, snap, false);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider2D(int id, Vector3 handlePos, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, CapFunction capFunction, Vector2 snap, bool drawHelper)
        {
            if (!ManipMeasured(nameof(Slider2D))) return default;
            return UnityEditorInternal.Slider2D.Do(id, handlePos, Vector3.zero, handleDir, slideDir1, slideDir2, handleSize, capFunction, snap, drawHelper);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider2D(Vector3 handlePos, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, CapFunction capFunction, float snap)
        {
            if (!ManipMeasured(nameof(Slider2D))) return default;
            return Slider2D(handlePos, handleDir, slideDir1, slideDir2, handleSize, capFunction, new Vector2(snap, snap), false);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Slider2D(Vector3 handlePos, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, CapFunction capFunction, float snap, bool drawHelper)
        {
            if (!ManipMeasured(nameof(Slider2D))) return default;
            return Slider2D(handlePos, handleDir, slideDir1, slideDir2, handleSize, capFunction, new Vector2(snap, snap), drawHelper);
        }

        // ------------------------------------------------------------ FreeMoveHandle

        [Obsolete("Rotation parameter is obsolete. (UnityUpgradable) -> !1")]
        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 FreeMoveHandle(Vector3 position, Quaternion rotation, float size, Vector3 snap, CapFunction capFunction)
        {
            if (!ManipMeasured(nameof(FreeMoveHandle))) return default;
            return FreeMoveHandle(position, size, snap, capFunction);
        }

        [Obsolete("Rotation parameter is obsolete. (UnityUpgradable) -> !2")]
        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 FreeMoveHandle(int controlID, Vector3 position, Quaternion rotation, float size, Vector3 snap, CapFunction capFunction)
        {
            if (!ManipMeasured(nameof(FreeMoveHandle))) return default;
            return FreeMoveHandle(controlID, position, size, snap, capFunction);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 FreeMoveHandle(Vector3 position, float size, Vector3 snap, CapFunction capFunction)
        {
            if (!ManipMeasured(nameof(FreeMoveHandle))) return default;
            int id = GUIUtility.GetControlID(s_FreeMoveHandleHash, FocusType.Passive);
            return FreeMove.Do(id, position, size, snap, capFunction);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 FreeMoveHandle(int controlID, Vector3 position, float size, Vector3 snap, CapFunction capFunction)
        {
            if (!ManipMeasured(nameof(FreeMoveHandle))) return default;
            return FreeMove.Do(controlID, position, size, snap, capFunction);
        }

        // ------------------------------------------------------------ Disc & FreeRotateHandle

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion Disc(int id, Quaternion rotation, Vector3 position, Vector3 axis, float size, bool cutoffPlane, float snap)
        {
            if (!ManipMeasured(nameof(Disc))) return default;
            return UnityEditorInternal.Disc.Do(id, rotation, position, axis, size, cutoffPlane, snap);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion Disc(Quaternion rotation, Vector3 position, Vector3 axis, float size, bool cutoffPlane, float snap)
        {
            if (!ManipMeasured(nameof(Disc))) return default;
            int id = GUIUtility.GetControlID(s_DiscHash, FocusType.Passive);
            return UnityEditorInternal.Disc.Do(id, rotation, position, axis, size, cutoffPlane, snap);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion FreeRotateHandle(int id, Quaternion rotation, Vector3 position, float size)
        {
            if (!ManipMeasured(nameof(FreeRotateHandle))) return default;
            return FreeRotate.Do(id, rotation, position, size);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion FreeRotateHandle(Quaternion rotation, Vector3 position, float size)
        {
            if (!ManipMeasured(nameof(FreeRotateHandle))) return default;
            int id = GUIUtility.GetControlID(s_FreeRotateHandleHash, FocusType.Passive);
            return FreeRotate.Do(id, rotation, position, size);
        }

        // ------------------------------------------------------------ ScaleSlider & ScaleValueHandle

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static float ScaleSlider(int id, float scale, Vector3 position, Vector3 direction, Quaternion rotation, float size, float snap)
        {
            if (!ManipMeasured(nameof(ScaleSlider))) return default;
            return SliderScale.DoAxis(id, scale, position, direction, rotation, size, snap);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static float ScaleSlider(float scale, Vector3 position, Vector3 direction, Quaternion rotation, float size, float snap)
        {
            if (!ManipMeasured(nameof(ScaleSlider))) return default;
            int id = GUIUtility.GetControlID(s_ScaleSliderHash, FocusType.Passive);
            return SliderScale.DoAxis(id, scale, position, direction, rotation, size, snap);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static float ScaleValueHandle(float value, Vector3 position, Quaternion rotation, float size, CapFunction capFunction, float snap)
        {
            if (!ManipMeasured(nameof(ScaleValueHandle))) return default;
            int id = GUIUtility.GetControlID(s_ScaleValueHandleHash, FocusType.Passive);
            return SliderScale.DoCenter(id, value, position, rotation, size, capFunction, snap);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static float ScaleValueHandle(int controlID, float value, Vector3 position, Quaternion rotation, float size, CapFunction capFunction, float snap)
        {
            if (!ManipMeasured(nameof(ScaleValueHandle))) return default;
            return SliderScale.DoCenter(controlID, value, position, rotation, size, capFunction, snap);
        }

        // ------------------------------------------------------------ RadiusHandle

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static float RadiusHandle(Quaternion rotation, Vector3 position, float radius)
        {
            if (!ManipMeasured(nameof(RadiusHandle))) return default;
            return DoRadiusHandle(rotation, position, radius, false);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static float RadiusHandle(Quaternion rotation, Vector3 position, float radius, bool handlesOnly)
        {
            if (!ManipMeasured(nameof(RadiusHandle))) return default;
            return DoRadiusHandle(rotation, position, radius, handlesOnly);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static float DoRadiusHandle(Quaternion rotation, Vector3 position, float radius, bool handlesOnly)
        {
            if (!ManipMeasured(nameof(DoRadiusHandle))) return default;
            RequireSceneGUI();
            Vector3 forward = Camera.current != null ? Camera.current.transform.forward : Vector3.forward;
            if (!handlesOnly)
            {
                DrawWireDisc(position, rotation * Vector3.up, radius);
                DrawWireDisc(position, rotation * Vector3.right, radius);
                DrawWireDisc(position, rotation * Vector3.forward, radius);
                if (Camera.current != null)
                {
                    Vector3 toCam = position - Camera.current.transform.position;
                    float sqrDist = toCam.sqrMagnitude;
                    float sqrRad = radius * radius;
                    if (sqrDist > sqrRad)
                    {
                        float r = Mathf.Sqrt(sqrRad - sqrRad * sqrRad / sqrDist);
                        DrawWireDisc(position - sqrRad * toCam / sqrDist, toCam, r);
                    }
                }
            }

            Color prev = color;
            try
            {
                float snap = EditorSnapSettings.scale;
                for (int i = 0; i < 6; i++)
                {
                    int id = GUIUtility.GetControlID(s_RadiusHandleHash, FocusType.Passive);
                    Vector3 dir = rotation * s_RadiusNormals[i];
                    Vector3 handlePos = position + dir * radius;
                    bool backfacing = Vector3.Dot(dir, forward) > 0f;
                    color = backfacing ? new Color(prev.r, prev.g, prev.b, prev.a * backfaceAlphaMultiplier) : prev;
                    float size = HandleUtility.GetHandleSize(handlePos) * 0.03f;
                    EditorGUI.BeginChangeCheck();
                    Vector3 moved = Slider1D.Do(id, handlePos, dir, size, DotHandleCap, snap);
                    if (EditorGUI.EndChangeCheck())
                        radius = Mathf.Max(0f, Vector3.Dot(moved - position, dir));
                }
            }
            finally { color = prev; }
            return radius;
        }

        // ------------------------------------------------------------ Composite Handles (Position, Rotation, Scale, Transform)

        static (int x, int y, int z, int xy, int xz, int yz, int xyz) AllocatePositionIds() => (
            GUIUtility.GetControlID(s_xAxisMoveHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_yAxisMoveHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_zAxisMoveHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_xyAxisMoveHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_xzAxisMoveHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_yzAxisMoveHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_FreeMoveHandleHash, FocusType.Passive));

        static (int x, int y, int z, int cameraAxis, int xyz) AllocateRotationIds() => (
            GUIUtility.GetControlID(s_xRotateHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_yRotateHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_zRotateHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_cameraAxisRotateHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_xyzRotateHandleHash, FocusType.Passive));

        static (int x, int y, int z, int xyz) AllocateScaleIds() => (
            GUIUtility.GetControlID(s_xScaleHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_yScaleHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_zScaleHandleHash, FocusType.Passive),
            GUIUtility.GetControlID(s_xyzScaleHandleHash, FocusType.Passive));

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 DoPositionHandle(Vector3 position, Quaternion rotation)
        {
            if (!ManipMeasured(nameof(DoPositionHandle))) return default;
            var ids = AllocatePositionIds();
            return DoPositionHandleCore(ids.x, ids.y, ids.z, ids.xy, ids.xz, ids.yz, ids.xyz, position, rotation);
        }

        static Vector3 DoPositionHandleCore(int idX, int idY, int idZ, int idXY, int idXZ, int idYZ, int idXYZ, Vector3 position, Quaternion rotation)
        {
            RequireSceneGUI();
            float size = HandleUtility.GetHandleSize(position);
            Color prevColor = color;
            try
            {
                Vector3 snap = EditorSnapSettings.move;
                int[] axisIds = { idX, idY, idZ };
                float[] axisSnaps = { snap.x, snap.y, snap.z };
                for (int i = 0; i < 3; i++)
                {
                    Vector3 dir = rotation * s_AxisVector[i];
                    color = GetColorByAxis(i);
                    position = Slider1D.Do(axisIds[i], position, dir, size, ArrowHandleCap, axisSnaps[i]);
                }

                // Plane handles (XY, YZ, XZ)
                float planeSize = size * 0.15f;
                float planeOffset = size * 0.25f;
                (int id, int a, int b, int n)[] planes =
                {
                    (idXY, 0, 1, 2),
                    (idYZ, 1, 2, 0),
                    (idXZ, 2, 0, 1),
                };
                foreach (var p in planes)
                {
                    Vector3 dirA = rotation * s_AxisVector[p.a];
                    Vector3 dirB = rotation * s_AxisVector[p.b];
                    Vector3 normal = rotation * s_AxisVector[p.n];
                    Vector3 offset = (dirA + dirB) * planeOffset;
                    color = GetColorByAxis(p.n);
                    position = UnityEditorInternal.Slider2D.Do(p.id, position, offset, normal, dirA, dirB, planeSize, RectangleHandleCap,
                        new Vector2(axisSnaps[p.a], axisSnaps[p.b]), false);
                }

                // FreeMove center handle
                color = centerColor;
                position = FreeMove.Do(idXYZ, position, size * 0.15f, snap, RectangleHandleCap);
            }
            finally { color = prevColor; }
            return position;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion RotationHandle(Quaternion rotation, Vector3 position)
        {
            if (!ManipMeasured(nameof(RotationHandle))) return default;
            return DoRotationHandle(rotation, position);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion DoRotationHandle(Quaternion rotation, Vector3 position)
        {
            if (!ManipMeasured(nameof(DoRotationHandle))) return default;
            var ids = AllocateRotationIds();
            return DoRotationHandleCore(ids.x, ids.y, ids.z, ids.cameraAxis, ids.xyz, rotation, position);
        }

        static Quaternion DoRotationHandleCore(int idX, int idY, int idZ, int idCam, int idXYZ, Quaternion rotation, Vector3 position)
        {
            RequireSceneGUI();
            float size = HandleUtility.GetHandleSize(position);
            Color prevColor = color;
            try
            {
                float snap = EditorSnapSettings.rotate;

                int[] axisIds = { idX, idY, idZ };
                for (int i = 0; i < 3; i++)
                {
                    color = GetColorByAxis(i);
                    rotation = UnityEditorInternal.Disc.Do(axisIds[i], rotation, position, rotation * s_AxisVector[i], size, true, snap);
                }

                // Camera-aligned outer ring
                color = centerColor;
                Vector3 camAxis = Camera.current != null ? Camera.current.transform.forward : Vector3.forward;
                rotation = UnityEditorInternal.Disc.Do(idCam, rotation, position, camAxis, size * 1.1f, false, snap);

                // Inner free-rotate sphere
                rotation = FreeRotate.Do(idXYZ, rotation, position, size);
            }
            finally { color = prevColor; }
            return rotation;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 ScaleHandle(Vector3 scale, Vector3 position, Quaternion rotation)
        {
            if (!ManipMeasured(nameof(ScaleHandle))) return default;
            return ScaleHandle(scale, position, rotation, HandleUtility.GetHandleSize(position));
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 ScaleHandle(Vector3 scale, Vector3 position, Quaternion rotation, float size)
        {
            if (!ManipMeasured(nameof(ScaleHandle))) return default;
            return DoScaleHandle(scale, position, rotation, size);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Vector3 ScaleHandle(Vector3 scale, Vector3 position, Quaternion rotation, float size, bool isProportionalScale)
        {
            if (!ManipMeasured(nameof(ScaleHandle))) return default;
            return DoScaleHandle(scale, position, rotation, size, isProportionalScale);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 DoScaleHandle(Vector3 scale, Vector3 position, Quaternion rotation, float size)
        {
            if (!ManipMeasured(nameof(DoScaleHandle))) return default;
            return DoScaleHandle(scale, position, rotation, size, false);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Vector3 DoScaleHandle(Vector3 scale, Vector3 position, Quaternion rotation, float size, bool isProportionalScale)
        {
            if (!ManipMeasured(nameof(DoScaleHandle))) return default;
            var ids = AllocateScaleIds();
            return DoScaleHandleCore(ids.x, ids.y, ids.z, ids.xyz, scale, position, rotation, size, isProportionalScale);
        }

        static Vector3 DoScaleHandleCore(int idX, int idY, int idZ, int idXYZ, Vector3 scale, Vector3 position, Quaternion rotation, float size, bool isProportionalScale)
        {
            RequireSceneGUI();
            Event evt = Event.current;
            if (evt.type == EventType.MouseDown && evt.button == 0)
            {
                int nearest = HandleUtility.nearestControl;
                if (nearest == idX || nearest == idY || nearest == idZ || nearest == idXYZ)
                    s_ScaleHandleStart = scale;
            }

            Color prevColor = color;
            try
            {
                float snap = EditorSnapSettings.scale;
                int[] axisIds = { idX, idY, idZ };
                for (int i = 0; i < 3; i++)
                {
                    color = GetColorByAxis(i);
                    scale = SliderScale.DoAxis(axisIds[i], scale, i, position, rotation * s_AxisVector[i], rotation, size, snap, 0f, 1f, s_ScaleHandleStart, isProportionalScale);
                }

                color = centerColor;
                EditorGUI.BeginChangeCheck();
                float uniform = SliderScale.DoCenter(idXYZ, 1f, position, rotation, size * 0.15f, CubeHandleCap, snap);
                if (EditorGUI.EndChangeCheck())
                    scale = s_ScaleHandleStart * uniform;
            }
            finally { color = prevColor; }
            return scale;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static void TransformHandle(ref Vector3 position, ref Quaternion rotation, ref Vector3 scale)
        {
            if (!ManipMeasured(nameof(TransformHandle))) return;
            var posIds = AllocatePositionIds();
            var rotIds = AllocateRotationIds();
            var scaleIds = AllocateScaleIds();
            RequireSceneGUI();
            float size = HandleUtility.GetHandleSize(position);
            position = DoPositionHandleCore(posIds.x, posIds.y, posIds.z, posIds.xy, posIds.xz, posIds.yz, posIds.xyz, position, rotation);
            rotation = DoRotationHandleCore(rotIds.x, rotIds.y, rotIds.z, rotIds.cameraAxis, rotIds.xyz, rotation, position);
            scale = DoScaleHandleCore(scaleIds.x, scaleIds.y, scaleIds.z, scaleIds.xyz, scale, position, rotation, size, false);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static void TransformHandle(ref Vector3 position, Quaternion rotation, ref Vector3 scale)
        {
            if (!ManipMeasured(nameof(TransformHandle))) return;
            Quaternion ignored = rotation;
            TransformHandle(ref position, ref ignored, ref scale);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static void TransformHandle(Vector3 position, ref Quaternion rotation, ref Vector3 scale)
        {
            if (!ManipMeasured(nameof(TransformHandle))) return;
            Vector3 ignored = position;
            TransformHandle(ref ignored, ref rotation, ref scale);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static void TransformHandle(ref Vector3 position, ref Quaternion rotation, ref float uniformScale)
        {
            if (!ManipMeasured(nameof(TransformHandle))) return;
            var posIds = AllocatePositionIds();
            var rotIds = AllocateRotationIds();
            var scaleIds = AllocateScaleIds();
            RequireSceneGUI();
            float size = HandleUtility.GetHandleSize(position);
            position = DoPositionHandleCore(posIds.x, posIds.y, posIds.z, posIds.xy, posIds.xz, posIds.yz, posIds.xyz, position, rotation);
            rotation = DoRotationHandleCore(rotIds.x, rotIds.y, rotIds.z, rotIds.cameraAxis, rotIds.xyz, rotation, position);
            Color prevColor = color;
            color = centerColor;
            try { uniformScale = SliderScale.DoCenter(scaleIds.xyz, uniformScale, position, rotation, size * 0.15f, CubeHandleCap, EditorSnapSettings.scale); }
            finally { color = prevColor; }
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static void TransformHandle(ref Vector3 position, Quaternion rotation, ref float uniformScale)
        {
            if (!ManipMeasured(nameof(TransformHandle))) return;
            Quaternion ignored = rotation;
            TransformHandle(ref position, ref ignored, ref uniformScale);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static void TransformHandle(Vector3 position, ref Quaternion rotation, ref float uniformScale)
        {
            if (!ManipMeasured(nameof(TransformHandle))) return;
            Vector3 ignored = position;
            TransformHandle(ref ignored, ref rotation, ref uniformScale);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static void TransformHandle(ref Vector3 position, ref Quaternion rotation)
        {
            if (!ManipMeasured(nameof(TransformHandle))) return;
            var posIds = AllocatePositionIds();
            var rotIds = AllocateRotationIds();
            _ = AllocateScaleIds();
            RequireSceneGUI();
            position = DoPositionHandleCore(posIds.x, posIds.y, posIds.z, posIds.xy, posIds.xz, posIds.yz, posIds.xyz, position, rotation);
            rotation = DoRotationHandleCore(rotIds.x, rotIds.y, rotIds.z, rotIds.cameraAxis, rotIds.xyz, rotation, position);
        }
    }

    public sealed partial class HandleUtility
    {
        static bool ManipMeasured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditor.HandleUtility." + member);
            return false;
        }

        /// <summary>Computes the scalar parameter along <paramref name="constraintDir"/> from
        /// <paramref name="constraintOrigin"/> where the world ray through
        /// <paramref name="guiPosition"/> intersects the camera-facing plane containing the
        /// constraint line.</summary>
        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static bool CalcParamOnConstraint(Camera camera, Vector2 guiPosition, Vector3 constraintOrigin, Vector3 constraintDir, out float parameterization)
        {
            if (!ManipMeasured(nameof(CalcParamOnConstraint)))
            {
                parameterization = default;
                return default;
            }
            if (camera == null)
                throw new NullReferenceException("Object reference not set to an instance of an object");
            parameterization = 0f;
            if (constraintDir.sqrMagnitude <= 1e-12f)
                return false;

            // Unity projects onto the plane through constraintOrigin containing constraintDir
            // whose normal is perpendicular to constraintDir and coplanar with the camera view
            // vector (camera.transform.forward for orthographic, constraintOrigin - camera.transform.position
            // for perspective). Notice GUIPointToWorldRay uses Camera.current (measured in
            // tests/projects/handlesmanipulators constraint/* and gui/constraint).
            Ray ray = GUIPointToWorldRay(guiPosition);
            Vector3 viewVec = camera.orthographic
                ? camera.transform.forward
                : constraintOrigin - camera.transform.position;
            Vector3 planeNormal = Vector3.Cross(constraintDir, Vector3.Cross(viewVec, constraintDir));
            float normalSqr = planeNormal.sqrMagnitude;
            if (normalSqr <= 1e-12f)
                return false;
            planeNormal /= Mathf.Sqrt(normalSqr);

            float denom = Vector3.Dot(ray.direction, planeNormal);
            if (Mathf.Abs(denom) <= 1e-6f)
                return false;
            float enter = Vector3.Dot(constraintOrigin - ray.origin, planeNormal) / denom;
            if (enter <= 0f)
                return false;

            Vector3 hit = ray.origin + ray.direction * enter;
            parameterization = Vector3.Dot(hit - constraintOrigin, constraintDir) / constraintDir.sqrMagnitude;
            return true;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static bool CalcPositionOnConstraint(Camera camera, Vector2 guiPosition, Vector3 constraintOrigin, Vector3 constraintDir, out Vector3 position)
        {
            if (!ManipMeasured(nameof(CalcPositionOnConstraint)))
            {
                position = default;
                return default;
            }
            if (CalcParamOnConstraint(camera, guiPosition, constraintOrigin, constraintDir, out float t))
            {
                position = constraintOrigin + constraintDir * t;
                return true;
            }
            position = Vector3.zero;
            return false;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static float DistanceToRectangleInternalWorldSpace(Vector3 position, Quaternion rotation, Vector2 size)
        {
            if (!ManipMeasured(nameof(DistanceToRectangleInternalWorldSpace))) return default;
            var prevMatrix = Handles.matrix;
            Handles.matrix = Matrix4x4.identity;
            try { return DistanceToRectangleInternal(position, rotation, size); }
            finally { Handles.matrix = prevMatrix; }
        }
    }
}

namespace UnityEditorInternal
{
    using UnityEditor;

    internal partial class Button
    {
        static bool Measured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditorInternal.Button." + member);
            return false;
        }

        public Button()
        {
            Measured("ctor");
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static bool Do(int id, Vector3 position, Quaternion direction, float size, float pickSize, Handles.CapFunction capFunction)
        {
            if (!Measured(nameof(Do))) return default;
            return Do(id, position, direction, size, pickSize, capFunction, true);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static bool Do(int id, Vector3 position, Quaternion direction, float size, float pickSize, Handles.CapFunction capFunction, bool useLayoutAndMouseMove)
        {
            if (!Measured(nameof(Do))) return default;
            Event evt = Event.current;
            switch (evt.GetTypeForControl(id))
            {
                case EventType.Layout:
                case EventType.MouseMove:
                    if (GUI.enabled && useLayoutAndMouseMove)
                        capFunction?.Invoke(id, position, direction, pickSize, EventType.Layout);
                    break;
                case EventType.MouseDown:
                    if (HandleUtility.nearestControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = id;
                        evt.Use();
                    }
                    break;
                case EventType.MouseUp:
                    if (GUIUtility.hotControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = 0;
                        evt.Use();
                        if (HandleUtility.nearestControl == id)
                            return true;
                    }
                    break;
                case EventType.Repaint:
                    Color origColor = Handles.color;
                    if (HandleUtility.nearestControl == id && GUI.enabled && GUIUtility.hotControl == 0)
                        Handles.color = Handles.preselectionColor;
                    capFunction?.Invoke(id, position, direction, size, EventType.Repaint);
                    Handles.color = origColor;
                    break;
            }
            return false;
        }
    }

    internal partial class Slider1D
    {
        static Vector2 s_StartMousePosition;
        static Vector2 s_CurrentMousePosition;
        static Vector3 s_StartPosition;

        static bool Measured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditorInternal.Slider1D." + member);
            return false;
        }

        public Slider1D()
        {
            Measured("ctor");
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Vector3 Do(int id, Vector3 position, Vector3 direction, float size, Handles.CapFunction capFunction, float snap)
        {
            if (!Measured(nameof(Do))) return default;
            return Do(id, position, Vector3.zero, direction, direction, size, capFunction, snap);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Vector3 Do(int id, Vector3 position, Vector3 offset, Vector3 handleDirection, Vector3 slideDirection, float size, Handles.CapFunction capFunction, float snap)
        {
            if (!Measured(nameof(Do))) return default;
            Event evt = Event.current;
            switch (evt.GetTypeForControl(id))
            {
                case EventType.Layout:
                case EventType.MouseMove:
                    if (capFunction != null)
                        capFunction(id, position + offset, Quaternion.LookRotation(handleDirection), size, EventType.Layout);
                    else
                        HandleUtility.AddControl(id, HandleUtility.DistanceToCircle(position + offset, size * 0.2f));
                    break;
                case EventType.MouseDown:
                    if (HandleUtility.nearestControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = id;
                        s_CurrentMousePosition = s_StartMousePosition = evt.mousePosition;
                        s_StartPosition = position;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(1);
                    }
                    break;
                case EventType.MouseDrag:
                    if (GUIUtility.hotControl == id)
                    {
                        // Measured in tests/projects/handlesmanipulators slider1d/persp: consecutive
                        // MouseDrag events at the same mousePosition do not accumulate evt.delta.
                        s_CurrentMousePosition = evt.mousePosition;
                        float dist = HandleUtility.CalcLineTranslation(s_StartMousePosition, s_CurrentMousePosition, s_StartPosition, slideDirection);
                        dist = Handles.SnapValue(dist, snap);
                        Vector3 worldDir = Handles.matrix.MultiplyVector(slideDirection);
                        float scale = worldDir.magnitude;
                        Vector3 newPos = Handles.matrix.MultiplyPoint(s_StartPosition) + (scale > 1e-6f ? worldDir * (dist / scale) : Vector3.zero);
                        position = Handles.inverseMatrix.MultiplyPoint(newPos);
                        GUI.changed = true;
                        evt.Use();
                    }
                    break;
                case EventType.MouseUp:
                    if (GUIUtility.hotControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = 0;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(0);
                    }
                    break;
                case EventType.Repaint:
                    Color temp = Handles.color;
                    if (id == GUIUtility.hotControl && GUI.enabled)
                        Handles.color = Handles.selectedColor;
                    if (capFunction != null)
                        capFunction(id, position + offset, Quaternion.LookRotation(handleDirection), size, EventType.Repaint);
                    Handles.color = temp;
                    break;
            }
            return position;
        }
    }

    internal partial class Slider2D
    {
        static Vector2 s_CurrentMousePosition;
        static Vector3 s_StartPosition;
        static Vector2 s_StartPlaneOffset;

        static bool Measured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditorInternal.Slider2D." + member);
            return false;
        }

        public Slider2D()
        {
            Measured("ctor");
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Do(int id, Vector3 handlePos, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, Handles.CapFunction capFunction, float snap, bool drawHelper)
        {
            if (!Measured(nameof(Do))) return default;
            return Do(id, handlePos, Vector3.zero, handleDir, slideDir1, slideDir2, handleSize, capFunction, new Vector2(snap, snap), drawHelper);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Do(int id, Vector3 handlePos, Vector3 offset, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, Handles.CapFunction capFunction, float snap, bool drawHelper)
        {
            if (!Measured(nameof(Do))) return default;
            return Do(id, handlePos, offset, handleDir, slideDir1, slideDir2, handleSize, capFunction, new Vector2(snap, snap), drawHelper);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Do(int id, Vector3 handlePos, Vector3 offset, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2, float handleSize, Handles.CapFunction capFunction, Vector2 snap, bool drawHelper)
        {
            if (!Measured(nameof(Do))) return default;
            Event evt = Event.current;
            switch (evt.GetTypeForControl(id))
            {
                case EventType.Layout:
                case EventType.MouseMove:
                    if (capFunction != null)
                        capFunction(id, handlePos + offset, Quaternion.LookRotation(handleDir, slideDir1), handleSize, EventType.Layout);
                    else
                        HandleUtility.AddControl(id, HandleUtility.DistanceToCircle(handlePos + offset, handleSize * 0.5f));
                    break;
                case EventType.MouseDown:
                    if (HandleUtility.nearestControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = id;
                        s_CurrentMousePosition = evt.mousePosition;
                        s_StartPosition = handlePos;
                        s_StartPlaneOffset = CalcDeltaAlongDirections(evt.mousePosition, handlePos, offset, handleDir, slideDir1, slideDir2);
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(1);
                    }
                    break;
                case EventType.MouseDrag:
                    if (GUIUtility.hotControl == id)
                    {
                        // Measured in tests/projects/handlesmanipulators slider2d/persp: consecutive
                        // MouseDrag events at the same mousePosition do not accumulate evt.delta.
                        s_CurrentMousePosition = evt.mousePosition;
                        Vector2 currentOffset = CalcDeltaAlongDirections(s_CurrentMousePosition, s_StartPosition, offset, handleDir, slideDir1, slideDir2);
                        Vector2 delta = currentOffset - s_StartPlaneOffset;
                        delta.x = Handles.SnapValue(delta.x, snap.x);
                        delta.y = Handles.SnapValue(delta.y, snap.y);
                        handlePos = s_StartPosition + slideDir1 * delta.x + slideDir2 * delta.y;
                        GUI.changed = true;
                        evt.Use();
                    }
                    break;
                case EventType.MouseUp:
                    if (GUIUtility.hotControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = 0;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(0);
                    }
                    break;
                case EventType.Repaint:
                    Color temp = Handles.color;
                    if (id == GUIUtility.hotControl && GUI.enabled)
                        Handles.color = Handles.selectedColor;
                    if (capFunction != null)
                        capFunction(id, handlePos + offset, Quaternion.LookRotation(handleDir, slideDir1), handleSize, EventType.Repaint);
                    Handles.color = temp;
                    break;
            }
            return handlePos;
        }

        static Vector2 CalcDeltaAlongDirections(Vector2 mousePosition, Vector3 handlePos, Vector3 offset, Vector3 handleDir, Vector3 slideDir1, Vector3 slideDir2)
        {
            Vector3 worldPos = Handles.matrix.MultiplyPoint(handlePos + offset);
            Vector3 worldNormal = Handles.matrix.MultiplyVector(handleDir).normalized;
            Vector3 worldDir1 = Handles.matrix.MultiplyVector(slideDir1);
            Vector3 worldDir2 = Handles.matrix.MultiplyVector(slideDir2);
            if (Camera.current == null)
                return Vector2.zero;
            Ray ray = HandleUtility.GUIPointToWorldRay(mousePosition);
            Plane plane = new Plane(worldNormal, worldPos);
            if (!plane.Raycast(ray, out float enter))
                return Vector2.zero;
            Vector3 hit = ray.GetPoint(enter) - worldPos;
            float d1 = worldDir1.sqrMagnitude > 1e-8f ? Vector3.Dot(hit, worldDir1) / worldDir1.sqrMagnitude : 0f;
            float d2 = worldDir2.sqrMagnitude > 1e-8f ? Vector3.Dot(hit, worldDir2) / worldDir2.sqrMagnitude : 0f;
            return new Vector2(d1, d2);
        }
    }

    internal partial class FreeMove
    {
        static Vector2 s_StartMousePosition;
        static Vector2 s_CurrentMousePosition;
        static Vector3 s_StartPosition;

        static bool Measured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditorInternal.FreeMove." + member);
            return false;
        }

        public FreeMove()
        {
            Measured("ctor");
        }

        [Obsolete("Rotation parameter is obsolete.")]
        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Do(int id, Vector3 position, Quaternion rotation, float size, Vector3 snap, Handles.CapFunction handleFunction)
        {
            if (!Measured(nameof(Do))) return default;
            return Do(id, position, size, snap, handleFunction);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Vector3 Do(int id, Vector3 position, float size, Vector3 snap, Handles.CapFunction handleFunction)
        {
            if (!Measured(nameof(Do))) return default;
            Vector3 worldPos = Handles.matrix.MultiplyPoint(position);
            Matrix4x4 cachedMatrix = Handles.matrix;
            Event evt = Event.current;
            switch (evt.GetTypeForControl(id))
            {
                case EventType.Layout:
                case EventType.MouseMove:
                    Handles.matrix = Matrix4x4.identity;
                    try
                    {
                        Quaternion rot = Camera.current != null ? Camera.current.transform.rotation : Quaternion.identity;
                        handleFunction?.Invoke(id, worldPos, rot, size, EventType.Layout);
                    }
                    finally { Handles.matrix = cachedMatrix; }
                    break;
                case EventType.MouseDown:
                    if (HandleUtility.nearestControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = id;
                        s_CurrentMousePosition = s_StartMousePosition = evt.mousePosition;
                        s_StartPosition = position;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(1);
                    }
                    break;
                case EventType.MouseDrag:
                    if (GUIUtility.hotControl == id)
                    {
                        s_CurrentMousePosition += new Vector2(evt.delta.x, -evt.delta.y);
                        if (Camera.current != null)
                        {
                            Vector3 startWorld = cachedMatrix.MultiplyPoint(s_StartPosition);
                            Vector3 screenPos = Camera.current.WorldToScreenPoint(startWorld);
                            Vector2 deltaPx = EditorGUIUtility.PointsToPixels(s_CurrentMousePosition - s_StartMousePosition);
                            // Note: s_CurrentMousePosition tracks +x and -y (flipped to screen-space Y).
                            Vector3 newScreen = new Vector3(screenPos.x + deltaPx.x, screenPos.y + deltaPx.y, screenPos.z);
                            Vector3 newWorld = Camera.current.ScreenToWorldPoint(newScreen);
                            Vector3 newLocal = Handles.inverseMatrix.MultiplyPoint(newWorld);
                            Vector3 localDelta = newLocal - s_StartPosition;
                            localDelta = Handles.SnapValue(localDelta, snap);
                            position = s_StartPosition + localDelta;
                        }
                        GUI.changed = true;
                        evt.Use();
                    }
                    break;
                case EventType.MouseUp:
                    if (GUIUtility.hotControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = 0;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(0);
                    }
                    break;
                case EventType.Repaint:
                    Color temp = Handles.color;
                    if (id == GUIUtility.hotControl && GUI.enabled)
                        Handles.color = Handles.selectedColor;
                    Handles.matrix = Matrix4x4.identity;
                    try
                    {
                        Quaternion rot = Camera.current != null ? Camera.current.transform.rotation : Quaternion.identity;
                        handleFunction?.Invoke(id, worldPos, rot, size, EventType.Repaint);
                    }
                    finally
                    {
                        Handles.matrix = cachedMatrix;
                        Handles.color = temp;
                    }
                    break;
            }
            return position;
        }
    }

    internal partial class Disc
    {
        static Vector2 s_StartMousePosition;
        static Vector2 s_CurrentMousePosition;
        static Vector3 s_StartPosition;
        static Vector3 s_StartAxis;
        static Quaternion s_StartRotation;
        static float s_RotationDist;

        static bool Measured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditorInternal.Disc." + member);
            return false;
        }

        public Disc()
        {
            Measured("ctor");
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion Do(int id, Quaternion rotation, Vector3 position, Vector3 axis, float size, bool cutoffPlane, float snap)
        {
            if (!Measured(nameof(Do))) return default;
            return Do(id, rotation, position, axis, size, cutoffPlane, snap, false, true, Handles.color);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion Do(int id, Quaternion rotation, Vector3 position, Vector3 axis, float size, bool cutoffPlane, float snap, bool enableRayDrag, bool showHotArc, Color fillColor)
        {
            if (!Measured(nameof(Do))) return default;
            Event evt = Event.current;
            switch (evt.GetTypeForControl(id))
            {
                case EventType.Layout:
                case EventType.MouseMove:
                    float dist;
                    if (cutoffPlane && Camera.current != null)
                    {
                        Vector3 from = Vector3.Cross(axis, Camera.current.transform.forward).normalized;
                        if (from.sqrMagnitude < 1e-6f)
                            dist = HandleUtility.DistanceToDisc(position, axis, size);
                        else
                            dist = HandleUtility.DistanceToArc(position, axis, from, 180f, size);
                    }
                    else
                    {
                        dist = HandleUtility.DistanceToDisc(position, axis, size);
                    }
                    HandleUtility.AddControl(id, dist * 0.5f);
                    break;
                case EventType.MouseDown:
                    if (HandleUtility.nearestControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = id;
                        s_StartRotation = rotation;
                        s_StartPosition = HandleUtility.ClosestPointToDisc(position, axis, size);
                        s_StartAxis = Vector3.Cross(axis, s_StartPosition - position).normalized;
                        s_StartMousePosition = s_CurrentMousePosition = evt.mousePosition;
                        s_RotationDist = 0f;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(1);
                    }
                    break;
                case EventType.MouseDrag:
                    if (GUIUtility.hotControl == id)
                    {
                        s_CurrentMousePosition += evt.delta;
                        bool rayDrag = enableRayDrag && Camera.current != null
                            && Mathf.Abs(Vector3.Dot(Camera.current.transform.forward, Handles.matrix.MultiplyVector(axis).normalized)) > 0.25f;
                        float angleDeg;
                        if (rayDrag)
                        {
                            Vector3 worldCenter = Handles.matrix.MultiplyPoint(position);
                            Vector3 worldAxis = Handles.matrix.MultiplyVector(axis).normalized;
                            Plane plane = new Plane(worldAxis, worldCenter);
                            Ray ray0 = HandleUtility.GUIPointToWorldRay(s_StartMousePosition);
                            Ray ray1 = HandleUtility.GUIPointToWorldRay(s_CurrentMousePosition);
                            if (plane.Raycast(ray0, out float e0) && plane.Raycast(ray1, out float e1))
                            {
                                Vector3 v0 = (ray0.GetPoint(e0) - worldCenter).normalized;
                                Vector3 v1 = (ray1.GetPoint(e1) - worldCenter).normalized;
                                angleDeg = Vector3.SignedAngle(v0, v1, worldAxis);
                            }
                            else
                            {
                                angleDeg = HandleUtility.CalcLineTranslation(s_StartMousePosition, s_CurrentMousePosition, s_StartPosition, s_StartAxis) / Mathf.Max(size, 1e-4f) * 30f;
                            }
                        }
                        else
                        {
                            angleDeg = HandleUtility.CalcLineTranslation(s_StartMousePosition, s_CurrentMousePosition, s_StartPosition, s_StartAxis) / Mathf.Max(size, 1e-4f) * 30f;
                        }
                        s_RotationDist = Handles.SnapValue(angleDeg, snap);
                        rotation = Quaternion.AngleAxis(s_RotationDist, axis) * s_StartRotation;
                        GUI.changed = true;
                        evt.Use();
                    }
                    break;
                case EventType.MouseUp:
                    if (GUIUtility.hotControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = 0;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(0);
                    }
                    break;
                case EventType.Repaint:
                    Color temp = Handles.color;
                    if (id == GUIUtility.hotControl && GUI.enabled)
                        Handles.color = Handles.selectedColor;
                    if (cutoffPlane && Camera.current != null)
                    {
                        Vector3 from = Vector3.Cross(axis, Camera.current.transform.forward).normalized;
                        if (from.sqrMagnitude < 1e-6f)
                            Handles.DrawWireDisc(position, axis, size);
                        else
                            Handles.DrawWireArc(position, axis, from, 180f, size);
                    }
                    else
                    {
                        Handles.DrawWireDisc(position, axis, size);
                    }
                    Handles.color = temp;
                    break;
            }
            return rotation;
        }
    }

    internal partial class FreeRotate
    {
        static bool Measured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditorInternal.FreeRotate." + member);
            return false;
        }

        public FreeRotate()
        {
            Measured("ctor");
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static Quaternion Do(int id, Quaternion rotation, Vector3 position, float size)
        {
            if (!Measured(nameof(Do))) return default;
            return Do(id, rotation, position, size, true);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Quaternion Do(int id, Quaternion rotation, Vector3 position, float size, bool drawCircle)
        {
            if (!Measured(nameof(Do))) return default;
            Vector3 worldPos = Handles.matrix.MultiplyPoint(position);
            Matrix4x4 cachedMatrix = Handles.matrix;
            Event evt = Event.current;
            switch (evt.GetTypeForControl(id))
            {
                case EventType.Layout:
                case EventType.MouseMove:
                    HandleUtility.AddControl(id, HandleUtility.DistanceToCircle(position, size) + 5f);
                    break;
                case EventType.MouseDown:
                    if (HandleUtility.nearestControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = id;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(1);
                    }
                    break;
                case EventType.MouseDrag:
                    if (GUIUtility.hotControl == id)
                    {
                        bool shift = evt.shift;
                        if (Camera.current != null)
                        {
                            Vector3 right = Camera.current.transform.right;
                            Vector3 up = Camera.current.transform.up;
                            Vector3 worldDir = right * -evt.delta.y + up * -evt.delta.x;
                            Vector3 localAxis = Handles.inverseMatrix.MultiplyVector(worldDir);
                            if (localAxis.sqrMagnitude > 1e-12f)
                            {
                                float angle = evt.delta.magnitude * (shift ? 0.5f : 1f);
                                rotation = Quaternion.AngleAxis(angle, localAxis.normalized) * rotation;
                            }
                        }
                        GUI.changed = true;
                        evt.Use();
                    }
                    break;
                case EventType.MouseUp:
                    if (GUIUtility.hotControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = 0;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(0);
                    }
                    break;
                case EventType.Repaint:
                    if (drawCircle && Camera.current != null)
                    {
                        Color temp = Handles.color;
                        if (id == GUIUtility.hotControl && GUI.enabled)
                            Handles.color = Handles.selectedColor;
                        Handles.matrix = Matrix4x4.identity;
                        try { Handles.DrawWireDisc(worldPos, Camera.current.transform.forward, size); }
                        finally
                        {
                            Handles.matrix = cachedMatrix;
                            Handles.color = temp;
                        }
                    }
                    break;
            }
            return rotation;
        }
    }

    internal partial class SliderScale
    {
        static float s_StartScale;
        static float s_ScaleDrawLength = 1f;
        static float s_ValueDrag;
        static bool s_HasCenterDragStart;
        static Vector2 s_StartMousePosition;
        static Vector2 s_CurrentMousePosition;

        static bool Measured(string member)
        {
            if (Compat.EditorHandlesManipulatorsMeasured) return true;
            Stubs.NotImplemented("UnityEditorInternal.SliderScale." + member);
            return false;
        }

        public SliderScale()
        {
            Measured("ctor");
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static float DoAxis(int id, float scale, Vector3 position, Vector3 direction, Quaternion rotation, float size, float snap)
        {
            if (!Measured(nameof(DoAxis))) return default;
            return DoAxis(id, scale, position, direction, rotation, size, snap, 0f, 1f);
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static float DoAxis(int id, float scale, Vector3 position, Vector3 direction, Quaternion rotation, float size, float snap, float handleOffset, float lineScale)
        {
            if (!Measured(nameof(DoAxis))) return default;
            Event evt = Event.current;
            switch (evt.GetTypeForControl(id))
            {
                case EventType.Layout:
                case EventType.MouseMove:
                    HandleUtility.AddControl(id, HandleUtility.DistanceToLine(position + direction * (size * handleOffset), position + direction * (size * lineScale)));
                    HandleUtility.AddControl(id, HandleUtility.DistanceToCircle(position + direction * (size * lineScale), size * 0.2f));
                    break;
                case EventType.MouseDown:
                    if (HandleUtility.nearestControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = id;
                        s_CurrentMousePosition = s_StartMousePosition = evt.mousePosition;
                        s_StartScale = scale;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(1);
                    }
                    break;
                case EventType.MouseDrag:
                    if (GUIUtility.hotControl == id)
                    {
                        s_CurrentMousePosition += evt.delta;
                        float dist = HandleUtility.CalcLineTranslation(s_StartMousePosition, s_CurrentMousePosition, position, direction);
                        dist = Handles.SnapValue(dist, snap);
                        float factor = 1f + dist / Mathf.Max(size, 1e-4f);
                        s_ScaleDrawLength = factor;
                        scale = s_StartScale * factor;
                        GUI.changed = true;
                        evt.Use();
                    }
                    break;
                case EventType.MouseUp:
                    if (GUIUtility.hotControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = 0;
                        s_ScaleDrawLength = 1f;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(0);
                    }
                    break;
                case EventType.Repaint:
                    Color temp = Handles.color;
                    if (id == GUIUtility.hotControl && GUI.enabled)
                        Handles.color = Handles.selectedColor;
                    float drawLen = id == GUIUtility.hotControl ? s_ScaleDrawLength : 1f;
                    Vector3 endPos = position + direction * (size * lineScale * drawLen);
                    Handles.DrawLine(position + direction * (size * handleOffset), endPos);
                    Handles.CubeHandleCap(id, endPos, rotation, size * 0.1f, EventType.Repaint);
                    Handles.color = temp;
                    break;
            }
            return scale;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        internal static Vector3 DoAxis(int id, Vector3 scale, int scaleItemIndex, Vector3 position, Vector3 direction, Quaternion rotation, float size, float snap, float handleOffset, float lineScale, Vector3 initialScale, bool constrainProportionsScaling)
        {
            if (!Measured(nameof(DoAxis))) return default;
            EditorGUI.BeginChangeCheck();
            float before = scale[scaleItemIndex];
            float after = DoAxis(id, before, position, direction, rotation, size, snap, handleOffset, lineScale);
            if (!EditorGUI.EndChangeCheck())
                return scale;
            if (!constrainProportionsScaling)
            {
                scale[scaleItemIndex] = after;
                return scale;
            }
            float refComponent = initialScale[scaleItemIndex];
            if (Mathf.Abs(refComponent) > 1e-6f)
                return initialScale * (after / refComponent);
            if (Mathf.Abs(before) > 1e-6f)
                return scale * (after / before);
            scale[scaleItemIndex] = after;
            return scale;
        }

        [Unbound.ImplementedIn(Compat.EditorHandlesManipulatorsFamily)]
        public static float DoCenter(int id, float value, Vector3 position, Quaternion rotation, float size, Handles.CapFunction capFunction, float snap)
        {
            if (!Measured(nameof(DoCenter))) return default;
            Event evt = Event.current;
            switch (evt.GetTypeForControl(id))
            {
                case EventType.Layout:
                case EventType.MouseMove:
                    capFunction?.Invoke(id, position, rotation, size, EventType.Layout);
                    break;
                case EventType.MouseDown:
                    if (HandleUtility.nearestControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = id;
                        s_StartScale = value;
                        s_ValueDrag = 0f;
                        s_HasCenterDragStart = false;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(1);
                        // On MouseDown, Unity sets hotControl and consumes the event before
                        // querying SceneView.currentDrawingSceneView, throwing NullReferenceException
                        // when no SceneView is drawing (measured in tests/projects/handlesmanipulators
                        // scalevalue/persp).
                        var sv = SceneView.currentDrawingSceneView;
                        if (sv == null)
                            throw new NullReferenceException("Object reference not set to an instance of an object");
                        s_HasCenterDragStart = true;
                    }
                    break;
                case EventType.MouseDrag:
                    if (GUIUtility.hotControl == id)
                    {
                        s_ValueDrag += HandleUtility.niceMouseDelta * 0.01f;
                        // When MouseDown threw before initializing the drag anchor (no SceneView),
                        // Unity keeps value unchanged on drag (measured in scalevalue/persp).
                        if (s_HasCenterDragStart)
                        {
                            value = Handles.SnapValue(s_ValueDrag, snap) + s_StartScale;
                            s_ScaleDrawLength = value / (Mathf.Abs(s_StartScale) > 1e-6f ? s_StartScale : 1f);
                        }
                        GUI.changed = true;
                        evt.Use();
                    }
                    break;
                case EventType.MouseUp:
                    if (GUIUtility.hotControl == id && evt.button == 0)
                    {
                        GUIUtility.hotControl = 0;
                        s_ScaleDrawLength = 1f;
                        s_HasCenterDragStart = false;
                        evt.Use();
                        EditorGUIUtility.SetWantsMouseJumping(0);
                    }
                    break;
                case EventType.Repaint:
                    Color temp = Handles.color;
                    if (id == GUIUtility.hotControl && GUI.enabled)
                        Handles.color = Handles.selectedColor;
                    try { capFunction?.Invoke(id, position, rotation, size, EventType.Repaint); }
                    finally { Handles.color = temp; }
                    break;
            }
            return value;
        }
    }
}
