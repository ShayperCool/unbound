using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine;
using Object = UnityEngine.Object;

namespace UnityEditor
{
    public enum InspectorMode
    {
        Normal = 0,
        Debug = 1,
        DebugInternal = 2,
    }

    internal partial interface IToolModeOwner
    {
        int GetInstanceID();
        Bounds GetWorldBoundsOfTargets();
        bool ModeSurvivesSelectionChange(int toolMode);
        bool areToolModesAvailable { get; }
    }

    internal partial interface IPropertyView
    {
        InspectorMode inspectorMode { get; }
    }

    /// <summary>
    /// An inspector of objects: the [CustomEditor] class for their type (else the Editor's own for
    /// built-in types, a generic one for others), its targets and its SerializedObject, OnEnable when
    /// made and OnDisable when destroyed. Unbound shows no inspectors: OnInspectorGUI draws only in an
    /// OnGUI (outside one it throws, as the Editor's does).
    /// </summary>
    [global::UnityEngine.@ExcludeFromObjectFactoryAttribute] public partial class Editor : ScriptableObject, IToolModeOwner
    {
        internal static float kLineHeight = 18f;
        internal delegate void OnEditorGUIDelegate(Editor editor, Rect drawRect);
        internal static OnEditorGUIDelegate OnPostIconGUI;

        internal partial class SerializedObjectNotCreatableException : Exception
        {
            public SerializedObjectNotCreatableException(string msg) : base(msg) { }
        }

        internal Object[] m_Targets;
        internal Object m_Context;
        internal SerializedObject m_SerializedObject;
        internal bool hideInspector;
        InspectorMode m_InspectorMode;
        bool m_FirstInspectedEditor;
        int m_IsDirty = 1;
        IPropertyView m_PropertyViewer;

        internal InspectorMode inspectorMode
        {
            get
            {
                if (!Compat.EditorUtilsProgramMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.inspectorMode");
                    return default;
                }
                return Compat.EditorToolsUtilsMeasured && m_PropertyViewer != null
                    ? m_PropertyViewer.inspectorMode
                    : m_InspectorMode;
            }
            set
            {
                if (!Compat.EditorUtilsProgramMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.inspectorMode");
                    return;
                }
                if (m_InspectorMode != value)
                {
                    m_InspectorMode = value;
                    m_SerializedObject = null;
                }
            }
        }

        internal bool firstInspectedEditor
        {
            [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
            get
            {
                if (!Compat.EditorMaterialEditorMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.firstInspectedEditor");
                    return default;
                }
                return m_FirstInspectedEditor;
            }
            [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
            set
            {
                if (!Compat.EditorMaterialEditorMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.firstInspectedEditor");
                    return;
                }
                m_FirstInspectedEditor = value;
            }
        }

        public Editor() { }

        public Object target
        {
            get => m_Targets[referenceTargetIndex];
            set => throw new InvalidOperationException("You can't set the target on an editor.");
        }

        public Object[] targets
        {
            get
            {
                if (!m_AllowMultiObjectAccess)
                    Debug.LogError("The targets array should not be used inside OnSceneGUI or OnPreviewGUI. Use the single target property instead.");
                return m_Targets;
            }
        }

        public SerializedObject serializedObject
        {
            get
            {
                if (!m_AllowMultiObjectAccess)
                    Debug.LogError("The serializedObject should not be used inside OnSceneGUI or OnPreviewGUI. Use the target property directly instead.");
                if (m_SerializedObject == null)
                {
                    // Reading `targets` preserves the multi-object access error on the first read
                    // inside OnSceneGUI/OnPreviewGUI (Unity 6000.0 Editor.cs CreateSerializedObject).
                    _ = targets;
                }
                return GetSerializedObjectInternal();
            }
        }

        internal virtual void PostSerializedObjectCreation() { }

        /// <summary>The serialized object of the targets, made without the preview-time errors of
        /// <see cref="serializedObject"/>.</summary>
        internal virtual SerializedObject GetSerializedObjectInternal()
        {
            if (m_SerializedObject == null)
            {
                try
                {
                    var t = m_Targets;
                    if (t == null || t.Length == 0)
                        m_SerializedObject = SerializedObject.CreateEmpty(m_Context);
                    else if (Array.TrueForAll(t, o => o != null))
                        m_SerializedObject = new SerializedObject(t, m_Context);
                    else
                        return null;
                    PostSerializedObjectCreation();
                }
                catch (ArgumentException)
                {
                    m_SerializedObject = null;
                    throw;
                }
            }
            return m_SerializedObject;
        }

        public bool hasUnsavedChanges { get; protected set; }

        /// <summary>What the Editor asks before it discards the editor's unsaved changes.</summary>
        public string saveChangesMessage { get; protected set; }

        /// <summary>Saves the editor's changes: the base class only has none left.</summary>
        public virtual void SaveChanges() => hasUnsavedChanges = false;

        /// <summary>Drops the editor's changes: the base class only has none left.</summary>
        public virtual void DiscardChanges() => hasUnsavedChanges = false;

        [global::System.ComponentModel.EditorBrowsable(global::System.ComponentModel.EditorBrowsableState.Never)]
        public void Initialize(Object[] targets) =>
            throw new InvalidOperationException("You shouldn't call Initialize for Editors");

        internal void InternalSetTargets(Object[] t) => m_Targets = t;

        public static Editor CreateEditor(Object targetObject) => CreateEditor(targetObject, null);

        public static Editor CreateEditor(Object targetObject, Type editorType) => targetObject == null ? null : Make(new[] { targetObject }, null, editorType);

        public static Editor CreateEditor(Object[] targetObjects) => CreateEditor(targetObjects, null);

        public static Editor CreateEditor(Object[] targetObjects, Type editorType) =>
            targetObjects == null || targetObjects.Length == 0 || targetObjects.Any(o => o == null) ? null : Make(targetObjects, null, editorType);

        public static Editor CreateEditorWithContext(Object[] targetObjects, Object context) => CreateEditorWithContext(targetObjects, context, null);

        public static Editor CreateEditorWithContext(Object[] targetObjects, Object context, Type editorType) =>
            targetObjects == null || targetObjects.Length == 0 || targetObjects.Any(o => o == null) ? null : Make(targetObjects, context, editorType);

        public static void CreateCachedEditor(Object targetObject, Type editorType, ref Editor previousEditor) =>
            CreateCachedEditorWithContext(new[] { targetObject }, null, editorType, ref previousEditor);

        public static void CreateCachedEditor(Object[] targetObjects, Type editorType, ref Editor previousEditor) =>
            CreateCachedEditorWithContext(targetObjects, null, editorType, ref previousEditor);

        public static void CreateCachedEditorWithContext(Object targetObject, Object context, Type editorType, ref Editor previousEditor) =>
            CreateCachedEditorWithContext(new[] { targetObject }, context, editorType, ref previousEditor);

        /// <summary>Keeps the previous editor when it inspects the same objects with the same class.</summary>
        public static void CreateCachedEditorWithContext(Object[] targetObjects, Object context, Type editorType, ref Editor previousEditor)
        {
            if (previousEditor != null && ArrayUtility.ArrayEquals(previousEditor.m_Targets, targetObjects) && previousEditor.m_Context == context
                && (editorType == null || previousEditor.GetType() == editorType))
                return;
            if (previousEditor != null) DestroyImmediate(previousEditor);
            previousEditor = CreateEditorWithContext(targetObjects, context, editorType);
        }

        static Editor Make(Object[] targets, Object context, Type editorType)
        {
            var type = editorType ?? CustomEditors.Find(targets[0].GetType(), targets.Length > 1);
            if (type == null || type.IsAbstract || !typeof(Editor).IsAssignableFrom(type))
            {
                if (editorType != null) Debug.LogError($"'{editorType.Name}' is not an Editor type.");
                return null;
            }
            var editor = (Editor)CreateInstanceWithoutCallbacks(type);
            editor.hideFlags = HideFlags.HideAndDontSave;
            editor.m_Targets = (Object[])targets.Clone();
            editor.m_Context = context;
            editor.RunCreationCallbacks();
            return editor;
        }

        /// <summary>The fields of the targets, each with its own control: only inside an OnGUI.</summary>
        public bool DrawDefaultInspector()
        {
            EditorGUI.RequireGUI();
            var so = serializedObject;
            if (so == null || !so.isValid) return false;
            EditorGUI.BeginChangeCheck();
            so.UpdateIfRequiredOrScript();
            var it = so.GetIterator();
            for (bool enter = true; it.NextVisible(enter); enter = false)
            {
                if (it.propertyPath == "m_Script") continue;
                EditorGUILayout.PropertyField(it, true);
            }
            so.ApplyModifiedProperties();
            return EditorGUI.EndChangeCheck();
        }

        [Unbound.EditorFaithful("no inspector window draws editors (as the batch-mode Editor)")]
        public void Repaint() { }

        public virtual void OnInspectorGUI() => DrawDefaultInspector();

        /// <summary>The editor's UI Toolkit GUI: none unless the editor builds one, and an
        /// InspectorElement then draws its IMGUI.</summary>
        [Unbound.EditorFaithful("Unity's base implementation")]
        public virtual UnityEngine.UIElements.VisualElement CreateInspectorGUI() => null;

        [Unbound.EditorFaithful("Unity's base implementation (tests/projects/inspectorelement editor.base)")]
        public virtual bool UseDefaultMargins() => true;

        [Unbound.EditorFaithful("Unity's base implementation")]
        public virtual bool RequiresConstantRepaint() => false;

        internal IPropertyView propertyViewer
        {
            [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
            get
            {
                if (!Compat.EditorToolsUtilsMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.propertyViewer");
                    return default;
                }
                return m_PropertyViewer;
            }
            [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
            set
            {
                if (!Compat.EditorToolsUtilsMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.propertyViewer");
                    return;
                }
                if (m_PropertyViewer != value)
                {
                    m_PropertyViewer = value;
                    if (value != null && m_InspectorMode != value.inspectorMode)
                    {
                        m_InspectorMode = value.inspectorMode;
                        m_SerializedObject = null;
                    }
                }
            }
        }

        internal bool canEditMultipleObjects
        {
            [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
            get
            {
                if (!Compat.EditorToolsUtilsMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.canEditMultipleObjects");
                    return default;
                }
                return Attribute.IsDefined(GetType(), typeof(CanEditMultipleObjects), false);
            }
        }

        internal bool isInspectorDirty
        {
            [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
            get
            {
                if (!Compat.EditorToolsUtilsMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.isInspectorDirty");
                    return default;
                }
                return m_IsDirty != 0;
            }
            [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
            set
            {
                if (!Compat.EditorToolsUtilsMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.isInspectorDirty");
                    return;
                }
                m_IsDirty = value ? 1 : 0;
            }
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal virtual bool HasLargeHeader()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.HasLargeHeader");
                return default;
            }
            return AssetDatabase.IsMainAsset(target) || AssetDatabase.IsSubAsset(target);
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        protected virtual bool ShouldHideOpenButton()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.ShouldHideOpenButton");
                return default;
            }
            return false;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal virtual bool CanOpenMultipleObjects()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.CanOpenMultipleObjects");
                return default;
            }
            return true;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal virtual bool ShouldTryToMakeEditableOnOpen()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.ShouldTryToMakeEditableOnOpen");
                return default;
            }
            return true;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal void InternalSetHidden(bool hidden)
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.InternalSetHidden");
                return;
            }
            hideInspector = hidden;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal void InternalSetContextObject(Object context)
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.InternalSetContextObject");
                return;
            }
            m_Context = context;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal void CleanupPropertyEditor()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.CleanupPropertyEditor");
                return;
            }
            if (m_SerializedObject != null)
            {
                m_SerializedObject.Dispose();
                m_SerializedObject = null;
            }
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal virtual void OnForceReloadInspector()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.OnForceReloadInspector");
                return;
            }
            if (m_SerializedObject != null)
            {
                m_SerializedObject.SetIsDifferentCacheDirty();
                InternalSetTargets(m_SerializedObject.targetObjects);
            }
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal virtual bool GetOptimizedGUIBlock(bool isDirty, bool isVisible, out float height)
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                height = default;
                Stubs.NotImplemented("UnityEditor.Editor.GetOptimizedGUIBlock");
                return default;
            }
            height = -1f;
            return false;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal virtual bool OnOptimizedInspectorGUI(Rect contentRect)
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.OnOptimizedInspectorGUI");
                return default;
            }
            Debug.LogError("Not supported");
            return false;
        }

        static Bounds CalculateGameObjectBounds(GameObject go)
        {
            if (go == null) return new Bounds();
            var renderers = go.GetComponentsInChildren<Renderer>();
            if (renderers.Length > 0)
            {
                Bounds b = renderers[0].bounds;
                for (int i = 1; i < renderers.Length; i++) b.Encapsulate(renderers[i].bounds);
                return b;
            }
            return go.transform != null ? new Bounds(go.transform.position, Vector3.zero) : new Bounds();
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal virtual Bounds GetWorldBoundsOfTarget(Object targetObject)
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.GetWorldBoundsOfTarget");
                return default;
            }
            return targetObject is Component c ? CalculateGameObjectBounds(c.gameObject) : new Bounds();
        }

        bool IToolModeOwner.areToolModesAvailable
        {
            [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
            get
            {
                if (!Compat.EditorToolsUtilsMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.Editor.areToolModesAvailable");
                    return default;
                }
                return !EditorUtility.IsPersistent(target);
            }
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        Bounds IToolModeOwner.GetWorldBoundsOfTargets()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.GetWorldBoundsOfTargets");
                return default;
            }
            var result = new Bounds();
            bool initialized = false;
            var list = targets;
            if (list != null)
            {
                for (int i = 0; i < list.Length; i++)
                {
                    var t = list[i];
                    if (t == null) continue;
                    Bounds targetBounds = GetWorldBoundsOfTarget(t);
                    if (!initialized)
                    {
                        result = targetBounds;
                        initialized = true;
                    }
                    else
                    {
                        result.Encapsulate(targetBounds);
                    }
                }
            }
            return result;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        bool IToolModeOwner.ModeSurvivesSelectionChange(int toolMode)
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.ModeSurvivesSelectionChange");
                return default;
            }
            return false;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        int IToolModeOwner.GetInstanceID()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.GetInstanceID");
                return default;
            }
            return GetInstanceID();
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal static bool IsAppropriateFileOpenForEdit(Object assetObject)
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.IsAppropriateFileOpenForEdit");
                return default;
            }
            if ((object)assetObject == null)
                return false;
            int instanceID = assetObject.GetInstanceID();
            if (instanceID == 0)
                return false;
            StatusQueryOptions opts = EditorUserSettings.allowAsyncStatusUpdate
                ? StatusQueryOptions.UseCachedAsync
                : StatusQueryOptions.UseCachedIfPossible;
            if (AssetDatabase.IsNativeAsset(assetObject))
            {
                string assetPath = AssetDatabase.GetAssetPath(instanceID);
                if (!AssetDatabase.IsOpenForEdit(assetPath, opts))
                    return false;
            }
            else if (AssetDatabase.IsForeignAsset(assetObject))
            {
                if (!AssetDatabase.IsMetaFileOpenForEdit(assetObject, opts))
                    return false;
            }
            return true;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal virtual bool IsEnabled()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.IsEnabled");
                return default;
            }
            var list = targets;
            if (list == null) return true;
            for (int i = 0; i < list.Length; i++)
            {
                var t = list[i];
                if (t == null) return false;
                if ((t.hideFlags & HideFlags.NotEditable) != 0) return false;
                if (EditorUtility.IsPersistent(t) && !IsAppropriateFileOpenForEdit(t)) return false;
            }
            return true;
        }

        [Unbound.ImplementedIn(Compat.EditorToolsUtilsFamily)]
        internal bool IsOpenForEdit()
        {
            if (!Compat.EditorToolsUtilsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.Editor.IsOpenForEdit");
                return default;
            }
            var list = targets;
            if (list == null) return true;
            for (int i = 0; i < list.Length; i++)
            {
                var t = list[i];
                if (EditorUtility.IsPersistent(t) && !IsAppropriateFileOpenForEdit(t)) return false;
            }
            return true;
        }
    }

    /// <summary>Which editor inspects a type: a [CustomEditor] class for it (or for a base class with
    /// editorForChildClasses), fallbacks last; else the Editor's built-in inspector of the type.</summary>
    internal static class CustomEditors
    {
        static readonly Dictionary<Type, string> s_BuiltIn = new Dictionary<Type, string>
        {
            [typeof(Transform)] = "UnityEditor.TransformInspector",
            [typeof(GameObject)] = "UnityEditor.GameObjectInspector",
            [typeof(Material)] = "UnityEditor.MaterialEditor",
        };

        internal static Type Find(Type target, bool multiEdit)
        {
            var custom = CustomEditorAttributes.FindCustomEditorTypeByType(target, multiEdit);
            if (custom != null) return custom;
            for (var t = target; t != null; t = t.BaseType)
                if (s_BuiltIn.TryGetValue(t, out var name)) return typeof(Editor).Assembly.GetType(name);
            return typeof(Editor).Assembly.GetType("UnityEditor.GenericInspector");
        }
    }

    public partial class CustomEditor : Attribute
    {
        internal Type m_InspectedType;
        internal bool m_EditorForChildClasses;

        public CustomEditor(Type inspectedType) => m_InspectedType = inspectedType;

        public CustomEditor(Type inspectedType, bool editorForChildClasses)
        {
            m_InspectedType = inspectedType;
            m_EditorForChildClasses = editorForChildClasses;
        }

        public bool isFallback { get; set; }
    }

    /// <summary>The targets of a focused inspector and default tracker state. Batch opening retains
    /// the lock without instantiating inspector editors.</summary>
    [global::System.Serializable]
    public sealed partial class ActiveEditorTracker
    {
        static ActiveEditorTracker s_Shared;
        static ActiveEditorTracker s_Fallback;
        static readonly List<WeakReference<ActiveEditorTracker>> s_LiveTrackers = new List<WeakReference<ActiveEditorTracker>>();
        static int s_NextCompactionCount = 16;
        static bool s_SharedPendingPlayModeDirty;

        Object[] m_FocusedTargets;
        bool m_IsLocked;
        bool m_IsDirty;
        InspectorMode m_InspectorMode;
        DataMode m_DataMode;

        static Action s_EditorTrackerRebuilt;

        internal static event Action editorTrackerRebuilt
        {
            add
            {
                if (!Compat.EditorToolsManagerMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.editorTrackerRebuilt");
                    return;
                }
                s_EditorTrackerRebuilt += value;
            }
            remove => s_EditorTrackerRebuilt -= value;
        }

        internal bool IsLockedNoStub => m_IsLocked && (m_FocusedTargets != null || Compat.SceneViewHelpersMeasured);
        Object[] m_LockedTargets;

        public ActiveEditorTracker()
        {
            RegisterLive(this);
        }

        ActiveEditorTracker(bool registerLive)
        {
            if (registerLive) RegisterLive(this);
        }

        internal ActiveEditorTracker(Object focusedTarget)
        {
            m_FocusedTargets = new[] { focusedTarget };
            m_IsLocked = true;
            RegisterLive(this);
        }

        static void RegisterLive(ActiveEditorTracker tracker)
        {
            if (!Compat.DefaultConstructorStateMeasured) return;
            if (s_LiveTrackers.Count >= s_NextCompactionCount)
                CompactLiveTrackers();
            s_LiveTrackers.Add(new WeakReference<ActiveEditorTracker>(tracker));
        }

        static void CompactLiveTrackers()
        {
            int write = 0;
            for (int i = 0; i < s_LiveTrackers.Count; i++)
            {
                if (s_LiveTrackers[i].TryGetTarget(out _))
                    s_LiveTrackers[write++] = s_LiveTrackers[i];
            }
            if (write < s_LiveTrackers.Count)
                s_LiveTrackers.RemoveRange(write, s_LiveTrackers.Count - write);
            s_NextCompactionCount = Math.Max(16, s_LiveTrackers.Count * 2);
        }

        /// <summary>Unity marks every existing regular ActiveEditorTracker (and sharedTracker, but
        /// not fallbackTracker) dirty when Play mode finishes starting (between AfterSceneLoad and
        /// the first frame), whereas trackers created later start clean (tests/projects/editorwindowgui
        /// tracker/* and tests/projects/defaultstate).</summary>
        internal static void MarkAllDirtyForPlayMode()
        {
            if (!Compat.DefaultConstructorStateMeasured) return;
            if (s_Shared != null) s_Shared.m_IsDirty = true;
            else s_SharedPendingPlayModeDirty = true;

            int write = 0;
            for (int i = 0; i < s_LiveTrackers.Count; i++)
            {
                if (s_LiveTrackers[i].TryGetTarget(out var tracker))
                {
                    tracker.m_IsDirty = true;
                    s_LiveTrackers[write++] = s_LiveTrackers[i];
                }
            }
            if (write < s_LiveTrackers.Count)
                s_LiveTrackers.RemoveRange(write, s_LiveTrackers.Count - write);
            s_NextCompactionCount = Math.Max(16, s_LiveTrackers.Count * 2);
        }

        internal static void ClearDomainState()
        {
            s_Shared = null;
            s_Fallback = null;
            s_LiveTrackers.Clear();
            s_NextCompactionCount = 16;
            s_SharedPendingPlayModeDirty = false;
        }

        public bool isLocked
        {
            get
            {
                if (m_FocusedTargets != null) return m_IsLocked;
                if (!Compat.SceneViewHelpersMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.isLocked");
                    return false;
                }
                return m_IsLocked;
            }
            set
            {
                if (m_FocusedTargets == null)
                {
                    if (!Compat.SceneViewHelpersMeasured)
                    {
                        Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.isLocked");
                        return;
                    }
                    if (m_IsLocked == value) return;
                    if (value)
                    {
                        var selected = Selection.objects;
                        if (selected == null || selected.Length == 0)
                            return;
                        m_LockedTargets = (Object[])selected.Clone();
                        m_IsLocked = true;
                    }
                    else
                    {
                        m_IsLocked = false;
                        m_LockedTargets = null;
                        m_IsDirty = true;
                    }
                    return;
                }
                if (m_IsLocked == value) return;
                m_FocusedTargets = value ? Selection.objects : Array.Empty<Object>();
                m_IsLocked = value;
            }
        }

        public bool isDirty
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.isDirty");
                    return default;
                }
                return m_IsDirty;
            }
        }

        public bool hasUnsavedChanges
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.hasUnsavedChanges");
                    return default;
                }
                return false;
            }
        }

        public bool hasComponentsWhichCannotBeMultiEdited
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.hasComponentsWhichCannotBeMultiEdited");
                    return default;
                }
                return false;
            }
        }

        public InspectorMode inspectorMode
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.inspectorMode");
                    return default;
                }
                return m_InspectorMode;
            }
            [Unbound.ImplementedIn("6000.0")]
            set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.inspectorMode");
                    return;
                }
                if (m_InspectorMode != value)
                {
                    m_InspectorMode = value;
                    m_IsDirty = true;
                }
            }
        }

        internal DataMode dataMode
        {
            [Unbound.ImplementedIn("6000.0")]
            get
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.dataMode");
                    return default;
                }
                return m_DataMode;
            }
            [Unbound.ImplementedIn("6000.0")]
            set
            {
                if (!Compat.DefaultConstructorStateMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.dataMode");
                    return;
                }
                m_DataMode = value;
            }
        }

        [Unbound.ImplementedIn("6000.0")]
        public void ClearDirty()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.ClearDirty");
                return;
            }
            m_IsDirty = false;
        }

        [Unbound.ImplementedIn("6000.0")]
        public void RebuildIfNecessary()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.RebuildIfNecessary");
                return;
            }
            if (m_FocusedTargets != null)
            {
                Stubs.Ignored("UnityEditor.ActiveEditorTracker.RebuildIfNecessary", "cannot rebuild editors for a focused inspector");
                return;
            }
            if (m_IsDirty && Selection.objects.Length > 0)
                Stubs.Ignored("UnityEditor.ActiveEditorTracker.RebuildIfNecessary", "cannot rebuild editors for selected objects in batch mode");
        }

        [Unbound.ImplementedIn("6000.0")]
        public void Destroy()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.Destroy");
                return;
            }
            if (ReferenceEquals(this, s_Shared) || ReferenceEquals(this, s_Fallback))
            {
                Stubs.Ignored("UnityEditor.ActiveEditorTracker.Destroy", "destroying sharedTracker or fallbackTracker is ignored");
                return;
            }
            m_IsDirty = false;
            m_IsLocked = false;
            m_FocusedTargets = null;
            m_LockedTargets = null;
            m_InspectorMode = InspectorMode.Normal;
            m_DataMode = DataMode.Disabled;
        }

        [Unbound.ImplementedIn("6000.0")]
        public override bool Equals(object o)
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.Equals");
                return default;
            }
            return o is ActiveEditorTracker other && ReferenceEquals(this, other);
        }

        [Unbound.ImplementedIn("6000.0")]
        public override int GetHashCode()
        {
            if (!Compat.DefaultConstructorStateMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.GetHashCode");
                return default;
            }
            return System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(this);
        }

        internal void GetObjectsLockedByThisTracker(List<Object> lockedObjects)
        {
            if (lockedObjects == null)
            {
                Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.GetObjectsLockedByThisTracker");
                return;
            }
            if (m_FocusedTargets != null)
            {
                lockedObjects.Clear();
                lockedObjects.AddRange(m_FocusedTargets);
                return;
            }
            if (!Compat.SceneViewHelpersMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.GetObjectsLockedByThisTracker");
                return;
            }
            lockedObjects.Clear();
            if (m_IsLocked && m_LockedTargets != null)
                lockedObjects.AddRange(m_LockedTargets);
        }

        [Unbound.EditorFaithful("batch mode has no active inspector editors (tests/projects/editorui and propertyeditoropen)")]
        public Editor[] activeEditors => Array.Empty<Editor>();

        public static ActiveEditorTracker sharedTracker
        {
            get
            {
                if (s_Shared == null)
                {
                    s_Shared = new ActiveEditorTracker();
                    if (s_SharedPendingPlayModeDirty && Compat.DefaultConstructorStateMeasured)
                    {
                        s_Shared.m_IsDirty = true;
                        s_SharedPendingPlayModeDirty = false;
                    }
                }
                return s_Shared;
            }
        }

        internal static ActiveEditorTracker fallbackTracker
        {
            get
            {
                if (!Compat.EditorToolsManagerMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.ActiveEditorTracker.fallbackTracker");
                    return null;
                }
                return s_Fallback ??= new ActiveEditorTracker(registerLive: false);
            }
        }

        public void ForceRebuild()
        {
            if (m_FocusedTargets != null)
                Stubs.Ignored("UnityEditor.ActiveEditorTracker.ForceRebuild", "cannot rebuild editors for a focused inspector");
            if (Compat.DefaultConstructorStateMeasured)
                m_IsDirty = true;
        }
    }

    internal partial class TransformInspector : Editor
    {
        public TransformInspector() { }

        [Unbound.EditorFaithful("the built-in inspector only prepares its drawing, which no window does")]
        public void OnEnable() { }
    }

    internal partial class GameObjectInspector : Editor
    {
        public GameObjectInspector() { }

        [Unbound.EditorFaithful("the built-in inspector only prepares its drawing (previews, header), which no window does")]
        public void OnEnable() { }

        [Unbound.EditorFaithful("header drawing properties only; no inspector window draws them")]
        internal override void PostSerializedObjectCreation() { }

        internal void OnDisable() { }
    }

    internal partial class GenericInspector : Editor
    {
        public GenericInspector() { }

        /// <summary>The default inspector: a container of the targets' PropertyFields
        /// (InspectorElement.FillDefaultInspector). The Editor inspects most engine types with
        /// their own editors, which Unbound does not have, so an engine type's generic GUI is
        /// reported instead of built; so is the level meter the Editor adds for a MonoBehaviour
        /// with OnAudioFilterRead.</summary>
        public override UnityEngine.UIElements.VisualElement CreateInspectorGUI()
        {
            if (serializedObject == null) return null;
            var type = target != null ? target.GetType() : null;
            if (type != null && type.Assembly == typeof(Object).Assembly)
            {
                Stubs.NotImplemented($"UnityEditor.GenericInspector (inspector of {type.FullName})");
                return null;
            }
            var root = new UnityEngine.UIElements.VisualElement();
            UnityEditor.UIElements.InspectorElement.FillDefaultInspector(root, serializedObject, this);
            if (target is Component component && AudioFilters.HasFilterScript(component))
                Stubs.NotImplemented("UnityEditor.GenericInspector (OnAudioFilterRead level meter)");
            return root;
        }
    }

    public partial class MaterialEditor : Editor
    {
        public MaterialEditor() { }

        /// <summary>Sets <paramref name="mat"/>'s GI flags from its _EmissionColor.</summary>
        public static void FixupEmissiveFlag(Material mat)
        {
            if (mat == null) throw new ArgumentNullException(nameof(mat));
            mat.globalIlluminationFlags = FixupEmissiveFlag(mat.GetColor("_EmissionColor"), mat.globalIlluminationFlags);
        }

        /// <summary>Baked emission of a black colour is marked black; other flags keep only their
        /// emissive bits (Unity's rule).</summary>
        public static MaterialGlobalIlluminationFlags FixupEmissiveFlag(Color col, MaterialGlobalIlluminationFlags flags)
        {
            if ((flags & MaterialGlobalIlluminationFlags.BakedEmissive) != 0 && col.maxColorComponent == 0f)
                flags |= MaterialGlobalIlluminationFlags.EmissiveIsBlack;
            else if (flags != MaterialGlobalIlluminationFlags.EmissiveIsBlack)
                flags &= MaterialGlobalIlluminationFlags.AnyEmissive;
            return flags;
        }

        [Unbound.EditorFaithful("the material inspector only prepares its drawing (previews, property lists), which no window does")]
        public virtual void Awake() { }
    }

    /// <summary>A context or drop-down menu: its items, shown by nothing (Unbound has no editor windows).</summary>
    public sealed partial class GenericMenu
    {
        readonly List<(GUIContent Content, bool Separator, bool On, bool Enabled, MenuFunction Func, MenuFunction2 Func2, object Data)> m_Items =
            new List<(GUIContent, bool, bool, bool, MenuFunction, MenuFunction2, object)>();

        public GenericMenu() { }

        public bool allowDuplicateNames { get; set; }

        public delegate void MenuFunction();

        public delegate void MenuFunction2(object userData);

        public void AddItem(GUIContent content, bool on, MenuFunction func) => m_Items.Add((content, false, on, true, func, null, null));

        public void AddItem(GUIContent content, bool on, MenuFunction2 func, object userData) => m_Items.Add((content, false, on, true, null, func, userData));

        public void AddDisabledItem(GUIContent content) => m_Items.Add((content, false, false, false, null, null, null));

        public void AddDisabledItem(GUIContent content, bool on) => m_Items.Add((content, false, on, false, null, null, null));

        public void AddSeparator(string path) => m_Items.Add((new GUIContent(path), true, false, false, null, null, null));

        public int GetItemCount() => m_Items.Count;

        [Unbound.EditorFaithful("no window shows the menu (measured: tests/projects/editorui GenericMenu.ShowAsContext)")]
        public void ShowAsContext() { }

        [Unbound.EditorFaithful("no window shows the menu (measured: tests/projects/editorui GenericMenu.DropDown)")]
        public void DropDown(Rect position) { }
    }

    /// <summary>Marks an editor that can inspect several objects at once.</summary>

    public sealed partial class CanEditMultipleObjects : Attribute
    {
        public CanEditMultipleObjects() { }
    }

    public enum MessageType
    {
        None = 0,
        Info = 1,
        Warning = 2,
        Error = 3,
    }

    public enum DragAndDropVisualMode
    {
        None = 0,
        Copy = 1,
        Link = 2,
        Move = 16,
        Generic = 4,
        Rejected = 32,
    }

    /// <summary>Drag and drop between editor views: its data (no view takes a drop in Unbound).</summary>
    public partial class DragAndDrop
    {
        static Object[] s_Objects = Array.Empty<Object>();
        static string[] s_Paths = Array.Empty<string>();
        static readonly Dictionary<string, object> s_Data = new Dictionary<string, object>();

        public static Object[] objectReferences { get => s_Objects; set => s_Objects = value ?? Array.Empty<Object>(); }

        public static string[] paths { get => s_Paths; set => s_Paths = value ?? Array.Empty<string>(); }

        public static DragAndDropVisualMode visualMode { get; set; }

        public static int activeControlID { get; set; }

        /// <summary>Clears the drag's objects, paths and data, and its visual mode (the active
        /// control stays; matches the Unity 6000.0.71f1 Editor, tests/projects/editorobjectfields
        /// dragAndDrop/reset: setting the objects or paths changes neither).</summary>
        public static void PrepareStartDrag()
        {
            s_Objects = Array.Empty<Object>();
            s_Paths = Array.Empty<string>();
            s_Data.Clear();
            visualMode = DragAndDropVisualMode.None;
        }

        /// <summary>A drag starts from an editor view's event: there is none outside one.</summary>
        public static void StartDrag(string title) => EditorGUI.RequireGUI();

        [Unbound.EditorFaithful("no view takes a drop (measured: tests/projects/editorui DragAndDrop.AcceptDrag)")]
        public static void AcceptDrag() { }

        public static object GetGenericData(string type) => type != null && s_Data.TryGetValue(type, out var v) ? v : null;

        public static void SetGenericData(string type, object data) => s_Data[type] = data;

        // Drop handlers by the destination view's id. The table starts with the Editor's own
        // handlers for the project browser, the inspector and the hierarchy (in that order) when it
        // is first used, and again after ClearDropHandlers (matches the Unity 6000.0.71f1 Editor,
        // tests/projects/editorload drop.handlers_*). No view takes a drop in Unbound, so no
        // handler is called.
        static Dictionary<int, List<Delegate>> m_DropHandlers;

        internal static ProjectBrowserDropHandler DefaultProjectBrowserDropHandler = DefaultProjectBrowserDropHandlerImpl;
        internal static InspectorDropHandler DefaultInspectorDropHandler = UnityEditorInternal.InternalEditorUtility.InspectorWindowDrag;
        internal static HierarchyDropHandler DefaultHierarchyDropHandler = UnityEditorInternal.InternalEditorUtility.HierarchyWindowDragByID;

        /// <summary>The Editor's own handlers drop into its project browser, inspector and hierarchy
        /// views, which Unbound does not have: a call reports that instead of approximating a drop.</summary>
        [global::Unbound.Stub]
        internal static DragAndDropVisualMode DefaultProjectBrowserDropHandlerImpl(int dragUponInstanceId, string dummy, bool perform) =>
            NoView("UnityEditor.DragAndDrop.DefaultProjectBrowserDropHandlerImpl");

        internal static DragAndDropVisualMode NoView(string member)
        {
            Stubs.NotImplemented(member);
            return DragAndDropVisualMode.None;
        }

        internal static Dictionary<int, List<Delegate>> dropHandlers
        {
            get
            {
                if (m_DropHandlers == null)
                {
                    m_DropHandlers = new Dictionary<int, List<Delegate>>();
                    AddDropHandler(DefaultProjectBrowserDropHandler);
                    AddDropHandler(DefaultInspectorDropHandler);
                    AddDropHandler(DefaultHierarchyDropHandler);
                }
                return m_DropHandlers;
            }
        }

        internal static void ClearDropHandlers()
        {
            m_DropHandlers?.Clear();
            m_DropHandlers = null;
        }

        /// <summary>Adds a handler for a view; one already added throws (null is a handler too)
        /// (measured: tests/projects/editorload drop.*).</summary>
        internal static void AddDropHandler(int dropDstId, Delegate handler)
        {
            if (HasHandler(dropDstId, handler))
                throw new Exception("Delegate already registered for dropDestinationId:" + dropDstId);
            if (!dropHandlers.TryGetValue(dropDstId, out var handlers))
                dropHandlers[dropDstId] = handlers = new List<Delegate>();
            handlers.Add(handler);
        }

        internal static void RemoveDropHandler(int dropDstId, Delegate handler)
        {
            if (dropHandlers.TryGetValue(dropDstId, out var handlers)) handlers.Remove(handler);
        }

        internal static bool HasHandler(int dropDstId) => dropHandlers.ContainsKey(dropDstId);

        public static bool HasHandler(int dropDstId, Delegate handler) => dropHandlers.TryGetValue(dropDstId, out var handlers) && handlers.Contains(handler);

        public static void AddDropHandler(ProjectBrowserDropHandler handler) => AddDropHandler(DragAndDropWindowTarget.projectBrowser, handler);
        public static void AddDropHandler(SceneDropHandler handler) => AddDropHandler(DragAndDropWindowTarget.sceneView, handler);
        public static void AddDropHandler(HierarchyDropHandler handler) => AddDropHandler(DragAndDropWindowTarget.hierarchy, handler);
        public static void AddDropHandler(InspectorDropHandler handler) => AddDropHandler(DragAndDropWindowTarget.inspector, handler);
        public static void RemoveDropHandler(ProjectBrowserDropHandler handler) => RemoveDropHandler(DragAndDropWindowTarget.projectBrowser, handler);
        public static void RemoveDropHandler(SceneDropHandler handler) => RemoveDropHandler(DragAndDropWindowTarget.sceneView, handler);
        public static void RemoveDropHandler(HierarchyDropHandler handler) => RemoveDropHandler(DragAndDropWindowTarget.hierarchy, handler);
        public static void RemoveDropHandler(InspectorDropHandler handler) => RemoveDropHandler(DragAndDropWindowTarget.inspector, handler);

        public unsafe delegate global::UnityEditor.DragAndDropVisualMode ProjectBrowserDropHandler(int dragInstanceId, string dropUponPath, bool perform);
        public unsafe delegate global::UnityEditor.DragAndDropVisualMode SceneDropHandler(global::UnityEngine.Object dropUpon, global::UnityEngine.Vector3 worldPosition, global::UnityEngine.Vector2 viewportPosition, global::UnityEngine.Transform parentForDraggedObjects, bool perform);
        public unsafe delegate global::UnityEditor.DragAndDropVisualMode InspectorDropHandler(global::UnityEngine.Object[] targets, bool perform);
        public unsafe delegate global::UnityEditor.DragAndDropVisualMode HierarchyDropHandler(int dropTargetInstanceID, global::UnityEditor.HierarchyDropFlags dropMode, global::UnityEngine.Transform parentForDraggedObjects, bool perform);
    }

    /// <summary>The ids of the views that take drops, as the Editor has them (measured:
    /// tests/projects/editorload drop.targets).</summary>
    public partial struct DragAndDropWindowTarget
    {
        public static readonly int projectBrowser = -417863675;
        public static readonly int sceneView = 1081994447;
        public static readonly int hierarchy = 1486780135;
        public static readonly int inspector = 1621880143;
    }

    [global::System.Flags]
    public enum HierarchyDropFlags
    {
        None = 0,
        DropUpon = 1,
        DropBetween = 2,
        DropAfterParent = 4,
        SearchActive = 8,
        DropAbove = 16,
    }

    public sealed partial class Handles
    {
        static Color s_Color = Color.white;
        static Matrix4x4 s_Matrix = Matrix4x4.identity;
        static Matrix4x4 s_InverseMatrix = Matrix4x4.identity;
        static bool s_InverseMatrixDirty;

        public static Color color { get => s_Color; set => s_Color = value; }

        public delegate void CapFunction(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType);

        public static Matrix4x4 matrix
        {
            get => s_Matrix;
            set => SetMatrix(value);
        }

        static void SetMatrix(Matrix4x4 value)
        {
            s_Matrix = value;
            s_InverseMatrixDirty = true;
        }

        /// <summary>Handles draw into a scene view's GUI: outside one the Editor's throw.</summary>
        static void RequireSceneGUI() => EditorGUI.RequireGUI();

        public static void DrawLine(Vector3 p1, Vector3 p2)
        {
            RequireSceneGUI();
            if (Compat.EditorHandleDrawingStateMeasured) DrawLineImpl(p1, p2, 0f);
        }

        public static void DrawLine(Vector3 p1, Vector3 p2, float thickness)
        {
            RequireSceneGUI();
            if (Compat.EditorHandleDrawingStateMeasured) DrawLineImpl(p1, p2, thickness);
        }

        public static void Label(Vector3 position, string text) => DrawLabel();

        // Unity's handle id hints (Handles.cs).
        internal static int s_xAxisMoveHandleHash = "xAxisFreeMoveHandleHash".GetHashCode();
        internal static int s_yAxisMoveHandleHash = "yAxisFreeMoveHandleHash".GetHashCode();
        internal static int s_zAxisMoveHandleHash = "zAxisFreeMoveHandleHash".GetHashCode();
        internal static int s_FreeMoveHandleHash = "FreeMoveHandleHash".GetHashCode();
        internal static int s_xzAxisMoveHandleHash = "xzAxisFreeMoveHandleHash".GetHashCode();
        internal static int s_xyAxisMoveHandleHash = "xyAxisFreeMoveHandleHash".GetHashCode();
        internal static int s_yzAxisMoveHandleHash = "yzAxisFreeMoveHandleHash".GetHashCode();
        internal static int s_ButtonHash = "ButtonHash".GetHashCode();

        /// <summary>As Unity's: the handle takes its seven control ids (PositionHandleIds.default),
        /// then needs a scene view's GUI (tests/projects/editorui Handles.PositionHandle: outside
        /// OnGUI each id logs a pending prefix label's exception before the handle throws).</summary>
        public static Vector3 PositionHandle(Vector3 position, Quaternion rotation)
        {
            GUIUtility.GetControlID(s_xAxisMoveHandleHash, FocusType.Passive);
            GUIUtility.GetControlID(s_yAxisMoveHandleHash, FocusType.Passive);
            GUIUtility.GetControlID(s_zAxisMoveHandleHash, FocusType.Passive);
            GUIUtility.GetControlID(s_xyAxisMoveHandleHash, FocusType.Passive);
            GUIUtility.GetControlID(s_xzAxisMoveHandleHash, FocusType.Passive);
            GUIUtility.GetControlID(s_yzAxisMoveHandleHash, FocusType.Passive);
            GUIUtility.GetControlID(s_FreeMoveHandleHash, FocusType.Passive);
            RequireSceneGUI();
            return position;
        }

        /// <summary>As Unity's: the button takes its control id, then needs a scene view's GUI.</summary>
        public static bool Button(Vector3 position, Quaternion direction, float size, float pickSize, CapFunction capFunction)
        {
            GUIUtility.GetControlID(s_ButtonHash, FocusType.Passive);
            RequireSceneGUI();
            return false;
        }

        public partial struct DrawingScope : IDisposable
        {
            bool m_Disposed;
            readonly Color m_OriginalColor;
            readonly Matrix4x4 m_OriginalMatrix;

            public DrawingScope(Color color) : this(color, s_Matrix) { }

            public DrawingScope(Matrix4x4 matrix) : this(s_Color, matrix) { }

            public DrawingScope(Color color, Matrix4x4 matrix)
            {
                m_Disposed = false;
                m_OriginalColor = s_Color;
                m_OriginalMatrix = s_Matrix;
                SetMatrix(matrix);
                s_Color = color;
            }

            public Color originalColor => m_OriginalColor;

            public Matrix4x4 originalMatrix => m_OriginalMatrix;

            public void Dispose()
            {
                if (m_Disposed) return;
                m_Disposed = true;
                s_Color = m_OriginalColor;
                SetMatrix(m_OriginalMatrix);
            }
        }
    }
}

namespace UnityEditorInternal
{
    public partial class InternalEditorUtility
    {
        /// <summary>A drop into the Editor's hierarchy view (the default hierarchy drop handler).</summary>
        [global::Unbound.Stub]
        public static UnityEditor.DragAndDropVisualMode HierarchyWindowDragByID(int dropTargetInstanceID, UnityEditor.HierarchyDropFlags dropMode, Transform parentForDraggedObjects, bool perform) =>
            UnityEditor.DragAndDrop.NoView("UnityEditorInternal.InternalEditorUtility.HierarchyWindowDragByID");

        /// <summary>A drop into the Editor's inspector (the default inspector drop handler).</summary>
        [global::Unbound.Stub]
        internal static UnityEditor.DragAndDropVisualMode InspectorWindowDrag(Object[] targets, bool perform) =>
            UnityEditor.DragAndDrop.NoView("UnityEditorInternal.InternalEditorUtility.InspectorWindowDrag");
    }
}
