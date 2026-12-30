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
                Assert.Empty(avatar.humanDescription.human);
                Assert.Empty(avatar.humanDescription.skeleton);
            }
            finally
            {
                Object.DestroyImmediate(avatar);
                Object.DestroyImmediate(incomplete);
            }
        }

        [Fact]
        public void ExplicitHumanMappingAndLimitsArePreservedWhenSkeletonIsEmpty()
        {
            var root = BuildStandardHumanHierarchy();
            try
            {
                var resolver = new TestResolver();
                resolver.Add(100, root);
                string[] required =
                {
                    "Hips", "Spine", "Head",
                    "LeftUpperLeg", "LeftLowerLeg", "LeftFoot",
                    "RightUpperLeg", "RightLowerLeg", "RightFoot",
                    "LeftUpperArm", "LeftLowerArm", "LeftHand",
                    "RightUpperArm", "RightLowerArm", "RightHand",
                };
                var sb = new System.Text.StringBuilder();
                sb.AppendLine("--- !u!90 &9000000");
                sb.AppendLine("Avatar:");
                sb.AppendLine("  m_Name: CustomLimitAvatar");
                sb.AppendLine("  m_UnboundRoot: {fileID: 100}");
                sb.AppendLine("  m_UnboundAutoGenerateAvatarMapping: 1");
                sb.AppendLine("  m_UnboundHumanDescription:");
                sb.AppendLine("    human:");
                foreach (var b in required)
                {
                    sb.AppendLine($"    - boneName: {b}");
                    sb.AppendLine($"      humanName: {b}");
                    sb.AppendLine("      limit:");
                    if (b == "Spine")
                    {
                        sb.AppendLine("        min: {x: -12, y: -15, z: -18}");
                        sb.AppendLine("        max: {x: 12, y: 15, z: 18}");
                        sb.AppendLine("        modified: 1");
                    }
                    else
                    {
                        sb.AppendLine("        modified: 0");
                    }
                }
                sb.AppendLine("    skeleton: []");

                var avatar = Avatar.Create();
                avatar.name = "CustomLimitAvatar";
                avatar.ReadSerialized(UnityYaml.Parse(sb.ToString()).Single().Body, resolver);
                try
                {
                    Assert.True(avatar.isValid);
                    Assert.True(avatar.isHuman);
                    var desc = avatar.humanDescription;
                    // Exact explicit 15-bone human mapping and custom Spine limit must survive.
                    Assert.Equal(15, desc.human.Length);
                    var spine = desc.human.Single(h => h.humanName == "Spine");
                    Assert.False(spine.limit.useDefaultValues);
                    Near.Equal(new Vector3(-12f, -15f, -18f), spine.limit.min, 1e-4f);
                    // Unspecified skeleton was generated.
                    Assert.True(desc.skeleton.Length >= 15);
                }
                finally
                {
                    Object.DestroyImmediate(avatar);
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }

        [Fact]
        public void DummyUnskinnedRequiredBoneSucceedsOnRetryPass()
        {
            var root = BuildStandardHumanHierarchy();
            var mesh = new Mesh { name = "PartialSkin" };
            try
            {
                // Skin every required bone EXCEPT intermediate required bone LeftLowerArm (whose
                // child LeftHand IS skinned) so DiscoverModelBones marks LeftLowerArm as dummy
                // (false). Pass 1 maps < 15 required bones and triggers the m_TreatDummyAsReal
                // retry pass (which clears mapping and match cache and maps LeftLowerArm).
                var skinnedNames = new[]
                {
                    "Hips", "Spine", "Chest", "UpperChest", "Neck", "Head",
                    "LeftUpperLeg", "LeftLowerLeg", "LeftFoot",
                    "RightUpperLeg", "RightLowerLeg", "RightFoot",
                    "LeftShoulder", "LeftUpperArm", "LeftHand",
                    "RightShoulder", "RightUpperArm", "RightLowerArm", "RightHand",
                };
                var allTransforms = root.GetComponentsInChildren<Transform>();
                var byName = allTransforms.ToDictionary(t => t.name, t => t);
                var bones = skinnedNames.Select(n => byName[n]).ToArray();
                var verts = new Vector3[bones.Length * 3];
                var weights = new BoneWeight[verts.Length];
                var tris = new int[verts.Length];
                var bindposes = new Matrix4x4[bones.Length];
                for (int i = 0; i < bones.Length; i++)
                {
                    var p = bones[i].position;
                    verts[i * 3 + 0] = p;
                    verts[i * 3 + 1] = p + new Vector3(0.01f, 0f, 0f);
                    verts[i * 3 + 2] = p + new Vector3(0f, 0.01f, 0f);
                    weights[i * 3 + 0] = weights[i * 3 + 1] = weights[i * 3 + 2] = new BoneWeight { boneIndex0 = i, weight0 = 1f };
                    tris[i * 3 + 0] = i * 3 + 0;
                    tris[i * 3 + 1] = i * 3 + 1;
                    tris[i * 3 + 2] = i * 3 + 2;
                    bindposes[i] = bones[i].worldToLocalMatrix * root.transform.localToWorldMatrix;
                }
                mesh.vertices = verts;
                mesh.triangles = tris;
                mesh.boneWeights = weights;
                mesh.bindposes = bindposes;

                var body = new GameObject("Body");
                body.transform.SetParent(root.transform, false);
                var smr = body.AddComponent<SkinnedMeshRenderer>();
                smr.sharedMesh = mesh;
                smr.bones = bones;
                smr.rootBone = byName["Hips"];

                var avatar = DeserializeModelHumanoidAvatar(root, autoGenerate: true);
                try
                {
                    Assert.True(avatar.isValid);
                    Assert.True(avatar.isHuman);
                    var mapped = avatar.humanDescription.human.ToDictionary(h => h.humanName, h => h.boneName);
                    Assert.Equal("LeftLowerArm", mapped["LeftLowerArm"]);
                    Assert.Equal("Hips", mapped["Hips"]);
                }
                finally
                {
                    Object.DestroyImmediate(avatar);
                }
            }
            finally
            {
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(root);
            }
        }

        [Fact]
        public void APoseRigEnforcesTPoseRotationsAndRetargetsAnimation()
        {
            var root = BuildStandardHumanHierarchy();
            try
            {
                // Angle both arms 45 degrees downward into an A-pose.
                var all = root.GetComponentsInChildren<Transform>().ToDictionary(t => t.name, t => t);
                all["LeftUpperArm"].localRotation = Quaternion.Euler(0f, 0f, 45f);
                all["RightUpperArm"].localRotation = Quaternion.Euler(0f, 0f, -45f);
                var origLeftRot = all["LeftUpperArm"].localRotation;
                var origRightRot = all["RightUpperArm"].localRotation;

                var avatar = DeserializeModelHumanoidAvatar(root, autoGenerate: true);
                try
                {
                    Assert.True(avatar.isValid);
                    Assert.True(avatar.isHuman);
                    var skelByName = avatar.humanDescription.skeleton.ToDictionary(s => s.name, s => s);
                    // Control: EnforceTPose must rotate the A-pose upper arms back toward T-pose
                    // (significantly different from the 45-degree A-pose rest rotation).
                    Assert.True(Quaternion.Angle(origLeftRot, skelByName["LeftUpperArm"].rotation) > 25f);
                    Assert.True(Quaternion.Angle(origRightRot, skelByName["RightUpperArm"].rotation) > 25f);
                    Assert.True(Quaternion.Angle(Quaternion.identity, skelByName["LeftUpperArm"].rotation) < 15f);
                    Assert.True(Quaternion.Angle(Quaternion.identity, skelByName["RightUpperArm"].rotation) < 15f);
                    // Virtual tree must leave the source hierarchy untouched.
                    Near.Equal(origLeftRot, all["LeftUpperArm"].localRotation, 1e-6f);
                }
                finally
                {
                    Object.DestroyImmediate(avatar);
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }

        [Fact]
        public void CopyFromOtherClipUsesInlineClipAvatarScaleInsteadOfMismatchedSourceAvatar()
        {
            // Target character rig at 6x scale vs animation clip model at 1x scale (CopyFromOther).
            var targetRoot = BuildStandardHumanHierarchy();
            targetRoot.name = "TargetRig";
            var clipRoot = BuildStandardHumanHierarchy();
            clipRoot.name = "ClipRig";
            try
            {
                foreach (var t in targetRoot.GetComponentsInChildren<Transform>())
                    if (t != targetRoot.transform) t.localPosition *= 6f;

                var targetAvatar = DeserializeModelHumanoidAvatar(targetRoot, autoGenerate: true);
                var required = new[]
                {
                    "Hips", "Spine", "Head",
                    "LeftUpperLeg", "LeftLowerLeg", "LeftFoot",
                    "RightUpperLeg", "RightLowerLeg", "RightFoot",
                    "LeftUpperArm", "LeftLowerArm", "LeftHand",
                    "RightUpperArm", "RightLowerArm", "RightHand",
                };
                try
                {
                    Assert.True(targetAvatar.isHuman);
                    float targetHipsY = targetRoot.transform.Find("Hips").localPosition.y;
                    float clipHipsY = clipRoot.transform.Find("Hips").localPosition.y;
                    Assert.True(Mathf.Abs(targetHipsY / clipHipsY - 6f) < 1e-4f);

                    string BuildClipYaml(bool withInlineClipAvatar, bool invalidInlineAvatar)
                    {
                        var sb = new System.Text.StringBuilder();
                        sb.AppendLine("--- !u!74 &7400000");
                        sb.AppendLine("AnimationClip:");
                        sb.AppendLine("  m_Name: Idle");
                        sb.AppendLine("  m_Legacy: 0");
                        sb.AppendLine("  m_SampleRate: 30");
                        sb.AppendLine("  m_PositionCurves:");
                        sb.AppendLine("  - curve:");
                        sb.AppendLine("      serializedVersion: 2");
                        sb.AppendLine("      m_Curve:");
                        sb.AppendLine("      - serializedVersion: 3");
                        sb.AppendLine("        time: 0");
                        sb.AppendLine($"        value: {{x: 0, y: {clipHipsY.ToString(System.Globalization.CultureInfo.InvariantCulture)}, z: 0}}");
                        sb.AppendLine("        inSlope: {x: 0, y: 0, z: 0}");
                        sb.AppendLine("        outSlope: {x: 0, y: 0, z: 0}");
                        sb.AppendLine("      - serializedVersion: 3");
                        sb.AppendLine("        time: 0.5");
                        sb.AppendLine($"        value: {{x: 0, y: {clipHipsY.ToString(System.Globalization.CultureInfo.InvariantCulture)}, z: 0}}");
                        sb.AppendLine("        inSlope: {x: 0, y: 0, z: 0}");
                        sb.AppendLine("        outSlope: {x: 0, y: 0, z: 0}");
                        sb.AppendLine("    path: Hips");
                        sb.AppendLine("  m_UnboundHumanAvatar: {fileID: 9000000}");
                        if (withInlineClipAvatar)
                        {
                            sb.AppendLine("  m_UnboundClipAvatar:");
                            sb.AppendLine("    m_Name: ClipRigAvatar");
                            sb.AppendLine("    m_UnboundRoot: {fileID: 200}");
                            sb.AppendLine("    m_UnboundAutoGenerateAvatarMapping: 0");
                            sb.AppendLine("    m_UnboundHumanDescription:");
                            sb.AppendLine("      human:");
                            if (invalidInlineAvatar)
                            {
                                sb.AppendLine("      - boneName: MissingBone");
                                sb.AppendLine("        humanName: Hips");
                            }
                            else
                            {
                                foreach (var b in required)
                                {
                                    sb.AppendLine($"      - boneName: {b}");
                                    sb.AppendLine($"        humanName: {b}");
                                }
                            }
                            sb.AppendLine("      skeleton: []");
                        }
                        return sb.ToString();
                    }

                    var resolver = new TestResolver();
                    resolver.Add(9000000, targetAvatar);
                    resolver.Add(200, clipRoot);

                    var clipWithInline = new AnimationClip();
                    var clipWithoutInline = new AnimationClip();
                    var clipInvalidInline = new AnimationClip();
                    try
                    {
                        // 1) With inline clip avatar: RootT.y is normalized against ClipRig's 1x HumanScale (~1.0),
                        // NOT collapsed by TargetRig's 6x HumanScale (~0.21), and no phantom Avatar is registered.
                        clipWithInline.ReadSerialized(UnityYaml.Parse(BuildClipYaml(true, false)).Single().Body, resolver);
                        Assert.DoesNotContain(Resources.FindObjectsOfTypeAll<Avatar>(), a => a.name == "ClipRigAvatar");
                        var values = new float[Unbound.Runtime.Humanoid.HumanClipImport.CurveCount];
                        clipWithInline.SampleHuman(0f, values);
                        float inlineRootY = values[Unbound.Runtime.Humanoid.HumanClipImport.RootFirst + 1];
                        Assert.True(Mathf.Abs(inlineRootY - 1f) < 0.05f,
                            $"Expected normalized RootT.y near 1.0 using clip avatar, got {inlineRootY}");

                        // 2) Control without inline clip avatar: falls back to 6x TargetRig source avatar,
                        // collapsing RootT.y to ~0.21 (proving inline clip avatar changes the result).
                        clipWithoutInline.ReadSerialized(UnityYaml.Parse(BuildClipYaml(false, false)).Single().Body, resolver);
                        var valuesNoInline = new float[Unbound.Runtime.Humanoid.HumanClipImport.CurveCount];
                        clipWithoutInline.SampleHuman(0f, valuesNoInline);
                        float fallbackRootY = valuesNoInline[Unbound.Runtime.Humanoid.HumanClipImport.RootFirst + 1];
                        Assert.True(fallbackRootY < 0.35f && inlineRootY / fallbackRootY > 3.5f,
                            $"Expected collapsed RootT.y on 6x source avatar ({fallbackRootY}) vs 1x clip avatar ({inlineRootY})");

                        // 3) Invalid inline clip avatar falls back cleanly to source avatar without breaking conversion.
                        clipInvalidInline.ReadSerialized(UnityYaml.Parse(BuildClipYaml(true, true)).Single().Body, resolver);
                        var valuesInvalid = new float[Unbound.Runtime.Humanoid.HumanClipImport.CurveCount];
                        clipInvalidInline.SampleHuman(0f, valuesInvalid);
                        Near.Equal(fallbackRootY, valuesInvalid[Unbound.Runtime.Humanoid.HumanClipImport.RootFirst + 1], 1e-4f);
                        Assert.DoesNotContain(Resources.FindObjectsOfTypeAll<Avatar>(), a => a.name == "ClipRigAvatar");
                    }
                    finally
                    {
                        Object.DestroyImmediate(clipWithInline);
                        Object.DestroyImmediate(clipWithoutInline);
                        Object.DestroyImmediate(clipInvalidInline);
                    }
                }
                finally
                {
                    Object.DestroyImmediate(targetAvatar);
                }
            }
            finally
            {
                Object.DestroyImmediate(targetRoot);
                Object.DestroyImmediate(clipRoot);
            }
        }

        [Fact]
        public void CopyFromOtherClipWithMissingMappedFingersUsesInlineClipAvatarScale()
        {
            // Measured on Unity 6000.0.71f1: when a CopyFromOther clip model's hierarchy omits
            // mapped finger bones that exist in the copied HumanDescription, the clip's inline
            // avatar still builds at the clip model's 1x scale instead of falling back to the
            // 6x source avatar (which would collapse RootT.y by 6x). Missing mapped body bones
            // (including optional ones such as Jaw) still invalidate the inline avatar.
            var targetRoot = BuildStandardHumanHierarchy();
            targetRoot.name = "TargetRig";
            var clipRoot = BuildStandardHumanHierarchy();
            clipRoot.name = "ClipRig";
            try
            {
                foreach (var t in targetRoot.GetComponentsInChildren<Transform>())
                    if (t != targetRoot.transform) t.localPosition *= 6f;

                var leftHand = clipRoot.transform.Find("Hips/Spine/LeftUpperArm/LeftLowerArm/LeftHand");
                var leftIndex = new GameObject("LeftIndex1");
                leftIndex.transform.SetParent(leftHand, false);
                leftIndex.transform.localPosition = new Vector3(-0.05f, 0f, 0f);

                var targetAvatar = DeserializeModelHumanoidAvatar(targetRoot, autoGenerate: true);
                var required = new[]
                {
                    "Hips", "Spine", "Head",
                    "LeftUpperLeg", "LeftLowerLeg", "LeftFoot",
                    "RightUpperLeg", "RightLowerLeg", "RightFoot",
                    "LeftUpperArm", "LeftLowerArm", "LeftHand",
                    "RightUpperArm", "RightLowerArm", "RightHand",
                };
                try
                {
                    float clipHipsY = clipRoot.transform.Find("Hips").localPosition.y;

                    string BuildClipYaml((string Human, string Bone)[] extraMappings)
                    {
                        var sb = new System.Text.StringBuilder();
                        sb.AppendLine("--- !u!74 &7400000");
                        sb.AppendLine("AnimationClip:");
                        sb.AppendLine("  m_Name: React");
                        sb.AppendLine("  m_Legacy: 0");
                        sb.AppendLine("  m_SampleRate: 30");
                        sb.AppendLine("  m_PositionCurves:");
                        sb.AppendLine("  - curve:");
                        sb.AppendLine("      serializedVersion: 2");
                        sb.AppendLine("      m_Curve:");
                        sb.AppendLine("      - serializedVersion: 3");
                        sb.AppendLine("        time: 0");
                        sb.AppendLine($"        value: {{x: 0, y: {clipHipsY.ToString(System.Globalization.CultureInfo.InvariantCulture)}, z: 0}}");
                        sb.AppendLine("        inSlope: {x: 0, y: 0, z: 0}");
                        sb.AppendLine("        outSlope: {x: 0, y: 0, z: 0}");
                        sb.AppendLine("      - serializedVersion: 3");
                        sb.AppendLine("        time: 0.5");
                        sb.AppendLine($"        value: {{x: 0, y: {clipHipsY.ToString(System.Globalization.CultureInfo.InvariantCulture)}, z: 0}}");
                        sb.AppendLine("        inSlope: {x: 0, y: 0, z: 0}");
                        sb.AppendLine("        outSlope: {x: 0, y: 0, z: 0}");
                        sb.AppendLine("    path: Hips");
                        sb.AppendLine("  m_UnboundHumanAvatar: {fileID: 9000000}");
                        sb.AppendLine("  m_UnboundClipAvatar:");
                        sb.AppendLine("    m_Name: ClipRigAvatar");
                        sb.AppendLine("    m_UnboundRoot: {fileID: 200}");
                        sb.AppendLine("    m_UnboundAutoGenerateAvatarMapping: 0");
                        sb.AppendLine("    m_UnboundHumanDescription:");
                        sb.AppendLine("      human:");
                        foreach (var b in required)
                        {
                            sb.AppendLine($"      - boneName: {b}");
                            sb.AppendLine($"        humanName: {b}");
                        }
                        foreach (var (humanName, boneName) in extraMappings)
                        {
                            sb.AppendLine($"      - boneName: {boneName}");
                            sb.AppendLine($"        humanName: {humanName}");
                        }
                        sb.AppendLine("      skeleton: []");
                        return sb.ToString();
                    }

                    var resolver = new TestResolver();
                    resolver.Add(9000000, targetAvatar);
                    resolver.Add(200, clipRoot);

                    var baselineClip = new AnimationClip();
                    var missingFingersClip = new AnimationClip();
                    var missingBodyBoneClip = new AnimationClip();
                    try
                    {
                        baselineClip.ReadSerialized(UnityYaml.Parse(BuildClipYaml(new[]
                        {
                            ("Left Index Proximal", "LeftIndex1"),
                        })).Single().Body, resolver);

                        missingFingersClip.ReadSerialized(UnityYaml.Parse(BuildClipYaml(new[]
                        {
                            ("Left Index Proximal", "LeftIndex1"),
                            ("Left Thumb Proximal", "MissingLeftThumb1"),
                            ("Left Thumb Intermediate", "MissingLeftThumb2"),
                            ("Left Thumb Distal", "MissingLeftThumb3"),
                            ("Right Thumb Proximal", "MissingRightThumb1"),
                            ("Right Thumb Intermediate", "MissingRightThumb2"),
                            ("Right Thumb Distal", "MissingRightThumb3"),
                        })).Single().Body, resolver);

                        missingBodyBoneClip.ReadSerialized(UnityYaml.Parse(BuildClipYaml(new[]
                        {
                            ("Jaw", "MissingJaw"),
                        })).Single().Body, resolver);

                        var baseVals = new float[Unbound.Runtime.Humanoid.HumanClipImport.CurveCount];
                        var missingFingerVals = new float[Unbound.Runtime.Humanoid.HumanClipImport.CurveCount];
                        var missingBodyVals = new float[Unbound.Runtime.Humanoid.HumanClipImport.CurveCount];
                        baselineClip.SampleHuman(0f, baseVals);
                        missingFingersClip.SampleHuman(0f, missingFingerVals);
                        missingBodyBoneClip.SampleHuman(0f, missingBodyVals);

                        float baseRootY = baseVals[Unbound.Runtime.Humanoid.HumanClipImport.RootFirst + 1];
                        float fingerRootY = missingFingerVals[Unbound.Runtime.Humanoid.HumanClipImport.RootFirst + 1];
                        float bodyRootY = missingBodyVals[Unbound.Runtime.Humanoid.HumanClipImport.RootFirst + 1];

                        Assert.True(Mathf.Abs(baseRootY - 1f) < 0.05f, $"Expected baseline RootT.y ~1.0, got {baseRootY}");
                        Near.Equal(baseRootY, fingerRootY, 1e-4f);
                        // Control: missing optional body bone (Jaw) invalidates inline clip avatar and falls back to 6x source avatar.
                        Assert.True(bodyRootY < 0.35f && fingerRootY / bodyRootY > 3.5f,
                            $"Expected missing body bone to fall back to 6x source avatar ({bodyRootY}) vs missing fingers ({fingerRootY})");
                    }
                    finally
                    {
                        Object.DestroyImmediate(baselineClip);
                        Object.DestroyImmediate(missingFingersClip);
                        Object.DestroyImmediate(missingBodyBoneClip);
                    }
                }
                finally
                {
                    Object.DestroyImmediate(targetAvatar);
                }
            }
            finally
            {
                Object.DestroyImmediate(targetRoot);
                Object.DestroyImmediate(clipRoot);
            }
        }

        [Fact]
        public void BuildHumanAvatarIgnoresMissingMappedFingerBonesButRejectsMissingBodyBones()
        {
            // Measured on Unity 6000.0.71f1: AvatarBuilder.BuildHumanAvatar ignores missing mapped
            // finger bones and unknown human bone names, while rejecting missing or ambiguous body
            // bones (including optional body bones like Jaw, LeftEye, Neck, LeftToes).
            var root = BuildStandardHumanHierarchy();
            try
            {
                var leftHand = root.transform.Find("Hips/Spine/LeftUpperArm/LeftLowerArm/LeftHand");
                var leftIndex = new GameObject("LeftIndex1");
                leftIndex.transform.SetParent(leftHand, false);
                leftIndex.transform.localPosition = new Vector3(-0.05f, 0f, 0f);

                var required = new[]
                {
                    "Hips", "Spine", "Head",
                    "LeftUpperLeg", "LeftLowerLeg", "LeftFoot",
                    "RightUpperLeg", "RightLowerLeg", "RightFoot",
                    "LeftUpperArm", "LeftLowerArm", "LeftHand",
                    "RightUpperArm", "RightLowerArm", "RightHand",
                };

                HumanDescription MakeDesc(params (string Human, string Bone)[] extra)
                {
                    var list = new System.Collections.Generic.List<HumanBone>();
                    foreach (var b in required)
                        list.Add(new HumanBone { humanName = b, boneName = b, limit = new HumanLimit { useDefaultValues = true } });
                    foreach (var (h, b) in extra)
                        list.Add(new HumanBone { humanName = h, boneName = b, limit = new HumanLimit { useDefaultValues = true } });
                    return new HumanDescription
                    {
                        human = list.ToArray(),
                        skeleton = System.Array.Empty<SkeletonBone>(),
                        upperArmTwist = 0.5f, lowerArmTwist = 0.5f, upperLegTwist = 0.5f, lowerLegTwist = 0.5f,
                        armStretch = 0.05f, legStretch = 0.05f, feetSpacing = 0f,
                    };
                }

                // 1) Missing mapped finger bones + unknown humanName succeed with no errors.
                var avMissingFingers = AvatarBuilder.BuildHumanAvatar(root, MakeDesc(
                    ("Left Index Proximal", "LeftIndex1"),
                    ("Left Thumb Proximal", "MissingLeftThumb1"),
                    ("Right Little Distal", "MissingRightLittle3"),
                    ("NotARealHumanBone", "MissingBogus")));
                try
                {
                    Assert.True(avMissingFingers.isValid);
                    Assert.True(avMissingFingers.isHuman);
                }
                finally { Object.DestroyImmediate(avMissingFingers); }

                // 2) Duplicate finger transform name under same parent still succeeds without double-counting.
                var dupFinger = new GameObject("LeftIndex1");
                dupFinger.transform.SetParent(leftHand, false);
                var avDupFinger = AvatarBuilder.BuildHumanAvatar(root, MakeDesc(("Left Index Proximal", "LeftIndex1")));
                try
                {
                    Assert.True(avDupFinger.isValid);
                    Assert.True(avDupFinger.isHuman);
                }
                finally
                {
                    Object.DestroyImmediate(avDupFinger);
                    Object.DestroyImmediate(dupFinger);
                }

                // 3) Controls: missing optional body bones (Jaw, LeftEye, Neck, LeftToes) are rejected.
                foreach (var bodyBone in new[] { "Jaw", "LeftEye", "Neck", "LeftToes" })
                {
                    var avMissingBody = AvatarBuilder.BuildHumanAvatar(root, MakeDesc((bodyBone, "Missing_" + bodyBone)));
                    try
                    {
                        Assert.False(avMissingBody.isValid, $"Missing body bone '{bodyBone}' must fail AvatarBuilder");
                        Assert.False(avMissingBody.isHuman);
                    }
                    finally { Object.DestroyImmediate(avMissingBody); }
                }

                // 4) Control: ambiguous body bone (duplicate Head) is rejected.
                var dupHead = new GameObject("Head");
                dupHead.transform.SetParent(root.transform, false);
                var avDupHead = AvatarBuilder.BuildHumanAvatar(root, MakeDesc());
                try
                {
                    Assert.False(avDupHead.isValid, "Ambiguous body bone 'Head' must fail AvatarBuilder");
                    Assert.False(avDupHead.isHuman);
                }
                finally
                {
                    Object.DestroyImmediate(avDupHead);
                    Object.DestroyImmediate(dupHead);
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }
    }
}
