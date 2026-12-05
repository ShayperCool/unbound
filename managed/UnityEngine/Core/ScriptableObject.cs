using System;
using System.Reflection;
using Unbound.Runtime;

namespace UnityEngine
{
    /// <summary>A data object independent of GameObjects. Awake and OnEnable run when one is created
    /// or loaded; OnDisable and OnDestroy when it is destroyed.</summary>
    public partial class ScriptableObject : Object
    {
        bool m_Enabled;
        internal bool m_IsDestroying;

        public ScriptableObject()
        {
            // Direct `new` on ScriptableObject or a subclass warns and runs Awake/OnEnable inside
            // the base constructor after checking the main thread (Unity 6000.0.71f1,
            // tests/projects/objectnew). Engine creation paths (CreateInstance, deserialization,
            // cloning) pre-associate backing via ObjectConstruction so they skip this path.
            if (Compat.UncreatedObjectWrappersMeasured && !ObjectConstruction.Loading && !ObjectConstruction.TakeBacking(this))
            {
                CheckMainThreadCreation("ScriptableObject.ctor");
                var type = GetType();
                Debug.LogWarning($"{UnityTypeName(type)} must be instantiated using the ScriptableObject.CreateInstance method instead of new {type.Name}.");
                RunCreationCallbacks();
            }
        }

        [Obsolete("Use EditorUtility.SetDirty instead")]
        public void SetDirty()
        {
            if (this == null) throw new NullReferenceException();
            UnityEditor.EditorUtility.SetDirty(this);
        }

        public static ScriptableObject CreateInstance(string className)
        {
            MainThreadCheck.Check("CreateScriptableObjectInstanceFromName");
            var type = GameDomain.FindTypeByName(className);
            if (type != null && typeof(MonoBehaviour).IsAssignableFrom(type))
            {
                // A behaviour script by name (tests/projects/objecterrors).
                Log.Engine(LogType.Error, $"Instance of {className} couldn't be created. The script class needs to derive from ScriptableObject.", null);
                return null;
            }
            if (type == null || !typeof(ScriptableObject).IsAssignableFrom(type))
            {
                Debug.LogError($"Instance of {className} couldn't be created because there is no script with that name.");
                return null;
            }
            return CreateInstance(type);
        }

        /// <summary>No type gives none, quietly; a behaviour script type fails the cast to
        /// ScriptableObject; a type outside the engine's object classes and an abstract script
        /// class are refused with the engine's diagnostics (tests/projects/objecterrors).</summary>
        public static ScriptableObject CreateInstance(Type type)
        {
            MainThreadCheck.Check("CreateScriptableObjectInstanceFromType");
            if (type == null) return null;
            if (typeof(MonoBehaviour).IsAssignableFrom(type)) throw new InvalidCastException();
            if (!typeof(Object).IsAssignableFrom(type))
            {
                Log.Engine(LogType.Assert, $"'{type.FullName}' is missing the class attribute 'ExtensionOfNativeClass'!", null);
                Log.Engine(LogType.Warning, $"The class named '{type.FullName}' is not derived from MonoBehaviour or ScriptableObject!", null);
                return null;
            }
            if (type.IsAbstract && typeof(ScriptableObject).IsAssignableFrom(type))
            {
                // The engine reports it twice.
                for (int i = 0; i < 2; i++)
                    Log.Engine(LogType.Warning, $"The class named '{type.FullName}' is abstract. The script class can't be abstract!", null);
                return null;
            }
            var instance = CreateInstanceWithoutCallbacks(type);
            instance?.RunCreationCallbacks();
            return instance;
        }

        public static T CreateInstance<T>() where T : ScriptableObject => (T)CreateInstance(typeof(T));

        internal static ScriptableObject CreateInstanceWithoutCallbacks(Type type)
        {
            if (type == null || type.IsAbstract || !typeof(ScriptableObject).IsAssignableFrom(type))
            {
                Debug.LogError($"Instance of {type?.Name} couldn't be created because it is abstract or not a ScriptableObject.");
                return null;
            }
            try
            {
                using var construction = MainThreadCheck.Construct(type);
                return (ScriptableObject)Unbound.Runtime.ObjectConstruction.CreateScriptable(type);
            }
            catch (TargetInvocationException e)
            {
                throw e.InnerException ?? e;
            }
        }

        /// <summary>Awake then OnEnable, as for a new or loaded instance.</summary>
        internal void RunCreationCallbacks()
        {
            PrepareCreationCallbacks();
            Call("Awake");
            m_Enabled = true;
            Call("OnEnable");
        }

