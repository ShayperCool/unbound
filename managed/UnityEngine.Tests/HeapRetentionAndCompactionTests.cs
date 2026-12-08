using System;
using System.Runtime.CompilerServices;
using System.Text;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class HeapRetentionAndCompactionTests
    {
        sealed class DummyScriptedImporter : ScriptedImporter
        {
            public int CustomValue;
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        [Fact]
        public void GfxStreamTrimsOversizedBufferOnExplicitTrimAndHysteresis()
        {
            GfxStream.Flush();
            GfxStream.TrimOversizedBuffer();
            try
            {
                // Grow GfxStream.s_Buffer beyond the 4 MB hysteresis threshold.
                var bigPayload = new byte[5 * 1024 * 1024];
                GfxStream.BufferData(1, 0, bigPayload);
                GfxStream.Flush();
                Assert.True(GfxStream.BufferCapacityForTests > 4 * 1024 * 1024);

                // Control: flushes > 1 MB keep the buffer without thrashing/shrinking.
                var mediumPayload = new byte[1536 * 1024];
                int grownCapacity = GfxStream.BufferCapacityForTests;
                for (int i = 0; i < 6; i++)
                {
                    GfxStream.BufferData(1, 0, mediumPayload);
                    GfxStream.Flush();
                }
                Assert.Equal(grownCapacity, GfxStream.BufferCapacityForTests);

                // Hysteresis: 4 consecutive small flushes (<= 1 MB) shrink the buffer to 1 MB.
                var smallPayload = new byte[1024];
                for (int i = 0; i < 4; i++)
                {
                    GfxStream.BufferData(1, 0, smallPayload);
                    GfxStream.Flush();
                }
                Assert.Equal(1 * 1024 * 1024, GfxStream.BufferCapacityForTests);

                // Explicit TrimOversizedBuffer shrinks an idle >1 MB buffer immediately (e.g., post-boot).
                GfxStream.BufferData(1, 0, bigPayload);
                GfxStream.Flush();
                Assert.True(GfxStream.BufferCapacityForTests > 4 * 1024 * 1024);
                GfxStream.BufferData(1, 0, smallPayload);
                GfxStream.Flush();
                Assert.True(GfxStream.TrimOversizedBuffer());
                Assert.True(GfxStream.BufferCapacityForTests <= 1 * 1024 * 1024);
                Assert.False(GfxStream.TrimOversizedBuffer());
            }
            finally
            {
                GfxStream.Flush();
                GfxStream.TrimOversizedBuffer();
            }
        }

        [Fact]
        public void ShaderDeclarationsCompressedSourceListRoundTripsAndCompresses()
        {
            var list = new ShaderDeclarations.CompressedSourceList();
            var sb = new StringBuilder();
            for (int i = 0; i < 400; i++)
                sb.AppendLine($"float4 frag_{i}(Varyings IN) : SV_Target {{ return SAMPLE_TEXTURE2D(_BaseMap, sampler_BaseMap, IN.uv) * _BaseColor; }}");
            string largeHlsl = sb.ToString();
            string shortHlsl = "// short pass";
            string unicodeHlsl = new string('λ', 200) + "\n// shader comment 日本語 " + largeHlsl;

            list.Add(null);
            list.Add(shortHlsl);
            list.Add(largeHlsl);
            list.Add(unicodeHlsl);

            Assert.Equal(4, list.Count);
            Assert.Null(list[0]);
            Assert.Equal(shortHlsl, list[1]);
            Assert.Equal(largeHlsl, list[2]);
            Assert.Equal(unicodeHlsl, list[3]);

            // Iteration (used by ShaderPasses.HasTangentChannelPass) preserves exact order and contents.
            int idx = 0;
            foreach (var code in list)
            {
                Assert.Equal(list[idx], code);
                idx++;
            }
            Assert.Equal(4, idx);

            // Compressed storage must be significantly smaller than uncompressed UTF-16.
            long rawUtf16Bytes = (shortHlsl.Length + largeHlsl.Length + unicodeHlsl.Length) * 2L;
            Assert.True(list.StoredBytesForTests() < rawUtf16Bytes / 4,
                $"expected >=4x compression, stored={list.StoredBytesForTests()} vs raw={rawUtf16Bytes}");
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheCleanTextureImporter(string path)
        {
            var imp = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            imp.m_AssetPath = path;
            imp.m_Settings = new YNode { Kind = YKind.Map, Keys = new[] { "isReadable" }, Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = "0" } } };
            AssetImporter.CacheForTests(path, imp);
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheDirtyTextureImporter(string path)
        {
            var imp = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            imp.m_AssetPath = path;
            imp.m_Settings = new YNode { Kind = YKind.Map, Keys = new[] { "isReadable" }, Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = "0" } } };
            AssetImporter.CacheForTests(path, imp);
            imp.Changed();
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheEditedPluginImporter(string path)
        {
            var imp = (PluginImporter)ObjectConstruction.CreateWithBacking(typeof(PluginImporter));
            imp.m_AssetPath = path;
            AssetImporter.CacheForTests(path, imp);
            imp.SetCompatibleWithPlatform("Android", true);
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheScriptedImporter(string path)
        {
            var imp = (DummyScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(DummyScriptedImporter));
            imp.m_AssetPath = path;
            imp.CustomValue = 77;
            AssetImporter.CacheForTests(path, imp);
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheAndMutateAfterDemotion(string path)
        {
            var imp = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            imp.m_AssetPath = path;
            imp.m_Settings = new YNode { Kind = YKind.Map, Keys = new[] { "isReadable" }, Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = "0" } } };
            AssetImporter.CacheForTests(path, imp);

            // Demote while clean, keeping live reference `imp`.
            AssetImporter.DemoteCleanCached();
            Assert.False(AssetImporter.IsStronglyCachedForTests(path));
            Assert.Same(imp, AssetImporter.TryGetCached(path));

            // Mutating a live weak-cached importer promotes it back to strong before `imp` leaves scope.
            EditorUtility.SetDirty(imp);
            Assert.True(AssetImporter.IsStronglyCachedForTests(path));
            return new WeakReference<AssetImporter>(imp);
        }

        [Fact]
        public void AssetImporterDemoteCleanCachedCollectsUnreferencedCleanAndPreservesEditedAndScripted()
        {
            const string cleanPath = "Assets/__O044_Clean.png";
            const string dirtyPath = "Assets/__O044_Dirty.png";
            const string pluginPath = "Assets/__O044_Plugin.dll";
            const string scriptedPath = "Assets/__O044_Custom.ext";
            const string promotedPath = "Assets/__O044_Promoted.png";
            try
            {
                var cleanWeak = CacheCleanTextureImporter(cleanPath);
                var dirtyWeak = CacheDirtyTextureImporter(dirtyPath);
                var pluginWeak = CacheEditedPluginImporter(pluginPath);
                var scriptedWeak = CacheScriptedImporter(scriptedPath);
                var promotedWeak = CacheAndMutateAfterDemotion(promotedPath);

                AssetImporter.DemoteCleanCached();

                Assert.False(AssetImporter.IsStronglyCachedForTests(cleanPath));
                Assert.True(AssetImporter.IsStronglyCachedForTests(dirtyPath));
                Assert.True(AssetImporter.IsStronglyCachedForTests(pluginPath));
                Assert.True(AssetImporter.IsStronglyCachedForTests(scriptedPath));
                Assert.True(AssetImporter.IsStronglyCachedForTests(promotedPath));

                // Force GC: unreferenced clean importer is collected; dirty, edited plugin,
                // ScriptedImporter, and promoted importers remain alive with edits intact.
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, true, true);
                GC.WaitForPendingFinalizers();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, true, true);

                Assert.False(cleanWeak.TryGetTarget(out _));
                Assert.Null(AssetImporter.TryGetCached(cleanPath));

                Assert.True(dirtyWeak.TryGetTarget(out var liveDirty));
                Assert.Same(liveDirty, AssetImporter.TryGetCached(dirtyPath));

                Assert.True(pluginWeak.TryGetTarget(out var livePlugin));
                Assert.Same(livePlugin, AssetImporter.TryGetCached(pluginPath));
                Assert.True(((PluginImporter)livePlugin).GetCompatibleWithPlatform("Android"));

                Assert.True(scriptedWeak.TryGetTarget(out var liveScripted));
                Assert.Same(liveScripted, AssetImporter.TryGetCached(scriptedPath));
                Assert.Equal(77, ((DummyScriptedImporter)liveScripted).CustomValue);

                Assert.True(promotedWeak.TryGetTarget(out var livePromoted));
                Assert.Same(livePromoted, AssetImporter.TryGetCached(promotedPath));

                // Second DemoteCleanCached sweeps dead weak entries cleanly.
                AssetImporter.DemoteCleanCached();
                Assert.Null(AssetImporter.TryGetCached(cleanPath));
            }
            finally
            {
                AssetImporter.Evict(cleanPath);
                AssetImporter.Evict(dirtyPath);
                AssetImporter.Evict(pluginPath);
                AssetImporter.Evict(scriptedPath);
                AssetImporter.Evict(promotedPath);
            }
        }

        [Fact]
        public void StartupCleanupPreservesLiveSceneObjectsAndOnlyDemotesImportersInPlayMode()
        {
            const string editModeImporterPath = "Assets/__O044_EditModeControl.png";
            const string playModeImporterPath = "Assets/__O044_PlayModeControl.png";
            var go = new GameObject("__O044_LiveSceneObject");
            try
            {
                var editWeak = CacheCleanTextureImporter(editModeImporterPath);
                // Control: EditMode startup cleanup must not demote cached importers.
                Unbound.Host.Game.FinishStartupMemoryCleanup(editMode: true);
                Assert.True(AssetImporter.IsStronglyCachedForTests(editModeImporterPath));
                Assert.True(editWeak.TryGetTarget(out _));

                // PlayMode startup cleanup demotes clean importers, compacts heap, and preserves live objects.
                var playWeak = CacheCleanTextureImporter(playModeImporterPath);
                Unbound.Host.Game.FinishStartupMemoryCleanup(editMode: false);
                Assert.False(AssetImporter.IsStronglyCachedForTests(playModeImporterPath));
                Assert.NotNull(go);
                Assert.Equal("__O044_LiveSceneObject", go.name);
                Assert.Contains(go, Resources.FindObjectsOfTypeAll<GameObject>());

                // Post-first-frame cleanup trims an oversized command buffer and returns true.
                var bigPayload = new byte[2 * 1024 * 1024];
                GfxStream.BufferData(1, 0, bigPayload);
                GfxStream.Flush();
                Assert.True(GfxStream.BufferCapacityForTests > 1 * 1024 * 1024);
                Assert.True(Unbound.Host.Game.RunPostFirstFrameCleanupIfNeeded());
                Assert.True(GfxStream.BufferCapacityForTests <= 1 * 1024 * 1024);

                GC.KeepAlive(playWeak);
            }
            finally
            {
                Object.DestroyImmediate(go);
                AssetImporter.Evict(editModeImporterPath);
                AssetImporter.Evict(playModeImporterPath);
                GfxStream.Flush();
                GfxStream.TrimOversizedBuffer();
            }
        }
    }
}
