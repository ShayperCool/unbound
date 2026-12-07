using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Animations;
using UnityEngine.Playables;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>Constraints loaded from a file whose documents put them before the Transform.</summary>
    [Collection("Animation")]
    public class ConstraintLoadingTests : System.IDisposable
    {
        readonly System.Collections.Generic.List<string> m_Logs = new System.Collections.Generic.List<string>();

        public ConstraintLoadingTests() => Application.logMessageReceived += OnLog;

        void OnLog(string message, string stackTrace, LogType type)
        {
            if (type != LogType.Log) m_Logs.Add($"{type}: {message}");
        }

        public void Dispose() => Application.logMessageReceived -= OnLog;

        // Documents are in file id order: the constraint (fileID 100) comes before the Transform (200).
        const string Yaml = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &1
GameObject:
  m_Name: Follower
  m_Component:
  - component: {fileID: 200}
  - component: {fileID: 100}
  m_IsActive: 1
--- !u!1818360608 &100
PositionConstraint:
  m_GameObject: {fileID: 1}
  m_Enabled: 1
  m_Weight: 0.5
  m_TranslationAtRest: {x: 1, y: 2, z: 3}
  m_TranslationOffset: {x: 0, y: 0, z: 0}
  m_AffectTranslationX: 1
  m_AffectTranslationY: 1
  m_AffectTranslationZ: 1
  m_Active: 1
  m_IsLocked: 1
  m_Sources: []
--- !u!4 &200
Transform:
  m_GameObject: {fileID: 1}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 7, y: 8, z: 9}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children: []
  m_Father: {fileID: 0}
";

        [Fact]
        public void AConstraintBeforeItsTransformLoadsWithItsSerializedRest()
        {
            var file = ObjectGraphBuilder.Build(UnityYaml.Parse(Yaml), "constraint.prefab", null, ObjectGraphBuilder.Kind.Asset, null);
            Assert.Empty(m_Logs);
            var constraint = Assert.IsType<PositionConstraint>(file.Objects[100]);
            Assert.Equal(new Vector3(1, 2, 3), constraint.translationAtRest);
            Assert.Equal(0.5f, constraint.weight);
            Assert.Same(file.Objects[200], constraint.transform);
        }

        [Fact]
        public void AnAddedConstraintTakesItsTransformAsTheRest()
        {
            // The control outside a file: AddComponent captures the Transform's values.
            var go = new GameObject("Added");
            go.transform.localPosition = new Vector3(4, 5, 6);
            var constraint = go.AddComponent<PositionConstraint>();
            Assert.Equal(new Vector3(4, 5, 6), constraint.translationAtRest);
            Object.DestroyImmediate(go);
        }

        [Fact]
        public void PositionConstraintWeightAndActiveAnimateThroughPlayablesAndSampleAndHashedBindings()
        {
            var root = new GameObject("AnimatedConstraintRoot");
            var source = new GameObject("ConstraintSource");
            source.transform.position = new Vector3(10f, 0f, 0f);
            try
            {
                var pc = root.AddComponent<PositionConstraint>();
                pc.AddSource(new ConstraintSource { sourceTransform = source.transform, weight = 1f });
                pc.translationAtRest = Vector3.zero;
                pc.weight = 0.8f;
                pc.constraintActive = true;
                var animator = root.AddComponent<Animator>();

                var clip = new AnimationClip { name = "ConstraintWeightClip" };
                clip.SetCurve("", typeof(PositionConstraint), "m_Weight", new AnimationCurve(
                    new Keyframe(0f, 0.25f),
                    new Keyframe(1f, -0.5f),
                    new Keyframe(2f, 1.5f)));
                clip.SetCurve("", typeof(PositionConstraint), "m_Active", new AnimationCurve(
                    new Keyframe(0f, 1f),
                    new Keyframe(1f, 0f)));

                var graph = PlayableGraph.Create("ConstraintWeightProbe");
                try
                {
                    var output = AnimationPlayableOutput.Create(graph, "Anim", animator);
                    var playable = AnimationClipPlayable.Create(graph, clip);
                    output.SetSourcePlayable(playable);
                    graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);

                    // Matches Unity 6000.0.71f1 Editor: raw curve value is written to weight; Evaluate clamps [0, 1].
                    playable.SetTime(0f);
                    graph.Evaluate(0f);
                    Assert.Equal(0.25f, pc.weight, 4);
                    Assert.True(pc.constraintActive);
                    pc.m_Constraint.Evaluate();
                    Assert.Equal(2.5f, root.transform.localPosition.x, 3);

                    playable.SetTime(1f);
                    graph.Evaluate(0f);
                    Assert.Equal(-0.5f, pc.weight, 4);
                    Assert.False(pc.constraintActive);

                    playable.SetTime(2f);
                    graph.Evaluate(0f);
                    Assert.Equal(1.5f, pc.weight, 4);
                    pc.m_Constraint.Evaluate();
                    Assert.Equal(10f, root.transform.localPosition.x, 3);
                }
                finally
                {
                    graph.Destroy();
                }

                // SampleAnimation path.
                clip.SampleAnimation(root, 0f);
                Assert.Equal(0.25f, pc.weight, 4);
                Assert.True(pc.constraintActive);

                // Hashed player clip binding path.
                var hashedClip = new AnimationClip { name = "HashedConstraintWeightClip" };
                hashedClip.m_Curves.Add(new ClipCurve
                {
                    Binding = new CurveBinding
                    {
                        Hashed = true,
                        PathHash = 0,
                        ClassId = ClassIds.IdOf(typeof(PositionConstraint)),
                        AttributeHash = HashedBindings.Crc32("m_Weight"),
                    },
                    Curve = AnimationCurve.Constant(0f, 1f, 0.6f),
                });
                hashedClip.SampleAnimation(root, 0.5f);
                Assert.Equal(0.6f, pc.weight, 4);
                Assert.Empty(m_Logs);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(source);
            }
        }

        [Fact]
        public void SiblingConstraintsAnimateWeightAndActiveWithoutWarnings()
        {
            var go = new GameObject("AllConstraints");
            try
            {
                IConstraint[] constraints =
                {
                    go.AddComponent<PositionConstraint>(),
                    go.AddComponent<RotationConstraint>(),
                    go.AddComponent<ScaleConstraint>(),
                    go.AddComponent<ParentConstraint>(),
                    go.AddComponent<AimConstraint>(),
                    go.AddComponent<LookAtConstraint>(),
                };
                var clip = new AnimationClip { name = "AllConstraintWeights" };
                for (int i = 0; i < constraints.Length; i++)
                {
                    var t = constraints[i].GetType();
                    float targetWeight = i == constraints.Length - 1 ? 1.5f : 0.1f * (i + 1);
                    clip.SetCurve("", t, "m_Weight", AnimationCurve.Constant(0f, 1f, targetWeight));
                    clip.SetCurve("", t, "m_Active", AnimationCurve.Constant(0f, 1f, i % 2 == 0 ? 1f : 0f));
                }

                clip.SampleAnimation(go, 0.5f);

                for (int i = 0; i < constraints.Length; i++)
                {
                    float expectedWeight = i == constraints.Length - 1 ? 1.5f : 0.1f * (i + 1);
                    Assert.Equal(expectedWeight, constraints[i].weight, 4);
                    Assert.Equal(i % 2 == 0, constraints[i].constraintActive);
                }
                Assert.Empty(m_Logs);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }
    }
}
