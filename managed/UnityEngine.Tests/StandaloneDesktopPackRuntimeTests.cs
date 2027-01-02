using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unbound.Runtime.Vfx;
using Unbound.UIElements;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;
using UnityEngine.VFX;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Localization.Tables
{
    internal struct TestLocalizationTableStub
    {
        internal string Raw;
    }
}

namespace UnityEngine.Tests
{
    public sealed class StandaloneDesktopPackRuntimeTests
    {
        [Fact]
        public void ScriptedArtifactReader_RoundTripsCompressedSiczHierarchyWithSortingGroupAndSprite()
        {
            const string guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
            var root = new GameObject("HeroRoot");
            var child = new GameObject("HeroSprite");
            child.transform.SetParent(root.transform, false);

            var group = root.AddComponent<SortingGroup>();
            group.sortingLayerID = 42;
            group.sortingOrder = 7;
            group.sortAtRoot = true;

            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            tex.name = "HeroAtlas";
            tex.SetPixel(0, 0, Color.red);
            tex.Apply(false, false);

            var sprite = Sprite.Create(tex, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 100f);
            sprite.name = "HeroBody";

            var sr = child.AddComponent<SpriteRenderer>();
            sr.sprite = sprite;

            var file = new LoadedFile
            {
                Guid = guid,
                Path = "Assets/Characters/Hero.psb",
                MainObject = root,
            };
            file.Objects[100] = root;
            file.Objects[101] = root.transform;
            file.Objects[102] = group;
            file.Objects[200] = child;
            file.Objects[201] = child.transform;
            file.Objects[202] = sr;
            file.Objects[300] = tex;
            file.Objects[301] = sprite;

            LoadedFile restored = null;
            try
            {
                bool ok = ScriptedArtifactObjectCodec.TrySerialize(
                    file,
                    file.Path,
                    guid,
                    out byte[] rawPayload,
                    out _,
                    out string skipReason);
                Assert.True(ok, skipReason);
                Assert.NotNull(rawPayload);

                // Verify Exported Prefab YAML also succeeds with SortingGroup.WriteSerialized.
                string hierarchyYaml = ImportedPrefabDocuments.Write(file, root);
                Assert.Contains("SortingGroup:", hierarchyYaml);
                Assert.Contains("m_SortingLayerID: 42", hierarchyYaml);
                Assert.Contains("m_SortingOrder: 7", hierarchyYaml);
                Assert.Contains("m_SortAtRoot: 1", hierarchyYaml);

                // Verify SICZ compression + transparent deserialization + publish hook.
                byte[] compressed = ScriptedArtifactReader.CompressPayload(rawPayload);
                Assert.True(compressed.Length <= rawPayload.Length);

                LoadedFile published = null;
                bool readOk = ScriptedArtifactReader.TryDeserialize(
                    compressed,
                    file.Path,
                    guid,
                    out restored,
                    out string readError,
                    f => published = f);
                Assert.True(readOk, readError);
                Assert.Same(restored, published);

                var restoredRoot = Assert.IsType<GameObject>(restored.MainObject);
                Assert.Equal("HeroRoot", restoredRoot.name);
                var restoredGroup = restoredRoot.GetComponent<SortingGroup>();
                Assert.NotNull(restoredGroup);
                Assert.Equal(42, restoredGroup.sortingLayerID);
                Assert.Equal(7, restoredGroup.sortingOrder);
                Assert.True(restoredGroup.sortAtRoot);

                var restoredSr = restoredRoot.GetComponentInChildren<SpriteRenderer>();
                Assert.NotNull(restoredSr);
                Assert.NotNull(restoredSr.sprite);
                Assert.Equal("HeroBody", restoredSr.sprite.name);
                Assert.NotNull(restoredSr.sprite.texture);
                Assert.Equal(4, restoredSr.sprite.texture.width);
            }
            finally
            {
                if (restored != null)
                {
                    foreach (var obj in restored.Objects.Values)
                        if (obj != null && !(obj is Component)) Object.DestroyImmediate(obj);
                }
                Object.DestroyImmediate(root);
                Object.DestroyImmediate(sprite);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void ScriptedArtifactReader_RejectsCorruptSiczPayload()
        {
            byte[] corrupt = { (byte)'S', (byte)'I', (byte)'C', (byte)'Z', 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0 };
            bool ok = ScriptedArtifactReader.TryDeserialize(corrupt, "Assets/Bad.psb", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", out var file, out var error);
            Assert.False(ok);
            Assert.Null(file);
            Assert.NotNull(error);
        }

        [Fact]
        public void ScriptedArtifactReader_RejectsOversizedSiczPayload()
        {
            var raw = new byte[4096];
            raw[0] = (byte)'S'; raw[1] = (byte)'I'; raw[2] = (byte)'C'; raw[3] = (byte)'O';
            byte[] compressed = ScriptedArtifactReader.CompressPayload(raw);
            Assert.True(compressed.Length < raw.Length);
            bool ok = ScriptedArtifactReader.TryUnwrapPayload(compressed, 512, out var unwrapped, out var error);
            Assert.False(ok);
            Assert.Null(unwrapped);
            Assert.Contains("exceeds limit", error);
        }

        [Fact]
        public void UxmlAttributeValues_UnknownNonLocalizationStructStillReportsProblem()
        {
            string problem = UxmlAttributeValues.Problem(typeof(UnityEngine.Localization.Tables.TestLocalizationTableStub), "TestElement", "stub");
            Assert.NotNull(problem);
            Assert.Contains("unknown type", problem);
        }

        [Fact]
        public void PlayerEntry_ShouldCompactAfterLoad_TriggersOnCommittedSlackFragmentationOrGfxTrim()
        {
            const long mb = 1024L * 1024L;
            // Control: tight heap with low fragmentation and no GfxStream trim does not force GC.
            Assert.False(Unbound.PlayerHost.PlayerEntry.ShouldCompactAfterLoad(
                gfxStreamTrimmed: false,
                fragmentedBytes: 4 * mb,
                totalCommittedBytes: 180 * mb,
                liveBytes: 160 * mb));

            // Multi-scene load spike: large committed slack (e.g. 432 MB committed vs 200 MB live) triggers compaction.
            Assert.True(Unbound.PlayerHost.PlayerEntry.ShouldCompactAfterLoad(
                gfxStreamTrimmed: false,
                fragmentedBytes: 2 * mb,
                totalCommittedBytes: 432 * mb,
                liveBytes: 200 * mb));

            // High LOH/Gen2 fragmentation alone triggers compaction.
            Assert.True(Unbound.PlayerHost.PlayerEntry.ShouldCompactAfterLoad(
                gfxStreamTrimmed: false,
                fragmentedBytes: 24 * mb,
                totalCommittedBytes: 100 * mb,
                liveBytes: 95 * mb));

            // Trimming an oversized GfxStream staging buffer triggers compaction.
            Assert.True(Unbound.PlayerHost.PlayerEntry.ShouldCompactAfterLoad(
                gfxStreamTrimmed: true,
                fragmentedBytes: 0,
                totalCommittedBytes: 50 * mb,
                liveBytes: 48 * mb));

            // Below desktop thresholds (16 MB fragmentation / 32 MB committed slack) does not compact.
            Assert.False(Unbound.PlayerHost.PlayerEntry.ShouldCompactAfterLoad(
                gfxStreamTrimmed: false,
                fragmentedBytes: 10 * mb,
                totalCommittedBytes: 120 * mb,
                liveBytes: 100 * mb));
        }

        [Fact]
        public void StandaloneHostRuntime_HandleLowMemoryPressure_RespectsCallbackSemanticsAndTrimsBuffers()
        {
            int lowMemoryCalls = 0;
            int nativeTrimCalls = 0;
            var prevOverride = Native.CallOverride;
            void OnLowMemory() => lowMemoryCalls++;
            Application.lowMemory += OnLowMemory;
            var idleRt = RenderTexture.GetTemporary(32, 32, 0);
            var activeRt = RenderTexture.GetTemporary(32, 32, 0);
            try
            {
                Native.CallOverride = (op, _) =>
                {
                    if (op == "bundle-trim-caches") nativeTrimCalls++;
                    return "{}";
                };
                var bigPayload = new byte[2 * 1024 * 1024];
                GfxStream.BufferData(1, 0, bigPayload);
                GfxStream.Flush();
                Assert.True(GfxStream.BufferCapacityForTests > 1 * 1024 * 1024);
                RenderTexture.ReleaseTemporary(idleRt);

                // Android TrimMemory path (invokeLowMemoryCallback: false): trims GfxStream and
                // idle temporary RTs without firing Application.lowMemory or redundant native trim.
                Unbound.StandaloneHost.StandaloneHostRuntime.HandleLowMemoryPressure(invokeLowMemoryCallback: false);
                Assert.Equal(0, lowMemoryCalls);
                Assert.Equal(0, nativeTrimCalls);
                Assert.True(GfxStream.BufferCapacityForTests <= 1 * 1024 * 1024);
                Assert.True(idleRt.m_Destroyed);
                Assert.False(activeRt.m_Destroyed);

                // iOS MemoryWarning path (invokeLowMemoryCallback: true, trimNativeCaches: true):
                // fires Application.lowMemory and trims native mobile caches.
                Unbound.StandaloneHost.StandaloneHostRuntime.HandleLowMemoryPressure(
                    invokeLowMemoryCallback: true,
                    trimNativeCaches: true);
                Assert.Equal(1, lowMemoryCalls);
                Assert.Equal(1, nativeTrimCalls);
            }
            finally
            {
                Native.CallOverride = prevOverride;
                Application.lowMemory -= OnLowMemory;
                if (activeRt is not null && !activeRt.m_Destroyed) RenderTexture.ReleaseTemporary(activeRt);
                RenderTexture.ReleaseIdleTemporaries();
                GfxStream.Flush();
                GfxStream.TrimOversizedBuffer();
            }
        }

        [Fact]
        public void StandaloneHostRuntime_MobileRunPostLoadCleanup_SkipsGcAndNativeTrimWhenLowPressure_AndReclaimsUnderPressure()
        {
            int nativeTrimCalls = 0;
            var prevOverride = Native.CallOverride;
            var prevPressure = Resources.MobileUnloadPressureOverride;
            int prevLastFullFrame = Resources.s_LastFullUnloadFrame;
            int prevSinceGc = Resources.s_MobileSingleUnloadSinceGc;
            int prevFrameCount = Time.s_FrameCount;
            var idleRt = RenderTexture.GetTemporary(32, 32, 0);
            try
            {
                Native.CallOverride = (op, _) =>
                {
                    if (op == "bundle-trim-caches") nativeTrimCalls++;
                    return "{}";
                };

                // Grow GfxStream past 1 MiB and release a temp RT to simulate a routine scene load.
                var bigPayload = new byte[2 * 1024 * 1024];
                GfxStream.BufferData(1, 0, bigPayload);
                GfxStream.Flush();
                Assert.True(GfxStream.BufferCapacityForTests > 1 * 1024 * 1024);
                RenderTexture.ReleaseTemporary(idleRt);

                // Low-pressure mobile post-load cleanup trims oversized GfxStream and idle temp RTs
                // WITHOUT wiping native caches or forcing a blocking LOH-compacting Gen2 GC.
                Resources.MobileUnloadPressureOverride = () => false;
                Resources.s_LastFullUnloadFrame = -1;
                int gen2Before = GC.CollectionCount(GC.MaxGeneration);
                bool compacted = Unbound.StandaloneHost.StandaloneHostRuntime.RunPostLoadCleanup(
                    trimNativeCaches: true,
                    mobileThresholds: true);
                Assert.False(compacted);
                Assert.Equal(0, nativeTrimCalls);
                Assert.Equal(gen2Before, GC.CollectionCount(GC.MaxGeneration));
                Assert.True(GfxStream.BufferCapacityForTests <= 1 * 1024 * 1024);
                Assert.True(idleRt.m_Destroyed);

                // Control 1: under genuine memory pressure, mobile post-load cleanup trims native
                // caches, runs compacting GC, and resets the periodic single-unload counter.
                Resources.MobileUnloadPressureOverride = () => true;
                Resources.s_MobileSingleUnloadSinceGc = 3;
                Time.s_FrameCount = 10;
                Resources.s_LastFullUnloadFrame = -1;
                compacted = Unbound.StandaloneHost.StandaloneHostRuntime.RunPostLoadCleanup(
                    trimNativeCaches: true,
                    mobileThresholds: true);
                Assert.True(compacted);
                Assert.Equal(1, nativeTrimCalls);
                Assert.Equal(0, Resources.s_MobileSingleUnloadSinceGc);

                // Control 2 (same-frame dedup): if UnloadAfterSingleLoad already ran a full sweep
                // on the current frame, mobile post-load cleanup short-circuits before querying
                // memory pressure and does not run a duplicate GC/trim.
                nativeTrimCalls = 0;
                int pressureChecks = 0;
                Resources.MobileUnloadPressureOverride = () =>
                {
                    pressureChecks++;
                    return true;
                };
                Resources.s_LastFullUnloadFrame = Time.s_FrameCount;
                compacted = Unbound.StandaloneHost.StandaloneHostRuntime.RunPostLoadCleanup(
                    trimNativeCaches: true,
                    mobileThresholds: true);
                Assert.False(compacted);
                Assert.Equal(0, nativeTrimCalls);
                Assert.Equal(0, pressureChecks);

                // Control 3 (AndroidEntry.RunPendingPostLoadCleanup): clears both pending flags,
                // respects QuitRequested, and delegates through the mobile low-pressure policy.
                bool prevFirstFrame = Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup;
                bool prevSceneLoad = Unbound.AndroidHost.AndroidEntry.s_PendingPostSceneLoadCleanup;
                var quitRequestedField = typeof(PlayerLoopDriver).GetField(
                    "s_QuitRequested",
                    System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                Assert.NotNull(quitRequestedField);
                bool prevQuit = (bool)quitRequestedField.GetValue(null)!;
                try
                {
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup = false;
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostSceneLoadCleanup = false;
                    Assert.False(Unbound.AndroidHost.AndroidEntry.RunPendingPostLoadCleanup());

                    // QuitRequested clears flags without running cleanup.
                    Resources.s_LastFullUnloadFrame = -1;
                    Resources.MobileUnloadPressureOverride = () => true;
                    quitRequestedField.SetValue(null, true);
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup = true;
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostSceneLoadCleanup = true;
                    Assert.False(Unbound.AndroidHost.AndroidEntry.RunPendingPostLoadCleanup());
                    Assert.False(Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup);
                    Assert.False(Unbound.AndroidHost.AndroidEntry.s_PendingPostSceneLoadCleanup);
                    Assert.Equal(0, nativeTrimCalls);

                    // Low-pressure pending scene-load cleanup clears flags without compacting/trimming.
                    quitRequestedField.SetValue(null, false);
                    Resources.MobileUnloadPressureOverride = () => false;
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostSceneLoadCleanup = true;
                    Assert.False(Unbound.AndroidHost.AndroidEntry.RunPendingPostLoadCleanup());
                    Assert.False(Unbound.AndroidHost.AndroidEntry.s_PendingPostSceneLoadCleanup);
                    Assert.Equal(0, nativeTrimCalls);

                    // Low-pressure pending post-first-frame cleanup ALWAYS trims cold-boot native
                    // decode caches and purges Scudo pages even below RSS pressure thresholds.
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup = true;
                    Assert.True(Unbound.AndroidHost.AndroidEntry.RunPendingPostLoadCleanup());
                    Assert.False(Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup);
                    Assert.Equal(1, nativeTrimCalls);

                    // Pressured pending post-first-frame cleanup compacts and trims native caches.
                    nativeTrimCalls = 0;
                    Resources.MobileUnloadPressureOverride = () => true;
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup = true;
                    Assert.True(Unbound.AndroidHost.AndroidEntry.RunPendingPostLoadCleanup());
                    Assert.False(Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup);
                    Assert.Equal(1, nativeTrimCalls);
                }
                finally
                {
                    quitRequestedField.SetValue(null, prevQuit);
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostFirstFrameCleanup = prevFirstFrame;
                    Unbound.AndroidHost.AndroidEntry.s_PendingPostSceneLoadCleanup = prevSceneLoad;
                }

                // Control 4 (desktop): desktop RunPostLoadCleanup (mobileThresholds: false) keeps
                // existing eager native cache trim and GfxStream-growth compaction behavior.
                Resources.MobileUnloadPressureOverride = () => false;
                GfxStream.BufferData(1, 0, bigPayload);
                GfxStream.Flush();
                nativeTrimCalls = 0;
                compacted = Unbound.StandaloneHost.StandaloneHostRuntime.RunPostLoadCleanup(
                    trimNativeCaches: true,
                    mobileThresholds: false);
                Assert.True(compacted);
                Assert.Equal(1, nativeTrimCalls);
            }
            finally
            {
                Time.s_FrameCount = prevFrameCount;
                Resources.s_LastFullUnloadFrame = prevLastFullFrame;
                Resources.s_MobileSingleUnloadSinceGc = prevSinceGc;
                Resources.MobileUnloadPressureOverride = prevPressure;
                Native.CallOverride = prevOverride;
                RenderTexture.ReleaseIdleTemporaries();
                GfxStream.Flush();
                GfxStream.TrimOversizedBuffer();
            }
        }

        [Fact]
        public void Texture2D_NonReadableApplyReleasesCpuPixels_WhileReadableKeepsGetPixels()
        {
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            ProjectInfo.IsDesktopPlayer = true;
            var nonReadable = new Texture2D(32, 32, TextureFormat.RGBA32, false);
            var readable = new Texture2D(32, 32, TextureFormat.RGBA32, false);
            try
            {
                nonReadable.SetPixel(1, 2, new Color(0.25f, 0.5f, 0.75f, 1f));
                readable.SetPixel(1, 2, new Color(0.25f, 0.5f, 0.75f, 1f));

                nonReadable.Apply(updateMipmaps: false, makeNoLongerReadable: true);
                readable.Apply(updateMipmaps: false, makeNoLongerReadable: false);

                Assert.False(nonReadable.isReadable);
                Assert.Null(nonReadable.m_Pixels);
                Assert.Null(nonReadable.m_Hdr);
                Assert.Null(nonReadable.m_Raw);
                Assert.Equal(0, nonReadable.RawBytes);
                Assert.Throws<ArgumentException>(() => nonReadable.GetPixels());

                // Control: readable texture retains CPU pixels and supports GetPixels.
                Assert.True(readable.isReadable);
                var px = readable.GetPixels();
                Assert.Equal(32 * 32, px.Length);
                Assert.InRange(px[2 * 32 + 1].r, 0.24f, 0.26f);
                Assert.InRange(px[2 * 32 + 1].g, 0.49f, 0.51f);
            }
            finally
            {
                Object.DestroyImmediate(nonReadable);
                Object.DestroyImmediate(readable);
                ProjectInfo.IsDesktopPlayer = prevDesktop;
            }
        }

        [Fact]
        public void ScriptedArtifactReader_RoundTripsVisualEffectAssetInStandaloneWithoutDiskWrites()
        {
            const string vfxGuid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
            const string extTexGuid = "cccccccccccccccccccccccccccccccc";
            string tempRoot = System.IO.Path.Combine(
                System.IO.Path.GetTempPath(),
                "unbound_vfx_sico_test_" + Guid.NewGuid().ToString("N"));
            string genDir = System.IO.Path.Combine(tempRoot, "Library", "Unbound", "GeneratedShaders");
            System.IO.Directory.CreateDirectory(genDir);

            string prevProjectPath = ProjectInfo.ProjectPath;
            string prevUnboundDir = ProjectInfo.UnboundDirectoryPath;
            var prevHooks = EditorHooks.Current;

            string compFile = System.IO.Path.Combine(genDir, "vfx_flame_update.compute");
            const string compSource = "#pragma kernel CSMain\n[numthreads(64,1,1)] void CSMain() {}\n";
            System.IO.File.WriteAllText(compFile, compSource);

            string shaderFile = System.IO.Path.Combine(genDir, "vfx_flame_out.shader");
            const string shaderSource = "Shader \"Hidden/VFX/TestFlame/Output\" { Properties { _MainTex (\"Tex\", 2D) = \"white\" {} } SubShader { Pass {} } }\n";
            System.IO.File.WriteAllText(shaderFile, shaderSource);

            ProjectInfo.ProjectPath = tempRoot;
            ProjectInfo.UnboundDirectoryPath = System.IO.Path.Combine(tempRoot, "Library", "Unbound");

            ComputeShader cs = null;
            Shader outShader = null;
            Material outMat = null;
            VisualEffectAsset vfx = null;
            Texture2D extTex = null;
            LoadedFile restored = null;
            try
            {
                cs = ComputeShader.FromFile(compFile, "VFXFlameUpdate", compSource);
                outShader = Shader.Create("Hidden/VFX/TestFlame/Output", 3000);
                outShader.IsPersistentAsset = true;
                Shader.Register(outShader);
                GeneratedShaders.RememberFile(outShader, shaderFile);

                outMat = new Material(outShader) { name = "Hidden/VFX/TestFlame/Output", IsPersistentAsset = true };

                extTex = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "FlameFlipbook" };
                var extTexFile = new LoadedFile { Guid = extTexGuid, Path = "Assets/Textures/FlameFlipbook.png", MainObject = extTex };
                extTexFile.Objects[2800000] = extTex;
                AssetDatabaseRuntime.RegisterFileForTests(extTexGuid, extTexFile);

                var compiled = new VisualEffectCompiledData
                {
                    CompiledVersion = 7,
                    ShadowCastingMode = ShadowCastingMode.Off,
                    MotionVectorGenerationMode = MotionVectorGenerationMode.ForceNoMotion,
                    Expressions = new[]
                    {
                        new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Float } },
                        new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Texture2D } },
                    },
                    ExpressionsPerSpawnEventAttribute = Array.Empty<VFXExpressionDesc>(),
                    Values = new VFXExpressionValueContainerDesc[]
                    {
                        new VFXExpressionValueContainerDesc<float> { expressionIndex = 0, value = 2.5f },
                        new VFXExpressionValueContainerDesc<Texture> { expressionIndex = 1, value = extTex },
                    },
                    Exposed = new[]
                    {
                        new VFXExposedMapping { mapping = new VFXMapping("FlameIntensity", 0), space = VFXSpace.None },
                    },
                    Systems = new[]
                    {
                        new VFXEditorSystemDesc
                        {
                            type = VFXSystemType.Particle,
                            flags = VFXSystemFlag.SystemDefault,
                            capacity = 64,
                            layer = 0,
                            name = "FlameSystem",
                            buffers = Array.Empty<VFXMapping>(),
                            values = Array.Empty<VFXMapping>(),
                            instanceSplitDescs = Array.Empty<VFXInstanceSplitDesc>(),
                            tasks = new[]
                            {
                                new VFXEditorTaskDesc
                                {
                                    type = VFXTaskType.Update,
                                    shaderSourceIndex = 0,
                                    buffers = Array.Empty<VFXMapping>(),
                                    temporaryBuffers = Array.Empty<VFXMappingTemporary>(),
                                    values = Array.Empty<VFXMapping>(),
                                    parameters = Array.Empty<VFXMapping>(),
                                },
                                new VFXEditorTaskDesc
                                {
                                    type = VFXTaskType.ParticleQuadOutput,
                                    shaderSourceIndex = 1,
                                    buffers = Array.Empty<VFXMapping>(),
                                    temporaryBuffers = Array.Empty<VFXMappingTemporary>(),
                                    values = Array.Empty<VFXMapping>(),
                                    parameters = Array.Empty<VFXMapping>(),
                                },
                            },
                        },
                    },
                    Events = new[]
                    {
                        new VFXEventDesc
                        {
                            name = VisualEffectAsset.PlayEventName,
                            startSystems = new uint[] { 0 },
                            stopSystems = Array.Empty<uint>(),
                            initSystems = Array.Empty<uint>(),
                        },
                    },
                    GpuBuffers = Array.Empty<VFXGPUBufferDesc>(),
                    CpuBuffers = Array.Empty<VFXCPUBufferDesc>(),
                    CpuInitialWords = Array.Empty<uint[]>(),
                    TemporaryBuffers = Array.Empty<VFXTemporaryGPUBufferDesc>(),
                    Processors = new Object[][] { new Object[] { cs, outMat } },
                    OutputRefusals = new string[][] { new string[] { null, null } },
                };
                compiled.Seal();

                vfx = VisualEffectAsset.Create();
                vfx.m_Name = "VFX_TestFlame";
                vfx.IsPersistentAsset = true;
                vfx.m_Settings = VisualEffectSettings.Default;
                vfx.m_Data = compiled;
                vfx.m_ShaderSourceIndices = new[] { new[] { 0, 1 } };
                vfx.m_Imported = new Object[] { cs, outShader, outMat };

                var file = new LoadedFile
                {
                    Guid = vfxGuid,
                    Path = "Assets/VFX/VFX_TestFlame.vfx",
                    MainObject = vfx,
                };
                file.Objects[8926484042661614526L] = vfx;
                file.Objects[1001] = cs;
                file.Objects[1002] = outShader;
                file.Objects[1003] = outMat;

                bool ok = ScriptedArtifactObjectCodec.TrySerialize(
                    file, file.Path, vfxGuid, out byte[] raw, out var externalGuids, out string skipReason);
                Assert.True(ok, skipReason);
                Assert.Contains(extTexGuid, externalGuids);

                // Negative control: uncompiled VisualEffectAsset (CompiledVersion == 0) is rejected cleanly.
                var uncompiled = VisualEffectAsset.Create();
                uncompiled.m_Name = "UncompiledVfx";
                var badFile = new LoadedFile { Guid = vfxGuid, Path = file.Path, MainObject = uncompiled };
                badFile.Objects[8926484042661614526L] = uncompiled;
                bool badOk = ScriptedArtifactObjectCodec.TrySerialize(
                    badFile, badFile.Path, vfxGuid, out _, out _, out string badReason);
                Assert.False(badOk);
                Assert.Contains("uncompiled", badReason, StringComparison.OrdinalIgnoreCase);
                Object.DestroyImmediate(uncompiled);

                byte[] compressed = ScriptedArtifactReader.CompressPayload(raw);

                // Simulate standalone desktop player: no UnityEditor loaded and a non-existent project dir.
                string standaloneDir = System.IO.Path.Combine(tempRoot, "StandaloneReadOnlyMissing");
                ProjectInfo.ProjectPath = standaloneDir;
                ProjectInfo.UnboundDirectoryPath = "";
                EditorHooks.ResetToStandalone();

                bool readOk = ScriptedArtifactReader.TryDeserialize(
                    compressed, file.Path, vfxGuid, out restored, out string readErr);
                Assert.True(readOk, readErr);
                Assert.NotNull(restored);
                Assert.False(
                    System.IO.Directory.Exists(standaloneDir),
                    "Standalone SICO restore must not write GeneratedShaders to disk");

                var restoredVfx = Assert.IsType<VisualEffectAsset>(restored.MainObject);
                Assert.Equal("VFX_TestFlame", restoredVfx.name);
                Assert.Equal(7u, restoredVfx.m_Data.CompiledVersion);
                Assert.Equal(3, restoredVfx.m_Imported.Length);

                var exposed = new List<VFXExposedProperty>();
                restoredVfx.GetExposedProperties(exposed);
                Assert.Single(exposed);
                Assert.Equal("FlameIntensity", exposed[0].name);
                Assert.Equal(typeof(float), exposed[0].type);

                var events = new List<string>();
                restoredVfx.GetEvents(events);
                Assert.Single(events);
                Assert.Equal(VisualEffectAsset.PlayEventName, events[0]);

                var restoredCs = Assert.IsType<ComputeShader>(restoredVfx.m_Data.Processors[0][0]);
                Assert.Equal("GeneratedShaders/vfx_flame_update.compute", restoredCs.m_File);
                Assert.True(restoredCs.HasKernel("CSMain"));

                var restoredMat = Assert.IsType<Material>(restoredVfx.m_Data.Processors[0][1]);
                Assert.NotNull(restoredMat.shader);
                Assert.Equal("Hidden/VFX/TestFlame/Output", restoredMat.shader.name);

                var restoredTexVal = Assert.IsType<VFXExpressionValueContainerDesc<Texture>>(restoredVfx.m_Data.Values[1]);
                Assert.Same(extTex, restoredTexVal.value);
            }
            finally
            {
                EditorHooks.Register(prevHooks);
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.UnboundDirectoryPath = prevUnboundDir;
                if (restored != null)
                {
                    foreach (var o in restored.Objects.Values)
                        if (o != null) Object.DestroyImmediate(o, true);
                }
                if (vfx != null) Object.DestroyImmediate(vfx, true);
                if (outMat != null) Object.DestroyImmediate(outMat, true);
                if (outShader != null) Object.DestroyImmediate(outShader, true);
                if (cs != null) Object.DestroyImmediate(cs, true);
                if (extTex != null) Object.DestroyImmediate(extTex, true);
                try { if (System.IO.Directory.Exists(tempRoot)) System.IO.Directory.Delete(tempRoot, true); }
                catch (Exception) { }
            }
        }

