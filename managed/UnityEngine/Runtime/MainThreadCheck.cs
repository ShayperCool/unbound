using System;
using System.Runtime.CompilerServices;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>
    /// Unity's main-thread check of its engine API. Measured in the Unity 6000.0.71f1 Editor
    /// (tests/projects/mainthread): a member that is not thread-safe throws
    /// <c>UnityException: &lt;binding&gt; can only be called from the main thread.</c> (plus two lines
    /// about loading-thread constructors) on any other thread, a Task.Run or job worker included,
    /// and also inside a job the main thread runs (IJob.Run): Unity counts executing a job as off
    /// the main thread. The name is the native binding's (get_time, GetName, Internal_CloneSingle,
    /// ...), so each member passes its own. Thread-safe members (math, Debug.Log, JsonUtility, ...)
    /// have no check.
    /// </summary>
    internal static class MainThreadCheck
    {
        [ThreadStatic] static int t_ThreadId;
        // Non-zero whenever this thread is inside an Engine scope, a Job/AnimationJob, or a Construct scope.
        // Combining all slow-path conditions into one thread-local counter lets the hot path perform a single
        // TLS block access + single static read of PlayerLoopDriver.s_MainThreadId.
        [ThreadStatic] static int t_SlowPathDepth;
        [ThreadStatic] static int t_EngineDepth;
        [ThreadStatic] internal static int t_JobDepth;
        [ThreadStatic] static Type t_Constructing;
        [ThreadStatic] static string t_ConstructingObject;

        /// <summary>Managed audio callbacks can run on the main thread during offline rendering.</summary>
        [ThreadStatic] internal static bool t_InAudioCallback;

        internal static int CurrentThreadId
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get
            {
                int tid = t_ThreadId;
                return tid != 0 ? tid : InitThreadId();
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static int InitThreadId() => t_ThreadId = Environment.CurrentManagedThreadId;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void EnterJob()
        {
            t_JobDepth++;
            t_SlowPathDepth++;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void ExitJob()
        {
            t_JobDepth--;
            t_SlowPathDepth--;
        }

        /// <summary>The caller may use the main-thread API: the main thread outside a job, or engine
        /// code inside an <see cref="Engine"/> scope.</summary>
        internal static bool Allowed
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get
            {
                int tid = t_ThreadId;
                if (tid > 0 && (t_SlowPathDepth | (PlayerLoopDriver.s_MainThreadId ^ tid)) == 0)
                    return true;
                return AllowedSlow();
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static bool AllowedSlow()
        {
            int tid = t_ThreadId;
            if (tid == 0) tid = t_ThreadId = Environment.CurrentManagedThreadId;
            if (t_Constructing != null) return false;
            if (t_EngineDepth > 0) return true;
            int mainId = PlayerLoopDriver.s_MainThreadId;
            return (mainId < 0 || mainId == tid) && t_JobDepth == 0;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void Check(string binding)
        {
            int tid = t_ThreadId;
            if (tid > 0 && (t_SlowPathDepth | (PlayerLoopDriver.s_MainThreadId ^ tid)) == 0)
                return;
            CheckSlow(binding);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void CheckSlow(string binding)
        {
            int tid = t_ThreadId;
            if (tid == 0)
            {
                tid = t_ThreadId = Environment.CurrentManagedThreadId;
                if ((t_SlowPathDepth | (PlayerLoopDriver.s_MainThreadId ^ tid)) == 0)
                    return;
            }
            if (!AllowedSlow()) Throw(binding);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        internal static void Throw(string binding)
        {
            var type = t_Constructing;
            if (type != null)
            {
                bool behaviour = typeof(MonoBehaviour).IsAssignableFrom(type);
                if (!behaviour && !typeof(ScriptableObject).IsAssignableFrom(type))
                    throw new UnityException(binding + " is not allowed to be called from a script constructor (or instance field initializer). Called from '"
                        + type.Name + "'.\nSee \"Script Serialization\" page in the Unity Manual for further details.");
                string kind = behaviour ? "MonoBehaviour" : "ScriptableObject";
                string callback = behaviour ? "Awake or Start" : "OnEnable";
                string owner = t_ConstructingObject == null ? "" : " on game object '" + t_ConstructingObject + "'";
                throw new UnityException(binding + " is not allowed to be called from a " + kind
                    + " constructor (or instance field initializer), call it in " + callback + " instead. Called from "
                    + kind + " '" + type.Name + "'" + owner + ".\nSee \"Script Serialization\" page in the Unity Manual for further details.");
            }
            throw new UnityException(binding + " can only be called from the main thread.\nConstructors and field initializers will be executed from the loading thread when loading a scene.\nDon't use this function in the constructor or field initializers, instead move initialization code to the Awake or Start function.");
        }

        /// <summary>Constructors have their own API restrictions even when creation runs on the
        /// main thread. The object name is available for AddComponent, but not deserialization.</summary>
        internal static ConstructionScope Construct(Type type, string objectName = null) => new ConstructionScope(type, objectName);

        internal readonly ref struct ConstructionScope
        {
            readonly Type m_Previous;
            readonly string m_PreviousObject;
            readonly bool m_Entered;

            internal ConstructionScope(Type type, string objectName)
            {
                if (Compat.MainThreadContextsMeasured && type != null)
                {
                    m_Previous = t_Constructing;
                    m_PreviousObject = t_ConstructingObject;
                    m_Entered = true;
                    t_Constructing = type;
                    t_ConstructingObject = objectName;
                    t_SlowPathDepth++;
                }
                else
                {
                    m_Previous = null;
                    m_PreviousObject = null;
                    m_Entered = false;
                }
            }

            public void Dispose()
            {
                if (m_Entered)
                {
                    t_Constructing = m_Previous;
                    t_ConstructingObject = m_PreviousObject;
                    t_SlowPathDepth--;
                }
            }
        }

        /// <summary>Object.GetInstanceID's own check (and so a destroyed object's comparison with
        /// null): only the thread counts, so it passes inside IJob.Run (measured).</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void EnsureRunningOnMainThread()
        {
            int tid = t_ThreadId;
            if (tid > 0 && PlayerLoopDriver.s_MainThreadId == tid)
                return;
            EnsureRunningOnMainThreadSlow();
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void EnsureRunningOnMainThreadSlow()
        {
            int tid = t_ThreadId;
            if (tid == 0) tid = t_ThreadId = Environment.CurrentManagedThreadId;
            int mainId = PlayerLoopDriver.s_MainThreadId;
            if (mainId < 0 || mainId == tid || t_EngineDepth > 0) return;
            ThrowNotMainThread();
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ThrowNotMainThread() =>
            throw new InvalidOperationException("EnsureRunningOnMainThread can only be called from the main thread");

        /// <summary>Engine code that does on another thread, or in a job, what Unity's native side
        /// does there (TransformAccess reading transforms for a transform job):
        /// <c>using (MainThreadCheck.Engine()) ...</c>.</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static EngineScope Engine()
        {
            t_EngineDepth++;
            t_SlowPathDepth++;
            return new EngineScope(entered: true);
        }

        internal readonly ref struct EngineScope
        {
            readonly bool m_Entered;

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal EngineScope(bool entered) { m_Entered = entered; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            public void Dispose()
            {
                if (m_Entered)
                {
                    t_EngineDepth--;
                    t_SlowPathDepth--;
                }
            }
        }
    }
}
