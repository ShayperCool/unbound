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

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheUserDataEditedTextureImporter(string path, string newUserData)
        {
            var imp = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            imp.m_AssetPath = path;
            imp.m_Settings = new YNode { Kind = YKind.Map, Keys = new[] { "isReadable" }, Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = "0" } } };
            imp.m_LoadedUserData = "";
            imp.m_Loaded = true;
            AssetImporter.CacheForTests(path, imp);
            imp.userData = newUserData;
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheDemoteThenGetAtPathAndEditUserData(string path, string newUserData)
        {
            var imp = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            imp.m_AssetPath = path;
            imp.m_Settings = new YNode { Kind = YKind.Map, Keys = new[] { "isReadable" }, Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = "0" } } };
            imp.m_LoadedUserData = "";
            imp.m_Loaded = true;
            AssetImporter.CacheForTests(path, imp);

            AssetImporter.DemoteCleanCached();
            Assert.False(AssetImporter.IsStronglyCachedForTests(path));

            // Re-fetching via GetAtPath promotes the live weak entry back to strong so userData
            // edits on built-in importers (which do not call SetDirty) survive GC.
            var fetched = AssetImporter.GetAtPath(path);
            Assert.Same(imp, fetched);
            Assert.True(AssetImporter.IsStronglyCachedForTests(path));
            fetched.userData = newUserData;
            return new WeakReference<AssetImporter>(imp);
        }

        [Fact]
        public void AssetImporterUserDataEditsSurviveDemotionOnMeasuredAndUnmeasuredReleases()
        {
            const string measuredPath = "Assets/__O044_UserDataMeasured.png";
            const string unmeasuredPath = "Assets/__O044_UserDataUnmeasured.png";
            const string repromotedPath = "Assets/__O044_UserDataRepromoted.png";
            try
            {
                var measuredWeak = CacheUserDataEditedTextureImporter(measuredPath, "edited-measured");
                WeakReference<AssetImporter> unmeasuredWeak;
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    unmeasuredWeak = CacheUserDataEditedTextureImporter(unmeasuredPath, "edited-unmeasured");
                    AssetImporter.DemoteCleanCached();
                    Assert.True(AssetImporter.IsStronglyCachedForTests(unmeasuredPath));
                }
                var repromotedWeak = CacheDemoteThenGetAtPathAndEditUserData(repromotedPath, "edited-after-get");

                AssetImporter.DemoteCleanCached();
                Assert.True(AssetImporter.IsStronglyCachedForTests(measuredPath));
                Assert.True(AssetImporter.IsStronglyCachedForTests(unmeasuredPath));
                Assert.True(AssetImporter.IsStronglyCachedForTests(repromotedPath));

                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, true, true);
                GC.WaitForPendingFinalizers();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, true, true);

                Assert.True(measuredWeak.TryGetTarget(out var liveMeasured));
                Assert.Equal("edited-measured", liveMeasured.userData);
                Assert.True(unmeasuredWeak.TryGetTarget(out var liveUnmeasured));
                Assert.Equal("edited-unmeasured", liveUnmeasured.userData);
                Assert.True(repromotedWeak.TryGetTarget(out var liveRepromoted));
                Assert.Equal("edited-after-get", liveRepromoted.userData);
            }
            finally
            {
                AssetImporter.Evict(measuredPath);
                AssetImporter.Evict(unmeasuredPath);
                AssetImporter.Evict(repromotedPath);
            }
        }

        [Fact]
        public void StartupCleanupPreservesLiveSceneObjectsAndRespectsPausedAndExitedFrames()
        {
            const string editModeImporterPath = "Assets/__O044_EditModeControl.png";
            const string playModeImporterPath = "Assets/__O044_PlayModeControl.png";
            var go = new GameObject("__O044_LiveSceneObject");
            try
            {
                var editWeak = CacheCleanTextureImporter(editModeImporterPath);
                // Control: EditMode startup cleanup must not demote cached importers or arm Play-mode cleanup.
                Unbound.Host.Game.FinishStartupMemoryCleanup(editMode: true);
                Assert.True(AssetImporter.IsStronglyCachedForTests(editModeImporterPath));
                Assert.False(Unbound.Host.Game.PendingPostFirstFrameCleanupForTests);
                Assert.True(editWeak.TryGetTarget(out _));

                // PlayMode startup cleanup demotes clean importers, compacts heap, arms post-Frame-1,
                // and preserves live objects.
                var playWeak = CacheCleanTextureImporter(playModeImporterPath);
                Unbound.Host.Game.FinishStartupMemoryCleanup(editMode: false);
                Assert.False(AssetImporter.IsStronglyCachedForTests(playModeImporterPath));
                Assert.True(Unbound.Host.Game.PendingPostFirstFrameCleanupForTests);
                Assert.NotNull(go);
                Assert.Equal("__O044_LiveSceneObject", go.name);
                Assert.Contains(go, Resources.FindObjectsOfTypeAll<GameObject>());

                // Paused Frame 1 must keep post-first-frame cleanup armed until an active frame runs.
                Unbound.Host.Game.OnFrameCompletedForPostFirstFrameCleanup(quitRequested: false, isPlaying: true, isPaused: true);
                Assert.True(Unbound.Host.Game.PendingPostFirstFrameCleanupForTests);

                // Active unpaused Frame 1 trims oversized buffer and disarms the one-time flag.
                var bigPayload = new byte[2 * 1024 * 1024];
                GfxStream.BufferData(1, 0, bigPayload);
                GfxStream.Flush();
                Assert.True(GfxStream.BufferCapacityForTests > 1 * 1024 * 1024);
                Unbound.Host.Game.OnFrameCompletedForPostFirstFrameCleanup(quitRequested: false, isPlaying: true, isPaused: false);
                Assert.False(Unbound.Host.Game.PendingPostFirstFrameCleanupForTests);
                Assert.True(GfxStream.BufferCapacityForTests <= 1 * 1024 * 1024);

                // Exiting Play mode before Frame 1 disarms without demoting Edit-mode importers.
                Unbound.Host.Game.FinishStartupMemoryCleanup(editMode: false);
                Assert.True(Unbound.Host.Game.PendingPostFirstFrameCleanupForTests);
                var afterExitWeak = CacheCleanTextureImporter(editModeImporterPath);
                Unbound.Host.Game.OnFrameCompletedForPostFirstFrameCleanup(quitRequested: false, isPlaying: false, isPaused: false);
                Assert.False(Unbound.Host.Game.PendingPostFirstFrameCleanupForTests);
                Assert.True(AssetImporter.IsStronglyCachedForTests(editModeImporterPath));

                GC.KeepAlive(playWeak);
                GC.KeepAlive(afterExitWeak);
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

        const string SpeedTreeMetaSection =
            "SpeedTreeImporter:\n"
            + "  externalObjects: {}\n"
            + "  serializedVersion: 7\n"
            + "  mainColor: {r: 1, g: 1, b: 1, a: 1}\n"
            + "  hueVariation: {r: 1, g: 0.5, b: 0, a: 0.1}\n"
            + "  alphaTestRef: 0.33\n"
            + "  bestWindQuality: 4\n"
            + "  selectedWindQuality: 3\n"
            + "  hasBillboard: 1\n"
            + "  lODSettings:\n"
            + "  - enableSettingOverride: 0\n"
            + "    height: 0.5\n"
            + "    castShadows: 1\n"
            + "    receiveShadows: 1\n"
            + "    useLightProbes: 1\n"
            + "    reflectionProbeUsage: 1\n"
            + "    enableBump: 1\n"
            + "    enableHue: 0\n"
            + "    enableSubsurface: 1\n"
            + "    windQuality: 4\n"
            + "  scaleFactor: 0.3048\n"
            + "  unitConversionEnumValue: 1\n"
            + "  materialLocation: 1\n"
            + "  fileIDType: 2\n"
            + "  userData: \n";

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheImportedSpeedTreeImporter(string path, string guid, YNode body)
        {
            var imp = (SpeedTreeImporter)AssetImporter.FromMeta(path, guid, "SpeedTreeImporter", body);
            Assert.False(imp.hasImported);
            imp.MarkImported();
            Assert.True(imp.hasImported);
            AssetImporter.CacheForTests(path, imp);
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheEditedSpeedTreeImporter(string path, string guid, YNode body)
        {
            var imp = (SpeedTreeImporter)AssetImporter.FromMeta(path, guid, "SpeedTreeImporter", body);
            AssetImporter.CacheForTests(path, imp);
            imp.scaleFactor = 1.75f;
            return new WeakReference<AssetImporter>(imp);
        }

        [Fact]
        public void SpeedTreeImporterHasImportedSurvivesDemotionAndCollectionWhileCleanImporterIsCollected()
        {
            const string importedPath = "Assets/__O044b_ImportedTree.spm";
            const string importedGuid = "a1b2c3d4e5f60718293a4b5c6d7e8f01";
            const string unimportedPath = "Assets/__O044b_UnimportedTree.spm";
            const string unimportedGuid = "a1b2c3d4e5f60718293a4b5c6d7e8f02";
            const string editedPath = "Assets/__O044b_EditedTree.spm";
            const string editedGuid = "a1b2c3d4e5f60718293a4b5c6d7e8f03";
            var body = TestYaml.DocumentBody(SpeedTreeMetaSection);
            try
            {
                var importedWeak = CacheImportedSpeedTreeImporter(importedPath, importedGuid, body);
                WeakReference<AssetImporter> editedWeak = null;
                if (TestRelease.RunMeasured)
                    editedWeak = CacheEditedSpeedTreeImporter(editedPath, editedGuid, body);

                // Clean imported SpeedTreeImporter must still be demoted and GC-collected to keep RAM savings.
                AssetImporter.DemoteCleanCached();
                Assert.False(AssetImporter.IsStronglyCachedForTests(importedPath));
                if (editedWeak != null)
                    Assert.True(AssetImporter.IsStronglyCachedForTests(editedPath));

                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, true, true);
                GC.WaitForPendingFinalizers();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, true, true);

                Assert.False(importedWeak.TryGetTarget(out _));
                Assert.Null(AssetImporter.TryGetCached(importedPath));

                // Recreating from .meta (as AssetImporter.GetAtPath does after GC collection) must
                // restore hasImported == true alongside all .meta settings.
                var recreated = (SpeedTreeImporter)AssetImporter.FromMeta(importedPath, importedGuid, "SpeedTreeImporter", body);
                Assert.True(recreated.hasImported);
                Assert.Equal(0.3048f, recreated.scaleFactor);
                Assert.True(recreated.hasBillboard);
                Assert.Equal(4, recreated.bestWindQuality);
                Assert.Equal(3, recreated.selectedWindQuality);
                Assert.Equal(SpeedTreeImporter.MaterialLocation.InPrefab, recreated.materialLocation);
                Assert.Equal(new[] { 0.5f }, recreated.LODHeights);

                // Control: a never-imported tree recreated from .meta still reports hasImported == false.
                var neverImported = (SpeedTreeImporter)AssetImporter.FromMeta(unimportedPath, unimportedGuid, "SpeedTreeImporter", body);
                Assert.False(neverImported.hasImported);

                // Control: clearing imported state (e.g. corrupt reimport) resets hasImported on both
                // the live instance and subsequent recreations from .meta.
                recreated.ClearImported();
                Assert.False(recreated.hasImported);
                var afterClear = (SpeedTreeImporter)AssetImporter.FromMeta(importedPath, importedGuid, "SpeedTreeImporter", body);
                Assert.False(afterClear.hasImported);

                // Control: ForgetImported (deleted asset) also clears recorded state.
                afterClear.MarkImported();
                Assert.True(afterClear.hasImported);
                SpeedTreeImporter.ForgetImported(importedGuid, importedPath);
                var afterForget = (SpeedTreeImporter)AssetImporter.FromMeta(importedPath, importedGuid, "SpeedTreeImporter", body);
                Assert.False(afterForget.hasImported);

                // Control: edited SpeedTreeImporter stayed pinned and survived GC.
                if (editedWeak != null)
                {
                    Assert.True(editedWeak.TryGetTarget(out var liveEdited));
                    Assert.Equal(1.75f, ((SpeedTreeImporter)liveEdited).scaleFactor);
                }
            }
            finally
            {
                SpeedTreeImporter.ForgetImported(importedGuid, importedPath);
                SpeedTreeImporter.ForgetImported(unimportedGuid, unimportedPath);
                SpeedTreeImporter.ForgetImported(editedGuid, editedPath);
                AssetImporter.Evict(importedPath);
                AssetImporter.Evict(unimportedPath);
                AssetImporter.Evict(editedPath);
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheDemoteThenMutateUserDataDirectly(string path, string newUserData)
        {
            var imp = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            imp.m_AssetPath = path;
            imp.m_Settings = new YNode { Kind = YKind.Map, Keys = new[] { "isReadable" }, Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = "0" } } };
            imp.m_LoadedUserData = "";
            imp.m_Loaded = true;
            AssetImporter.CacheForTests(path, imp);

            AssetImporter.DemoteCleanCached();
            Assert.False(AssetImporter.IsStronglyCachedForTests(path));

            // Mutating userData on a live weak-cached reference promotes it without another GetAtPath.
            imp.userData = newUserData;
            Assert.True(AssetImporter.IsStronglyCachedForTests(path));
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheUncompressedTextureFormatEdit(string path)
        {
            var imp = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            imp.m_AssetPath = path;
            imp.m_Settings = new YNode { Kind = YKind.Map, Keys = new[] { "isReadable" }, Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = "0" } } };
            imp.m_Loaded = true;
            AssetImporter.CacheForTests(path, imp);

            AssetImporter.DemoteCleanCached();
            Assert.False(AssetImporter.IsStronglyCachedForTests(path));

            // Uncompressed legacy textureFormat does not touch textureCompression/Changed(),
            // so it must still promote and stay pinned to preserve m_LastSetTextureFormat.
#pragma warning disable CS0618
            imp.textureFormat = TextureImporterFormat.RGBA32;
#pragma warning restore CS0618
            Assert.True(AssetImporter.IsStronglyCachedForTests(path));
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheModelImporterWithReimportedAutoMapReset(string path, bool triggerReimport)
        {
            var body = TestYaml.DocumentBody("ModelImporter:\n  autoGenerateAvatarMappingIfUnspecified: 0\n  userData: \n");
            var imp = (ModelImporter)AssetImporter.FromMeta(path, "b1b2c3d4e5f60718293a4b5c6d7e8f01", "ModelImporter", body);
            AssetImporter.CacheForTests(path, imp);
            if (triggerReimport)
                imp.Reimported();
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheVisualEffectImporter(string path, bool editTemplate)
        {
            var body = TestYaml.DocumentBody("VisualEffectImporter:\n  userData: \n");
            var imp = (UnityEditor.VFX.VisualEffectImporter)AssetImporter.FromMeta(path, "c1b2c3d4e5f60718293a4b5c6d7e8f01", "VisualEffectImporter", body);
            AssetImporter.CacheForTests(path, imp);
            if (editTemplate)
            {
                AssetImporter.DemoteCleanCached();
                Assert.False(AssetImporter.IsStronglyCachedForTests(path));
                imp.templateProperty = new UnityEditor.VFX.VFXTemplate
                {
                    name = "CustomTemplate",
                    category = "Effects",
                    description = "In-memory edit",
                };
                Assert.True(AssetImporter.IsStronglyCachedForTests(path));
            }
            return new WeakReference<AssetImporter>(imp);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static WeakReference<AssetImporter> CacheDemoteThenMutateBundleDirectly(string path, string bundleName, string bundleVariant)
        {
            var body = TestYaml.DocumentBody("TextureImporter:\n  isReadable: 0\n  userData: \n");
            var imp = (TextureImporter)AssetImporter.FromMeta(path, "d1b2c3d4e5f60718293a4b5c6d7e8f01", "TextureImporter", body);
            AssetImporter.CacheForTests(path, imp);

            AssetImporter.DemoteCleanCached();
            Assert.False(AssetImporter.IsStronglyCachedForTests(path));

            // Setting assetBundleName/assetBundleVariant when .meta cannot be written (e.g. a
            // read-only package asset) must promote and pin the importer so the in-memory edit
            // survives GC.
            using var listing = AssetDatabase.ListForTests("[]");
            AssetDatabase.SetRootsForTests(("Packages/com.readonly", false));
            try
            {
                imp.SetAssetBundleNameAndVariant(bundleName, bundleVariant);
            }
            finally
            {
                AssetDatabase.SetRootsForTests(null);
            }
            Assert.True(AssetImporter.IsStronglyCachedForTests(path));
            return new WeakReference<AssetImporter>(imp);
        }

        [Fact]
        public void BuiltInImportersPreserveInMemoryOnlyStateAcrossDemotionAndCollection()
        {
            const string directUserDataPath = "Assets/__O044b_DirectUserData.png";
            const string directBundlePath = "Packages/com.readonly/__O044b_DirectBundle.png";
            const string texFormatPath = "Assets/__O044b_TexFormat.png";
            const string cleanModelPath = "Assets/__O044b_CleanModel.fbx";
            const string resetModelPath = "Assets/__O044b_ResetModel.fbx";
            const string cleanVfxPath = "Assets/__O044b_Clean.vfx";
            const string editedVfxPath = "Assets/__O044b_Edited.vfx";
            try
            {
                var directUserDataWeak = CacheDemoteThenMutateUserDataDirectly(directUserDataPath, "direct-edit");
                var directBundleWeak = CacheDemoteThenMutateBundleDirectly(directBundlePath, "mybundle", "hd");
                var cleanModelWeak = CacheModelImporterWithReimportedAutoMapReset(cleanModelPath, triggerReimport: false);
                var cleanVfxWeak = CacheVisualEffectImporter(cleanVfxPath, editTemplate: false);
                var editedVfxWeak = CacheVisualEffectImporter(editedVfxPath, editTemplate: true);
                WeakReference<AssetImporter> texFormatWeak = null;
                WeakReference<AssetImporter> resetModelWeak = null;
                if (TestRelease.RunMeasured)
                {
                    texFormatWeak = CacheUncompressedTextureFormatEdit(texFormatPath);
                    resetModelWeak = CacheModelImporterWithReimportedAutoMapReset(resetModelPath, triggerReimport: true);
                }

                AssetImporter.DemoteCleanCached();

                Assert.True(AssetImporter.IsStronglyCachedForTests(directUserDataPath));
                Assert.True(AssetImporter.IsStronglyCachedForTests(directBundlePath));
                Assert.False(AssetImporter.IsStronglyCachedForTests(cleanModelPath));
                Assert.False(AssetImporter.IsStronglyCachedForTests(cleanVfxPath));
                Assert.True(AssetImporter.IsStronglyCachedForTests(editedVfxPath));
                if (TestRelease.RunMeasured)
                {
                    Assert.True(AssetImporter.IsStronglyCachedForTests(texFormatPath));
                    Assert.True(AssetImporter.IsStronglyCachedForTests(resetModelPath));
                }

                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, true, true);
                GC.WaitForPendingFinalizers();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Aggressive, true, true);

                // Clean ModelImporter and VisualEffectImporter are still collected.
                Assert.False(cleanModelWeak.TryGetTarget(out _));
                Assert.False(cleanVfxWeak.TryGetTarget(out _));

                // In-memory-only edits survive GC with their values intact.
                Assert.True(directUserDataWeak.TryGetTarget(out var liveUserData));
                Assert.Equal("direct-edit", liveUserData.userData);

                Assert.True(directBundleWeak.TryGetTarget(out var liveBundle));
                Assert.Equal("mybundle", liveBundle.assetBundleName);
                Assert.Equal("hd", liveBundle.assetBundleVariant);

                Assert.True(editedVfxWeak.TryGetTarget(out var liveVfx));
                Assert.Equal("CustomTemplate", ((UnityEditor.VFX.VisualEffectImporter)liveVfx).templateProperty.name);

                if (TestRelease.RunMeasured)
                {
                    Assert.True(texFormatWeak.TryGetTarget(out var liveTex));
#pragma warning disable CS0618
                    Assert.Equal(TextureImporterFormat.RGBA32, ((TextureImporter)liveTex).textureFormat);
#pragma warning restore CS0618

                    Assert.True(resetModelWeak.TryGetTarget(out var liveModel));
                    Assert.True(((ModelImporter)liveModel).autoGenerateAvatarMappingIfUnspecified);
                }
            }
            finally
            {
                AssetImporter.Evict(directUserDataPath);
                AssetImporter.Evict(directBundlePath);
                AssetImporter.Evict(texFormatPath);
                AssetImporter.Evict(cleanModelPath);
                AssetImporter.Evict(resetModelPath);
                AssetImporter.Evict(cleanVfxPath);
                AssetImporter.Evict(editedVfxPath);
            }
        }
    }
}
