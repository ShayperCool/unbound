using System;
using Unbound.Runtime;

namespace UnityEngine
{
    /// <summary>
    /// A Transform with a rectangle placed relative to its parent's: the anchors pick a region of the
    /// parent rect, sizeDelta grows it, anchoredPosition places the pivot relative to the anchor
    /// reference point. These are the state; the local position follows from them and the parent.
    /// </summary>
    [NativeClass("RectTransform")]
    public sealed partial class RectTransform : Transform
    {
        public delegate void ReapplyDrivenProperties(RectTransform driven);

        public static event ReapplyDrivenProperties reapplyDrivenProperties;

        internal Vector2 m_AnchorMin = new Vector2(0.5f, 0.5f);
        internal Vector2 m_AnchorMax = new Vector2(0.5f, 0.5f);
        internal Vector2 m_AnchoredPosition;
        internal Vector2 m_SizeDelta = new Vector2(100f, 100f);
        internal Vector2 m_Pivot = new Vector2(0.5f, 0.5f);
        Rect m_LastRect;
        bool m_HasLastRect;
        bool m_SendChildDimensionsChange;

        /// <summary>Set by a component that controls this rect (a root Canvas, a layout group).</summary>
        internal Object m_DrivenBy;
        internal DrivenTransformProperties m_DrivenProperties;

        public RectTransform() { }

        public Rect rect
        {
            get
            { MainThreadCheck.Check("get_rect");
                var size = ParentSize() * (m_AnchorMax - m_AnchorMin) + m_SizeDelta;
                return new Rect(-m_Pivot.x * size.x, -m_Pivot.y * size.y, size.x, size.y);
            }
        }

        public bool sendChildDimensionsChange
        {
            get { MainThreadCheck.Check("get_sendChildDimensionsChange"); return m_SendChildDimensionsChange; }
            set { MainThreadCheck.Check("set_sendChildDimensionsChange"); m_SendChildDimensionsChange = value; }
        }

        public Vector2 anchorMin
        {
            get { MainThreadCheck.Check("get_anchorMin"); return m_AnchorMin; }
            set { MainThreadCheck.Check("set_anchorMin"); if (m_AnchorMin != value) { m_AnchorMin = value; DimensionsChanged(); UnityEditor.EditorUtility.MarkObjectDirty(this); } }
        }

        public Vector2 anchorMax
        {
            get { MainThreadCheck.Check("get_anchorMax"); return m_AnchorMax; }
            set { MainThreadCheck.Check("set_anchorMax"); if (m_AnchorMax != value) { m_AnchorMax = value; DimensionsChanged(); UnityEditor.EditorUtility.MarkObjectDirty(this); } }
        }

        public Vector2 anchoredPosition
        {
            get { MainThreadCheck.Check("get_anchoredPosition"); return m_AnchoredPosition; }
            set { MainThreadCheck.Check("set_anchoredPosition"); if (m_AnchoredPosition != value) { m_AnchoredPosition = value; MarkChanged(layoutChanged: true, deferDirty: false); UnityEditor.EditorUtility.MarkObjectDirty(this); } }
        }

        public Vector3 anchoredPosition3D
        {
            get => new Vector3(m_AnchoredPosition.x, m_AnchoredPosition.y, m_LocalPosition.z);
            set
            {
                var position = new Vector2(value.x, value.y);
                bool layoutChanged = !position.Equals(m_AnchoredPosition);
                bool zChanged = m_LocalPosition.z != value.z;
                m_AnchoredPosition = position;
                m_LocalPosition.z = value.z;
                MarkChanged(layoutChanged, deferDirty: false);
                if (layoutChanged || zChanged) UnityEditor.EditorUtility.MarkObjectDirty(this);
            }
        }

        public Vector2 sizeDelta
        {
            get { MainThreadCheck.Check("get_sizeDelta"); return m_SizeDelta; }
            set { MainThreadCheck.Check("set_sizeDelta"); if (m_SizeDelta != value) { m_SizeDelta = value; DimensionsChanged(); UnityEditor.EditorUtility.MarkObjectDirty(this); } }
        }

