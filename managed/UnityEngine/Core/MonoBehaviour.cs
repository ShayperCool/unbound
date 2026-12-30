using System;
using System.Collections;
using System.Runtime.CompilerServices;
using System.Threading;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class MonoBehaviour : Behaviour
    {
        const uint MbFlagDidAwake = 1u << 0;
        const uint MbFlagEnabledState = 1u << 1;
        const uint MbFlagDestroyDisableSent = 1u << 2;
        internal const uint MbFlagDidStart = 1u << 3;
        const uint MbFlagTrackedWillRender = 1u << 4;
        const uint MbFlagUseGUILayout = 1u << 5;
        const uint MbFlagRunInEditMode = 1u << 6;
        const uint MbFlagHasDestroyToken = 1u << 7;
        const uint MbFlagActiveAndEnabled = 1u << 8;
        internal const uint MbFlagInUpdate = 1u << 9;
        internal const uint MbFlagInLateUpdate = 1u << 10;
        internal const uint MbFlagInFixedUpdate = 1u << 11;
        internal const uint MbFlagInPendingStart = 1u << 12;
        internal const uint MbFlagInOnGUI = 1u << 13;
        internal const uint MbFlagInOnRenderObject = 1u << 14;
        internal const uint MbFlagAudioFilterChecked = 1u << 15;
        internal const uint MbFlagHasAudioFilterRead = 1u << 16;
        internal const uint MbFlagAnyUpdateList =
            MbFlagInUpdate | MbFlagInLateUpdate | MbFlagInFixedUpdate | MbFlagInOnGUI | MbFlagInOnRenderObject;

        internal uint m_MbFlags = MbFlagUseGUILayout;
        internal long m_LifecycleSeq;
        internal CoroutineState m_CoroutinesHead;
        internal Invokes.Entry m_InvokesHead;
        ScriptMessages m_CachedMessages;
        int m_CachedMessagesEpoch;
        static ConditionalWeakTable<MonoBehaviour, CancellationTokenSource> s_DestroyTokens;

        internal ScriptMessages CachedMessages
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get
            {
                var cached = m_CachedMessages;
                int epoch = ScriptMessages.s_CacheEpoch;
                if (cached != null && m_CachedMessagesEpoch == epoch) return cached;
                cached = ScriptMessages.For(GetType());
                m_CachedMessages = cached;
                m_CachedMessagesEpoch = epoch;
                return cached;
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        bool GetMbFlag(uint mask) => (m_MbFlags & mask) != 0;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        void SetMbFlag(uint mask, bool value)
        {
            if (value) m_MbFlags |= mask;
            else m_MbFlags &= ~mask;
        }

        /// <summary>Whether this MonoBehaviour is currently in its active-and-enabled lifecycle
        /// state: false before its own activation turn (e.g. while an ancestor Canvas sends
        /// OnCanvasHierarchyChanged before child scripts awake/enable), true from its activation
        /// turn while enabled and active in hierarchy, and false once disabled, deactivated, or
        /// destroyed.</summary>
        internal bool m_ActiveAndEnabled
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => GetMbFlag(MbFlagActiveAndEnabled);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => SetMbFlag(MbFlagActiveAndEnabled, value);
        }

        internal override bool IsActiveAndEnabledNoThrow => m_ActiveAndEnabled && base.IsActiveAndEnabledNoThrow;

        internal bool m_DidAwake
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => GetMbFlag(MbFlagDidAwake);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => SetMbFlag(MbFlagDidAwake, value);
        }
        /// <summary>OnEnable ran and OnDisable has not: the only state in which Unity sends OnDisable.</summary>
        internal bool m_EnabledState
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => GetMbFlag(MbFlagEnabledState);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => SetMbFlag(MbFlagEnabledState, value);
        }
        internal bool m_DestroyDisableSent
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => GetMbFlag(MbFlagDestroyDisableSent);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => SetMbFlag(MbFlagDestroyDisableSent, value);
        }
        internal bool m_DidStart
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => GetMbFlag(MbFlagDidStart);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => SetMbFlag(MbFlagDidStart, value);
        }
        bool m_TrackedWillRender
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => GetMbFlag(MbFlagTrackedWillRender);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => SetMbFlag(MbFlagTrackedWillRender, value);
        }
        bool m_UseGUILayout
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => GetMbFlag(MbFlagUseGUILayout);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => SetMbFlag(MbFlagUseGUILayout, value);
        }
        bool m_RunInEditMode
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => GetMbFlag(MbFlagRunInEditMode);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => SetMbFlag(MbFlagRunInEditMode, value);
        }

        internal override void OnAttached()
        {
            if (ScriptMessages.For(GetType()).OnWillRenderObject != null)
            {
                m_TrackedWillRender = true;
                Renderer.s_WillRenderScriptCount++;
            }
        }

        internal override void OnEngineDestroy()
        {
            if (m_TrackedWillRender)
            {
                m_TrackedWillRender = false;
                Renderer.s_WillRenderScriptCount--;
            }
        }

        internal override void DetachDestroyedReferences()
        {
            m_CoroutinesHead = null;
            m_InvokesHead = null;
            m_CachedMessages = null;
            base.DetachDestroyedReferences();
        }

        public MonoBehaviour()
        {
            if (Compat.UncreatedObjectWrappersMeasured && m_InstanceID == 0 && m_Destroyed)
                WarnManualMonoBehaviour();
        }

        void CheckState(string binding)
        {
            if (!Compat.UncreatedObjectWrappersMeasured) return;
            ThrowIfUncreated();
            MainThreadCheck.Check(binding);
        }

        public bool useGUILayout
        {
            get { CheckState("get_useGUILayout"); return m_UseGUILayout; }
            set { CheckState("set_useGUILayout"); m_UseGUILayout = value; }
        }

        public bool runInEditMode
        {
            get
            {
                if (Compat.UncreatedObjectWrappersMeasured) CheckState("get_runInEditMode");
                return m_RunInEditMode || (Compat.UncreatedObjectWrappersMeasured && ScriptMessages.For(GetType()).RunsInEditMode);
            }
            set
            {
                if (Compat.UncreatedObjectWrappersMeasured) CheckState("set_runInEditMode");
                m_RunInEditMode = value;
            }
        }

        public bool didStart { get { CheckState("get_didStart"); return m_DidStart; } }
        public bool didAwake { get { CheckState("get_didAwake"); return m_DidAwake; } }

        /// <summary>Cancelled when the behaviour is destroyed.</summary>
        public CancellationToken destroyCancellationToken
        {
            get
            {
                if (m_Destroyed)
                    throw new MissingReferenceException($"DestroyCancellation token should be called atleast once before destroying the monobehaviour object");
                var table = s_DestroyTokens ??= new ConditionalWeakTable<MonoBehaviour, CancellationTokenSource>();
                if (!table.TryGetValue(this, out var cts))
                {
                    cts = new CancellationTokenSource();
                    table.AddOrUpdate(this, cts);
                    m_MbFlags |= MbFlagHasDestroyToken;
                }
                return cts.Token;
            }
        }

        internal void CancelDestroyToken()
        {
            if ((m_MbFlags & MbFlagHasDestroyToken) != 0 && s_DestroyTokens != null && s_DestroyTokens.TryGetValue(this, out var cts))
            {
                try { cts.Cancel(); }
                catch (Exception e) { Debug.LogException(e); }
            }
        }

        // ------------------------------------------------------------------ coroutines

        public Coroutine StartCoroutine(IEnumerator routine)
        {
            if (routine == null)
                throw new NullReferenceException("routine is null");
            MainThreadCheck.Check("IsObjectMonoBehaviour");
            ThrowIfDestroyed();
            // A disabled behaviour of an active object starts and runs coroutines (measured:
            // tests/projects/messages); an inactive object refuses.
            if (!m_GameObject.ActiveInHierarchyNoThrow)
            {
                Debug.LogError($"Coroutine couldn't be started because the the game object '{name}' is inactive!", this);
                return null;
            }
            return Coroutines.Start(this, routine, null);
        }

        public Coroutine StartCoroutine(string methodName, [UnityEngine.Internal.DefaultValue("null")] object value)
        {
            if (string.IsNullOrEmpty(methodName))
                throw new NullReferenceException("methodName is null or empty");
            MainThreadCheck.Check("IsObjectMonoBehaviour");
            ThrowIfDestroyed();
            if (!m_GameObject.ActiveInHierarchyNoThrow)
            {
                Debug.LogError($"Coroutine '{methodName}' couldn't be started because the the game object '{name}' is inactive!", this);
                return null;
            }
            var routine = Messaging.InvokeForEnumerator(this, methodName, value);
            if (routine == null)
            {
                Debug.LogError($"Coroutine '{methodName}' couldn't be started!", this);
                return null;
            }
            return Coroutines.Start(this, routine, methodName);
        }

        public Coroutine StartCoroutine(string methodName) => StartCoroutine(methodName, null);

        [Obsolete("StartCoroutine_Auto has been deprecated. Use StartCoroutine instead (UnityUpgradable) -> StartCoroutine([mscorlib] System.Collections.IEnumerator)", false)]
        public Coroutine StartCoroutine_Auto(IEnumerator routine) => StartCoroutine(routine);

        public void StopCoroutine(IEnumerator routine)
        {
            if (routine == null)
                throw new NullReferenceException("routine is null");
            Coroutines.Stop(this, routine);
        }

        public void StopCoroutine(Coroutine routine)
        {
            if (routine == null)
                throw new NullReferenceException("routine is null");
            Coroutines.Stop(this, routine);
        }

        public void StopCoroutine(string methodName) => Coroutines.StopByName(this, methodName);

        public void StopAllCoroutines() => Coroutines.StopAll(this);

        // ------------------------------------------------------------------ Invoke

        public void Invoke(string methodName, float time) => Invokes.Schedule(this, methodName, time, -1f);

        public void InvokeRepeating(string methodName, float time, float repeatRate)
        {
            if (repeatRate <= 1e-05f && repeatRate != 0f)
                throw new UnityException("Invoke repeat rate has to be larger than 0.00001F");
            Invokes.Schedule(this, methodName, time, repeatRate);
        }

        public void CancelInvoke() { MainThreadCheck.Check("Internal_CancelInvokeAll"); Invokes.Cancel(this, null); }

        public void CancelInvoke(string methodName) { MainThreadCheck.Check("CancelInvoke"); Invokes.Cancel(this, methodName); }

        public bool IsInvoking() { MainThreadCheck.Check("Internal_IsInvokingAll"); return Invokes.IsInvoking(this, null); }

        public bool IsInvoking(string methodName) { MainThreadCheck.Check("IsInvoking"); return Invokes.IsInvoking(this, methodName); }

        public static void print(object message) => Debug.Log(message);
    }
}
