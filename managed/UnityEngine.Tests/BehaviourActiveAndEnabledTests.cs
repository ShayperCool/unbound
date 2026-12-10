using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>MonoBehaviour.isActiveAndEnabled lifecycle timing (matches the Unity 6000.0.71f1
    /// Editor): false before a script's own activation turn (including when an ancestor Canvas
    /// sends OnCanvasHierarchyChanged during SetActive(true) or Instantiate), true during its
    /// Awake/OnEnable when enabled, and false during OnDisable/OnDestroy or while its GameObject
    /// is inactive in hierarchy.</summary>
    [Collection("Frames")]
    public class BehaviourActiveAndEnabledTests
    {
        public sealed class CanvasChildProbe : MonoBehaviour
        {
            internal readonly List<string> Events = new List<string>();
            internal int RegisteredOnCanvasChange;

            void Awake() => Events.Add($"Awake:{enabled}:{isActiveAndEnabled}");
            void OnEnable() => Events.Add($"OnEnable:{enabled}:{isActiveAndEnabled}");
            void OnDisable() => Events.Add($"OnDisable:{enabled}:{isActiveAndEnabled}");
            void OnDestroy() => Events.Add($"OnDestroy:{enabled}:{isActiveAndEnabled}");
            void OnCanvasHierarchyChanged()
            {
                Events.Add($"CanvasHierarchy:{enabled}:{isActiveAndEnabled}");
                if (isActiveAndEnabled) RegisteredOnCanvasChange++;
            }
        }

        public sealed class SiblingFirst : MonoBehaviour
        {
            internal SiblingSecond Other;
            internal readonly List<string> Events = new List<string>();

            void Awake() => Events.Add($"Awake:self={isActiveAndEnabled}:other={Other.isActiveAndEnabled}");
            void OnEnable() => Events.Add($"OnEnable:self={isActiveAndEnabled}:other={Other.isActiveAndEnabled}");
        }

        public sealed class SiblingSecond : MonoBehaviour
        {
            internal readonly List<string> Events = new List<string>();

            void Awake() => Events.Add($"Awake:self={isActiveAndEnabled}");
            void OnEnable() => Events.Add($"OnEnable:self={isActiveAndEnabled}");
        }

        public sealed class ChildChecksParentOnDisable : MonoBehaviour
        {
            internal MonoBehaviour ParentScript;
            internal bool? SawParentActiveInOnDisable;

            void OnDisable() => SawParentActiveInOnDisable = ParentScript?.isActiveAndEnabled;
        }

        public sealed class ThrowingAwakeProbe : MonoBehaviour
        {
            internal bool SawActiveInAwake;
            internal bool? SawActiveInOnDisable;

            void Awake()
            {
                SawActiveInAwake = isActiveAndEnabled;
                throw new InvalidOperationException("intentional awake failure");
            }

            void OnDisable() => SawActiveInOnDisable = isActiveAndEnabled;
        }

        public sealed class AwakeMutator : MonoBehaviour
        {
            internal Action<AwakeMutator> OnAwake;
            internal readonly List<string> Events = new List<string>();

            void Awake()
            {
                Events.Add($"AwakeStart:{enabled}:{isActiveAndEnabled}");
                OnAwake?.Invoke(this);
                Events.Add($"AwakeEnd:{enabled}:{isActiveAndEnabled}");
            }

            void OnEnable() => Events.Add($"OnEnable:{enabled}:{isActiveAndEnabled}");
            void OnDisable() => Events.Add($"OnDisable:{enabled}:{isActiveAndEnabled}");
        }

        public sealed class EditModePlainScript : MonoBehaviour
        {
            internal readonly List<string> Events = new List<string>();

            void Awake() => Events.Add($"Awake:{isActiveAndEnabled}");
            void OnEnable() => Events.Add($"OnEnable:{isActiveAndEnabled}");
            void OnCanvasHierarchyChanged() => Events.Add($"CanvasHierarchy:{isActiveAndEnabled}");
        }

        sealed class QuietLogHandler : ILogHandler, IDisposable
        {
            readonly ILogger m_Logger = Debug.unityLogger;
            readonly ILogHandler m_Previous;
            internal readonly List<Exception> Exceptions = new List<Exception>();

            public QuietLogHandler()
            {
                m_Previous = m_Logger.logHandler;
                m_Logger.logHandler = this;
            }

            public void LogFormat(LogType logType, Object context, string format, params object[] args) { }
            public void LogException(Exception exception, Object context) => Exceptions.Add(exception);
            public void Dispose() => m_Logger.logHandler = m_Previous;
        }

        sealed class Owned : IDisposable
        {
            readonly List<GameObject> m_Objects = new List<GameObject>();

            public GameObject Track(GameObject go)
            {
                m_Objects.Add(go);
                return go;
            }

            public void Dispose()
            {
                for (int i = m_Objects.Count - 1; i >= 0; i--)
                    if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i]);
            }
        }

        [Fact]
        public void OnCanvasHierarchyChangedDuringActivationAndInstantiateSeesChildInactive()
        {
            using var owned = new Owned();
            var root = owned.Track(new GameObject("CanvasRoot", typeof(RectTransform), typeof(Canvas)));
            root.SetActive(false);

            var child = new GameObject("Child", typeof(RectTransform));
            child.transform.SetParent(root.transform, false);
            var probe = child.AddComponent<CanvasChildProbe>();
            Assert.False(probe.isActiveAndEnabled);

            // Initial activation: Canvas enables before child MonoBehaviour awakes/enables.
            root.SetActive(true);
            Assert.Equal(new[]
            {
                "CanvasHierarchy:True:False",
                "Awake:True:True",
                "OnEnable:True:True",
            }, probe.Events);
            Assert.Equal(0, probe.RegisteredOnCanvasChange);
            Assert.True(probe.isActiveAndEnabled);

            // Deactivate and re-activate: already-awake child still sees False during Canvas enable.
            probe.Events.Clear();
            root.SetActive(false);
            Assert.Contains("OnDisable:True:False", probe.Events);
            Assert.False(probe.isActiveAndEnabled);

            probe.Events.Clear();
            root.SetActive(true);
            Assert.Equal(new[]
            {
                "CanvasHierarchy:True:False",
                "OnEnable:True:True",
            }, probe.Events);
            Assert.Equal(0, probe.RegisteredOnCanvasChange);

            // Instantiate an active Canvas hierarchy: clone's child sees False during Canvas enable.
            var clone = owned.Track(Object.Instantiate(root));
            var cloneProbe = clone.GetComponentInChildren<CanvasChildProbe>();
            Assert.Equal(new[]
            {
                "CanvasHierarchy:True:False",
                "Awake:True:True",
                "OnEnable:True:True",
            }, cloneProbe.Events);
            Assert.Equal(0, cloneProbe.RegisteredOnCanvasChange);

            // Control: toggling Canvas.enabled while the child is already active and enabled DOES
            // see isActiveAndEnabled == true inside OnCanvasHierarchyChanged.
            probe.Events.Clear();
            var canvas = root.GetComponent<Canvas>();
            canvas.enabled = false;
            canvas.enabled = true;
            Assert.Equal(new[]
            {
                "CanvasHierarchy:True:True",
                "CanvasHierarchy:True:True",
            }, probe.Events);
            Assert.Equal(2, probe.RegisteredOnCanvasChange);

            // Destruction: OnDisable and OnDestroy both see isActiveAndEnabled == false.
            probe.Events.Clear();
            Object.DestroyImmediate(root);
            Assert.Contains("OnDisable:True:False", probe.Events);
            Assert.Contains("OnDestroy:True:False", probe.Events);
        }

        [Fact]
        public void SameGameObjectCanvasAndParentDeactivationReportInactiveImmediately()
        {
            using var owned = new Owned();

            // Canvas precedes MonoBehaviour on the same GameObject: SetActive(false) and
            // DestroyImmediate must report isActiveAndEnabled == false during Canvas.OnEngineDisable.
            var sameGo = owned.Track(new GameObject("SameGoCanvas", typeof(RectTransform), typeof(Canvas)));
            var sameProbe = sameGo.AddComponent<CanvasChildProbe>();
            sameProbe.Events.Clear();
            sameProbe.RegisteredOnCanvasChange = 0;

            sameGo.SetActive(false);
            Assert.Equal(0, sameProbe.RegisteredOnCanvasChange);
            Assert.Contains("CanvasHierarchy:True:False", sameProbe.Events);
            Assert.Contains("OnDisable:True:False", sameProbe.Events);
            Assert.False(sameProbe.isActiveAndEnabled);

            // DestroyGameObject clears m_IsActive before Deactivate under Compat.DestroyPhasesMeasured.
            using (TestRelease.Pin(TestRelease.Measured))
            {
                sameGo.SetActive(true);
                sameProbe.Events.Clear();
                sameProbe.RegisteredOnCanvasChange = 0;
                Object.DestroyImmediate(sameGo);
                Assert.Equal(0, sameProbe.RegisteredOnCanvasChange);
            }

            // Parent deactivated: child.OnDisable runs before parent's Deactivate entry, yet
            // parent.isActiveAndEnabled must already be false because activeInHierarchy is false.
            var parentGo = owned.Track(new GameObject("Parent"));
            var parentMb = parentGo.AddComponent<CanvasChildProbe>();
            var childGo = new GameObject("Child");
            childGo.transform.SetParent(parentGo.transform, false);
            var childMb = childGo.AddComponent<ChildChecksParentOnDisable>();
            childMb.ParentScript = parentMb;

            parentGo.SetActive(false);
            Assert.Equal(false, childMb.SawParentActiveInOnDisable);
            Assert.False(parentMb.isActiveAndEnabled);
        }

        [Fact]
        public void SiblingActivationReportsLaterSiblingInactiveUntilItsOwnTurn()
        {
            using var owned = new Owned();
            var go = owned.Track(new GameObject("Siblings"));
            go.SetActive(false);
            var first = go.AddComponent<SiblingFirst>();
            var second = go.AddComponent<SiblingSecond>();
            first.Other = second;

            go.SetActive(true);

            Assert.Equal(new[]
            {
                "Awake:self=True:other=False",
                "OnEnable:self=True:other=False",
            }, first.Events);
            Assert.Equal(new[]
            {
                "Awake:self=True",
                "OnEnable:self=True",
            }, second.Events);
            Assert.True(first.isActiveAndEnabled);
            Assert.True(second.isActiveAndEnabled);
        }

        [Fact]
        public void DisabledScriptAwakeThrowingAwakeAndAwakeSelfMutationsKeepFlagConsistent()
        {
            using var owned = new Owned();

            var disabledGo = owned.Track(new GameObject("DisabledAwake"));
            disabledGo.SetActive(false);
            var disabledProbe = disabledGo.AddComponent<CanvasChildProbe>();
            disabledProbe.enabled = false;
            disabledGo.SetActive(true);

            Assert.Equal(new[] { "Awake:False:False" }, disabledProbe.Events);
            Assert.False(disabledProbe.isActiveAndEnabled);

            disabledProbe.enabled = true;
            Assert.True(disabledProbe.isActiveAndEnabled);
            Assert.Equal("OnEnable:True:True", disabledProbe.Events[^1]);

            disabledProbe.enabled = false;
            Assert.False(disabledProbe.isActiveAndEnabled);
            Assert.Equal("OnDisable:False:False", disabledProbe.Events[^1]);

            using (var quiet = new QuietLogHandler())
            {
                var throwingGo = owned.Track(new GameObject("ThrowingAwake"));
                throwingGo.SetActive(false);
                var throwing = throwingGo.AddComponent<ThrowingAwakeProbe>();
                throwingGo.SetActive(true);

                Assert.True(throwing.SawActiveInAwake);
                Assert.Equal(false, throwing.SawActiveInOnDisable);
                Assert.False(throwing.enabled);
                Assert.False(throwing.isActiveAndEnabled);
                Assert.Single(quiet.Exceptions);
            }

            // Awake self-mutation: enabled = false leaves the script inactive and skips OnEnable.
            var disableSelfGo = owned.Track(new GameObject("DisableSelfInAwake"));
            disableSelfGo.SetActive(false);
            var disableSelf = disableSelfGo.AddComponent<AwakeMutator>();
            disableSelf.OnAwake = m => m.enabled = false;
            disableSelfGo.SetActive(true);
            Assert.False(disableSelf.enabled);
            Assert.False(disableSelf.isActiveAndEnabled);
            Assert.Equal(new[] { "AwakeStart:True:True", "AwakeEnd:False:False" }, disableSelf.Events);

            // Awake self-mutation: gameObject.SetActive(false) leaves the script inactive.
            var deactivateSelfGo = owned.Track(new GameObject("DeactivateSelfInAwake"));
            deactivateSelfGo.SetActive(false);
            var deactivateSelf = deactivateSelfGo.AddComponent<AwakeMutator>();
            deactivateSelf.OnAwake = m => m.gameObject.SetActive(false);
            deactivateSelfGo.SetActive(true);
            Assert.False(deactivateSelf.isActiveAndEnabled);
            Assert.Equal(new[] { "AwakeStart:True:True", "AwakeEnd:True:False" }, deactivateSelf.Events);

            // Awake self-mutation: disabled script enables itself in Awake -> OnEnable runs once.
            var enableSelfGo = owned.Track(new GameObject("EnableSelfInAwake"));
            enableSelfGo.SetActive(false);
            var enableSelf = enableSelfGo.AddComponent<AwakeMutator>();
            enableSelf.enabled = false;
            enableSelf.OnAwake = m => m.enabled = true;
            enableSelfGo.SetActive(true);
            Assert.True(enableSelf.enabled);
            Assert.True(enableSelf.isActiveAndEnabled);
            Assert.Equal(new[] { "AwakeStart:False:False", "OnEnable:True:True", "AwakeEnd:True:True" }, enableSelf.Events);
        }

        [Fact]
        public void EditModePlainMonoBehaviourTracksStateAndResetsWhenEnteringPlayMode()
        {
            using var owned = new Owned();
            bool previousPlaying = EditorSession.IsPlaying;
            try
            {
                EditorSession.IsPlaying = false;
                var root = owned.Track(new GameObject("EditModeCanvas", typeof(RectTransform), typeof(Canvas)));
                var child = new GameObject("EditModePlain", typeof(RectTransform));
                child.transform.SetParent(root.transform, false);
                var script = child.AddComponent<EditModePlainScript>();
                Assert.True(script.enabled);
                Assert.True(script.isActiveAndEnabled);

                script.enabled = false;
                Assert.False(script.isActiveAndEnabled);
                script.enabled = true;
                Assert.True(script.isActiveAndEnabled);

                root.SetActive(false);
                Assert.False(script.isActiveAndEnabled);
                root.SetActive(true);
                Assert.True(script.isActiveAndEnabled);

                // Transition to Play mode on a kept scene (without StopOpenScenesForPlay): the
                // plain script has not awakened yet, so Canvas.OnEngineEnable during PlayOpenScenes
                // must see isActiveAndEnabled == false before the script's own Awake/OnEnable.
                script.Events.Clear();
                EditorSession.IsPlaying = true;
                EditorSession.PlayOpenScenes(reloaded: false);
                Assert.Equal(new[]
                {
                    "CanvasHierarchy:False",
                    "Awake:True",
                    "OnEnable:True",
                }, script.Events);
                Assert.True(script.isActiveAndEnabled);
            }
            finally
            {
                EditorSession.IsPlaying = previousPlaying;
            }
        }
    }
}