        public Vector2 pivot
        {
            get { MainThreadCheck.Check("get_pivot"); return m_Pivot; }
            set { MainThreadCheck.Check("set_pivot"); if (m_Pivot != value) { m_Pivot = value; DimensionsChanged(); UnityEditor.EditorUtility.MarkObjectDirty(this); } }
        }

        public Vector2 offsetMin
        {
            get => m_AnchoredPosition - Vector2.Scale(m_SizeDelta, m_Pivot);
            set
            {
                var offset = value - (m_AnchoredPosition - Vector2.Scale(m_SizeDelta, m_Pivot));
                bool changed = !offset.Equals(Vector2.zero);
                m_SizeDelta -= offset;
                m_AnchoredPosition += Vector2.Scale(offset, Vector2.one - m_Pivot);
                DimensionsChanged(changed);
                if (changed) UnityEditor.EditorUtility.MarkObjectDirty(this);
            }
        }

        public Vector2 offsetMax
        {
            get => m_AnchoredPosition + Vector2.Scale(m_SizeDelta, Vector2.one - m_Pivot);
            set
            {
                var offset = value - (m_AnchoredPosition + Vector2.Scale(m_SizeDelta, Vector2.one - m_Pivot));
                bool changed = !offset.Equals(Vector2.zero);
                m_SizeDelta += offset;
                m_AnchoredPosition += Vector2.Scale(offset, m_Pivot);
                DimensionsChanged(changed);
                if (changed) UnityEditor.EditorUtility.MarkObjectDirty(this);
            }
        }

        public Object drivenByObject
        {
            get => m_DrivenBy;
            internal set => m_DrivenBy = value;
        }

        internal DrivenTransformProperties drivenProperties
        {
            get => m_DrivenProperties;
            set => m_DrivenProperties = value;
        }

        Vector2 ParentSize() => m_Parent is RectTransform parentRect ? parentRect.rect.size : Vector2.zero;

        /// <summary>Where anchoredPosition is measured from, in the parent's space.</summary>
        internal Vector2 AnchorReference()
        {
            if (!(m_Parent is RectTransform parentRect)) return Vector2.zero;
            var r = parentRect.rect;
            var anchor = new Vector2(
                Mathf.LerpUnclamped(m_AnchorMin.x, m_AnchorMax.x, m_Pivot.x),
                Mathf.LerpUnclamped(m_AnchorMin.y, m_AnchorMax.y, m_Pivot.y));
            return r.min + Vector2.Scale(r.size, anchor);
        }

        internal override Vector3 GetLocalPosition()
        {
            var reference = AnchorReference();
            return new Vector3(reference.x + m_AnchoredPosition.x, reference.y + m_AnchoredPosition.y, m_LocalPosition.z);
        }

        internal override void SetLocalPosition(Vector3 value)
        {
            var reference = AnchorReference();
            var position = new Vector2(value.x - reference.x, value.y - reference.y);
            bool layoutChanged = !position.Equals(m_AnchoredPosition);
            m_AnchoredPosition = position;
            m_LocalPosition = value;
            MarkChanged(layoutChanged);
        }

        public void ForceUpdateRectTransforms() => EnsureWorld();

        public void GetLocalCorners(Vector3[] fourCornersArray)
        {
            if (fourCornersArray == null || fourCornersArray.Length < 4)
            {
                Debug.LogError("Calling GetLocalCorners with an array that is null or has less than 4 elements.");
                return;
            }
            var r = rect;
            fourCornersArray[0] = new Vector3(r.xMin, r.yMin, 0f);
            fourCornersArray[1] = new Vector3(r.xMin, r.yMax, 0f);
            fourCornersArray[2] = new Vector3(r.xMax, r.yMax, 0f);
            fourCornersArray[3] = new Vector3(r.xMax, r.yMin, 0f);
        }

        public void GetWorldCorners(Vector3[] fourCornersArray)
        {
            if (fourCornersArray == null || fourCornersArray.Length < 4)
            {
                Debug.LogError("Calling GetWorldCorners with an array that is null or has less than 4 elements.");
                return;
            }
            GetLocalCorners(fourCornersArray);
            var m = localToWorldMatrix;
            for (int i = 0; i < 4; i++) fourCornersArray[i] = m.MultiplyPoint(fourCornersArray[i]);
        }

