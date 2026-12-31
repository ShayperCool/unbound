using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class SkinnedMeshTests
    {
        [Fact]
        public void VerticesFollowTheirBones()
        {
            var root = new GameObject("root");
            var boneA = new GameObject("a").transform;
            var boneB = new GameObject("b").transform;
            boneA.SetParent(root.transform, false);
            boneB.SetParent(root.transform, false);
            boneB.localPosition = new Vector3(0f, 1f, 0f);

            var mesh = new Mesh
            {
                vertices = new[] { new Vector3(0f, 0f, 0f), new Vector3(0f, 1f, 0f), new Vector3(0f, 0.5f, 0f) },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[]
                {
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 1, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 0, weight0 = 0.5f, boneIndex1 = 1, weight1 = 0.5f },
                },
                // Mesh space to each bone's space at bind time.
                bindposes = new[] { boneA.worldToLocalMatrix, boneB.worldToLocalMatrix },
            };
            var renderer = root.AddComponent<SkinnedMeshRenderer>();
            renderer.sharedMesh = mesh;
            renderer.bones = new[] { boneA, boneB };

            // Bone b moves 2 to the right: its vertex follows, the shared one half as much.
            boneB.localPosition += new Vector3(2f, 0f, 0f);
            Time.s_FrameCount++;
            var baked = new Mesh();
            renderer.BakeMesh(baked);
            var v = baked.vertices;
            Assert.Equal(new Vector3(0f, 0f, 0f), v[0]);
            Assert.Equal(new Vector3(2f, 1f, 0f), v[1]);
            Assert.Equal(new Vector3(1f, 0.5f, 0f), v[2]);

            // One bone per vertex: the shared vertex takes its heaviest (first) bone only.
            renderer.quality = SkinQuality.Bone1;
            Time.s_FrameCount++;
            renderer.BakeMesh(baked);
            Assert.Equal(new Vector3(0f, 0.5f, 0f), baked.vertices[2]);
            Object.DestroyImmediate(root);
        }

        /// <summary>The mesh a skinned renderer draws keeps its arrays from frame to frame (a
        /// frame's skinning allocates none) and takes each frame's pose, normals and tangents
        /// included; the shared mesh keeps its own.</summary>
        [Fact]
        public void TheDrawnMeshFollowsEachFramesPoseInTheSameArrays()
        {
            var root = new GameObject("root");
            var bone = new GameObject("bone").transform;
            bone.SetParent(root.transform, false);
            var mesh = new Mesh
            {
                vertices = new[] { new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f) },
                normals = new[] { Vector3.forward, Vector3.forward, Vector3.forward },
                tangents = new[] { new Vector4(1f, 0f, 0f, 1f), new Vector4(1f, 0f, 0f, 1f), new Vector4(1f, 0f, 0f, -1f) },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[]
                {
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                },
                bindposes = new[] { bone.worldToLocalMatrix },
            };
            var renderer = root.AddComponent<SkinnedMeshRenderer>();
            renderer.sharedMesh = mesh;
            renderer.bones = new[] { bone };
            try
            {
                Time.s_FrameCount++;
                var drawn = renderer.DrawGeometry(out _);
                drawn.EnsureNativeSkinReadback();
                var (positions, normals, tangents) = (drawn.m_Vertices, drawn.m_Normals, drawn.m_Tangents);
                Assert.Equal(new Vector3(1f, 0f, 0f), positions[1]);

                // A quarter turn about z and a move: positions, normals and tangents follow.
                bone.localPosition = new Vector3(0f, 0f, 2f);
                bone.localRotation = Quaternion.Euler(0f, 0f, 90f);
                Time.s_FrameCount++;
                Assert.Same(drawn, renderer.DrawGeometry(out _));
                drawn.EnsureNativeSkinReadback();
                Assert.Same(positions, drawn.m_Vertices);
                Assert.Same(normals, drawn.m_Normals);
                Assert.Same(tangents, drawn.m_Tangents);
                Assert.True((drawn.m_Vertices[1] - new Vector3(0f, 1f, 2f)).sqrMagnitude < 1e-10f);
                Assert.True((drawn.m_Tangents[2] - new Vector4(0f, 1f, 0f, -1f)).sqrMagnitude < 1e-10f);
                Assert.Equal(Vector3.forward, drawn.m_Normals[0]);
                Assert.True((drawn.bounds.center - new Vector3(-0.5f, 0.5f, 2f)).sqrMagnitude < 1e-10f);
                // The shared mesh is untouched.
                Assert.Equal(new Vector3(1f, 0f, 0f), mesh.vertices[1]);
                Assert.Equal(new Vector4(1f, 0f, 0f, -1f), mesh.tangents[2]);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(mesh);
            }
        }

        /// <summary>A renderer skins once a skinning pass (before a frame's UpdateAllSkinnedMeshes
        /// the last frame's goes on, so a bone moved since is drawn from the next pass); its previous
        /// buffer is the current one unless a camera drew its motion vectors in the last pass, then
        /// the last pass's skin (tests/projects/renderapi prevskin.*).</summary>
        [Fact]
        public void SkinBuffersAlternateOnlyAfterMotionVectorsWereDrawn()
        {
            var root = new GameObject("root");
            var bone = new GameObject("bone").transform;
            bone.SetParent(root.transform, false);
            var mesh = new Mesh
            {
                vertices = new[] { new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f) },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[] { new BoneWeight { weight0 = 1f }, new BoneWeight { weight0 = 1f }, new BoneWeight { weight0 = 1f } },
                bindposes = new[] { Matrix4x4.identity },
            };
            var renderer = root.AddComponent<SkinnedMeshRenderer>();
            renderer.sharedMesh = mesh;
            renderer.bones = new[] { bone };
            renderer.updateWhenOffscreen = true;
            try
            {
                Assert.Null(renderer.GetVertexBuffer());
                Assert.Null(renderer.GetPreviousVertexBuffer());
                NextSkinningFrame();
                float Current() => renderer.m_Skinned.vertices[0].x;
                using (var current = renderer.GetVertexBuffer())
                using (var previous = renderer.GetPreviousVertexBuffer())
                {
                    Assert.Equal(current.Handle, previous.Handle);
                    Assert.Equal(0f, Current());
                }
                // Moved within the pass: its skin waits for the next one.
                bone.localPosition = new Vector3(1f, 0f, 0f);
                renderer.DrawGeometry(out _);
                using (renderer.GetVertexBuffer()) Assert.Equal(0f, Current());
                // No motion vectors drawn: the previous buffer is the current one.
                NextSkinningFrame();
                using (var current = renderer.GetVertexBuffer())
                using (var previous = renderer.GetPreviousVertexBuffer())
                {
                    Assert.Equal(1f, Current());
                    Assert.Equal(current.Handle, previous.Handle);
                }
                // Motion vectors drawn in this pass: the next pass keeps this skin as the previous.
                renderer.m_MotionEpoch = SkinnedMeshRenderer.SkinPass;
                bone.localPosition = new Vector3(2f, 0f, 0f);
                NextSkinningFrame();
                using (var current = renderer.GetVertexBuffer())
                using (var previous = renderer.GetPreviousVertexBuffer())
                {
                    Assert.Equal(2f, Current());
                    Assert.NotEqual(current.Handle, previous.Handle);
                    Assert.Equal(1f, renderer.m_SkinnedPrevious.vertices[0].x);
                }
                // Then the two buffers swap again: the last pass's skin is the previous one.
                renderer.m_MotionEpoch = SkinnedMeshRenderer.SkinPass;
                bone.localPosition = new Vector3(3f, 0f, 0f);
                NextSkinningFrame();
                using (var current = renderer.GetVertexBuffer())
                using (var previous = renderer.GetPreviousVertexBuffer())
                {
                    Assert.Equal(3f, Current());
                    Assert.Equal(2f, renderer.m_SkinnedPrevious.vertices[0].x);
                    Assert.NotEqual(current.Handle, previous.Handle);
                }
                // Skinning now (BakeMesh) between a read and the next pass leaves the pass's skin.
                var baked = new Mesh();
                renderer.m_MotionEpoch = SkinnedMeshRenderer.SkinPass;
                bone.localPosition = new Vector3(3.5f, 0f, 0f);
                renderer.BakeMesh(baked);
                Assert.Equal(3.5f, baked.vertices[0].x);
                Assert.Equal(3f, Current());
                Object.DestroyImmediate(baked);
                NextSkinningFrame();
                using (var current = renderer.GetVertexBuffer())
                using (var previous = renderer.GetPreviousVertexBuffer())
                {
                    Assert.Equal(3.5f, Current());
                    Assert.Equal(3f, renderer.m_SkinnedPrevious.vertices[0].x);
                    Assert.NotEqual(current.Handle, previous.Handle);
                }
                // Without skinnedMotionVectors the buffers do not alternate.
                renderer.skinnedMotionVectors = false;
                renderer.m_MotionEpoch = SkinnedMeshRenderer.SkinPass;
                bone.localPosition = new Vector3(4f, 0f, 0f);
                NextSkinningFrame();
                using (var current = renderer.GetVertexBuffer())
                using (var previous = renderer.GetPreviousVertexBuffer())
                {
                    Assert.Equal(4f, Current());
                    Assert.Equal(current.Handle, previous.Handle);
                }
                // A disabled renderer keeps its last skin.
                renderer.enabled = false;
                bone.localPosition = new Vector3(5f, 0f, 0f);
                NextSkinningFrame();
                using (renderer.GetVertexBuffer()) Assert.Equal(4f, Current());
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(mesh);
            }
        }

        /// <summary>The skin buffer holds the vertices in the root bone's space, not the
        /// renderer's, when the two differ (tests/projects/vfx <c>skinned/*/buffer</c>: a root
        /// bone turned and moved from the renderer); drawn and baked, the skin is where it was.
        /// The root bone an effect applies: its world transform, of this frame and of the frame
        /// before.</summary>
        [Fact]
        public void TheSkinBufferIsInTheRootBonesSpace()
        {
            var root = new GameObject("root");
            root.transform.SetPositionAndRotation(new Vector3(0.4f, 0.1f, 0f), Quaternion.Euler(0f, 0f, 15f));
            var lower = new GameObject("lower").transform;
            lower.SetParent(root.transform, false);
            lower.localPosition = new Vector3(0f, -1f, 0f);
            lower.localRotation = Quaternion.Euler(0f, 0f, -10f);
            var mesh = new Mesh
            {
                vertices = new[] { new Vector3(-0.3f, -1f, 0f), new Vector3(0.3f, -1f, 0f), new Vector3(-0.3f, -0.5f, 0f) },
                triangles = new[] { 0, 2, 1 },
                boneWeights = new[] { new BoneWeight { weight0 = 1f }, new BoneWeight { weight0 = 1f }, new BoneWeight { weight0 = 1f } },
                bindposes = new[] { lower.worldToLocalMatrix * root.transform.localToWorldMatrix },
            };
            var renderer = root.AddComponent<SkinnedMeshRenderer>();
            renderer.sharedMesh = mesh;
            renderer.bones = new[] { lower };
            renderer.rootBone = lower;
            renderer.updateWhenOffscreen = true;
            var baked = new Mesh();
            try
            {
                Assert.Null(renderer.GetVertexBuffer());
                NextSkinningFrame();
                using (renderer.GetVertexBuffer())
                {
                    // (-0.3, -1) of the renderer is (-0.3, 0) from the root bone, turned by 10 degrees.
                    var inRoot = renderer.m_Skinned.vertices[0];
                    var expected = Quaternion.Euler(0f, 0f, 10f) * new Vector3(-0.3f, 0f, 0f);
                    Assert.True((inRoot - expected).sqrMagnitude < 1e-10f, inRoot.ToString("F6"));
                }
                var drawn = renderer.DrawGeometry(out var model);
                var world = root.transform.TransformPoint(new Vector3(-0.3f, -1f, 0f));
                Assert.True((model.MultiplyPoint3x4(drawn.vertices[0]) - world).sqrMagnitude < 1e-10f);
                renderer.BakeMesh(baked);
                Assert.True((baked.vertices[0] - new Vector3(-0.3f, -1f, 0f)).sqrMagnitude < 1e-10f, baked.vertices[0].ToString("F6"));
                // The root bone as an effect applies it: its world transform (tests/projects/vfx
                // `skinned operations`), not the one relative to the renderer.
                var before = lower.localToWorldMatrix;
                Assert.Equal(before, renderer.EffectRootTransform(false));
                Assert.NotEqual(root.transform.worldToLocalMatrix * before, renderer.EffectRootTransform(false));
                // Asked for the first time: the frame before's is this frame's.
                Assert.Equal(before, renderer.EffectRootTransform(true));
                // The next frame, after the bone moved: the frame before's is the last one asked.
                lower.localPosition = new Vector3(0f, -2f, 0f);
                NextSkinningFrame();
                Assert.Equal(before, renderer.EffectRootTransform(true));
                Assert.Equal(lower.localToWorldMatrix, renderer.EffectRootTransform(false));
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(baked);
            }
        }

        /// <summary>What an effect samples of a renderer (tests/projects/vfx `skinned*`): its skin,
        /// whose first stream holds positions and normals and whose vertex count is the mesh's;
        /// once sampled the renderer's vertex buffer has gained the target effects read
        /// (Vertex and Structured, 1 to 17). No skin before the first pass; a destroyed renderer
        /// gives none.</summary>
        [Fact]
        public void AnEffectSamplesTheSkinAndTheRendererGainsTheTarget()
        {
            var (root, bone, mesh, renderer) = OneBoneSkin();
            try
            {
                Assert.Equal(GraphicsBuffer.Target.Vertex, renderer.vertexBufferTarget);
                Assert.Null(renderer.EffectSkin(false));
                Assert.Equal(GraphicsBuffer.Target.Vertex | GraphicsBuffer.Target.Structured, renderer.vertexBufferTarget);
                NextSkinningFrame();
                var skin = renderer.EffectSkin(false);
                Assert.NotNull(skin);
                Assert.Same(skin, renderer.EffectSkin(true));
                Assert.Equal(mesh.vertexCount, skin.vertexCount);
                Assert.Equal(0, skin.GetVertexAttributeStream(UnityEngine.Rendering.VertexAttribute.Position));
                Assert.Equal(GraphicsBuffer.Target.Vertex | GraphicsBuffer.Target.Structured, skin.vertexBufferTarget);
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(mesh);
            }
        }

        /// <summary>Under a non-uniform scale a skin's normals light the same once its buffer was
        /// asked for (tests/projects/renderapi <c>skinNormal.*</c>: before, after and the next
        /// frame draw alike): baked, they are the normals of before.</summary>
        [Fact]
        public void AskingForTheBufferKeepsTheNormalsUnderANonUniformScale()
        {
            var (root, bone, mesh, renderer) = OneBoneSkin();
            root.transform.localScale = new Vector3(2f, 3f, 4f);
            bone.localRotation = Quaternion.Euler(20f, 30f, 40f);
            mesh.normals = new[] { new Vector3(0f, 0f, -1f), new Vector3(0.6f, 0f, -0.8f), new Vector3(0f, 0.6f, -0.8f) };
            var before = new Mesh();
            var after = new Mesh();
            try
            {
                NextSkinningFrame();
                renderer.BakeMesh(before);
                using (renderer.GetVertexBuffer()) { }
                NextSkinningFrame();
                using (renderer.GetVertexBuffer()) { }
                renderer.BakeMesh(after);
                for (int i = 0; i < 3; i++)
                {
                    Assert.True((before.normals[i] - after.normals[i]).sqrMagnitude < 1e-10f, before.normals[i].ToString("F6") + " " + after.normals[i].ToString("F6"));
                    Assert.True((before.vertices[i] - after.vertices[i]).sqrMagnitude < 1e-10f, before.vertices[i].ToString("F6") + " " + after.vertices[i].ToString("F6"));
                }
            }
            finally
            {
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(before);
                Object.DestroyImmediate(after);
            }
        }

        /// <summary>The next frame, and its skinning pass (UpdateAllSkinnedMeshes), whatever pass
        /// other tests left last.</summary>
        internal static void NextSkinningFrame()
        {
            Time.s_FrameCount++;
            SkinnedMeshRenderer.SkinningPass();
        }

        static (GameObject root, Transform bone, Mesh mesh, SkinnedMeshRenderer renderer) OneBoneSkin()
        {
            var root = new GameObject("root");
            var bone = new GameObject("bone").transform;
            bone.SetParent(root.transform, false);
            var mesh = new Mesh
            {
                vertices = new[] { new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(0f, 1f, 0f) },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[] { new BoneWeight { weight0 = 1f }, new BoneWeight { weight0 = 1f }, new BoneWeight { weight0 = 1f } },
                bindposes = new[] { Matrix4x4.identity },
            };
            var renderer = root.AddComponent<SkinnedMeshRenderer>();
            renderer.sharedMesh = mesh;
            renderer.bones = new[] { bone };
            renderer.updateWhenOffscreen = true;
            return (root, bone, mesh, renderer);
        }

        /// <summary>The skinning pass skips a renderer whose buffer was asked for once its mesh is
        /// removed or destroyed, and the renderers after it still skin.</summary>
        [Fact]
        public void TheSkinningPassSkipsRenderersWithoutAMesh()
        {
            var a = OneBoneSkin();
            var b = OneBoneSkin();
            try
            {
                NextSkinningFrame();
                using (a.renderer.GetVertexBuffer()) { }
                using (b.renderer.GetVertexBuffer()) { }
                a.renderer.sharedMesh = null;
                b.bone.localPosition = new Vector3(1f, 0f, 0f);
                NextSkinningFrame();
                Assert.Equal(1f, b.renderer.m_Skinned.vertices[0].x);
                Assert.Null(a.renderer.GetVertexBuffer());
                // A destroyed mesh: not skinned again (its skin keeps the last pose).
                Object.DestroyImmediate(b.mesh);
                b.bone.localPosition = new Vector3(2f, 0f, 0f);
                NextSkinningFrame();
                Assert.Equal(1f, b.renderer.m_Skinned.vertices[0].x);
            }
            finally
            {
                Object.DestroyImmediate(a.root); Object.DestroyImmediate(a.mesh);
                Object.DestroyImmediate(b.root); Object.DestroyImmediate(b.mesh);
            }
        }

        /// <summary>A renderer draws one skin a skinning pass, its first draw's; with
        /// forceMatrixRecalculationPerRender each draw skins the bones as they are then (the
        /// Scripting API: set it "to manually render a skinned mesh multiple times within a
        /// single update").</summary>
        [Fact]
        public void ForcedRecalculationSkinsEachDraw()
        {
            var s = OneBoneSkin();
            try
            {
                NextSkinningFrame();
                Assert.Equal(0f, s.renderer.DrawGeometry(out _).vertices[0].x);
                s.bone.localPosition = new Vector3(1f, 0f, 0f);
                Assert.Equal(0f, s.renderer.DrawGeometry(out _).vertices[0].x);
                // A frame whose pass has not run yet (a camera rendered in Update) draws the last
                // pass's skin; the particle shape takes the pose as it is.
                Time.s_FrameCount++;
                Assert.Equal(0f, s.renderer.DrawGeometry(out _).vertices[0].x);
                var current = s.renderer.CurrentGeometry(out _);
                Assert.Equal(1f, current.vertices[0].x);
                Assert.Equal(0f, s.renderer.DrawGeometry(out _).vertices[0].x);
                // The current pose is skinned once a frame (an emission of many particles reads it
                // once), and again after BakeMesh skinned now, with the bones as they are then.
                int version = current.m_PositionsVersion;
                s.bone.localPosition = new Vector3(1.5f, 0f, 0f);
                Assert.Same(current, s.renderer.CurrentGeometry(out _));
                Assert.Equal(version, current.m_PositionsVersion);
                var baked = new Mesh();
                s.renderer.BakeMesh(baked);
                Object.DestroyImmediate(baked);
                s.bone.localPosition = new Vector3(1.75f, 0f, 0f);
                Assert.Equal(1.75f, s.renderer.CurrentGeometry(out _).vertices[0].x);
                s.bone.localPosition = new Vector3(1f, 0f, 0f);
                s.renderer.forceMatrixRecalculationPerRender = true;
                Assert.Equal(1f, s.renderer.DrawGeometry(out _).vertices[0].x);
                s.bone.localPosition = new Vector3(2f, 0f, 0f);
                Assert.Equal(2f, s.renderer.DrawGeometry(out _).vertices[0].x);
            }
            finally
            {
                Object.DestroyImmediate(s.root); Object.DestroyImmediate(s.mesh);
            }
        }

        /// <summary>The current pose (a particle system's emission shape) is a skin made now, in
        /// world space whether or not the buffer was asked for: asking for it moves only the
        /// pass's skin into the root bone's space. Under a scaled root bone its positions and
        /// normals are the same before and after the request.</summary>
        [Fact]
        public void TheCurrentPoseStaysInWorldSpaceAfterABufferRequest()
        {
            var s = OneBoneSkin();
            try
            {
                s.root.transform.position = new Vector3(10f, 0f, 0f);
                s.bone.localScale = new Vector3(100f, 2f, 3f);
                s.renderer.rootBone = s.bone;
                s.mesh.normals = new[] { new Vector3(0f, 0f, -1f), new Vector3(0.6f, 0f, -0.8f), new Vector3(0f, 0.6f, -0.8f) };
                NextSkinningFrame();
                var before = s.renderer.CurrentGeometry(out var world);
                var vertices = before.vertices;
                var normals = before.normals;
                Assert.Equal(Matrix4x4.identity, world);
                using (s.renderer.GetVertexBuffer()) { }
                NextSkinningFrame();
                using (s.renderer.GetVertexBuffer()) { }
                var after = s.renderer.CurrentGeometry(out var stillWorld);
                Assert.Equal(Matrix4x4.identity, stillWorld);
                for (int i = 0; i < 3; i++)
                {
                    Assert.Equal(vertices[i], after.vertices[i]);
                    Assert.Equal(normals[i], after.normals[i]);
                }
            }
            finally
            {
                Object.DestroyImmediate(s.root); Object.DestroyImmediate(s.mesh);
            }
        }

        /// <summary>World-space skinning flips winding from the effective root bone's world parity
        /// (rootBone when set, else the renderer's transform), matching Unity 6000.0.71f1: a
        /// negatively scaled rootBone flips winding even under a positively scaled renderer, two
        /// negations cancel to no flip, local-buffer skinning does not double-flip, and unmeasured
        /// families do not flip.</summary>
        [Fact]
        public void DrawFlipWindingFollowsEffectiveRootBoneParity()
        {
            var s = OneBoneSkin();
            try
            {
                s.renderer.rootBone = s.bone;

                // Positive renderer + positive rootBone -> no flip.
                s.root.transform.localScale = Vector3.one;
                s.bone.localScale = Vector3.one;
                Assert.False(s.renderer.DrawFlipWinding(Matrix4x4.identity));

                // Positive renderer + negatively scaled rootBone -> flip for world-space skinning.
                s.bone.localScale = new Vector3(-1f, 1f, 1f);
                Assert.True(s.renderer.DrawFlipWinding(Matrix4x4.identity));

                // Local-buffer skinning submits SkinRoot.localToWorldMatrix (det < 0) -> no extra flip.
                Assert.False(s.renderer.DrawFlipWinding(s.bone.localToWorldMatrix));

                // Negatively scaled renderer + negatively scaled child rootBone -> rootBone world
                // determinant is positive (+1), so world-space skinning must NOT flip.
                s.root.transform.localScale = new Vector3(-1f, 1f, 1f);
                s.bone.localScale = new Vector3(-1f, 1f, 1f);
                Assert.True(s.bone.localToWorldMatrix.determinant > 0f);
                Assert.False(s.renderer.DrawFlipWinding(Matrix4x4.identity));

                // With rootBone unset, falls back to the renderer's own transform (det < 0 -> flip).
                s.renderer.rootBone = null;
                Assert.True(s.renderer.DrawFlipWinding(Matrix4x4.identity));

                // Unskinned renderer (no bones) uses renderer transform parity against model.
                s.renderer.bones = System.Array.Empty<Transform>();
                Assert.False(s.renderer.DrawFlipWinding(s.root.transform.localToWorldMatrix));

                // Unmeasured release family disables the measured flip.
                s.renderer.bones = new[] { s.bone };
                s.renderer.rootBone = s.bone;
                s.root.transform.localScale = Vector3.one;
                s.bone.localScale = new Vector3(-1f, 1f, 1f);
                using (TestRelease.Pin(TestRelease.Unmeasured))
                    Assert.False(s.renderer.DrawFlipWinding(Matrix4x4.identity));
            }
            finally
            {
                Object.DestroyImmediate(s.root); Object.DestroyImmediate(s.mesh);
            }
        }

        [Fact]
        public void SharedMeshSetUVsAndColorsPropagateToCachedSkinnedOutput()
        {
            var s = OneBoneSkin();
            try
            {
                // Initial skin creates m_Skinned before runtime SetUVs(3, ...) runs.
                NextSkinningFrame();
                var first = s.renderer.DrawGeometry(out _);
                Assert.NotNull(first);
                var uv3Before = new System.Collections.Generic.List<Vector3>();
                first.GetUVs(3, uv3Before);
                Assert.Empty(uv3Before);

                // Runtime script writes UV3 (e.g. rest-pose normals) and vertex colors onto sharedMesh.
                var restNormals = new[] { Vector3.up, Vector3.right, Vector3.forward };
                s.mesh.SetUVs(3, restNormals);
                var colors = new[] { Color.red, Color.green, Color.blue };
                s.mesh.colors = colors;

                // Next pass with unchanged bone pose must still propagate UV3 and colors into m_Skinned.
                NextSkinningFrame();
                var updated = s.renderer.DrawGeometry(out _);
                var uv3After = new System.Collections.Generic.List<Vector3>();
                updated.GetUVs(3, uv3After);
                Assert.Equal(3, uv3After.Count);
                Assert.Equal(Vector3.up, uv3After[0]);
                Assert.Equal(Vector3.right, uv3After[1]);
                Assert.Equal(Vector3.forward, uv3After[2]);
                Assert.Equal(3, updated.colors.Length);
                Assert.Equal((Color32)Color.green, updated.colors32[1]);

                // Changed pose on the same frame as static UV3 + dimension change (Vector3 -> Vector4)
                // exercises CommitNativeSkinResult and verifies m_Skinned's cached m_Layout updates.
                s.bone.localPosition = new Vector3(2f, 0f, 0f);
                var uv3Vec4 = new[]
                {
                    new Vector4(1f, 2f, 3f, 4f),
                    new Vector4(5f, 6f, 7f, 8f),
                    new Vector4(9f, 10f, 11f, 12f),
                };
                s.mesh.SetUVs(3, uv3Vec4);
                NextSkinningFrame();
                var afterPoseAndDim = s.renderer.DrawGeometry(out _);
                var uv3Vec4Out = new System.Collections.Generic.List<Vector4>();
                afterPoseAndDim.GetUVs(3, uv3Vec4Out);
                Assert.Equal(uv3Vec4, uv3Vec4Out);
                var attrsAfterDim = afterPoseAndDim.GetVertexAttributes();
                Assert.Contains(attrsAfterDim, d =>
                    d.attribute == UnityEngine.Rendering.VertexAttribute.TexCoord3 &&
                    d.dimension == 4 &&
                    d.stream == 1);

                // SetVertexBufferParams + SetVertexBufferData with Float32 Color format (and skinning
                // streams so IsSkinned remains true and DrawGeometry returns m_Skinned) must update
                // both the color values and the Color/TexCoord3 attribute descriptors in m_Skinned.
                var customLayout = new[]
                {
                    new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.Position, UnityEngine.Rendering.VertexAttributeFormat.Float32, 3, stream: 0),
                    new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.Color, UnityEngine.Rendering.VertexAttributeFormat.Float32, 4, stream: 0),
                    new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.TexCoord3, UnityEngine.Rendering.VertexAttributeFormat.Float32, 2, stream: 0),
                    new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.BlendWeight, UnityEngine.Rendering.VertexAttributeFormat.Float32, 4, stream: 1),
                    new UnityEngine.Rendering.VertexAttributeDescriptor(UnityEngine.Rendering.VertexAttribute.BlendIndices, UnityEngine.Rendering.VertexAttributeFormat.UInt32, 4, stream: 1),
                };
                s.mesh.SetVertexBufferParams(3, customLayout);
                var rawStream0 = new float[3 * 9];
                for (int i = 0; i < 3; i++)
                {
                    int o = i * 9;
                    rawStream0[o + 0] = i; rawStream0[o + 1] = 0f; rawStream0[o + 2] = 0f;
                    rawStream0[o + 3] = 0.25f; rawStream0[o + 4] = 0.5f; rawStream0[o + 5] = 0.75f; rawStream0[o + 6] = 1f;
                    rawStream0[o + 7] = 0.1f * (i + 1); rawStream0[o + 8] = 0.2f * (i + 1);
                }
                s.mesh.SetVertexBufferData(rawStream0, 0, 0, rawStream0.Length, stream: 0);
                var rawStream1 = new uint[3 * 8];
                uint oneBits = System.BitConverter.SingleToUInt32Bits(1f);
                for (int i = 0; i < 3; i++)
                {
                    rawStream1[i * 8 + 0] = oneBits; // weight0 = 1.0, boneIndex0 = 0
                }
                s.mesh.SetVertexBufferData(rawStream1, 0, 0, rawStream1.Length, stream: 1);
                NextSkinningFrame();
                var afterRaw = s.renderer.DrawGeometry(out _);
                Assert.NotSame(s.mesh, afterRaw);
                var attrsAfterRaw = afterRaw.GetVertexAttributes();
                Assert.Contains(attrsAfterRaw, d =>
                    d.attribute == UnityEngine.Rendering.VertexAttribute.Color &&
                    d.format == UnityEngine.Rendering.VertexAttributeFormat.Float32 &&
                    d.dimension == 4 &&
                    d.stream == 1);
                Assert.Contains(attrsAfterRaw, d =>
                    d.attribute == UnityEngine.Rendering.VertexAttribute.TexCoord3 &&
                    d.dimension == 2 &&
                    d.stream == 1);
                var uv3Vec2Out = new System.Collections.Generic.List<Vector2>();
                afterRaw.GetUVs(3, uv3Vec2Out);
                Assert.Equal(3, uv3Vec2Out.Count);
                Assert.Equal(0.2f, uv3Vec2Out[1].x, 4);
                Assert.Equal(0.4f, uv3Vec2Out[1].y, 4);

                // Mesh.Clear(false) must clear static attributes and drop them from m_Skinned's layout
                // even on the vertCount == 0 path (force Deform via vertexBufferTarget/GetVertexBuffer).
                using (var _vb = s.renderer.GetVertexBuffer())
                {
                    s.mesh.Clear(false);
                    NextSkinningFrame();
                    var afterClear = s.renderer.DrawGeometry(out _);
                    Assert.NotSame(s.mesh, afterClear);
                    var uv3AfterClear = new System.Collections.Generic.List<Vector4>();
                    afterClear.GetUVs(3, uv3AfterClear);
                    Assert.Empty(uv3AfterClear);
                    Assert.Empty(afterClear.colors);
                    Assert.DoesNotContain(afterClear.GetVertexAttributes(), d =>
                        d.attribute == UnityEngine.Rendering.VertexAttribute.Color ||
                        d.attribute == UnityEngine.Rendering.VertexAttribute.TexCoord3);
                }
            }
            finally
            {
                Object.DestroyImmediate(s.root); Object.DestroyImmediate(s.mesh);
            }
        }

        /// <summary>Pass skinning outputs deformed positions and normals in <see cref="SkinnedMeshRenderer.SkinRoot"/>
        /// local space and submits <c>SkinRoot.localToWorldMatrix</c> as the draw model matrix, matching Unity
        /// 6000.0.71f1. Shaders that blend <c>v.normal</c> with static local-space vertex attributes (such as
        /// <c>TEXCOORD3</c>) under rotated/scaled parents then stay in the same object space, while
        /// <see cref="SkinnedMeshRenderer.CurrentGeometry"/> and <see cref="SkinnedMeshRenderer.BakeMesh"/>
        /// preserve their existing world/local semantics.</summary>
        [Fact]
        public void PassSkinningStaysInSkinRootSpaceForLocalNormalBlending()
        {
            var parent = new GameObject("RotatedParent");
            var s = OneBoneSkin();
            var baked = new Mesh();
            try
            {
                parent.transform.position = new Vector3(3f, -2f, 5f);
                parent.transform.rotation = Quaternion.Euler(0f, 180f, 0f);
                s.root.transform.SetParent(parent.transform, false);
                s.mesh.normals = new[] { Vector3.forward, Vector3.right, Vector3.up };
                s.mesh.SetUVs(3, new[] { Vector3.forward, Vector3.right, Vector3.up });
                s.renderer.rootBone = null;

                NextSkinningFrame();
                var drawn = s.renderer.DrawGeometry(out var model);
                Assert.NotSame(s.mesh, drawn);
                Assert.Equal(s.root.transform.localToWorldMatrix, model);

                // In bind pose under a 180-degree Y-rotated parent, SkinRoot-space normals must align
                // with static local-space UV3 (+Z, +X, +Y) rather than inverted world-space (-Z, -X, +Y).
                var uv3 = new System.Collections.Generic.List<Vector3>();
                drawn.GetUVs(3, uv3);
                Assert.Equal(3, uv3.Count);
                for (int i = 0; i < 3; i++)
                {
                    Assert.True((drawn.normals[i] - uv3[i]).sqrMagnitude < 1e-6f,
                        $"vertex {i}: normal={drawn.normals[i]} uv3={uv3[i]}");
                    var expectedWorld = s.root.transform.TransformPoint(s.mesh.vertices[i]);
                    Assert.True((model.MultiplyPoint3x4(drawn.vertices[i]) - expectedWorld).sqrMagnitude < 1e-6f);
                }

                // Native draw-table fast path must also expose the SkinRoot transform.
                Assert.True(s.renderer.TryGetCurrentPassSkinnedMesh(out var fastMesh, out var skinRoot));
                Assert.Same(drawn, fastMesh);
                Assert.Same(s.root.transform, skinRoot);

                // Control: explicit rootBone (unit scale) returns rootBone.localToWorldMatrix bit-for-bit.
                s.bone.localPosition = new Vector3(1f, 2f, 0f);
                s.bone.localRotation = Quaternion.Euler(0f, 90f, 0f);
                s.renderer.rootBone = s.bone;
                NextSkinningFrame();
                var rootedDrawn = s.renderer.DrawGeometry(out var rootedModel);
                Assert.Equal(s.bone.localToWorldMatrix, rootedModel);
                Assert.True(s.renderer.TryGetCurrentPassSkinnedMesh(out _, out var rootedSkinRoot));
                Assert.Same(s.bone, rootedSkinRoot);
                Assert.False(s.renderer.DrawFlipWinding(rootedModel));

                // Control: negative scale on rootBone on measured release submits the unscaled rigid
                // root matrix TRS(pos, rot, 1) (det +1, matching Unity 6000.0.71f1) and flips winding
                // via DrawFlipWinding. On unmeasured releases, pass draws fall back to scaled
                // SkinRoot.localToWorldMatrix (det < 0) with DrawFlipWinding == false so native and
                // fallback paths remain consistent without inside-out culling.
                s.bone.localScale = new Vector3(-1f, 1f, 1f);
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    NextSkinningFrame();
                    s.renderer.DrawGeometry(out var mirroredModel);
                    Assert.True(mirroredModel.determinant > 0f);
                    Assert.Equal(Matrix4x4.TRS(s.bone.position, s.bone.rotation, Vector3.one), mirroredModel);
                    Assert.True(s.renderer.DrawFlipWinding(mirroredModel));
                }
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    NextSkinningFrame();
                    s.renderer.DrawGeometry(out var unmeasuredMirroredModel);
                    Assert.True(unmeasuredMirroredModel.determinant < 0f);
                    Assert.False(s.renderer.DrawFlipWinding(unmeasuredMirroredModel));
                }

                // Control: non-uniform scale on SkinRoot keeps the draw model rigid (unit scale, matching
                // Unity 6000.0.71f1) and bakes the scale into deformed vertices/normals (v.vertex = S*p,
                // v.normal = S*n) while preserving exact world positions, normals, tangents, and
                // EffectRootTransform * EffectSkin world-space alignment (measured release only; under
                // unmeasured releases EffectRootTransform stays aligned with scaled SkinRoot.localToWorldMatrix).
                s.bone.localScale = new Vector3(2f, 0.5f, 3f);
                s.mesh.normals = new[]
                {
                    new Vector3(1f, 1f, 0f).normalized,
                    new Vector3(0f, 1f, 1f).normalized,
                    new Vector3(1f, 0f, 1f).normalized,
                };
                s.mesh.tangents = new[]
                {
                    new Vector4(0f, 0f, 1f, 1f),
                    new Vector4(1f, 0f, 0f, -1f),
                    new Vector4(0f, 1f, 0f, 1f),
                };
                NextSkinningFrame();
                var nonUniformDrawn = s.renderer.DrawGeometry(out var nonUniformModel);
                Assert.Equal(
                    SkinnedMeshRenderer.UseUnscaledRigidRoot
                        ? Matrix4x4.TRS(s.bone.position, s.bone.rotation, Vector3.one)
                        : s.bone.localToWorldMatrix,
                    nonUniformModel);
                Assert.False(s.renderer.DrawFlipWinding(nonUniformModel));
                var effectRoot = s.renderer.EffectRootTransform(false);
                Assert.Equal(nonUniformModel, effectRoot);
                var worldRef = s.renderer.CurrentGeometry(out var worldRefModel);
                Assert.Equal(Matrix4x4.identity, worldRefModel);
                var normalMatrix = nonUniformModel.inverse.transpose;
                for (int i = 0; i < 3; i++)
                {
                    if (SkinnedMeshRenderer.UseUnscaledRigidRoot)
                    {
                        var expectedScaledPos = Vector3.Scale(s.bone.localScale, s.mesh.vertices[i]);
                        Assert.True((nonUniformDrawn.vertices[i] - expectedScaledPos).sqrMagnitude < 1e-5f,
                            $"scaled root-space pos[{i}]: got={nonUniformDrawn.vertices[i]} expected={expectedScaledPos}");

                        var expectedScaledNorm = Vector3.Scale(s.bone.localScale, s.mesh.normals[i]);
                        Assert.True((nonUniformDrawn.normals[i] - expectedScaledNorm).sqrMagnitude < 1e-5f,
                            $"scaled root-space norm[{i}]: got={nonUniformDrawn.normals[i]} expected={expectedScaledNorm}");
                    }

                    var worldPos = nonUniformModel.MultiplyPoint3x4(nonUniformDrawn.vertices[i]);
                    Assert.True((worldPos - worldRef.vertices[i]).sqrMagnitude < 1e-5f,
                        $"non-uniform pos[{i}]: got={worldPos} expected={worldRef.vertices[i]}");
                    var effectWorldPos = effectRoot.MultiplyPoint3x4(nonUniformDrawn.vertices[i]);
                    Assert.True((effectWorldPos - worldRef.vertices[i]).sqrMagnitude < 1e-5f,
                        $"EffectRootTransform pos[{i}]: got={effectWorldPos} expected={worldRef.vertices[i]}");

                    var worldNormal = normalMatrix.MultiplyVector(nonUniformDrawn.normals[i]).normalized;
                    Assert.True((worldNormal - worldRef.normals[i].normalized).sqrMagnitude < 1e-5f,
                        $"non-uniform normal[{i}]: got={worldNormal} expected={worldRef.normals[i].normalized}");

                    var tLocal = nonUniformDrawn.tangents[i];
                    var tWorld = nonUniformModel.MultiplyVector(new Vector3(tLocal.x, tLocal.y, tLocal.z)).normalized;
                    var tExpected = new Vector3(worldRef.tangents[i].x, worldRef.tangents[i].y, worldRef.tangents[i].z).normalized;
                    Assert.True((tWorld - tExpected).sqrMagnitude < 1e-5f,
                        $"non-uniform tangent[{i}]: got={tWorld} expected={tExpected}");
                    Assert.Equal(worldRef.tangents[i].w, tLocal.w);
                }

                // Control: BakeMesh and CurrentGeometry still produce expected local / world outputs.
                s.renderer.BakeMesh(baked);
                Assert.Equal(3, baked.vertexCount);
                Assert.Equal(3, worldRef.vertexCount);
            }
            finally
            {
                Object.DestroyImmediate(baked);
                Object.DestroyImmediate(s.root);
                Object.DestroyImmediate(s.mesh);
                Object.DestroyImmediate(parent);
            }
        }

        [Fact]
        public void SamePassStaticUvAndIndexUpdatesPropagateImmediatelyToSkinnedDrawMesh()
        {
            var s = OneBoneSkin();
            try
            {
                NextSkinningFrame();
                var initial = s.renderer.DrawGeometry(out _);
                Assert.NotSame(s.mesh, initial);
                var uv3 = new System.Collections.Generic.List<Vector3>();
                initial.GetUVs(3, uv3);
                Assert.Empty(uv3);

                // Mutate static UV3, vertex colors, and submesh indices in the SAME SkinPass
                // (without calling NextSkinningFrame) as happens when Start() updates sharedMesh
                // after an earlier Camera.Render() in the same frame.
                var firstUv3 = new[] { Vector3.up, Vector3.right, Vector3.forward };
                var firstColors = new[] { Color.red, Color.green, Color.blue };
                s.mesh.SetUVs(3, firstUv3);
                s.mesh.colors = firstColors;
                s.mesh.SetTriangles(new[] { 0, 2, 1 }, 0);

                // 1. TryGetCurrentPassSkinnedMesh must immediately sync static attributes and indices.
                Assert.True(s.renderer.TryGetCurrentPassSkinnedMesh(out var fastMesh, out _));
                Assert.Same(initial, fastMesh);
                fastMesh.GetUVs(3, uv3);
                Assert.Equal(3, uv3.Count);
                for (int i = 0; i < 3; i++)
                {
                    Assert.Equal(firstUv3[i], uv3[i]);
                    Assert.Equal(firstColors[i], fastMesh.colors[i]);
                }
                Assert.Equal(new[] { 0, 2, 1 }, fastMesh.triangles);

                // 2. Subsequent same-pass UV3 mutation must propagate through DrawGeometry().
                var secondUv3 = new[] { Vector3.down, Vector3.left, Vector3.back };
                s.mesh.SetUVs(3, secondUv3);
                var redrawn = s.renderer.DrawGeometry(out _);
                Assert.Same(initial, redrawn);
                redrawn.GetUVs(3, uv3);
                Assert.Equal(3, uv3.Count);
                for (int i = 0; i < 3; i++)
                    Assert.Equal(secondUv3[i], uv3[i]);

                // 3. Subsequent same-pass UV3 mutation marks NeedsSkinForCurrentPass() and
                //    propagates through SkinBatch().
                var thirdUv3 = new[] { new Vector3(0.2f, 0.4f, 0.6f), new Vector3(0.6f, 0.4f, 0.2f), Vector3.one };
                s.mesh.SetUVs(3, thirdUv3);
                Assert.True(s.renderer.NeedsSkinForCurrentPass);
                SkinnedMeshRenderer.SkinBatch(new[] { s.renderer });
                Assert.False(s.renderer.NeedsSkinForCurrentPass);
                initial.GetUVs(3, uv3);
                Assert.Equal(3, uv3.Count);
                for (int i = 0; i < 3; i++)
                    Assert.Equal(thirdUv3[i], uv3[i]);
            }
            finally
            {
                Object.DestroyImmediate(s.root);
                Object.DestroyImmediate(s.mesh);
            }
        }
    }
}
