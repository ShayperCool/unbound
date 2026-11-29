using System;
using System.Collections.Generic;
using Unity.Profiling;
using Unity.Profiling.Editor;
using UnityEditor.Profiling;
using UnityEditor.VFX;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.VFX;
using Xunit;

namespace UnityEngine.Tests
{
    public class VfxProfTests
    {
        [Fact]
        public void VfxManager_BatchAndSettings()
        {
            uint origCap = VFXManager.maxCapacity;
            uint origLife = VFXManager.batchEmptyLifetime;
            bool origScene = VFXManager.renderInSceneView;
            try
            {
                Assert.Equal(100000000u, origCap);
                Assert.Equal(300u, origLife);
                Assert.True(origScene);
                Assert.Equal("", VFXManager.renderPipeSettingsPath);

                VFXManager.maxCapacity = 50000u;
                VFXManager.batchEmptyLifetime = 120u;
                VFXManager.renderInSceneView = false;
                Assert.Equal(50000u, VFXManager.maxCapacity);
                Assert.Equal(120u, VFXManager.batchEmptyLifetime);
                Assert.False(VFXManager.renderInSceneView);
            }
            finally
            {
                VFXManager.maxCapacity = origCap;
                VFXManager.batchEmptyLifetime = origLife;
                VFXManager.renderInSceneView = origScene;
            }

            Assert.Throws<ArgumentNullException>(() => VFXManager.GetBatchedEffectInfo(null));
            Assert.Throws<ArgumentNullException>(() => VFXManager.GetBatchedEffectInfos(null));
            var list = new List<VFXBatchedEffectInfo> { default };
            VFXManager.GetBatchedEffectInfos(list);
            Assert.Empty(list);
            VFXManager.FlushEmptyBatches();
        }

        [Fact]
        public void VisualEffect_ProfilingAndMarkers()
        {
            var go = new GameObject("VfxProfTest");
            var vfx = go.AddComponent<VisualEffect>();
            try
            {
                Assert.True(vfx.IsRegisteredForProfiling());
                vfx.RegisterForProfiling();
                Assert.True(vfx.IsRegisteredForProfiling());
                vfx.UnregisterForProfiling();
                Assert.False(vfx.IsRegisteredForProfiling());
                vfx.RecreateData();

                Assert.Throws<ArgumentException>(() => vfx.GetCPUEffectMarkerName(0));
                Assert.Throws<ArgumentException>(() => vfx.GetCPUEffectMarkerName(VisualEffect.VFXCPUEffectMarkers.FullUpdate));
                Assert.Throws<ArgumentException>(() => vfx.GetCPUSystemMarkerName("SysA"));
                Assert.Throws<ArgumentException>(() => vfx.GetGPUTaskMarkerName("SysA", 0));
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
            }

            bool origRb = VisualEffectUtility.renderBounds;
            try
            {
                VisualEffectUtility.renderBounds = !origRb;
                Assert.Equal(!origRb, VisualEffectUtility.renderBounds);
            }
            finally
            {
                VisualEffectUtility.renderBounds = origRb;
            }
        }