        public void SetInsetAndSizeFromParentEdge(Edge edge, float inset, float size)
        {
            int axis = edge == Edge.Top || edge == Edge.Bottom ? 1 : 0;
            bool end = edge == Edge.Top || edge == Edge.Right;
            float anchorValue = end ? 1f : 0f;
            var min = m_AnchorMin;
            var max = m_AnchorMax;
            min[axis] = anchorValue;
            max[axis] = anchorValue;
            var sd = m_SizeDelta;
            sd[axis] = size;
            var pos = m_AnchoredPosition;
            pos[axis] = end ? -inset - size * (1f - m_Pivot[axis]) : inset + size * m_Pivot[axis];
            bool layoutChanged = !m_AnchorMin.Equals(min) || !m_AnchorMax.Equals(max)
                || !m_SizeDelta.Equals(sd) || !m_AnchoredPosition.Equals(pos);
            m_AnchorMin = min;
            m_AnchorMax = max;
            m_SizeDelta = sd;
            m_AnchoredPosition = pos;
            DimensionsChanged(layoutChanged);
        }

        public void SetSizeWithCurrentAnchors(Axis axis, float size)
        {
            int i = (int)axis;
            var sd = m_SizeDelta;
            sd[i] = size - ParentSize()[i] * (m_AnchorMax[i] - m_AnchorMin[i]);
            sizeDelta = sd;
        }

        internal static void SendReapplyDrivenProperties(RectTransform driven) => reapplyDrivenProperties?.Invoke(driven);

        /// <summary>The rect may have changed: move dependents and tell the scripts whose rect did.</summary>
        void DimensionsChanged(bool layoutChanged = true)
        {
            MarkChanged(layoutChanged, deferDirty: false);
        }

        bool m_SkipActivationReapply;

        internal override void OnAttached()
        {
            // Replacing an existing Transform is an API creation. Loaders and clones attach
            // their Transform to a bare object and publish it after copying its state.
            if (m_GameObject.m_Transform != null) SendReapplyDrivenProperties(this);
        }

        internal override void OnEngineEnable()
        {
            if (!m_SkipActivationReapply) SendReapplyDrivenProperties(this);
            m_SkipActivationReapply = false;
        }

        internal override void OnEngineDisable() => SendReapplyDrivenProperties(this);

        internal override void OnLocalChanged() => NotifyIfRectChanged();

        internal override void OnParentChanged() => NotifyIfRectChanged();

        internal override void OnHierarchyChanged() => NotifyIfRectChanged();

        void NotifyIfRectChanged()
        {
            var r = rect;
            if (m_HasLastRect && r == m_LastRect) return;
            bool first = !m_HasLastRect;
            m_LastRect = r;
            m_HasLastRect = true;
            if (first || m_GameObject == null || m_GameObject.m_IsPrefabAsset) return;
            UiMessages.DimensionsChanged(this);
        }

        internal override void KeepWorldPose(Vector3 worldPosition, Quaternion worldRotation, Vector3 worldScale, Transform newParent)
        {
            if (m_HasLastRect) m_SizeDelta = m_LastRect.size - ParentSize() * (m_AnchorMax - m_AnchorMin);
            base.KeepWorldPose(worldPosition, worldRotation, worldScale, newParent);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (RectTransform)source;
            m_LastRect = s.rect;
            m_HasLastRect = true;
            m_SkipActivationReapply = true;
            m_AnchorMin = s.m_AnchorMin;
            m_AnchorMax = s.m_AnchorMax;
            m_AnchoredPosition = s.m_AnchoredPosition;
            m_SizeDelta = s.m_SizeDelta;
            m_Pivot = s.m_Pivot;
            m_LocalPosition = s.m_LocalPosition;
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            base.ReadSerialized(body, resolver);
            m_AnchorMin = body.Vector2("m_AnchorMin");
            m_AnchorMax = body.Vector2("m_AnchorMax");
            m_AnchoredPosition = body.Vector2("m_AnchoredPosition");
            m_SizeDelta = body.Vector2("m_SizeDelta");
            m_Pivot = body.Get("m_Pivot") != null ? body.Vector2("m_Pivot") : new Vector2(0.5f, 0.5f);
            InitializePoseSnapshot();
        }

