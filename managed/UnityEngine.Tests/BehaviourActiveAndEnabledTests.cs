using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>MonoBehaviour.isActiveAndEnabled lifecycle timing (matches the Unity 6000.0.71f1
    /// Editor): false before a script's own activation turn (including when an ancestor Canvas
    /// sends OnCanvasHierarchyChanged during SetActive(true) or Instantiate), true during its
    /// Awake/OnEnable when enabled, and false during OnDisable/OnDestroy.</summary>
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

        public sealed class EditModePlainScript : MonoBehaviour { }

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
        public void DisabledScriptAwakeAndThrowingAwakeReportInactive()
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

            var throwingGo = owned.Track(new GameObject("ThrowingAwake"));
            throwingGo.SetActive(false);
            var throwing = throwingGo.AddComponent<ThrowingAwakeProbe>();
            throwingGo.SetActive(true);

            Assert.True(throwing.SawActiveInAwake);
            Assert.Equal(false, throwing.SawActiveInOnDisable);
            Assert.False(throwing.enabled);
            Assert.False(throwing.isActiveAndEnabled);
        }

        [Fact]
        public void EditModePlainMonoBehaviourTracksEnabledAndHierarchyActive()
        {
            using var owned = new Owned();
            bool previousPlaying = EditorSession.IsPlaying;
            try
            {
                EditorSession.IsPlaying = false;
                var go = owned.Track(new GameObject("EditModePlain"));
                var script = go.AddComponent<EditModePlainScript>();
                Assert.True(script.enabled);
                Assert.True(script.isActiveAndEnabled);

                script.enabled = false;
                Assert.False(script.isActiveAndEnabled);
                script.enabled = true;
                Assert.True(script.isActiveAndEnabled);

                go.SetActive(false);
                Assert.False(script.isActiveAndEnabled);
                go.SetActive(true);
                Assert.True(script.isActiveAndEnabled);
            }
            finally
            {
                EditorSession.IsPlaying = previousPlaying;
            }
        }
    }
}