        [Fact]
        public void VfxExpressionMeshAndTexture_MatchMeasuredLayoutAndColor()
        {
            var mesh = new Mesh
            {
                vertices = new[] { new Vector3(1f, 2f, 3f), new Vector3(4f, 5f, 6f), new Vector3(7f, 8f, 9f) },
                normals = new[] { Vector3.up, Vector3.right, Vector3.forward },
                uv = new[] { new Vector2(0.25f, 0.75f), new Vector2(0.5f, 1f), new Vector2(0f, 0f) },
                colors = new[] { new Color(0.2f, 0.4f, 0.6f, 0.8f), Color.white, Color.black },
                triangles = new[] { 0, 2, 1 },
            };
            try
            {
                Assert.Equal(3u, VFXExpressionMesh.GetVertexCount(mesh));
                Assert.Equal(0u, VFXExpressionMesh.GetIndexFormat(mesh));
                Assert.Equal(3u, VFXExpressionMesh.GetIndexCount(mesh));
                Assert.Equal(2u, VFXExpressionMesh.GetIndex(mesh, 1u, 0u));

                uint stride = VFXExpressionMesh.GetVertexStride(mesh, 0u);
                uint posOff = VFXExpressionMesh.GetChannelOffset(mesh, 0u);
                uint posInfos = VFXExpressionMesh.GetChannelInfos(mesh, 0u);
                uint colOff = VFXExpressionMesh.GetChannelOffset(mesh, 3u);
                uint colInfos = VFXExpressionMesh.GetChannelInfos(mesh, 3u);
                uint uvOff = VFXExpressionMesh.GetChannelOffset(mesh, 4u);
                uint uvInfos = VFXExpressionMesh.GetChannelInfos(mesh, 4u);

                Assert.Equal(12u, stride);
                Assert.Equal(768u, posInfos);
                Assert.Equal(1024u, colInfos);
                Assert.Equal(512u, uvInfos);
                Assert.Equal(uint.MaxValue, VFXExpressionMesh.GetChannelInfos(mesh, 7u));

                Assert.Equal(new Vector3(4f, 5f, 6f), VFXExpressionMesh.GetFloat3(mesh, stride + posOff, posInfos));
                Assert.Equal(new Vector2(0.25f, 0.75f), VFXExpressionMesh.GetFloat2(mesh, uvOff, uvInfos));
                var c0 = VFXExpressionMesh.GetColor(mesh, colOff, colInfos);
                Assert.Equal(3f, Mathf.Round(c0.x * 100f));
                Assert.Equal(13f, Mathf.Round(c0.y * 100f));
                Assert.Equal(32f, Mathf.Round(c0.z * 100f));
                Assert.Equal(80f, Mathf.Round(c0.w * 100f));

                Assert.Equal(0u, VFXExpressionMesh.GetVertexCount(null));
                Assert.Equal(0u, VFXExpressionMesh.GetIndexCount(null));
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(mesh);
            }

            var tRgba = new Texture2D(2, 2, TextureFormat.RGBA32, false);
            var tFloat = new Texture2D(2, 2, TextureFormat.RGBAFloat, false);
            var t3d = new Texture3D(2, 2, 2, TextureFormat.RGBA32, false);
            var tCube = new Cubemap(2, TextureFormat.RGBA32, false);
            var tDestroyed = new Texture2D(2, 2, TextureFormat.RGBA32, false);
            UnityEngine.Object.DestroyImmediate(tDestroyed);
            var rtUnorm = new RenderTexture(4, 4, 0, GraphicsFormat.R8G8B8A8_UNorm);
            var rtDepth = new RenderTexture(4, 4, 24, GraphicsFormat.None);
            try
            {
                Assert.Equal((uint)TextureFormat.RGBA32, VFXExpressionTexture.GetTextureFormat(tRgba));
                Assert.Equal((uint)TextureFormat.RGBAFloat, VFXExpressionTexture.GetTextureFormat(tFloat));
                Assert.Equal((uint)TextureFormat.RGBA32, VFXExpressionTexture.GetTextureFormat(t3d));
                Assert.Equal((uint)TextureFormat.RGBA32, VFXExpressionTexture.GetTextureFormat(tCube));
                Assert.Equal(uint.MaxValue, VFXExpressionTexture.GetTextureFormat(tDestroyed));
                Assert.Equal(uint.MaxValue, VFXExpressionTexture.GetTextureFormat(rtUnorm));
                Assert.Equal(uint.MaxValue, VFXExpressionTexture.GetTextureFormat(rtDepth));
                Assert.Equal(uint.MaxValue, VFXExpressionTexture.GetTextureFormat(null));
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(tRgba);
                UnityEngine.Object.DestroyImmediate(tFloat);
                UnityEngine.Object.DestroyImmediate(t3d);
                UnityEngine.Object.DestroyImmediate(tCube);
                UnityEngine.Object.DestroyImmediate(rtUnorm);
                UnityEngine.Object.DestroyImmediate(rtDepth);
            }
        }

