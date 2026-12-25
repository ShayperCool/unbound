using System;
using UnityEditor;
using UnityEngine;
using UnityEngine.AI;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class BuiltinInspectorSerializedFieldsTests
    {
        [Fact]
        public void SkinnedMeshRenderer_ExposesAndRoundTripsUnity6000InspectorFields()
        {
            var go = new GameObject("SkinnedChar");
            var boneGo = new GameObject("Hips");
            boneGo.transform.SetParent(go.transform);
            var anchorGo = new GameObject("Anchor");
            var mesh = new Mesh { name = "BodyMesh" };
            mesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
            mesh.AddBlendShapeFrame("Smile", 100f,
                new[] { Vector3.up * 0.1f, Vector3.up * 0.1f, Vector3.up * 0.1f }, null, null);
            mesh.AddBlendShapeFrame("Blink", 100f,
                new[] { Vector3.down * 0.1f, Vector3.down * 0.1f, Vector3.down * 0.1f }, null, null);

            try
            {
                var smr = go.AddComponent<SkinnedMeshRenderer>();
                smr.sharedMesh = mesh;

                using var so = new SerializedObject(smr);
                so.Update();

                var pQuality = so.FindProperty("m_Quality");
                var pOffscreen = so.FindProperty("m_UpdateWhenOffscreen");
                var pMotion = so.FindProperty("m_SkinnedMotionVectors");
                var pMesh = so.FindProperty("m_Mesh");
                var pRootBone = so.FindProperty("m_RootBone");
                var pBounds = so.FindProperty("m_AABB");
                var pWeights = so.FindProperty("m_BlendShapeWeights");
                var pMaterials = so.FindProperty("m_Materials");
                var pCast = so.FindProperty("m_CastShadows");
                var pRecv = so.FindProperty("m_ReceiveShadows");
                var pLightProbes = so.FindProperty("m_LightProbeUsage");
                var pReflProbes = so.FindProperty("m_ReflectionProbeUsage");
                var pAnchor = so.FindProperty("m_ProbeAnchor");
                var pMotionMode = so.FindProperty("m_MotionVectors");
                var pDynOcc = so.FindProperty("m_DynamicOccludee");
                var pLayerMask = so.FindProperty("m_RenderingLayerMask");

                Assert.NotNull(pQuality);
                Assert.NotNull(pOffscreen);
                Assert.NotNull(pMotion);
                Assert.NotNull(pMesh);
                Assert.NotNull(pRootBone);
                Assert.NotNull(pBounds);
                Assert.NotNull(pWeights);
                Assert.NotNull(pMaterials);
                Assert.NotNull(pCast);
                Assert.NotNull(pRecv);
                Assert.NotNull(pLightProbes);
                Assert.NotNull(pReflProbes);
                Assert.NotNull(pAnchor);
                Assert.NotNull(pMotionMode);
                Assert.NotNull(pDynOcc);
                Assert.NotNull(pLayerMask);

                Assert.Equal(2, pWeights.arraySize);
                Assert.Same(mesh, pMesh.objectReferenceValue);

                pQuality.intValue = (int)SkinQuality.Bone4;
                pOffscreen.boolValue = true;
                pMotion.boolValue = false;
                pRootBone.objectReferenceValue = boneGo.transform;
                pBounds.boundsValue = new Bounds(new Vector3(0f, 1f, 0f), new Vector3(1f, 2f, 0.8f));
                pWeights.GetArrayElementAtIndex(0).floatValue = 65.5f;
                pWeights.GetArrayElementAtIndex(1).floatValue = 25.0f;
                pCast.intValue = (int)ShadowCastingMode.TwoSided;
                pRecv.boolValue = false;
                pLightProbes.intValue = (int)LightProbeUsage.Off;
                pReflProbes.intValue = (int)ReflectionProbeUsage.Simple;
                pAnchor.objectReferenceValue = anchorGo.transform;
                pMotionMode.intValue = (int)MotionVectorGenerationMode.ForceNoMotion;
                pDynOcc.boolValue = false;
                pLayerMask.intValue = 3;

                Assert.True(so.ApplyModifiedPropertiesWithoutUndo());

                Assert.Equal(SkinQuality.Bone4, smr.quality);
                Assert.True(smr.updateWhenOffscreen);
                Assert.False(smr.skinnedMotionVectors);
                Assert.Same(boneGo.transform, smr.rootBone);
                Assert.Equal(new Vector3(0f, 1f, 0f), smr.localBounds.center);
                Assert.Equal(new Vector3(0.5f, 1f, 0.4f), smr.localBounds.extents);
                Assert.Equal(65.5f, smr.GetBlendShapeWeight(0), 2);
                Assert.Equal(25.0f, smr.GetBlendShapeWeight(1), 2);
                Assert.Equal(ShadowCastingMode.TwoSided, smr.shadowCastingMode);
                Assert.False(smr.receiveShadows);
                Assert.Equal(LightProbeUsage.Off, smr.lightProbeUsage);
                Assert.Equal(ReflectionProbeUsage.Simple, smr.reflectionProbeUsage);
                Assert.Same(anchorGo.transform, smr.probeAnchor);
                Assert.Equal(MotionVectorGenerationMode.ForceNoMotion, smr.motionVectorGenerationMode);
                Assert.False(smr.allowOcclusionWhenDynamic);
                Assert.Equal(3u, smr.renderingLayerMask);
            }
            finally
            {
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(anchorGo);
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void StandardBuiltinComponents_ExposeEditableSerializedProperties()
        {
            var go = new GameObject("BuiltinAudit");
            try
            {
                var rp = go.AddComponent<ReflectionProbe>();
                using (var so = new SerializedObject(rp))
                {
                    so.FindProperty("m_IntensityMultiplier").floatValue = 1.75f;
                    so.FindProperty("m_BoxProjection").boolValue = true;
                    so.FindProperty("m_Resolution").intValue = 256;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(1.75f, rp.intensity, 2);
                Assert.True(rp.boxProjection);
                Assert.Equal(256, rp.resolution);

                var lpg = go.AddComponent<LightProbeGroup>();
                using (var so = new SerializedObject(lpg))
                {
                    so.FindProperty("m_Dering").boolValue = false;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.False(lpg.dering);

                var anim = go.AddComponent<Animation>();
                using (var so = new SerializedObject(anim))
                {
                    so.FindProperty("m_PlayAutomatically").boolValue = false;
                    so.FindProperty("m_AnimatePhysics").boolValue = true;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.False(anim.playAutomatically);
                Assert.True(anim.animatePhysics);

                var cc = go.AddComponent<CharacterController>();
                using (var so = new SerializedObject(cc))
                {
                    so.FindProperty("m_SlopeLimit").floatValue = 52f;
                    so.FindProperty("m_StepOffset").floatValue = 0.45f;
                    so.FindProperty("m_Radius").floatValue = 0.6f;
                    so.FindProperty("m_Height").floatValue = 2.1f;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(52f, cc.slopeLimit, 2);
                Assert.Equal(0.45f, cc.stepOffset, 2);
                Assert.Equal(0.6f, cc.radius, 2);
                Assert.Equal(2.1f, cc.height, 2);

                var rb2d = go.AddComponent<Rigidbody2D>();
                using (var so = new SerializedObject(rb2d))
                {
                    so.FindProperty("m_BodyType").intValue = (int)RigidbodyType2D.Kinematic;
                    so.FindProperty("m_GravityScale").floatValue = 2.5f;
                    so.FindProperty("m_Mass").floatValue = 4.2f;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(RigidbodyType2D.Kinematic, rb2d.bodyType);
                Assert.Equal(2.5f, rb2d.gravityScale, 2);
                Assert.Equal(4.2f, rb2d.mass, 2);

                var box2d = go.AddComponent<BoxCollider2D>();
                using (var so = new SerializedObject(box2d))
                {
                    so.FindProperty("m_Size").vector2Value = new Vector2(3f, 4f);
                    so.FindProperty("m_EdgeRadius").floatValue = 0.25f;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(new Vector2(3f, 4f), box2d.size);
                Assert.Equal(0.25f, box2d.edgeRadius, 2);

                var circle2d = go.AddComponent<CircleCollider2D>();
                using (var so = new SerializedObject(circle2d))
                {
                    so.FindProperty("m_Radius").floatValue = 1.35f;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(1.35f, circle2d.radius, 2);

                var poly2d = go.AddComponent<PolygonCollider2D>();
                using (var so = new SerializedObject(poly2d))
                {
                    Assert.NotNull(so.FindProperty("m_Points"));
                    so.FindProperty("m_AutoTiling").boolValue = true;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.True(poly2d.autoTiling);

                var listener = go.AddComponent<AudioListener>();
                using (var so = new SerializedObject(listener))
                {
                    so.FindProperty("m_VelocityUpdateMode").intValue = (int)AudioVelocityUpdateMode.Fixed;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(AudioVelocityUpdateMode.Fixed, listener.velocityUpdateMode);

                var lr = go.AddComponent<LineRenderer>();
                using (var so = new SerializedObject(lr))
                {
                    so.FindProperty("m_Loop").boolValue = true;
                    so.FindProperty("m_WidthMultiplier").floatValue = 0.35f;
                    so.FindProperty("m_NumCornerVertices").intValue = 4;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.True(lr.loop);
                Assert.Equal(0.35f, lr.widthMultiplier, 2);
                Assert.Equal(4, lr.numCornerVertices);

                var trGo = new GameObject("TrailObj");
                try
                {
                    var tr = trGo.AddComponent<TrailRenderer>();
                    using (var so = new SerializedObject(tr))
                    {
                        so.FindProperty("m_Time").floatValue = 1.5f;
                        so.FindProperty("m_MinVertexDistance").floatValue = 0.2f;
                        so.FindProperty("m_Emitting").boolValue = false;
                        so.ApplyModifiedPropertiesWithoutUndo();
                    }
                    Assert.Equal(1.5f, tr.time, 2);
                    Assert.Equal(0.2f, tr.minVertexDistance, 2);
                    Assert.False(tr.emitting);
                }
                finally
                {
                    Object.DestroyImmediate(trGo);
                }

                var lod = go.AddComponent<LODGroup>();
                using (var so = new SerializedObject(lod))
                {
                    so.FindProperty("m_FadeMode").intValue = (int)LODFadeMode.CrossFade;
                    so.FindProperty("m_AnimateCrossFading").boolValue = true;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(LODFadeMode.CrossFade, lod.fadeMode);
                Assert.True(lod.animateCrossFading);

                var ps = go.AddComponent<ParticleSystem>();
                using (var so = new SerializedObject(ps))
                {
                    so.FindProperty("lengthInSec").floatValue = 8.5f;
                    so.FindProperty("looping").boolValue = false;
                    so.FindProperty("maxParticles").intValue = 250;
                    so.FindProperty("m_RateOverTime").floatValue = 35f;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(8.5f, ps.main.duration, 2);
                Assert.False(ps.main.loop);
                Assert.Equal(250, ps.main.maxParticles);
                Assert.Equal(35f, ps.emission.rateOverTimeMultiplier, 2);

                var agent = go.AddComponent<NavMeshAgent>();
                using (var so = new SerializedObject(agent))
                {
                    so.FindProperty("m_Speed").floatValue = 6.5f;
                    so.FindProperty("m_AngularSpeed").floatValue = 240f;
                    so.FindProperty("m_StoppingDistance").floatValue = 0.75f;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(6.5f, agent.speed, 2);
                Assert.Equal(240f, agent.angularSpeed, 2);
                Assert.Equal(0.75f, agent.stoppingDistance, 2);

                var terrain = go.AddComponent<Terrain>();
                using (var so = new SerializedObject(terrain))
                {
                    so.FindProperty("m_HeightmapPixelError").floatValue = 12f;
                    so.FindProperty("m_DrawInstanced").boolValue = true;
                    so.FindProperty("m_TreeDistance").floatValue = 1200f;
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
                Assert.Equal(12f, terrain.heightmapPixelError, 2);
                Assert.True(terrain.drawInstanced);
                Assert.Equal(1200f, terrain.treeDistance, 2);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }
    }
}
