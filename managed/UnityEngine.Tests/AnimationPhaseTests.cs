using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using Unbound.Runtime.Playables;
using Unbound.Tests;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The automatic Animator update in its two player-loop leaves and the state callback
    /// order of an update (Unity 6000.0.71f1, tests/projects/animcallbacks).</summary>
    [Collection("Animation")]
    public sealed class AnimationPhaseTests : System.IDisposable
    {
        readonly float m_SavedDelta = Time.s_DeltaTime;
        readonly float m_SavedUnscaledDelta = Time.s_UnscaledDeltaTime;
        readonly bool m_SavedFixedStep = Time.s_InFixedTimeStep;

        public AnimationPhaseTests()
        {
            Time.s_DeltaTime = 0f;
            Time.s_UnscaledDeltaTime = 0f;
            Time.s_InFixedTimeStep = false;
            PlayableSystem.ResetClockForTests();
        }

        public void Dispose()
        {
            Time.s_DeltaTime = m_SavedDelta;
            Time.s_UnscaledDeltaTime = m_SavedUnscaledDelta;
            Time.s_InFixedTimeStep = m_SavedFixedStep;
            PlayableSystem.ResetClockForTests();
        }

        static readonly List<string> s_Calls = new List<string>();

        public class SlotRecorder : StateMachineBehaviour
        {
            static string Name(AnimatorStateInfo info) => info.IsName("New State") ? "A" : info.IsName("PanelShowClip") ? "B" : "?";
            public override void OnStateEnter(Animator animator, AnimatorStateInfo info, int layer) => s_Calls.Add("enter " + Name(info));
            public override void OnStateUpdate(Animator animator, AnimatorStateInfo info, int layer) => s_Calls.Add("update " + Name(info));
            public override void OnStateExit(Animator animator, AnimatorStateInfo info, int layer) => s_Calls.Add("exit " + Name(info));
            public override void OnStateMove(Animator animator, AnimatorStateInfo info, int layer) => s_Calls.Add("move " + Name(info));
        }

        public class MoveLogger : MonoBehaviour
        {
            internal bool UpdateAgain;
            void OnAnimatorMove()
            {
                s_Calls.Add("OnAnimatorMove");
                // Ignored: the Animator is still in its update.
                if (UpdateAgain) GetComponent<Animator>().Update(0.1f);
            }
        }

        static RuntimeAnimatorController SlotController(out SlotRecorder recorder)
        {
            var file = ObjectGraphBuilder.Build(UnityYaml.Parse(AnimationFixtures.PanelController), "test.asset", null, ObjectGraphBuilder.Kind.Asset, null);
            recorder = ScriptableObject.CreateInstance<SlotRecorder>();
            foreach (var state in file.Objects.Values.OfType<UnityEditor.Animations.AnimatorState>()) state.Behaviours.Add(recorder);
            return (RuntimeAnimatorController)file.Objects[9100000];
        }

        // With a playable output on the same Animator, the state callbacks still precede the
        // movement: measured on 6000.0.71f1 (animcallbacks humanControllerGraph), and the earlier
        // single pass of unmeasured releases keeps them before it too.
        [Theory]
        [InlineData("6000.0.71f1")]
        [InlineData("6000.1.0f1")]
        public void StateCallbacksPrecedeMovementWithAnOutput(string release)
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = release;
            s_Calls.Clear();
            var root = new GameObject("Panel", typeof(RectTransform));
            var animator = root.AddComponent<Animator>();
            animator.runtimeAnimatorController = SlotController(out var recorder);
            root.AddComponent<MoveLogger>();
            var clip = new AnimationClip();
            clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0.5f, 1f, 1f));
            var graph = PlayableGraph.Create("controller-output");
            try
            {
                var output = AnimationPlayableOutput.Create(graph, "Animation", animator);
                output.SetSourcePlayable(AnimationClipPlayable.Create(graph, clip));
                graph.Play();
                // States enter with an advancing update; the loop's own updates run at zero time here.
                animator.Update(0.1f);
                s_Calls.Clear();
                for (int i = 0; i < 3; i++) AnimationTestLoop.Update(fixedStep: false);
                int move = s_Calls.LastIndexOf("OnAnimatorMove");
                int update = s_Calls.LastIndexOf("update A");
                Assert.True(update >= 0 && move > update, string.Join(", ", s_Calls));
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(recorder);
                ProjectInfo.UnityVersion = version;
            }
        }

        // Movement callbacks of the split update are part of the Animator's update: an
        // Animator.Update from them is ignored, as within an explicit update.
        [Fact]
        public void AnUpdateFromADeferredMovementCallbackIsIgnored()
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            s_Calls.Clear();
            var root = new GameObject("Panel", typeof(RectTransform));
            var animator = root.AddComponent<Animator>();
            animator.runtimeAnimatorController = SlotController(out var recorder);
            root.AddComponent<MoveLogger>().UpdateAgain = true;
            try
            {
                animator.Update(0.1f);
                s_Calls.Clear();
                AnimationTestLoop.Update(fixedStep: false);
                AnimationTestLoop.Update(fixedStep: false);
                // One state update and one movement per automatic update: the nested ones are ignored.
                Assert.Equal(2, s_Calls.Count(c => c == "OnAnimatorMove"));
                Assert.Equal(2, s_Calls.Count(c => c == "update A"));
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(recorder);
                ProjectInfo.UnityVersion = version;
            }
        }

        public class MoveObserver : MonoBehaviour
        {
            internal Transform Body;
            internal readonly List<float> SeenX = new List<float>();
            void OnAnimatorMove() => SeenX.Add(Body.localPosition.x);
        }

        [Fact]
        public void ATransitionsStartAndEndFollowSlotOrder()
        {
            // New State (A) leaves at 0.75 of its second for PanelShowClip (B) over 0.25 s.
            s_Calls.Clear();
            var file = ObjectGraphBuilder.Build(UnityYaml.Parse(AnimationFixtures.PanelController), "test.asset", null, ObjectGraphBuilder.Kind.Asset, null);
            var recorder = ScriptableObject.CreateInstance<SlotRecorder>();
            foreach (var state in file.Objects.Values.OfType<UnityEditor.Animations.AnimatorState>()) state.Behaviours.Add(recorder);
            var root = new GameObject("Panel", typeof(RectTransform));
            var animator = root.AddComponent<Animator>();
            animator.runtimeAnimatorController = (RuntimeAnimatorController)file.Objects[9100000];
            var updates = new List<string[]>();
            for (int i = 0; i < 14; i++)
            {
                s_Calls.Clear();
                animator.Update(0.1f);
                updates.Add(s_Calls.ToArray());
            }
            // The update that starts the transition: the source's Update before the destination's
            // Enter; both get OnStateMove.
            Assert.Contains(updates, u => u.SequenceEqual(new[] { "update A", "enter B", "move A", "move B" }));
            // The update that completes it: Exit(source) then Update(destination); the source still
            // gets OnStateMove in that update.
            Assert.Contains(updates, u => u.SequenceEqual(new[] { "exit A", "update B", "move A", "move B" }));
            // Afterwards only the destination.
            Assert.Equal(new[] { "update B", "move B" }, updates[^1]);
            Object.DestroyImmediate(root);
            Object.DestroyImmediate(recorder);
        }

        [Theory]
        [InlineData("6000.0.71f1", true)]
        // Unmeasured releases keep the single pass in the Begin leaf.
        [InlineData("6000.1.0f1", false)]
        public void TheAutomaticUpdateMovesInTheBeginLeafAndWritesInTheEndLeaf(string release, bool split)
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = release;
            var root = new GameObject("Root");
            var body = new GameObject("Body").transform;
            body.SetParent(root.transform, false);
            var animator = root.AddComponent<Animator>();
            var observer = root.AddComponent<MoveObserver>();
            observer.Body = body;
            var clip = new AnimationClip();
            clip.SetCurve("Body", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0.5f, 1f, 1f));
            var graph = PlayableGraph.Create("phases");
            try
            {
                var output = AnimationPlayableOutput.Create(graph, "Animation", animator);
                output.SetSourcePlayable(AnimationClipPlayable.Create(graph, clip));
                graph.Play();
                PlayableGraphData.UpdateAll();
                AnimationSystem.UpdateAnimators(fixedStep: false);
                // Movement ran before any pose was written.
                Assert.Equal(new[] { 0f }, observer.SeenX);
                Assert.Equal(split ? 0f : 0.5f, body.localPosition.x, 4);
                AnimationPhases.WritePoses();
                Assert.Equal(0.5f, body.localPosition.x, 4);

                // An explicit evaluation still writes at once, after its movement.
                graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);
                graph.Evaluate(0.5f);
                Assert.Equal(new[] { 0f, 0.5f }, observer.SeenX);
                Assert.Equal(0.75f, body.localPosition.x, 4);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                ProjectInfo.UnityVersion = version;
            }
        }

        // The Animator's own Transform is written in the Begin leaf with the movement, the
        // transforms below it in the End leaf, for a controller and for a graph output, without
        // any movement script (6000.0.71f1, animcallbacks rootPlain and rootGraph).
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void TheRootIsWrittenWithTheMovementAndTheRestInTheEndLeaf(bool output)
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var root = new GameObject("Root");
            root.transform.localPosition = new Vector3(-1f, 0f, 0f);
            var child = new GameObject("Child").transform;
            child.SetParent(root.transform, false);
            child.localPosition = new Vector3(0f, -1f, 0f);
            var animator = root.AddComponent<Animator>();
            animator.applyRootMotion = false;
            var graph = PlayableGraph.Create("root-leaf");
            try
            {
                if (output)
                {
                    var clip = new AnimationClip();
                    clip.SetCurve("", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 2f));
                    clip.SetCurve("Child", typeof(Transform), "m_LocalPosition.y", AnimationCurve.Linear(0f, 0f, 1f, 3f));
                    var playable = AnimationPlayableOutput.Create(graph, "Animation", animator);
                    playable.SetSourcePlayable(AnimationClipPlayable.Create(graph, clip));
                    graph.Play();
                }
                else
                {
                    // Move: the root's x from 0 to 2 and Child's y from 0 to 3 over a second.
                    animator.runtimeAnimatorController = (RuntimeAnimatorController)ObjectGraphBuilder.Build(
                        UnityYaml.Parse(AnimationFixtures.RootMotion), "rootleaf.asset", null, ObjectGraphBuilder.Kind.Asset, null).Objects[9100000];
                    animator.Play("Move");
                }
                PlayableGraphData.UpdateAll();
                AnimationSystem.UpdateAnimators(fixedStep: false);
                Assert.Equal(0f, root.transform.localPosition.x, 4);
                Assert.Equal(-1f, child.localPosition.y);
                AnimationPhases.WritePoses();
                Assert.Equal(0f, root.transform.localPosition.x, 4);
                Assert.Equal(0f, child.localPosition.y, 4);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                ProjectInfo.UnityVersion = version;
            }
        }

        [Fact]
        public void ALoopWithoutTheEndLeafWritesAtTheNextBegin()
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var root = new GameObject("Root");
            var body = new GameObject("Body").transform;
            body.SetParent(root.transform, false);
            var animator = root.AddComponent<Animator>();
            var clip = new AnimationClip();
            clip.SetCurve("Body", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0.5f, 1f, 1f));
            var graph = PlayableGraph.Create("no-end");
            try
            {
                var output = AnimationPlayableOutput.Create(graph, "Animation", animator);
                output.SetSourcePlayable(AnimationClipPlayable.Create(graph, clip));
                graph.Play();
                PlayableGraphData.UpdateAll();
                AnimationSystem.UpdateAnimators(fixedStep: false);
                Assert.Equal(0f, body.localPosition.x);
                // The next Begin writes the update the missing End leaf left.
                body.localPosition = new Vector3(-1f, 0f, 0f);
                graph.Stop();
                AnimationSystem.UpdateAnimators(fixedStep: false);
                Assert.Equal(0.5f, body.localPosition.x, 4);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                ProjectInfo.UnityVersion = version;
            }
        }

        public class EvaluateOnMove : MonoBehaviour
        {
            internal PlayableGraph Graph;
            void OnAnimatorMove()
            {
                var graph = Graph;
                Graph = default;
                if (graph.IsValid()) graph.Evaluate(0.5f);
            }
        }

        // An explicit evaluation between the leaves replaces the deferred automatic one: the End
        // leaf does not write the older pose over it.
        [Fact]
        public void ANewerExplicitEvaluationIsNotOverwrittenByTheEndLeaf()
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var root = new GameObject("Root");
            var body = new GameObject("Body").transform;
            body.SetParent(root.transform, false);
            var animator = root.AddComponent<Animator>();
            var hook = root.AddComponent<EvaluateOnMove>();
            var clip = new AnimationClip();
            clip.SetCurve("Body", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0.5f, 1f, 1f));
            var graph = PlayableGraph.Create("explicit-between");
            try
            {
                var output = AnimationPlayableOutput.Create(graph, "Animation", animator);
                output.SetSourcePlayable(AnimationClipPlayable.Create(graph, clip));
                graph.Play();
                hook.Graph = graph;
                PlayableGraphData.UpdateAll();
                AnimationSystem.UpdateAnimators(fixedStep: false);
                // The explicit evaluation in OnAnimatorMove wrote its pose at once.
                Assert.Equal(0.75f, body.localPosition.x, 4);
                AnimationPhases.WritePoses();
                Assert.Equal(0.75f, body.localPosition.x, 4);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                ProjectInfo.UnityVersion = version;
            }
        }

        [Fact]
        public void AnAnimatorDisabledBetweenTheLeavesIsNotWritten()
        {
            string version = ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            var root = new GameObject("Root");
            var body = new GameObject("Body").transform;
            body.SetParent(root.transform, false);
            var animator = root.AddComponent<Animator>();
            var clip = new AnimationClip();
            clip.SetCurve("Body", typeof(Transform), "m_LocalPosition.x", AnimationCurve.Linear(0f, 0.5f, 1f, 1f));
            var graph = PlayableGraph.Create("disabled");
            try
            {
                var output = AnimationPlayableOutput.Create(graph, "Animation", animator);
                output.SetSourcePlayable(AnimationClipPlayable.Create(graph, clip));
                graph.Play();
                PlayableGraphData.UpdateAll();
                AnimationSystem.UpdateAnimators(fixedStep: false);
                animator.enabled = false;
                AnimationPhases.WritePoses();
                Assert.Equal(0f, body.localPosition.x);
            }
            finally
            {
                graph.Destroy();
                Object.DestroyImmediate(root);
                ProjectInfo.UnityVersion = version;
            }
        }
    }
}