        [Fact]
        public void ProfilerDescriptorsAndSelection_MatchMeasuredBehavior()
        {
            var c1 = new ProfilerCounterDescriptor("MyCounter", "Scripts");
            Assert.Equal("MyCounter", c1.Name);
            Assert.Equal("Scripts", c1.CategoryName);
            Assert.Equal("MyCounter (Scripts)", c1.ToString());

            var c2 = new ProfilerCounterDescriptor("DrawCalls", ProfilerCategory.Render);
            Assert.Equal("DrawCalls", c2.Name);
            Assert.Equal("Render", c2.CategoryName);

            var attrDefault = new ProfilerModuleMetadataAttribute("Default Module");
            Assert.Equal("Profiler.Custom", attrDefault.IconPath);
            Assert.Throws<ArgumentNullException>(() => new ProfilerModuleMetadataAttribute("X", null));
            Assert.Throws<ArgumentException>(() => new ProfilerModuleMetadataAttribute("X", typeof(object)));

            var attr = new ProfilerModuleMetadataAttribute("Custom Module") { IconPath = "Icons/Test.png" };
            Assert.Equal("Custom Module", attr.DisplayName);
            Assert.Equal("Icons/Test.png", attr.IconPath);

            Assert.True(ProfilerModuleChartType.StackedArea.IsStackedChartType());
            Assert.True(ProfilerModuleChartType.StackedTimeArea.IsStackedChartType());
            Assert.False(ProfilerModuleChartType.Line.IsStackedChartType());

            var sel1 = new ProfilerTimeSampleSelection(5, null, "Main Thread", 1234UL, 7, "MySample");
            Assert.Equal(5, sel1.frameIndex);
            Assert.Equal("", sel1.threadGroupName);
            Assert.Equal("Main Thread", sel1.threadName);
            Assert.Equal(1234UL, sel1.threadId);
            Assert.Equal(7, sel1.rawSampleIndex);
            Assert.Single(sel1.rawSampleIndices);
            Assert.Equal("MySample", sel1.sampleDisplayName);
            Assert.Null(sel1.markerNamePath);
            Assert.Null(sel1.markerIdPath);
            Assert.Equal(0, sel1.markerPathDepth);

            var sel2 = new ProfilerTimeSampleSelection(9, "", "Worker 0", 99UL, new[] { 3, 5, 8 }, "BatchSample");
            Assert.Equal(3, sel2.rawSampleIndex);
            Assert.Equal(new[] { 3, 5, 8 }, sel2.rawSampleIndices);

            var copy = new ProfilerTimeSampleSelection(sel2);
            Assert.Equal(9, copy.frameIndex);
            Assert.Equal(3, copy.rawSampleIndex);
            Assert.Equal("BatchSample", copy.sampleDisplayName);
            Assert.False(copy.frameIndexIsSafe);

            Assert.Throws<ArgumentOutOfRangeException>(() => new ProfilerTimeSampleSelection(-1, "", "Main", 0, 0));
            Assert.Throws<ArgumentNullException>(() => new ProfilerTimeSampleSelection(0, "", null, 0, 0));
            Assert.Throws<ArgumentException>(() => new ProfilerTimeSampleSelection(0, "", "", 0, 0));
            Assert.Throws<ArgumentOutOfRangeException>(() => new ProfilerTimeSampleSelection(0, "", "Main", 0, -1));
            Assert.Throws<ArgumentOutOfRangeException>(() => new ProfilerTimeSampleSelection(0, "", "Main", 0, new[] { 0, -2 }));
            Assert.Throws<ArgumentNullException>(() => new ProfilerTimeSampleSelection(0, "", "Main", 0, (IList<int>)null));
            Assert.Throws<ArgumentException>(() => new ProfilerTimeSampleSelection(0, "", "Main", 0, Array.Empty<int>()));
            Assert.Throws<ArgumentNullException>(() => new ProfilerTimeSampleSelection(null));
        }
    }
}
