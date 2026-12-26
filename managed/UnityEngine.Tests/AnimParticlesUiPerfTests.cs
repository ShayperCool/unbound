using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using Unbound.Runtime;
using UnityEditor.Animations;
using UnityEngine.Rendering;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Deterministic micro-benchmarks and allocation/parity checks for:
    /// 1. Animation / SkinnedMesh evaluation (50 characters x 60 bones x 100 frames)
    /// 2. ParticleSystem simulation + mesh generation (20 systems x 500 particles x 100 frames)
    /// 3. Canvas / RectTransform / CanvasRenderer dirty propagation, hierarchy sync & rebuilds (200 UI elements x 100 frames)
    /// </summary>
    [Collection("Frames")]
    public sealed class AnimParticlesUiPerfTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly List<Object> m_Owned = new List<Object>();
        readonly string m_SavedVersion;
        readonly float m_SavedDelta;
        readonly float m_SavedUnscaledDelta;
        readonly int m_SavedFrameCount;

        public AnimParticlesUiPerfTests(ITestOutputHelper output)
        {
            m_Output = output;
            m_SavedVersion = ProjectInfo.UnityVersion;
            m_SavedDelta = Time.s_DeltaTime;
            m_SavedUnscaledDelta = Time.s_UnscaledDeltaTime;
            m_SavedFrameCount = Time.s_FrameCount;
            ProjectInfo.UnityVersion = "6000.0.71f1";
            Time.s_DeltaTime = 1f / 60f;
            Time.s_UnscaledDeltaTime = 1f / 60f;
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i] != null) Object.DestroyImmediate(m_Owned[i], true);
            m_Owned.Clear();
            ProjectInfo.UnityVersion = m_SavedVersion;
            Time.s_DeltaTime = m_SavedDelta;
            Time.s_UnscaledDeltaTime = m_SavedUnscaledDelta;
            Time.s_FrameCount = m_SavedFrameCount;
        }

        T Track<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        static double TicksToMs(long ticks) => ticks * 1000.0 / Stopwatch.Frequency;

        // =========================================================================
        // Benchmark 1: Animation / SkinnedMesh (50 characters x 60 bones x 100 frames)
        // =========================================================================

        static int ParentBoneIndex(int b)
        {
            if (b == 0) return -1;       // Root / Hips
            if (b <= 5) return b - 1;    // Spine chain (1..5)
            if (b <= 15) return b == 6 ? 3 : b - 1;  // Left arm + hand chain (6..15)
            if (b <= 25) return b == 16 ? 3 : b - 1; // Right arm + hand chain (16..25)
            if (b <= 35) return b == 26 ? 0 : b - 1; // Left leg + foot chain (26..35)
            if (b <= 45) return b == 36 ? 0 : b - 1; // Right leg + foot chain (36..45)
            if (b <= 52) return b == 46 ? 5 : b - 1; // Head / neck / face (46..52)
            return b == 53 ? 2 : b - 1;              // Secondary cape/weapon chain (53..59)
        }

        static string BuildBonePath(int b)
        {
            var chain = new List<string>();
            int cur = b;
            while (cur >= 0)
            {
                chain.Add($"Bone_{cur:D2}");
                cur = ParentBoneIndex(cur);
            }
            chain.Reverse();
            return string.Join("/", chain);
        }

        static AnimationCurve MakeCyclicCurve(float baseVal, float amp, float phase)
        {
            var keys = new Keyframe[5];
            for (int k = 0; k < 5; k++)
            {
                float t = k * 0.25f;
                float angle = t * MathF.PI * 2f + phase;
                keys[k] = new Keyframe(t, baseVal + MathF.Sin(angle) * amp,
                    MathF.Cos(angle) * amp * MathF.PI * 2f,
                    MathF.Cos(angle) * amp * MathF.PI * 2f);
            }
            return new AnimationCurve(keys);
        }

        Mesh BuildSkinnedCharacterMesh(int vertexCount, int boneCount, Matrix4x4[] bindposes)
        {
            var verts = new Vector3[vertexCount];
            var norms = new Vector3[vertexCount];
            var tans = new Vector4[vertexCount];
            var weights = new BoneWeight[vertexCount];
            int triCount = (vertexCount / 3) * 3;
            var tris = new int[triCount];

            for (int i = 0; i < vertexCount; i++)
            {
                verts[i] = new Vector3(
                    ((i * 13) % 97) * 0.02f - 0.9f,
                    ((i * 29) % 89) * 0.025f,
                    ((i * 7) % 53) * 0.02f - 0.5f);
                norms[i] = new Vector3(0.3f + (i % 5) * 0.1f, 0.7f, -0.4f + (i % 3) * 0.2f).normalized;
                tans[i] = new Vector4(0.8f, -0.6f, 0f, (i & 1) == 0 ? 1f : -1f);
                int b0 = i % boneCount;
                int b1 = (i + 7) % boneCount;
                int b2 = (i + 17) % boneCount;
                int b3 = (i + 31) % boneCount;
                weights[i] = new BoneWeight
                {
                    boneIndex0 = b0, weight0 = 0.45f,
                    boneIndex1 = b1, weight1 = 0.30f,
                    boneIndex2 = b2, weight2 = 0.15f,
                    boneIndex3 = b3, weight3 = 0.10f,
                };
            }
            for (int i = 0; i < triCount; i++) tris[i] = i % vertexCount;

            var mesh = Track(new Mesh
            {
                name = "BenchCharacterMesh",
                vertices = verts,
                normals = norms,
                tangents = tans,
                boneWeights = weights,
                bindposes = bindposes,
            });
            mesh.SetTriangles(tris, 0);
            mesh.RecalculateBounds();
            return mesh;
        }

        [Fact]
        public void Benchmark_AnimationAndSkinning_50x60Bones_100Frames()
        {
            const int CharCount = 50;
            const int BoneCount = 60;
            const int VertCount = 512;
            const int WarmupFrames = 15;
            const int MeasureFrames = 100;

            Assert.True(SkinningNative.HasRetained, "Native retained skinning should be active");

            // Build shared 60-bone clip with pos/rot/scale curves on all 60 bones.
            var clip = Track(new AnimationClip { name = "Run60Bones", m_LoopTime = true });
            for (int b = 0; b < BoneCount; b++)
            {
                string path = BuildBonePath(b);
                float ph = b * 0.37f;
                clip.SetCurve(path, typeof(Transform), "m_LocalPosition.x", MakeCyclicCurve(0.05f * (b % 3), 0.03f, ph));
                clip.SetCurve(path, typeof(Transform), "m_LocalPosition.y", MakeCyclicCurve(0.12f, 0.02f, ph + 0.5f));
                clip.SetCurve(path, typeof(Transform), "m_LocalPosition.z", MakeCyclicCurve(-0.02f, 0.025f, ph + 1.1f));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.x", MakeCyclicCurve(0f, 0.18f, ph));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.y", MakeCyclicCurve(0f, 0.14f, ph + 0.7f));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.z", MakeCyclicCurve(0f, 0.12f, ph + 1.4f));
                clip.SetCurve(path, typeof(Transform), "m_LocalRotation.w", MakeCyclicCurve(0.97f, 0.02f, ph + 2.1f));
                if ((b & 3) == 0)
                {
                    clip.SetCurve(path, typeof(Transform), "m_LocalScale.x", MakeCyclicCurve(1f, 0.04f, ph));
                    clip.SetCurve(path, typeof(Transform), "m_LocalScale.y", MakeCyclicCurve(1f, 0.04f, ph + 0.3f));
                    clip.SetCurve(path, typeof(Transform), "m_LocalScale.z", MakeCyclicCurve(1f, 0.04f, ph + 0.6f));
                }
            }

            var ctrl = Track(new AnimatorController { name = "BenchCtrl" });
            ctrl.AddLayer("Base");
            ctrl.layers[0].stateMachine.AddState("Run").motion = clip;

            var smrs = new SkinnedMeshRenderer[CharCount];
            var allBones = new Transform[CharCount][];
            Mesh sharedMesh = null;

            for (int c = 0; c < CharCount; c++)
            {
                var root = Track(new GameObject($"Char_{c:D2}"));
                root.transform.position = new Vector3((c % 10) * 2.5f, 0f, (c / 10) * 2.5f);
                root.transform.rotation = Quaternion.Euler(0f, c * 7.2f, 0f);

                var bones = new Transform[BoneCount];
                var bindposes = new Matrix4x4[BoneCount];
                for (int b = 0; b < BoneCount; b++)
                {
                    var boneGo = new GameObject($"Bone_{b:D2}");
                    int p = ParentBoneIndex(b);
                    boneGo.transform.SetParent(p < 0 ? root.transform : bones[p], false);
                    boneGo.transform.localPosition = new Vector3(0.05f * (b % 3), 0.12f, -0.02f);
                    boneGo.transform.localRotation = Quaternion.identity;
                    bones[b] = boneGo.transform;
                    bindposes[b] = bones[b].worldToLocalMatrix * root.transform.localToWorldMatrix;
                }
                if (sharedMesh == null)
                    sharedMesh = BuildSkinnedCharacterMesh(VertCount, BoneCount, bindposes);

                var smr = root.AddComponent<SkinnedMeshRenderer>();
                smr.sharedMesh = sharedMesh;
                smr.bones = bones;
                smr.rootBone = bones[0];
                smr.updateWhenOffscreen = true;
                smrs[c] = smr;
                allBones[c] = bones;

                var anim = root.AddComponent<Animator>();
                anim.cullingMode = AnimatorCullingMode.AlwaysAnimate;
                anim.runtimeAnimatorController = ctrl;
                // Stagger start phase deterministically
                anim.Play("Run", 0, (c * 0.019f) % 1f);
            }

            // Warmup
            for (int f = 0; f < WarmupFrames; f++)
            {
                Time.s_FrameCount++;
                AnimationSystem.TickAnimators(false);
                AnimationPhases.WritePoses();
                SkinnedMeshRenderer.SkinBatch(smrs);
            }

            GC.Collect();
            GC.WaitForPendingFinalizers();
            EmptyAllocationContext();

            long animTickTicks = 0;
            long animWriteTicks = 0;
            long skinBatchTicks = 0;
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int f = 0; f < MeasureFrames; f++)
            {
                Time.s_FrameCount++;
                long t0 = Stopwatch.GetTimestamp();
                AnimationSystem.TickAnimators(false);
                long t1 = Stopwatch.GetTimestamp();
                AnimationPhases.WritePoses();
                long t2 = Stopwatch.GetTimestamp();
                SkinnedMeshRenderer.SkinBatch(smrs);
                long t3 = Stopwatch.GetTimestamp();

                animTickTicks += t1 - t0;
                animWriteTicks += t2 - t1;
                skinBatchTicks += t3 - t2;
            }
            long allocTotal = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

            // Deterministic checksum across bones & skinned bounds/vertices
            double bonePosSum = 0;
            double boundsSum = 0;
            for (int c = 0; c < CharCount; c++)
            {
                var pLast = allBones[c][BoneCount - 1].position;
                var pMid = allBones[c][15].position;
                bonePosSum += pLast.x + pLast.y + pLast.z + pMid.x + pMid.y + pMid.z;
                var b = smrs[c].bounds;
                boundsSum += b.center.x + b.center.y + b.center.z + b.size.x + b.size.y + b.size.z;
            }
            // Also bake one character to check actual skinned vertex positions
            var baked = Track(new Mesh());
            smrs[0].BakeMesh(baked);
            double vertSum = 0;
            var bv = baked.m_Vertices;
            for (int i = 0; i < bv.Length; i++)
                vertSum += bv[i].x + bv[i].y + bv[i].z;

            double totalMs = TicksToMs(animTickTicks + animWriteTicks + skinBatchTicks) / MeasureFrames;
            double tickMs = TicksToMs(animTickTicks) / MeasureFrames;
            double writeMs = TicksToMs(animWriteTicks) / MeasureFrames;
            double skinMs = TicksToMs(skinBatchTicks) / MeasureFrames;
            double allocPerFrame = (double)allocTotal / MeasureFrames;

            m_Output.WriteLine($"[BENCH Animation+Skinning 50x60bonesx512verts] Total={totalMs:F3} ms/f (Tick={tickMs:F3}, WritePoses={writeMs:F3}, SkinBatch={skinMs:F3}) | Alloc={allocPerFrame:F1} B/f (total {allocTotal} B)");
            m_Output.WriteLine($"[CHECKSUM Anim] bonePosSum={bonePosSum:F6}, boundsSum={boundsSum:F6}, bakedVertSum={vertSum:F6}");

            Assert.True(double.IsFinite(bonePosSum) && double.IsFinite(boundsSum) && double.IsFinite(vertSum));
            Assert.Equal(0L, allocTotal);
        }

        // =========================================================================
        // Benchmark 2: ParticleSystem (20 systems x 500 particles x 100 frames)
        // =========================================================================

        static ParticleSystemRenderer.View BenchParticleView()
        {
            var pos = new Vector3(0f, 6f, -18f);
            var rot = Quaternion.LookRotation((Vector3.zero - pos).normalized, Vector3.up);
            var w2c = Matrix4x4.TRS(pos, rot, new Vector3(1f, 1f, -1f)).inverse;
            var view = ParticleSystemRenderer.View.FromMatrix(w2c, pos, orthographic: false, null);
            view.TanHalfFov = Mathf.Tan(30f * Mathf.Deg2Rad);
            view.Aspect = 16f / 9f;
            view.Velocity = new Vector3(0.5f, 0f, 0.2f);
            return view;
        }

        Mesh BuildUnitQuadParticleMesh()
        {
            var m = Track(new Mesh
            {
                name = "ParticleUnitCube",
                vertices = new[]
                {
                    new Vector3(-0.5f, -0.5f, 0f), new Vector3(0.5f, -0.5f, 0f),
                    new Vector3(0.5f, 0.5f, 0f), new Vector3(-0.5f, 0.5f, 0f),
                },
                normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back },
                uv = new[] { new Vector2(0, 0), new Vector2(1, 0), new Vector2(1, 1), new Vector2(0, 1) },
            });
            m.SetTriangles(new[] { 0, 1, 2, 0, 2, 3 }, 0);
            m.RecalculateBounds();
            return m;
        }

        [Fact]
        public void Benchmark_ParticleSystem_20x500_100Frames()
        {
            const int SystemCount = 20;
            const int TargetParticles = 500;
            const int WarmupSteps = 120; // 2 seconds to reach steady ~500 particles
            const int MeasureFrames = 100;

            Assert.True(ParticleNative.HasNative, "Native particle simulation should be active");
            Assert.True(ParticleMeshNative.HasNativeBuffers, "Native particle mesh staging buffers should be active");

            var systems = new ParticleSystem[SystemCount];
            var renderers = new ParticleSystemRenderer[SystemCount];
            var geometries = new ParticleSystemRenderer.Geometry[SystemCount];
            var unitMesh = BuildUnitQuadParticleMesh();

            var sizeCurve = AnimationCurve.EaseInOut(0f, 0.4f, 1f, 1.3f);
            var velXCurve = AnimationCurve.Linear(0f, -0.5f, 1f, 0.8f);
            var velYCurve = AnimationCurve.EaseInOut(0f, 1.5f, 1f, -0.4f);
            var velZCurve = AnimationCurve.Linear(0f, 0.3f, 1f, -0.3f);
            var rotCurve = AnimationCurve.Linear(0f, 0.5f, 1f, 2.2f);
            var colorGrad = new Gradient { mode = GradientMode.Blend };
            colorGrad.SetKeys(
                new[] { new GradientColorKey(new Color(1f, 0.8f, 0.3f), 0f), new GradientColorKey(new Color(0.2f, 0.5f, 1f), 1f) },
                new[] { new GradientAlphaKey(0.9f, 0f), new GradientAlphaKey(0.1f, 1f) });

            for (int s = 0; s < SystemCount; s++)
            {
                var go = Track(new GameObject($"PS_{s:D2}"));
                go.transform.position = new Vector3((s % 5) * 3f - 6f, 0f, (s / 5) * 3f - 4.5f);
                var ps = go.AddComponent<ParticleSystem>();
                ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                ps.useAutoRandomSeed = false;
                ps.randomSeed = (uint)(1000 + s * 37);

                var main = ps.main;
                main.playOnAwake = false;
                main.loop = true;
                main.duration = 5f;
                main.maxParticles = TargetParticles;
                main.startLifetime = new ParticleSystem.MinMaxCurve(1.8f, 2.2f);
                main.startSpeed = new ParticleSystem.MinMaxCurve(1.5f, 4.0f);
                main.startSize = new ParticleSystem.MinMaxCurve(0.2f, 0.6f);
                main.startRotation = new ParticleSystem.MinMaxCurve(0f, 3.14f);
                main.startColor = new ParticleSystem.MinMaxGradient(new Color(1f, 0.7f, 0.4f, 1f), new Color(0.6f, 0.9f, 1f, 1f));
                main.gravityModifier = 0.25f;
                main.simulationSpace = (s % 2 == 0) ? ParticleSystemSimulationSpace.Local : ParticleSystemSimulationSpace.World;

                var emission = ps.emission;
                emission.enabled = true;
                emission.rateOverTime = 260f; // 260/s * 2.0s ~= 500 steady particles with continuous churn

                var shape = ps.shape;
                shape.enabled = true;
                shape.shapeType = (s % 2 == 0) ? ParticleSystemShapeType.Cone : ParticleSystemShapeType.Sphere;
                shape.radius = 0.5f;

                var vel = ps.velocityOverLifetime;
                vel.enabled = true;
                vel.x = new ParticleSystem.MinMaxCurve(1f, velXCurve);
                vel.y = new ParticleSystem.MinMaxCurve(1f, velYCurve);
                vel.z = new ParticleSystem.MinMaxCurve(1f, velZCurve);

                var sol = ps.sizeOverLifetime;
                sol.enabled = true;
                sol.size = new ParticleSystem.MinMaxCurve(1f, sizeCurve);

                var col = ps.colorOverLifetime;
                col.enabled = true;
                col.color = new ParticleSystem.MinMaxGradient(colorGrad);

                var rol = ps.rotationOverLifetime;
                rol.enabled = true;
                rol.z = new ParticleSystem.MinMaxCurve(1f, rotCurve);

                var r = go.GetComponent<ParticleSystemRenderer>();
                if (s < 12)
                {
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                }
                else if (s < 16)
                {
                    r.renderMode = ParticleSystemRenderMode.Stretch;
                    r.lengthScale = 2.0f;
                    r.velocityScale = 0.3f;
                }
                else
                {
                    r.renderMode = ParticleSystemRenderMode.Mesh;
                    r.mesh = unitMesh;
                }

                ps.Play(false);
                systems[s] = ps;
                renderers[s] = r;
                geometries[s] = new ParticleSystemRenderer.Geometry();
            }

            var view = BenchParticleView();

            // Warmup to steady ~500 particles per system
            for (int f = 0; f < WarmupSteps; f++)
            {
                ParticleSystemManager.UpdateAll();
                ParticleSystemManager.EndUpdateAll();
                if (f >= WarmupSteps - 5)
                {
                    for (int s = 0; s < SystemCount; s++)
                        geometries[s].BuildAndUploadNative(renderers[s], systems[s], view, null, out _);
                }
            }

            int activeParticlesStart = 0;
            for (int s = 0; s < SystemCount; s++) activeParticlesStart += systems[s].particleCount;

            GC.Collect();
            GC.WaitForPendingFinalizers();
            EmptyAllocationContext();

            long simUpdateTicks = 0;
            long simEndTicks = 0;
            long meshBuildTicks = 0;
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int f = 0; f < MeasureFrames; f++)
            {
                long t0 = Stopwatch.GetTimestamp();
                ParticleSystemManager.UpdateAll();
                long t1 = Stopwatch.GetTimestamp();
                ParticleSystemManager.EndUpdateAll();
                long t2 = Stopwatch.GetTimestamp();
                for (int s = 0; s < SystemCount; s++)
                    geometries[s].BuildAndUploadNative(renderers[s], systems[s], view, null, out _);
                long t3 = Stopwatch.GetTimestamp();

                simUpdateTicks += t1 - t0;
                simEndTicks += t2 - t1;
                meshBuildTicks += t3 - t2;
            }
            long allocTotal = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

            int activeParticlesEnd = 0;
            long totalVerts = 0;
            double posChecksum = 0;
            double centerChecksum = 0;
            for (int s = 0; s < SystemCount; s++)
            {
                var ps = systems[s];
                activeParticlesEnd += ps.m_Count;
                for (int i = 0; i < ps.m_Count; i++)
                {
                    var p = ps.m_Particles[i].position;
                    posChecksum += p.x + p.y + p.z;
                }
                totalVerts += geometries[s].VertexCount;
                var c = geometries[s].Center;
                centerChecksum += c.x + c.y + c.z;
            }

            double totalMs = TicksToMs(simUpdateTicks + simEndTicks + meshBuildTicks) / MeasureFrames;
            double updateMs = TicksToMs(simUpdateTicks) / MeasureFrames;
            double endMs = TicksToMs(simEndTicks) / MeasureFrames;
            double meshMs = TicksToMs(meshBuildTicks) / MeasureFrames;
            double allocPerFrame = (double)allocTotal / MeasureFrames;

            m_Output.WriteLine($"[BENCH ParticleSystem 20x500 ({activeParticlesStart}->{activeParticlesEnd} active)] Total={totalMs:F3} ms/f (UpdateAll={updateMs:F3}, EndUpdateAll={endMs:F3}, MeshBuild={meshMs:F3}) | Alloc={allocPerFrame:F1} B/f (total {allocTotal} B)");
            m_Output.WriteLine($"[CHECKSUM Particles] active={activeParticlesEnd}, totalVerts={totalVerts}, posSum={posChecksum:F4}, centerSum={centerChecksum:F4}");

            Assert.True(activeParticlesEnd >= 8000, $"Expected steady ~10k active particles, got {activeParticlesEnd}");
            Assert.True(double.IsFinite(posChecksum) && double.IsFinite(centerChecksum));
            Assert.Equal(0L, allocTotal);
        }

        // =========================================================================
        // Benchmark 3: Canvas / RectTransform / UI (200 elements x 100 frames)
        // =========================================================================

        Mesh CreateUiQuadMesh(int quads, float width, float height, float phase)
        {
            int vc = quads * 4;
            int ic = quads * 6;
            var verts = new Vector3[vc];
            var norms = new Vector3[vc];
            var cols = new Color32[vc];
            var uvs = new Vector2[vc];
            var tris = new int[ic];
            for (int q = 0; q < quads; q++)
            {
                float x0 = q * (width / quads) + phase * 0.5f;
                float x1 = x0 + (width / quads) * 0.9f;
                int v = q * 4;
                verts[v + 0] = new Vector3(x0, 0f, 0f);
                verts[v + 1] = new Vector3(x1, 0f, 0f);
                verts[v + 2] = new Vector3(x1, height, 0f);
                verts[v + 3] = new Vector3(x0, height, 0f);
                norms[v + 0] = norms[v + 1] = norms[v + 2] = norms[v + 3] = Vector3.back;
                byte r = (byte)(200 + (q * 11) % 55);
                byte g = (byte)(180 + (q * 17) % 75);
                cols[v + 0] = cols[v + 1] = cols[v + 2] = cols[v + 3] = new Color32(r, g, 240, 255);
                uvs[v + 0] = new Vector2(0f, 0f);
                uvs[v + 1] = new Vector2(1f, 0f);
                uvs[v + 2] = new Vector2(1f, 1f);
                uvs[v + 3] = new Vector2(0f, 1f);
                int t = q * 6;
                tris[t + 0] = v; tris[t + 1] = v + 1; tris[t + 2] = v + 2;
                tris[t + 3] = v; tris[t + 4] = v + 2; tris[t + 5] = v + 3;
            }
            var m = new Mesh { name = "UIQuad", vertices = verts, normals = norms, colors32 = cols, uv = uvs };
            m.SetTriangles(tris, 0);
            m.RecalculateBounds();
            return m;
        }

        [Fact]
        public void Benchmark_CanvasAndUI_200Elements_100Frames()
        {
            const int ElementCount = 200;
            const int WarmupFrames = 15;
            const int MeasureFrames = 100;

            var uiShader = Shader.Create("Tests/AnimParticlesUiPerf/UI", 3000);
            var uiMat = Track(new Material(uiShader) { name = "BenchUIMat", m_Handle = 9901, m_Dirty = false });
            var quadMesh = Track(CreateUiQuadMesh(1, 80f, 32f, 0f));
            var textMeshA = Track(CreateUiQuadMesh(12, 160f, 24f, 0f));
            var textMeshB = Track(CreateUiQuadMesh(12, 160f, 24f, 1f));
            var tex = Track(new Texture2D(4, 4));

            // 2 root overlay canvases (HUD 120 elements, Popup 80 elements) + nested groups/sub-canvases
            var hudGo = Track(new GameObject("HUDCanvas", typeof(RectTransform)));
            var hudCanvas = hudGo.AddComponent<Canvas>();
            hudCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            hudCanvas.sortingOrder = 0;
            hudCanvas.scaleFactor = 1f;

            var popupGo = Track(new GameObject("PopupCanvas", typeof(RectTransform)));
            var popupCanvas = popupGo.AddComponent<Canvas>();
            popupCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            popupCanvas.sortingOrder = 10;
            popupCanvas.scaleFactor = 1f;

            // Nested containers (groups of 10 elements each, 2 levels deep)
            var containers = new RectTransform[20];
            for (int g = 0; g < 20; g++)
            {
                var parent = g < 12 ? hudCanvas.transform : popupCanvas.transform;
                var panel = new GameObject($"Panel_{g:D2}", typeof(RectTransform));
                panel.transform.SetParent(parent, false);
                var prt = (RectTransform)panel.transform;
                prt.anchorMin = new Vector2(0.1f * (g % 5), 0.2f * (g / 5));
                prt.anchorMax = new Vector2(0.1f * (g % 5) + 0.18f, 0.2f * (g / 5) + 0.18f);
                prt.anchoredPosition = new Vector2(g * 4f, -g * 3f);
                prt.sizeDelta = new Vector2(200f, 120f);
                if (g == 4 || g == 15)
                {
                    var sub = panel.AddComponent<Canvas>();
                    sub.overrideSorting = true;
                    sub.sortingOrder = g == 4 ? 5 : 15;
                }
                if (g % 4 == 0)
                {
                    var cg = panel.AddComponent<CanvasGroup>();
                    cg.alpha = 0.95f;
                }

                var inner = new GameObject($"Inner_{g:D2}", typeof(RectTransform));
                inner.transform.SetParent(prt, false);
                var irt = (RectTransform)inner.transform;
                irt.anchorMin = Vector2.zero;
                irt.anchorMax = Vector2.one;
                irt.sizeDelta = Vector2.zero;
                containers[g] = irt;
            }

            var rects = new RectTransform[ElementCount];
            var crs = new CanvasRenderer[ElementCount];
            for (int i = 0; i < ElementCount; i++)
            {
                var elem = new GameObject($"Elem_{i:D3}", typeof(RectTransform), typeof(CanvasRenderer));
                elem.transform.SetParent(containers[i / 10], false);
                var rt = (RectTransform)elem.transform;
                rt.anchorMin = new Vector2(0.5f, 0.5f);
                rt.anchorMax = new Vector2(0.5f, 0.5f);
                rt.anchoredPosition = new Vector2((i % 10) * 18f - 80f, (i % 5) * 14f - 28f);
                rt.sizeDelta = new Vector2(64f, 24f);
                rects[i] = rt;

                var cr = elem.GetComponent<CanvasRenderer>();
                cr.SetMesh((i % 5 == 0) ? textMeshA : quadMesh);
                cr.SetMaterial(uiMat, tex);
                cr.SetColor(new Color(0.9f, 0.95f, 1f, 0.95f));
                if (i >= 120 && i < 160)
                    cr.EnableRectClipping(new Rect(-200f, -200f, 400f, 400f));
                crs[i] = cr;
            }

            var draws = new List<FrameBuilder.DrawItem>(256);
            var corners = new Vector3[4];

            void StepUiFrame(int f)
            {
                // 1. Animate 40 RectTransforms (including 4 parent containers + 36 leaf elements)
                float phase = f * 0.1f;
                for (int g = 0; g < 4; g++)
                    containers[g * 5].anchoredPosition = new Vector2(MathF.Sin(phase + g) * 20f, MathF.Cos(phase + g) * 10f);
                for (int i = 0; i < 36; i++)
                {
                    int idx = (i * 5 + 1) % ElementCount;
                    rects[idx].anchoredPosition = new Vector2(MathF.Sin(phase + i) * 30f, MathF.Cos(phase + i) * 15f);
                    if ((i & 3) == 0)
                        rects[idx].sizeDelta = new Vector2(64f + MathF.Sin(phase + i) * 8f, 24f);
                }

                // 2. Animate 40 CanvasRenderer colors/alphas
                for (int i = 0; i < 40; i++)
                {
                    int idx = (i * 5 + 2) % ElementCount;
                    float a = 0.5f + 0.45f * MathF.Sin(phase + i * 0.3f);
                    crs[idx].SetColor(new Color(0.9f, 0.8f + 0.1f * a, 1f, a));
                }

                // 3. Rebuild 20 dynamic "text" meshes
                var textMesh = (f & 1) == 0 ? textMeshA : textMeshB;
                for (int i = 0; i < 20; i++)
                {
                    int idx = i * 10;
                    crs[idx].SetMesh(textMesh);
                }

                // 4. Layout/culling rect reads on 50 elements
                for (int i = 0; i < 50; i++)
                {
                    var rt = rects[i * 4];
                    _ = rt.rect;
                    rt.GetWorldCorners(corners);
                }
            }

            // Warmup
            for (int f = 0; f < WarmupFrames; f++)
            {
                StepUiFrame(f);
                CanvasSystem.DriveRootRects();
                CanvasSystem.UpdateDepths();
                draws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(draws);
            }

            GC.Collect();
            GC.WaitForPendingFinalizers();
            EmptyAllocationContext();

            long mutateTicks = 0;
            long driveDepthTicks = 0;
            long collectTicks = 0;
            long allocBefore = GC.GetAllocatedBytesForCurrentThread();

            for (int f = 0; f < MeasureFrames; f++)
            {
                long t0 = Stopwatch.GetTimestamp();
                StepUiFrame(WarmupFrames + f);
                long t1 = Stopwatch.GetTimestamp();
                CanvasSystem.DriveRootRects();
                CanvasSystem.UpdateDepths();
                long t2 = Stopwatch.GetTimestamp();
                draws.Clear();
                CanvasSystem.Instance.CollectOverlayDraws(draws);
                long t3 = Stopwatch.GetTimestamp();

                mutateTicks += t1 - t0;
                driveDepthTicks += t2 - t1;
                collectTicks += t3 - t2;
            }
            long allocTotal = GC.GetAllocatedBytesForCurrentThread() - allocBefore;

            double cornerSum = 0;
            double vertSum = 0;
            long colorSum = 0;
            var prepField = typeof(CanvasRenderer).GetField("m_PreparedMesh", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            for (int i = 0; i < ElementCount; i++)
            {
                rects[i].GetWorldCorners(corners);
                for (int k = 0; k < 4; k++) cornerSum += corners[k].x + corners[k].y;
                var pm = prepField?.GetValue(crs[i]) as Mesh;
                if (pm != null && pm.m_Vertices != null)
                {
                    for (int v = 0; v < pm.m_Vertices.Length; v++)
                        vertSum += pm.m_Vertices[v].x + pm.m_Vertices[v].y;
                    if (pm.m_Colors != null)
                        for (int v = 0; v < pm.m_Colors.Length; v++)
                            colorSum += pm.m_Colors[v].r + pm.m_Colors[v].g + pm.m_Colors[v].b + pm.m_Colors[v].a;
                }
            }

            double totalMs = TicksToMs(mutateTicks + driveDepthTicks + collectTicks) / MeasureFrames;
            double mutMs = TicksToMs(mutateTicks) / MeasureFrames;
            double ddMs = TicksToMs(driveDepthTicks) / MeasureFrames;
            double colMs = TicksToMs(collectTicks) / MeasureFrames;
            double allocPerFrame = (double)allocTotal / MeasureFrames;

            m_Output.WriteLine($"[BENCH Canvas+UI 200elems] Total={totalMs:F3} ms/f (Mutate+Layout={mutMs:F3}, Drive+Depths={ddMs:F3}, CollectDraws={colMs:F3}) | Draws={draws.Count} | Alloc={allocPerFrame:F1} B/f (total {allocTotal} B)");
            m_Output.WriteLine($"[CHECKSUM UI] draws={draws.Count}, cornerSum={cornerSum:F4}, vertSum={vertSum:F4}, colorSum={colorSum}");

            Assert.Equal(ElementCount, draws.Count);
            Assert.True(double.IsFinite(cornerSum) && double.IsFinite(vertSum));
            Assert.Equal(0L, allocTotal);
        }

        // =========================================================================
        // Permanent regression & edge-case tests for animation, particles, and UI
        // =========================================================================

        [Fact]
        public void AnimationDirtyBatch_PropagatesUnanimatedDescendants_HandlesRectFallbackAndNonFinite()
        {
            // 1. Plain Transform hierarchy: animated parent -> unanimated child -> animated grandchild
            //    and a sibling unanimated branch; compare batched vs unbatched world positions + hasChanged.
            Transform BuildPlainRig(string prefix, out Transform mid, out Transform leaf, out Transform sibling)
            {
                var root = Track(new GameObject(prefix + "_Root")).transform;
                root.position = new Vector3(1.5f, -2f, 3f);
                root.rotation = Quaternion.Euler(15f, 30f, -10f);
                root.localScale = new Vector3(1.2f, 0.9f, 1.1f);

                var midGo = new GameObject(prefix + "_Mid");
                mid = midGo.transform;
                mid.SetParent(root, false);
                mid.localPosition = new Vector3(0.5f, 1f, -0.25f);
                mid.localRotation = Quaternion.Euler(0f, 45f, 0f);

                var leafGo = new GameObject(prefix + "_Leaf");
                leaf = leafGo.transform;
                leaf.SetParent(mid, false);
                leaf.localPosition = new Vector3(0f, 0.75f, 0.4f);

                var sibGo = new GameObject(prefix + "_Sib");
                sibling = sibGo.transform;
                sibling.SetParent(root, false);
                sibling.localPosition = new Vector3(-1f, 0.2f, 0.3f);
                return root;
            }

            var refRoot = BuildPlainRig("Ref", out var refMid, out var refLeaf, out var refSib);
            var batRoot = BuildPlainRig("Bat", out var batMid, out var batLeaf, out var batSib);

            // Force initial world caches and clear hasChanged on both rigs.
            _ = refLeaf.position; _ = refSib.position;
            _ = batLeaf.position; _ = batSib.position;
            refRoot.hasChanged = refMid.hasChanged = refLeaf.hasChanged = refSib.hasChanged = false;
            batRoot.hasChanged = batMid.hasChanged = batLeaf.hasChanged = batSib.hasChanged = false;

            var newPos = new Vector3(4.25f, 0.5f, -1.75f);
            var newRot = Quaternion.Euler(22f, -60f, 18f);
            var newScale = new Vector3(1.5f, 1.5f, 0.8f);
            var leafLocalPos = new Vector3(0.3f, -0.4f, 0.9f);

            // Unbatched reference writes
            refRoot.m_LocalPosition = newPos;
            refRoot.m_LocalRotation = newRot;
            refRoot.m_LocalScale = newScale;
            refRoot.MarkChanged();
            refLeaf.m_LocalPosition = leafLocalPos;
            refLeaf.m_LocalRotation = Quaternion.Euler(5f, 10f, 15f);
            refLeaf.m_LocalScale = Vector3.one;
            refLeaf.MarkChanged();

            // Batched writes
            Span<byte> dirtyMarks = stackalloc byte[64];
            var batch = new Transform.AnimatedDirtyBatch(dirtyMarks);
            try
            {
                batRoot.m_LocalPosition = newPos;
                batRoot.m_LocalRotation = newRot;
                batRoot.m_LocalScale = newScale;
                batch.Mark(batRoot);

                batLeaf.m_LocalPosition = leafLocalPos;
                batLeaf.m_LocalRotation = Quaternion.Euler(5f, 10f, 15f);
                batLeaf.m_LocalScale = Vector3.one;
                batch.Mark(batLeaf);
            }
            finally
            {
                batch.Flush();
            }

            Assert.True(batMid.hasChanged && batLeaf.hasChanged && batSib.hasChanged);
            Assert.Equal(refMid.position.x, batMid.position.x, 5);
            Assert.Equal(refMid.position.y, batMid.position.y, 5);
            Assert.Equal(refMid.position.z, batMid.position.z, 5);
            Assert.Equal(refLeaf.position.x, batLeaf.position.x, 5);
            Assert.Equal(refLeaf.position.y, batLeaf.position.y, 5);
            Assert.Equal(refLeaf.position.z, batLeaf.position.z, 5);
            Assert.Equal(refSib.position.x, batSib.position.x, 5);
            Assert.Equal(refSib.position.y, batSib.position.y, 5);
            Assert.Equal(refSib.position.z, batSib.position.z, 5);

            // 2. Control: plain Transform parent with a RectTransform descendant must still
            //    propagate dirty state to the RectTransform and update its world corners.
            var mixRoot = Track(new GameObject("MixRoot")).transform;
            var rectGo = new GameObject("MixRect", typeof(RectTransform));
            var rect = rectGo.GetComponent<RectTransform>();
            rect.SetParent(mixRoot, false);
            rect.sizeDelta = new Vector2(100f, 50f);
            var cornersBefore = new Vector3[4];
            rect.GetWorldCorners(cornersBefore);

            var mixBatch = new Transform.AnimatedDirtyBatch(dirtyMarks);
            try
            {
                mixRoot.m_LocalPosition = new Vector3(10f, 20f, 0f);
                mixRoot.m_LocalRotation = Quaternion.identity;
                mixRoot.m_LocalScale = Vector3.one;
                mixBatch.Mark(mixRoot);
            }
            finally
            {
                mixBatch.Flush();
            }
            var cornersAfter = new Vector3[4];
            rect.GetWorldCorners(cornersAfter);
            Assert.Equal(cornersBefore[0].x + 10f, cornersAfter[0].x, 4);
            Assert.Equal(cornersBefore[0].y + 20f, cornersAfter[0].y, 4);

            // 3. Edge cases: zero scale & NaN localPosition inside a batch must not throw or poison siblings.
            var edgeBatch = new Transform.AnimatedDirtyBatch(dirtyMarks);
            try
            {
                batMid.m_LocalPosition = new Vector3(float.NaN, 1f, 0f);
                batMid.m_LocalRotation = Quaternion.identity;
                batMid.m_LocalScale = Vector3.zero;
                edgeBatch.Mark(batMid);

                batSib.m_LocalPosition = new Vector3(2f, 3f, 4f);
                batSib.m_LocalRotation = Quaternion.identity;
                batSib.m_LocalScale = Vector3.one;
                edgeBatch.Mark(batSib);
            }
            finally
            {
                edgeBatch.Flush();
            }
            Assert.True(float.IsNaN(batMid.position.x));
            Assert.True(float.IsFinite(batSib.position.x) && float.IsFinite(batSib.position.y) && float.IsFinite(batSib.position.z));
        }

        [Fact]
        public void CanvasUI_PrepareCanvasMesh_TransformOnlyVsColorAndLutBitExactness()
        {
            var mesh = Track(CreateUiQuadMesh(2, 100f, 40f, 0f));
            var rootGo = Track(new GameObject("PrepCanvasRoot", typeof(RectTransform), typeof(Canvas)));
            var rootCanvas = rootGo.GetComponent<Canvas>();
            rootCanvas.renderMode = RenderMode.ScreenSpaceOverlay;
            var childGo = new GameObject("PrepElem", typeof(RectTransform), typeof(CanvasRenderer));
            var childRt = childGo.GetComponent<RectTransform>();
            childRt.SetParent(rootGo.transform, false);
            childRt.anchoredPosition = new Vector2(12f, -8f);
            var cr = childGo.GetComponent<CanvasRenderer>();
            cr.SetMesh(mesh);

            var tint = new Color(0.73f, 0.41f, 0.89f, 0.65f);
            var rootFromWorld = rootGo.transform.worldToLocalMatrix;

            // Initial build: full dirty upload required.
            var prepared = cr.PrepareCanvasMesh(tint, convertToLinear: true, childRt, rootGo.transform, in rootFromWorld, rootGo.transform.m_Version, SceneRegistry.HierarchyRevision, rootIsIdentity: false);
            Assert.True(prepared.m_Dirty);

            // Verify LUT-based linear & float tables match scalar reference bit-for-bit across all 256 byte values.
            for (int b = 0; b < 256; b++)
            {
                Assert.Equal(
                    BitConverter.SingleToInt32Bits(b / 255f),
                    BitConverter.SingleToInt32Bits(CanvasRenderer.s_ByteToFloat[b]));
                Assert.Equal(
                    BitConverter.SingleToInt32Bits(Mathf.GammaToLinearSpace(b / 255f)),
                    BitConverter.SingleToInt32Bits(CanvasRenderer.s_ByteToLinear[b]));
            }
            // Verify prepared mesh vertex colors match scalar VertexColors.Byte reference for Linear path.
            for (int i = 0; i < mesh.m_Colors.Length; i++)
            {
                var sc = mesh.m_Colors[i];
                float lr = Mathf.GammaToLinearSpace(sc.r / 255f) * Mathf.GammaToLinearSpace(tint.r);
                float lg = Mathf.GammaToLinearSpace(sc.g / 255f) * Mathf.GammaToLinearSpace(tint.g);
                float lb = Mathf.GammaToLinearSpace(sc.b / 255f) * Mathf.GammaToLinearSpace(tint.b);
                byte er = VertexColors.Byte(lr);
                byte eg = VertexColors.Byte(lg);
                byte eb = VertexColors.Byte(lb);
                byte ea = VertexColors.Byte((sc.a / 255f) * tint.a);
                Assert.Equal(new Color32(er, eg, eb, ea), prepared.m_Colors[i]);
            }

            // Simulate GPU full upload having completed so transform-only fast path is eligible.
            var fullUploadedField = typeof(Mesh).GetField("m_FullUploadedVertexCount", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            var deformedOnlyField = typeof(Mesh).GetField("m_DeformedOnlyDirty", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            Assert.NotNull(fullUploadedField);
            Assert.NotNull(deformedOnlyField);
            prepared.m_Dirty = false;
            fullUploadedField!.SetValue(prepared, prepared.m_Vertices.Length);
            deformedOnlyField!.SetValue(prepared, false);

            var colorsBefore = (Color32[])prepared.m_Colors.Clone();

            // 1. Transform-only mutation: should update positions and set m_DeformedOnlyDirty (with m_Dirty=true so Sync sends DEFORMED_ONLY).
            childRt.anchoredPosition = new Vector2(45f, 19f);
            var preparedMoved = cr.PrepareCanvasMesh(tint, convertToLinear: true, childRt, rootGo.transform, in rootFromWorld, rootGo.transform.m_Version, SceneRegistry.HierarchyRevision, rootIsIdentity: false);
            Assert.Same(prepared, preparedMoved);
            Assert.True(prepared.m_Dirty);
            Assert.True((bool)deformedOnlyField.GetValue(prepared)!);
            var expectedM = rootFromWorld * childRt.localToWorldMatrix;
            for (int i = 0; i < mesh.m_Vertices.Length; i++)
            {
                var expV = expectedM.MultiplyPoint3x4(mesh.m_Vertices[i]);
                Assert.Equal(expV.x, prepared.m_Vertices[i].x, 4);
                Assert.Equal(expV.y, prepared.m_Vertices[i].y, 4);
                Assert.Equal(expV.z, prepared.m_Vertices[i].z, 4);
                Assert.Equal(colorsBefore[i], prepared.m_Colors[i]);
            }

            // 2. Color-only mutation on unchanged transform: must trigger full dirty upload and update colors.
            var newTint = new Color(0.25f, 0.9f, 0.5f, 0.4f);
            cr.PrepareCanvasMesh(newTint, convertToLinear: false, childRt, rootGo.transform, in rootFromWorld, rootGo.transform.m_Version, SceneRegistry.HierarchyRevision, rootIsIdentity: false);
            Assert.True(prepared.m_Dirty);
            Assert.False((bool)deformedOnlyField.GetValue(prepared)!);
            for (int i = 0; i < mesh.m_Colors.Length; i++)
            {
                var sc = mesh.m_Colors[i];
                byte er = VertexColors.Byte((sc.r / 255f) * newTint.r);
                byte eg = VertexColors.Byte((sc.g / 255f) * newTint.g);
                byte eb = VertexColors.Byte((sc.b / 255f) * newTint.b);
                byte ea = VertexColors.Byte((sc.a / 255f) * newTint.a);
                Assert.Equal(new Color32(er, eg, eb, ea), prepared.m_Colors[i]);
            }

            // 3. Switching mesh to a different vertex count resets full-dirty state.
            prepared.m_Dirty = false;
            var largerMesh = Track(CreateUiQuadMesh(4, 100f, 40f, 0f));
            cr.SetMesh(largerMesh);
            var preparedLarger = cr.PrepareCanvasMesh(newTint, convertToLinear: false, childRt, rootGo.transform, in rootFromWorld, rootGo.transform.m_Version, SceneRegistry.HierarchyRevision, rootIsIdentity: false);
            Assert.Equal(largerMesh.m_Vertices.Length, preparedLarger.m_Vertices.Length);
            Assert.True(preparedLarger.m_Dirty);
        }

        sealed class DimensionsChangeRecorder : MonoBehaviour
        {
            public int Count;
            void OnRectTransformDimensionsChange() => Count++;
        }

        [Fact]
        public void CanvasUI_ParentRootCache_ClippingMaterialCache_AndRectDimensionsInvalidation()
        {
            // 1. Canvas parent/root cache must invalidate on reparenting and detaching.
            var rootA = Track(new GameObject("CanvasRootA", typeof(RectTransform), typeof(Canvas)));
            var canvasA = rootA.GetComponent<Canvas>();
            canvasA.renderMode = RenderMode.ScreenSpaceOverlay;

            var rootB = Track(new GameObject("CanvasRootB", typeof(RectTransform), typeof(Canvas)));
            var canvasB = rootB.GetComponent<Canvas>();
            canvasB.renderMode = RenderMode.ScreenSpaceOverlay;

            var subGo = new GameObject("SubCanvas", typeof(RectTransform), typeof(Canvas));
            subGo.transform.SetParent(rootA.transform, false);
            var subCanvas = subGo.GetComponent<Canvas>();
            subCanvas.overrideSorting = true;

            Assert.Same(canvasA, subCanvas.rootCanvas);
            // Warm cache read
            Assert.Same(canvasA, subCanvas.rootCanvas);

            // Reparent to rootB -> cache must invalidate
            subGo.transform.SetParent(rootB.transform, false);
            Assert.Same(canvasB, subCanvas.rootCanvas);

            // Disabling parent canvas / toggling ancestor active state must invalidate cache
            canvasB.enabled = false;
            Assert.Same(canvasB, subCanvas.rootCanvas);
            rootB.SetActive(false);
            Assert.Same(subCanvas, subCanvas.rootCanvas);
            rootB.SetActive(true);
            canvasB.enabled = true;
            Assert.Same(canvasB, subCanvas.rootCanvas);

            // Detach to top-level -> subCanvas is now its own root
            subGo.transform.SetParent(null, false);
            Track(subGo);
            Assert.Same(subCanvas, subCanvas.rootCanvas);

            // Detached (HideAndDontSave) hierarchy does not bump SceneRegistry.HierarchyRevision on reparenting,
            // so Canvas.rootCanvas must bypass caching and never return a stale root across reparenting.
            var detachedRootA = Track(new GameObject("DetachedCanvasA", typeof(RectTransform), typeof(Canvas)) { hideFlags = HideFlags.HideAndDontSave });
            var detachedRootB = Track(new GameObject("DetachedCanvasB", typeof(RectTransform), typeof(Canvas)) { hideFlags = HideFlags.HideAndDontSave });
            var detachedSub = new GameObject("DetachedSub", typeof(RectTransform), typeof(Canvas)) { hideFlags = HideFlags.HideAndDontSave };
            Assert.True(SceneRegistry.IsDetached(detachedRootA.m_Scene));
            detachedSub.transform.SetParent(detachedRootA.transform, false);
            var detachedSubCanvas = detachedSub.GetComponent<Canvas>();
            Assert.Same(detachedRootA.GetComponent<Canvas>(), detachedSubCanvas.rootCanvas);
            long revBeforeReparent = SceneRegistry.HierarchyRevision;
            detachedSub.transform.SetParent(detachedRootB.transform, false);
            Assert.Equal(revBeforeReparent, SceneRegistry.HierarchyRevision);
            Assert.Same(detachedRootB.GetComponent<Canvas>(), detachedSubCanvas.rootCanvas);

            // 2. CanvasRenderer clipping material cache invalidates on clip toggle, material mutation,
            //    destroyed cached variant, and parent material variant reparenting.
            var uiShader = Shader.Create("Tests/AnimParticlesUiPerf/ClipUI", 3000);
            var baseMat = Track(new Material(uiShader) { name = "ClipBase", m_Handle = 9910 });
            var childMat = Track(new Material(uiShader) { name = "ClipChild", m_Handle = 9911, parent = baseMat });
            typeof(Material).GetProperty("m_InheritKeywords", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!.SetValue(childMat, true);
            var crGo = Track(new GameObject("ClipElem", typeof(RectTransform), typeof(CanvasRenderer)));
            var cr = crGo.GetComponent<CanvasRenderer>();

            var matUnclipped = cr.CanvasMaterial(baseMat);
            Assert.Same(baseMat, matUnclipped);

            cr.EnableRectClipping(new Rect(0f, 0f, 100f, 100f));
            var matClipped = cr.CanvasMaterial(baseMat);
            Assert.NotSame(baseMat, matClipped);
            Assert.True(matClipped.IsKeywordEnabled("UNITY_UI_CLIP_RECT"));
            // Repeated lookup returns cached variant
            Assert.Same(matClipped, cr.CanvasMaterial(baseMat));

            // Destroying the cached clip variant must invalidate and regenerate a live variant
            Object.DestroyImmediate(matClipped);
            var matClippedRebuilt = cr.CanvasMaterial(baseMat);
            Assert.NotNull(matClippedRebuilt);
            Assert.False(matClippedRebuilt.m_Destroyed);
            Assert.NotSame(matClipped, matClippedRebuilt);
            Assert.True(matClippedRebuilt.IsKeywordEnabled("UNITY_UI_CLIP_RECT"));

            // Disabling clipping restores base material
            cr.DisableRectClipping();
            Assert.Same(baseMat, cr.CanvasMaterial(baseMat));

            // Inherited material reflects parent keyword changes (HasParent bypasses stale version)
            var matChild1 = cr.CanvasMaterial(childMat);
            Assert.Same(childMat, matChild1);
            baseMat.EnableKeyword("UNITY_UI_CLIP_RECT");
            var matChild2 = cr.CanvasMaterial(childMat);
            Assert.NotSame(childMat, matChild2);
            Assert.False(matChild2.IsKeywordEnabled("UNITY_UI_CLIP_RECT"));

            // Material.parent reparenting to a different renderQueue must bump CanvasSystem.s_VisualVersion
            var lowQueueParent = Track(new Material(uiShader) { name = "LowQ", renderQueue = 2000 });
            int visualVerBefore = CanvasSystem.s_VisualVersion;
            childMat.parent = lowQueueParent;
            Assert.NotEqual(visualVerBefore, CanvasSystem.s_VisualVersion);
            Assert.Equal(2000, childMat.RenderQueueInternal());

            // 3. RectTransform fast-path dirty propagation notifies stretched child of dimension changes.
            var parentRtGo = Track(new GameObject("ParentRt", typeof(RectTransform)));
            var parentRt = parentRtGo.GetComponent<RectTransform>();
            parentRt.sizeDelta = new Vector2(200f, 100f);

            var childRtGo = new GameObject("ChildRt", typeof(RectTransform));
            var childRt = childRtGo.GetComponent<RectTransform>();
            childRt.SetParent(parentRt, false);
            childRt.anchorMin = Vector2.zero;
            childRt.anchorMax = Vector2.one;
            childRt.sizeDelta = Vector2.zero;
            var rec = childRtGo.AddComponent<DimensionsChangeRecorder>();
            rec.Count = 0;

            // Moving anchoredPosition only: child dimensions do not change
            parentRt.anchoredPosition = new Vector2(50f, 25f);
            Assert.Equal(0, rec.Count);

            // Resizing parent sizeDelta: stretched child dimensions MUST change and notify
            parentRt.sizeDelta = new Vector2(320f, 180f);
            Assert.True(rec.Count >= 1);
            Assert.Equal(320f, childRt.rect.width, 3);
            Assert.Equal(180f, childRt.rect.height, 3);
        }

        [Fact]
        public void SkinnedMeshRenderer_StaticRigCache_SkipsSteadyAndInvalidatesOnBonesOrRootReassign()
        {
            const int BoneCount = 6;
            const int VertCount = 64;

            var rootA = Track(new GameObject("SkinStaticRootA"));
            var rootB = Track(new GameObject("SkinStaticRootB"));
            rootB.transform.position = new Vector3(10f, 0f, 0f);
            var peerGo = Track(new GameObject("SkinStaticPeer"));

            Transform[] BuildRig(Transform parent, Vector3 rootOffset, out Matrix4x4[] bindposes)
            {
                var bones = new Transform[BoneCount];
                bindposes = new Matrix4x4[BoneCount];
                for (int b = 0; b < BoneCount; b++)
                {
                    var go = new GameObject($"RigBone_{b}");
                    go.transform.SetParent(b == 0 ? parent : bones[b - 1], false);
                    go.transform.localPosition = b == 0 ? rootOffset : new Vector3(0f, 0.25f, 0f);
                    bones[b] = go.transform;
                    bindposes[b] = bones[b].worldToLocalMatrix * parent.localToWorldMatrix;
                }
                return bones;
            }

            var rigA = BuildRig(rootA.transform, Vector3.zero, out var bindposesA);
            var rigB = BuildRig(rootB.transform, new Vector3(5f, 2f, -3f), out _);
            var rigPeer = BuildRig(peerGo.transform, Vector3.zero, out _);
            var sharedMesh = Track(BuildSkinnedCharacterMesh(VertCount, BoneCount, bindposesA));

            // Pre-create a second rootBone transform BEFORE frame 1 so assigning it does NOT bump TopologyVersion!
            var altRootGo = Track(new GameObject("AltRootBone"));
            altRootGo.transform.position = new Vector3(0f, 4f, 0f);

            var smr = rootA.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = sharedMesh;
            smr.bones = rigA;
            smr.rootBone = rigA[0];

            var peer = peerGo.AddComponent<SkinnedMeshRenderer>();
            peer.sharedMesh = sharedMesh;
            peer.bones = rigPeer;
            peer.rootBone = rigPeer[0];

            var batch = new[] { smr, peer };
            var skinnedField = typeof(SkinnedMeshRenderer).GetField("m_Skinned", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
            Assert.NotNull(skinnedField);

            // Frame 1: initial batched skin populates m_Skinned and records bone versions.
            Time.s_FrameCount++;
            SkinnedMeshRenderer.SkinBatch(batch);
            var skinnedMesh = (Mesh)skinnedField!.GetValue(smr)!;
            Assert.NotNull(skinnedMesh);
            int posVerFrame1 = skinnedMesh.m_PositionsVersion;

            // Frame 2: steady static rig MUST hit CheckStaticBoneVersions and skip re-skinning!
            Time.s_FrameCount++;
            SkinnedMeshRenderer.SkinBatch(batch);
            Assert.Equal(posVerFrame1, skinnedMesh.m_PositionsVersion);

            var bakedBefore = Track(new Mesh());
            smr.BakeMesh(bakedBefore);
            var v0Before = bakedBefore.m_Vertices[0];

            // Frame 3: reassign bones to pre-existing rigB (TopologyVersion unchanged, identical slot versions!)
            // MUST invalidate static cache, re-skin, and move vertices.
            smr.bones = rigB;
            Time.s_FrameCount++;
            SkinnedMeshRenderer.SkinBatch(batch);
            int posVerFrame3 = skinnedMesh.m_PositionsVersion;
            Assert.True(posVerFrame3 > posVerFrame1, "reassigning bones must invalidate static skin cache");

            var bakedAfterBones = Track(new Mesh());
            smr.BakeMesh(bakedAfterBones);
            Assert.True((bakedAfterBones.m_Vertices[0] - v0Before).sqrMagnitude > 1f);

            // Frame 4: steady again on rigB -> hits static skip path.
            Time.s_FrameCount++;
            SkinnedMeshRenderer.SkinBatch(batch);
            Assert.Equal(posVerFrame3, skinnedMesh.m_PositionsVersion);

            // Frame 5: reassign rootBone to pre-existing altRootGo (TopologyVersion unchanged!)
            // MUST invalidate static cache and re-skin into the new root space.
            smr.rootBone = altRootGo.transform;
            Time.s_FrameCount++;
            SkinnedMeshRenderer.SkinBatch(batch);
            Assert.True(skinnedMesh.m_PositionsVersion > posVerFrame3, "reassigning rootBone must invalidate static skin cache");
        }
    }
}
