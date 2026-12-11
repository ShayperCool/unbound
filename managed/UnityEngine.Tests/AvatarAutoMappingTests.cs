using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using Unbound.Runtime.Humanoid;
using Unbound.Tests;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Model humanoid Avatar bone discovery, auto-mapping, and invalid-avatar fallback
    /// (matches the Unity 6000.0.71f1 Editor, tests/projects/humanmotionavatar).</summary>
    [Collection("Animation")]
    public sealed class AvatarAutoMappingTests
    {
        sealed class TestResolver : IReferenceResolver
        {
            readonly Dictionary<long, Object> m_Map = new Dictionary<long, Object>();
            public void Add(long id, Object obj) => m_Map[id] = obj;
            public Object Resolve(ObjectRef reference, Type expectedType) =>
                m_Map.TryGetValue(reference.FileId, out var obj) ? obj : null;
        }

        static Transform Bone(string name, Transform parent, Vector3 localPos)
        {
            var t = new GameObject(name).transform;
            t.SetParent(parent, false);
            t.localPosition = localPos;
            return t;
        }

        static GameObject BuildStandardHumanHierarchy(string prefix = "")
        {
            string N(string s) => prefix + s;
            var root = new GameObject("Character");
            var hips = Bone(N("Hips"), root.transform, new Vector3(0f, 0.96f, 0f));

            var spine = Bone(N("Spine"), hips, new Vector3(0f, 0.12f, 0f));
            var chest = Bone(N("Chest"), spine, new Vector3(0f, 0.14f, 0f));
            var upperChest = Bone(N("UpperChest"), chest, new Vector3(0f, 0.14f, 0f));
            var neck = Bone(N("Neck"), upperChest, new Vector3(0f, 0.10f, 0f));
            var head = Bone(N("Head"), neck, new Vector3(0f, 0.10f, 0f));
            Bone(N("HeadEnd"), head, new Vector3(0f, 0.16f, 0f));

            var lUpLeg = Bone(N("LeftUpperLeg"), hips, new Vector3(-0.10f, -0.04f, 0f));
            var lLoLeg = Bone(N("LeftLowerLeg"), lUpLeg, new Vector3(0f, -0.42f, 0f));
            var lFoot = Bone(N("LeftFoot"), lLoLeg, new Vector3(0f, -0.40f, 0f));
            Bone(N("LeftToes"), lFoot, new Vector3(0f, -0.10f, 0.14f));

            var rUpLeg = Bone(N("RightUpperLeg"), hips, new Vector3(0.10f, -0.04f, 0f));
            var rLoLeg = Bone(N("RightLowerLeg"), rUpLeg, new Vector3(0f, -0.42f, 0f));
            var rFoot = Bone(N("RightFoot"), rLoLeg, new Vector3(0f, -0.40f, 0f));
            Bone(N("RightToes"), rFoot, new Vector3(0f, -0.10f, 0.14f));

            var lSh = Bone(N("LeftShoulder"), upperChest, new Vector3(-0.08f, 0.06f, 0f));
            var lUpArm = Bone(N("LeftUpperArm"), lSh, new Vector3(-0.10f, 0f, 0f));
            var lLoArm = Bone(N("LeftLowerArm"), lUpArm, new Vector3(-0.26f, 0f, 0f));
            var lHand = Bone(N("LeftHand"), lLoArm, new Vector3(-0.24f, 0f, 0f));
            Bone(N("LeftHandTip"), lHand, new Vector3(-0.10f, 0f, 0f));

            var rSh = Bone(N("RightShoulder"), upperChest, new Vector3(0.08f, 0.06f, 0f));
            var rUpArm = Bone(N("RightUpperArm"), rSh, new Vector3(0.10f, 0f, 0f));
            var rLoArm = Bone(N("RightLowerArm"), rUpArm, new Vector3(0.26f, 0f, 0f));
            var rHand = Bone(N("RightHand"), rLoArm, new Vector3(0.24f, 0f, 0f));
            Bone(N("RightHandTip"), rHand, new Vector3(0.10f, 0f, 0f));

            return root;
        }

        static GameObject BuildBipedHierarchy()
        {
            var root = new GameObject("BipedChar");
            var bip = Bone("Bip01", root.transform, new Vector3(0f, 0.96f, 0f));
            var pelvis = Bone("Bip01 Pelvis", bip, Vector3.zero);
            var spine = Bone("Bip01 Spine", pelvis, new Vector3(0f, 0.12f, 0f));
            var spine1 = Bone("Bip01 Spine1", spine, new Vector3(0f, 0.14f, 0f));
            var neck = Bone("Bip01 Neck", spine1, new Vector3(0f, 0.16f, 0f));
            var head = Bone("Bip01 Head", neck, new Vector3(0f, 0.12f, 0f));
            Bone("Bip01 HeadNub", head, new Vector3(0f, 0.14f, 0f));

            var lThigh = Bone("Bip01 L Thigh", pelvis, new Vector3(-0.10f, -0.04f, 0f));
            var lCalf = Bone("Bip01 L Calf", lThigh, new Vector3(0f, -0.42f, 0f));
            var lFoot = Bone("Bip01 L Foot", lCalf, new Vector3(0f, -0.40f, 0f));
            Bone("Bip01 L Toe0", lFoot, new Vector3(0f, -0.10f, 0.14f));

            var rThigh = Bone("Bip01 R Thigh", pelvis, new Vector3(0.10f, -0.04f, 0f));
            var rCalf = Bone("Bip01 R Calf", rThigh, new Vector3(0f, -0.42f, 0f));
            var rFoot = Bone("Bip01 R Foot", rCalf, new Vector3(0f, -0.40f, 0f));
            Bone("Bip01 R Toe0", rFoot, new Vector3(0f, -0.10f, 0.14f));

            var lClav = Bone("Bip01 L Clavicle", spine1, new Vector3(-0.08f, 0.08f, 0f));
            var lUpArm = Bone("Bip01 L UpperArm", lClav, new Vector3(-0.10f, 0f, 0f));
            var lForearm = Bone("Bip01 L Forearm", lUpArm, new Vector3(-0.26f, 0f, 0f));
            var lHand = Bone("Bip01 L Hand", lForearm, new Vector3(-0.24f, 0f, 0f));
            Bone("Bip01 L Finger0", lHand, new Vector3(-0.08f, 0f, 0f));

            var rClav = Bone("Bip01 R Clavicle", spine1, new Vector3(0.08f, 0.08f, 0f));
            var rUpArm = Bone("Bip01 R UpperArm", rClav, new Vector3(0.10f, 0f, 0f));
            var rForearm = Bone("Bip01 R Forearm", rUpArm, new Vector3(0.26f, 0f, 0f));
            var rHand = Bone("Bip01 R Hand", rForearm, new Vector3(0.24f, 0f, 0f));
            Bone("Bip01 R Finger0", rHand, new Vector3(0.08f, 0f, 0f));

            return root;
        }

        static Avatar DeserializeModelHumanoidAvatar(GameObject root, bool autoGenerate)
        {
            var resolver = new TestResolver();
            resolver.Add(100, root);
            string yaml =
                "--- !u!90 &9000000\n" +
                "Avatar:\n" +
                $"  m_Name: {root.name}Avatar\n" +
                "  m_UnboundRoot: {fileID: 100}\n" +
                "  m_UnboundHumanDescription:\n" +
                "    human: []\n" +
                "    skeleton: []\n" +
                $"  m_UnboundAutoGenerateAvatarMapping: {(autoGenerate ? 1 : 0)}\n";
            var body = UnityYaml.Parse(yaml).Single().Body;
            var avatar = Avatar.Create();
            avatar.name = root.name + "Avatar";
            avatar.ReadSerialized(body, resolver);
            return avatar;
        }

        [Fact]
        public void AutoGenerateMappingFlagControlsHumanoidAvatarDiscovery()
        {
            var root = BuildStandardHumanHierarchy();
            try
            {
                var enabled = DeserializeModelHumanoidAvatar(root, autoGenerate: true);
                var disabled = DeserializeModelHumanoidAvatar(root, autoGenerate: false);
                try
                {
                    Assert.True(enabled.isValid);
                    Assert.True(enabled.isHuman);
                    var desc = enabled.humanDescription;
                    Assert.True(desc.human.Length >= 15);
                    Assert.True(desc.skeleton.Length >= 15);
                    var mapped = desc.human.ToDictionary(b => b.humanName, b => b.boneName);
                    Assert.Equal("Hips", mapped["Hips"]);
                    Assert.Equal("Spine", mapped["Spine"]);
                    Assert.Equal("Chest", mapped["Chest"]);
                    Assert.Equal("UpperChest", mapped["UpperChest"]);
                    Assert.Equal("Head", mapped["Head"]);
                    Assert.Equal("LeftFoot", mapped["LeftFoot"]);
                    Assert.Equal("RightHand", mapped["RightHand"]);

                    var anim = root.AddComponent<Animator>();
                    anim.avatar = enabled;
                    Assert.Equal("Hips", anim.GetBoneTransform(HumanBodyBones.Hips)?.name);
                    Assert.Equal("Head", anim.GetBoneTransform(HumanBodyBones.Head)?.name);
                    Assert.True(anim.humanScale > 0.5f && anim.humanScale < 2f);

                    // Control: disabling autoGenerateAvatarMappingIfUnspecified on the exact same
                    // hierarchy leaves the imported avatar valid-but-non-human with empty maps.
                    Assert.True(disabled.isValid);
                    Assert.False(disabled.isHuman);
                    Assert.Empty(disabled.humanDescription.human);
                    Assert.Empty(disabled.humanDescription.skeleton);
                }
                finally
                {
                    Object.DestroyImmediate(enabled);
                    Object.DestroyImmediate(disabled);
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }

        [Fact]
        public void PrefixedAndBipedRigsAutoMapWithoutMutatingPrefabTransforms()
        {
            var prefixed = BuildStandardHumanHierarchy("rig:");
            var biped = BuildBipedHierarchy();
            try
            {
                var hipsBefore = prefixed.transform.Find("rig:Hips").localPosition;
                var prefixedAvatar = DeserializeModelHumanoidAvatar(prefixed, autoGenerate: true);
                var bipedAvatar = DeserializeModelHumanoidAvatar(biped, autoGenerate: true);
                try
                {
                    Assert.True(prefixedAvatar.isValid);
                    Assert.True(prefixedAvatar.isHuman);
                    var pMap = prefixedAvatar.humanDescription.human.ToDictionary(b => b.humanName, b => b.boneName);
                    Assert.Equal("rig:Hips", pMap["Hips"]);
                    Assert.Equal("rig:Head", pMap["Head"]);
                    Near.Equal(hipsBefore, prefixed.transform.Find("rig:Hips").localPosition, 1e-6f);

                    Assert.True(bipedAvatar.isValid);
                    Assert.True(bipedAvatar.isHuman);
                    var bMap = bipedAvatar.humanDescription.human.ToDictionary(b => b.humanName, b => b.boneName);
                    Assert.Equal("Bip01 Pelvis", bMap["Hips"]);
                    Assert.Equal("Bip01 Head", bMap["Head"]);
                    Assert.Equal("Bip01 L Foot", bMap["LeftFoot"]);
                    Assert.Equal("Bip01 R Hand", bMap["RightHand"]);
                }
                finally
                {
                    Object.DestroyImmediate(prefixedAvatar);
                    Object.DestroyImmediate(bipedAvatar);
                }
            }
            finally
            {
                Object.DestroyImmediate(prefixed);
                Object.DestroyImmediate(biped);
            }
        }

        [Fact]
        public void DegenerateAndIncompleteHierarchiesFailGracefullyWithoutThrowing()
        {
            var incomplete = new GameObject("Incomplete");
            Bone("Hips", incomplete.transform, Vector3.zero);
            Bone("Spine", incomplete.transform.GetChild(0), Vector3.zero); // coincident zero-length bone

            var avatar = DeserializeModelHumanoidAvatar(incomplete, autoGenerate: true);
            try
            {
                Assert.True(avatar.isValid);
                Assert.False(avatar.isHuman);
            }
            finally
            {
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(incomplete);
            }
        }
    }
}