        /// <summary>The Transform's fields, then those <see cref="ReadSerialized"/> reads, as a
        /// RectTransform's document has them.</summary>
        internal override void WriteSerialized(Unbound.Runtime.UnityYamlWriter.Writer w)
        {
            base.WriteSerialized(w);
            w.Vector2("m_AnchorMin", m_AnchorMin);
            w.Vector2("m_AnchorMax", m_AnchorMax);
            w.Vector2("m_AnchoredPosition", m_AnchoredPosition);
            w.Vector2("m_SizeDelta", m_SizeDelta);
            w.Vector2("m_Pivot", m_Pivot);
        }

        public enum Edge
        {
            Left = 0,
            Right = 1,
            Top = 2,
            Bottom = 3,
        }

        public enum Axis
        {
            Horizontal = 0,
            Vertical = 1,
        }
    }

    [Flags]
    public enum DrivenTransformProperties
    {
        None = 0,
        All = -1,
        AnchoredPositionX = 2,
        AnchoredPositionY = 4,
        AnchoredPositionZ = 8,
        Rotation = 16,
        ScaleX = 32,
        ScaleY = 64,
        ScaleZ = 128,
        AnchorMinX = 256,
        AnchorMinY = 512,
        AnchorMaxX = 1024,
        AnchorMaxY = 2048,
        SizeDeltaX = 4096,
        SizeDeltaY = 8192,
        PivotX = 16384,
        PivotY = 32768,
        AnchoredPosition = 6,
        AnchoredPosition3D = 14,
        Scale = 224,
        AnchorMin = 768,
        AnchorMax = 3072,
        Anchors = 3840,
        SizeDelta = 12288,
        Pivot = 49152,
    }

    /// <summary>Records which RectTransform properties a component drives (an Editor concept; at
    /// runtime it only marks the driver).</summary>
    public partial struct DrivenRectTransformTracker
    {
        System.Collections.Generic.List<RectTransform> m_Tracked;

        public void Add(Object driver, RectTransform rectTransform, DrivenTransformProperties drivenProperties)
        {
            if (rectTransform == null) return;
            m_Tracked ??= new System.Collections.Generic.List<RectTransform>();
            if (rectTransform.m_DrivenBy != driver)
                rectTransform.m_DrivenProperties = DrivenTransformProperties.None;
            rectTransform.m_DrivenBy = driver;
            rectTransform.m_DrivenProperties |= drivenProperties;
            m_Tracked.Add(rectTransform);
        }

        /// <summary>As Unity's: the tracked RectTransforms are no longer driven.</summary>
        public void Clear()
        {
            if (m_Tracked == null) return;
            foreach (var rt in m_Tracked)
            {
                if (rt == null) continue;
                rt.m_DrivenBy = null;
                rt.m_DrivenProperties = DrivenTransformProperties.None;
            }
            m_Tracked.Clear();
        }

        [Obsolete("revertValues parameter is ignored. Please use Clear() instead.")]
        public void Clear(bool revertValues) => Clear();

        [Unbound.EditorFaithful("undo recording of driven values happens outside Play mode only")]
        public static void StopRecordingUndo() { }

        [Unbound.EditorFaithful("undo recording of driven values happens outside Play mode only")]
        public static void StartRecordingUndo() { }
    }

    /// <summary>Marks a class as the managed side of a native engine class (Unity's binding attribute).</summary>
    [global::System.@AttributeUsageAttribute(global::System.AttributeTargets.Class | global::System.AttributeTargets.Struct, Inherited = false)]
    internal sealed partial class NativeClassAttribute : Attribute
    {
        public NativeClassAttribute(string name) { }
    }
}

namespace Unbound.Runtime
{
    /// <summary>UI dimension messages on a rect and its flagged direct parent.</summary>
    internal static class UiMessages
    {
        internal static void DimensionsChanged(UnityEngine.RectTransform t)
        {
            var go = t.m_GameObject;
            if (go == null || go.m_Destroyed) return;
            Messaging.SendFast(go, "OnRectTransformDimensionsChange");
            // A self callback can reparent the rect, so resolve the receiver afterward.
            if (t.m_Parent is UnityEngine.RectTransform parent && parent.sendChildDimensionsChange)
                Messaging.SendFast(parent.m_GameObject, "OnChildRectTransformDimensionsChange");
        }
    }
}
