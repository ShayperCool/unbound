using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor.VFX;
using UnityEngine.Rendering;
using UnityEngine.VFX;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Cloning <see cref="VisualEffect"/>, <see cref="VFXRenderer"/>, general
    /// <see cref="Renderer"/> settings and <see cref="Behaviour.enabled"/> via
    /// <see cref="Object.Instantiate"/> (Unity 6000.0.71f1, tests/projects/vfxclone).</summary>
    [Collection("Frames")]
    public sealed class VfxRendererCloneTests : IDisposable
    {
        readonly List<Object> m_Created = new List<Object>();

        T Track<T>(T obj) where T : Object
        {
            if (obj != null) m_Created.Add(obj);
            return obj;
        }

        public void Dispose()
        {
            for (int i = m_Created.Count - 1; i >= 0; i--)
                if (m_Created[i]) Object.DestroyImmediate(m_Created[i]);
            m_Created.Clear();
        }

        VisualEffectAsset MakeAssetWithOneOutput(out Material material)
        {
            var shader = Track(UnityEditor.ShaderUtil.CreateShaderAsset(
                "Shader \"Tests/VfxCloneMat\" { SubShader { Pass { } } }"));
            material = Track(new Material(shader) { name = "VfxCloneOutputMat" });
            var asset = Track(VisualEffectAsset.Create());
            var system = new VFXEditorSystemDesc
            {
                type = VFXSystemType.Particle,
                capacity = 4,
                name = "System",
                tasks = new[]
                {
                    new VFXEditorTaskDesc { type = VFXTaskType.ParticleQuadOutput },
                },
            };
            var data = VisualEffectResource.CompiledData(
                new VFXExpressionSheet(),
                new[] { system },
                Array.Empty<VFXEventDesc>(),
                Array.Empty<VFXGPUBufferDesc>(),
                Array.Empty<VFXCPUBufferDesc>(),
                Array.Empty<VFXTemporaryGPUBufferDesc>(),
                ShadowCastingMode.Off,
                MotionVectorGenerationMode.Camera,
                VFXInstancingDisabledReason.None,
                1u);
            data.Processors = new Object[][] { new Object[] { material } };
            data.Seal();
            asset.m_Data = data;
            return asset;
        }

        [Fact]
        public void InstantiateVfxClonesRendererPropertiesAndRemapsInternalProbeAnchor()
        {
            var asset = MakeAssetWithOneOutput(out var mat);
            var source = Track(new GameObject("SourceVfx"));
            var childAnchor = new GameObject("Anchor");
            childAnchor.transform.SetParent(source.transform, false);
            var childLppv = new GameObject("Lppv");
            childLppv.transform.SetParent(source.transform, false);

            var vfx = source.AddComponent<VisualEffect>();
            vfx.visualEffectAsset = asset;
            var ren = source.GetComponent<VFXRenderer>();
            ren.sortingLayerID = 1471039481;
            ren.sortingOrder = 95;
            ren.renderingLayerMask = 3u;
            ren.rendererPriority = 7;
            ren.lightProbeUsage = LightProbeUsage.BlendProbes;
            ren.reflectionProbeUsage = ReflectionProbeUsage.Simple;
            ren.allowOcclusionWhenDynamic = false;
            ren.staticShadowCaster = true;
            ren.smallMeshCulling = false;
            ren.probeAnchor = childAnchor.transform;
            ren.lightProbeProxyVolumeOverride = childLppv;

            // Active clone.
            var clone = Track(Object.Instantiate(source));
            var cloneVfx = clone.GetComponent<VisualEffect>();
            var cloneRen = clone.GetComponent<VFXRenderer>();
            Assert.True(cloneVfx.enabled);
            Assert.True(cloneRen.enabled);
            Assert.Equal(1471039481, cloneRen.sortingLayerID);
            Assert.Equal(95, cloneRen.sortingOrder);
            Assert.Equal(3u, cloneRen.renderingLayerMask);
            Assert.Equal(7, cloneRen.rendererPriority);
            Assert.Equal(LightProbeUsage.BlendProbes, cloneRen.lightProbeUsage);
            Assert.Equal(ReflectionProbeUsage.Simple, cloneRen.reflectionProbeUsage);
            Assert.False(cloneRen.allowOcclusionWhenDynamic);
            Assert.True(cloneRen.staticShadowCaster);
            Assert.False(cloneRen.smallMeshCulling);
            Assert.Same(clone.transform.Find("Anchor"), cloneRen.probeAnchor);
            Assert.NotSame(childAnchor.transform, cloneRen.probeAnchor);
            Assert.Same(clone.transform.Find("Lppv").gameObject, cloneRen.lightProbeProxyVolumeOverride);
            Assert.Single(cloneRen.sharedMaterials);
            Assert.Same(mat, cloneRen.sharedMaterials[0]);

            // Inactive clone (before OnEnable runs): keeps renderer properties and output materials.
            var holder = Track(new GameObject("InactiveHolder"));
            holder.SetActive(false);
            var inactive = Object.Instantiate(source, holder.transform);
            var inactiveVfx = inactive.GetComponent<VisualEffect>();
            var inactiveRen = inactive.GetComponent<VFXRenderer>();
            Assert.True(inactiveVfx.enabled);
            Assert.True(inactiveRen.enabled);
            Assert.Equal(1471039481, inactiveRen.sortingLayerID);
            Assert.Equal(95, inactiveRen.sortingOrder);
            Assert.Equal(7, inactiveRen.rendererPriority);
            Assert.Same(inactive.transform.Find("Anchor"), inactiveRen.probeAnchor);
            Assert.Single(inactiveRen.sharedMaterials);
            Assert.Same(mat, inactiveRen.sharedMaterials[0]);
        }

        [Fact]
        public void InstantiateVfxPreservesExternalProbeAnchorAndEnabledCoupling()
        {
            var asset = MakeAssetWithOneOutput(out _);
            var externalAnchor = Track(new GameObject("ExternalAnchor")).transform;

            // External probeAnchor stays pointing at the external transform.
            var source = Track(new GameObject("SceneSource"));
            var vfx = source.AddComponent<VisualEffect>();
            vfx.visualEffectAsset = asset;
            var ren = source.GetComponent<VFXRenderer>();
            ren.sortingLayerID = 1471039481;
            ren.sortingOrder = 5;
            ren.rendererPriority = -3;
            ren.probeAnchor = externalAnchor;

            var clone = Track(Object.Instantiate(source));
            var cloneRen = clone.GetComponent<VFXRenderer>();
            Assert.Same(externalAnchor, cloneRen.probeAnchor);
            Assert.Equal(-3, cloneRen.rendererPriority);
            Assert.Equal(5, cloneRen.sortingOrder);

            // Disabled VisualEffect + VFXRenderer stays disabled on clone while keeping materials.
            var disabledGo = Track(new GameObject("DisabledSource"));
            var dVfx = disabledGo.AddComponent<VisualEffect>();
            dVfx.visualEffectAsset = asset;
            var dRen = disabledGo.GetComponent<VFXRenderer>();
            dRen.sortingLayerID = 1471039481;
            dRen.sortingOrder = 42;
            dRen.rendererPriority = -5;
            dVfx.enabled = false;
            dRen.enabled = false;

            var dClone = Track(Object.Instantiate(disabledGo));
            var dCloneVfx = dClone.GetComponent<VisualEffect>();
            var dCloneRen = dClone.GetComponent<VFXRenderer>();
            Assert.False(dCloneVfx.enabled);
            Assert.False(dCloneRen.enabled);
            Assert.Equal(42, dCloneRen.sortingOrder);
            Assert.Equal(-5, dCloneRen.rendererPriority);
            Assert.Single(dCloneRen.sharedMaterials);

            // Enabled VisualEffect with disabled VFXRenderer mirrors VisualEffect.enabled onto clone's VFXRenderer.
            var renOffGo = Track(new GameObject("RenOffSource"));
            var rVfx = renOffGo.AddComponent<VisualEffect>();
            rVfx.visualEffectAsset = asset;
            var rRen = renOffGo.GetComponent<VFXRenderer>();
            rRen.sortingOrder = 11;
            rRen.enabled = false;

            var rClone = Track(Object.Instantiate(renOffGo));
            Assert.True(rClone.GetComponent<VisualEffect>().enabled);
            Assert.True(rClone.GetComponent<VFXRenderer>().enabled);
            Assert.Equal(11, rClone.GetComponent<VFXRenderer>().sortingOrder);
        }

        [Fact]
        public void InstantiateMeshRendererAndDisabledBehaviourPreserveSerializedState()
        {
            var root = Track(new GameObject("MeshRoot"));
            var anchor = new GameObject("ProbeAnchor");
            anchor.transform.SetParent(root.transform, false);
            var mr = root.AddComponent<MeshRenderer>();
            mr.sortingLayerID = 1471039481;
            mr.sortingOrder = 12;
            mr.rendererPriority = 9;
            mr.allowOcclusionWhenDynamic = false;
            mr.staticShadowCaster = true;
            mr.smallMeshCulling = false;
            mr.probeAnchor = anchor.transform;
            var cam = root.AddComponent<Camera>();
            cam.enabled = false;

            var clone = Track(Object.Instantiate(root));
            var cloneMr = clone.GetComponent<MeshRenderer>();
            Assert.Equal(1471039481, cloneMr.sortingLayerID);
            Assert.Equal(12, cloneMr.sortingOrder);
            Assert.Equal(9, cloneMr.rendererPriority);
            Assert.False(cloneMr.allowOcclusionWhenDynamic);
            Assert.True(cloneMr.staticShadowCaster);
            Assert.False(cloneMr.smallMeshCulling);
            Assert.Same(clone.transform.Find("ProbeAnchor"), cloneMr.probeAnchor);
            Assert.NotSame(anchor.transform, cloneMr.probeAnchor);
            Assert.False(clone.GetComponent<Camera>().enabled);
        }
    }
}