        internal virtual void PrepareCreationCallbacks() { }

        internal void RunDestroyCallbacks()
        {
            if (m_Enabled)
            {
                m_Enabled = false;
                Call("OnDisable");
            }
            Call("OnDestroy");
        }

        void Call(string message)
        {
            var method = FindMessage(GetType(), message);
            if (method == null) return;
            try
            {
                method.Invoke(this, null);
            }
            catch (TargetInvocationException e)
            {
                Debug.LogException(e.InnerException ?? e, this);
            }
        }

        static MethodInfo FindMessage(Type type, string name)
        {
            const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
            for (var t = type; t != null && t != typeof(ScriptableObject); t = t.BaseType)
            {
                var m = t.GetMethod(name, flags, null, Type.EmptyTypes, null);
                if (m != null) return m;
            }
            return null;
        }
    }

    public partial class AsyncOperation : YieldInstruction
    {
        internal bool m_IsDone;
        internal float m_Progress;
        bool m_AllowSceneActivation = true;
        Action<AsyncOperation> m_Completed;
        internal Action m_OnAllowActivation;
        /// <summary>The first coroutine that yielded the operation while it ran: it resumes when the
        /// operation completes, before the completed handlers; others yielding it resume at their
        /// next coroutine point (measured: tests/projects/navbaked resume.*).</summary>
        internal Coroutine m_Waiter;

        [Flags]
        internal enum OperationCapabilities { None = 0, Priority = 1, SceneActivation = 2 }
        bool m_HasOperation;
        int m_Priority;
        float m_CompletionProgress = 1f;
        OperationCapabilities m_Capabilities = OperationCapabilities.Priority | OperationCapabilities.SceneActivation;

        internal virtual bool HasOperation => m_HasOperation;
        internal virtual OperationCapabilities Capabilities => m_Capabilities;
        internal void RequireOperation()
        {
            if (Compat.UncreatedObjectWrappersMeasured && !HasOperation) throw new NullReferenceException();
        }

        internal static T Bind<T>(T operation, OperationCapabilities capabilities = OperationCapabilities.Priority,
            float completionProgress = 1f) where T : AsyncOperation
        {
            operation.m_HasOperation = true;
            operation.m_Capabilities = Compat.UncreatedObjectWrappersMeasured ? capabilities
                : OperationCapabilities.Priority | OperationCapabilities.SceneActivation;
            operation.m_CompletionProgress = completionProgress;
            return operation;
        }

        public bool isDone { get { RequireOperation(); return m_IsDone; } }
        public float progress { get { RequireOperation(); return Compat.UncreatedObjectWrappersMeasured ? m_Progress : m_IsDone ? 1f : m_Progress; } }
        public int priority
        {
            get { RequireOperation(); return (Capabilities & OperationCapabilities.Priority) != 0 ? m_Priority : 0; }
            set { RequireOperation(); if ((Capabilities & OperationCapabilities.Priority) != 0) m_Priority = value; }
        }

        public bool allowSceneActivation
        {
            get { RequireOperation(); return (Capabilities & OperationCapabilities.SceneActivation) == 0 || m_AllowSceneActivation; }
            set
            {
                RequireOperation();
                if ((Capabilities & OperationCapabilities.SceneActivation) == 0) return;
                bool changed = !m_AllowSceneActivation && value;
                m_AllowSceneActivation = value;
                if (changed) m_OnAllowActivation?.Invoke();
            }
        }

        /// <summary>Raised when the operation completes; a handler added after completion runs at once.</summary>
        public event Action<AsyncOperation> completed
        {
            add
            {
                if (isDone) value(this);
                else m_Completed += value;
            }
            remove => m_Completed -= value;
        }

        internal void Complete()
        {
            if (m_IsDone) return;
            m_IsDone = true;
            m_Progress = Compat.UncreatedObjectWrappersMeasured ? m_CompletionProgress : 1f;
            var waiter = m_Waiter;
            m_Waiter = null;
            if (waiter != null) Unbound.Runtime.Coroutines.Resume(waiter, this);
            var handlers = m_Completed;
            m_Completed = null;
            if (handlers != null)
            {
                try { handlers(this); }
                catch (Exception e) { Debug.LogException(e); }
            }
        }

        internal static AsyncOperation Completed()
        {
            var op = Bind(new AsyncOperation());
            op.m_IsDone = true;
            op.m_Progress = 1f;
            return op;
        }
    }
}