        [Fact]
        public void ComputeShaderImporter_StandaloneFallsBackToPackedKernelHeaderWhenFileAbsent()
        {
            var prevLookup = BuiltinShaders.PackedSourceLookup;
            LoadedFile loaded = null;
            try
            {
                const string pkgPath = "Packages/com.unity.visualeffectgraph/Shaders/Sort.compute";
                BuiltinShaders.PackedSourceLookup = name =>
                    name == pkgPath ? "#pragma kernel BitonicSort128\n#pragma kernel MergePass\n" : null;
                var info = new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = "dddddddddddddddddddddddddddddddd",
                    Path = pkgPath,
                    File = "",
                    Kind = "compute",
                };
                loaded = Unbound.Runtime.ComputeShaderImporter.Import(info);
                var cs = Assert.IsType<ComputeShader>(loaded.MainObject);
                Assert.Equal(pkgPath, cs.m_File);
                Assert.True(cs.HasKernel("BitonicSort128"));
                Assert.True(cs.HasKernel("MergePass"));
                Assert.False(cs.HasKernel("NonExistentKernel"));
            }
            finally
            {
                BuiltinShaders.PackedSourceLookup = prevLookup;
                if (loaded?.MainObject != null) Object.DestroyImmediate(loaded.MainObject, true);
            }
        }

        [Fact]
        public void ComputeShaderImporter_PackedRawBinUsesUnityAssetPathAsFileKey()
        {
            string tempDir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "unbound-cs-raw-" + Guid.NewGuid().ToString("N"));
            System.IO.Directory.CreateDirectory(tempDir);
            LoadedFile packedLoaded = null;
            LoadedFile normalLoaded = null;
            try
            {
                const string source = "#pragma kernel MainUploadScatterInstances\n#pragma kernel OccluderDepthDownscale\n";
                string rawBin = System.IO.Path.Combine(tempDir, "0123456789abcdef0123456789abcdef.bin");
                System.IO.File.WriteAllText(rawBin, source);
                const string unityPath = "Packages/com.unity.render-pipelines.universal/Shaders/PostProcessing/OccluderDepthDownscale.compute";
                packedLoaded = Unbound.Runtime.ComputeShaderImporter.Import(new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = "0123456789abcdef0123456789abcdef",
                    Path = unityPath,
                    File = rawBin,
                    Kind = "compute",
                });
                var packedCs = Assert.IsType<ComputeShader>(packedLoaded.MainObject);
                Assert.Equal(unityPath, packedCs.m_File);
                Assert.True(packedCs.HasKernel("OccluderDepthDownscale"));

                // Control: a regular on-disk .compute file retains its disk path for runtime compilation.
                string normalCompute = System.IO.Path.Combine(tempDir, "Scatter.compute");
                System.IO.File.WriteAllText(normalCompute, source);
                normalLoaded = Unbound.Runtime.ComputeShaderImporter.Import(new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = "11111111111111111111111111111111",
                    Path = "Assets/Shaders/Scatter.compute",
                    File = normalCompute,
                    Kind = "compute",
                });
                var normalCs = Assert.IsType<ComputeShader>(normalLoaded.MainObject);
                Assert.Equal(normalCompute, normalCs.m_File);
                Assert.True(normalCs.HasKernel("MainUploadScatterInstances"));
            }
            finally
            {
                if (packedLoaded?.MainObject != null) Object.DestroyImmediate(packedLoaded.MainObject, true);
                if (normalLoaded?.MainObject != null) Object.DestroyImmediate(normalLoaded.MainObject, true);
                if (System.IO.Directory.Exists(tempDir)) System.IO.Directory.Delete(tempDir, true);
            }
        }
    }
}
