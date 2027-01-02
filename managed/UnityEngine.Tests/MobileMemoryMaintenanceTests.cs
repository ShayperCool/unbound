using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Reflection;
using System.Runtime.CompilerServices;
using Unbound.AndroidHost;
using Unbound.Runtime;
using Unbound.Runtime.Profiling;
using Unbound.StandaloneHost;
using UnityEngine;
using UnityEngine.TextCore.Text;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Engine")]
    public class MobileMemoryMaintenanceTests
    {
        static void ForceGcAndFinalizers()
        {
            for (int i = 0; i < 3; i++)
            {
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true, compacting: true);
                GC.WaitForPendingFinalizers();
                GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: true, compacting: true);
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void CreateAndAbandonRenderTexture(int width, int height, int depthBits)
        {
            var rt = new RenderTexture(width, height, depthBits);
            Assert.True(rt.Create());
        }

        [Fact]
        public void MemoryPressure_AccountsForTrackedGpuBytes_AndRenderTextureTracksLifecycle()
        {
            const long mb = 1024L * 1024L;
            // Below 600 MiB threshold on CPU VmRSS alone (450 MiB), so pressure is false.
            Assert.False(Resources.IsMobileUnloadUnderMemoryPressure(
                managedHeapBytes: 32L * mb,
                committedHeapBytes: 48L * mb,
                totalAvailableMemoryBytes: 512L * mb,
                processWorkingSetBytes: 450L * mb,
                totalDeviceMemoryBytes: 4096L * mb,
                trackedGpuBytes: 0L));

            // Adding 160 MiB of tracked GPU/RT bytes pushes effective memory to 610 MiB >= 600 MiB.
            Assert.True(Resources.IsMobileUnloadUnderMemoryPressure(
                managedHeapBytes: 32L * mb,
                committedHeapBytes: 48L * mb,
                totalAvailableMemoryBytes: 512L * mb,
                processWorkingSetBytes: 450L * mb,
                totalDeviceMemoryBytes: 4096L * mb,
                trackedGpuBytes: 160L * mb));

            // Control: small GPU allocation (64 MiB) stays under 600 MiB (514 MiB total).
            Assert.False(Resources.IsMobileUnloadUnderMemoryPressure(
                managedHeapBytes: 32L * mb,
                committedHeapBytes: 48L * mb,
                totalAvailableMemoryBytes: 512L * mb,
                processWorkingSetBytes: 450L * mb,
                totalDeviceMemoryBytes: 4096L * mb,
                trackedGpuBytes: 64L * mb));

            // Verify RenderTexture.TrackedGpuBytes tracks Create() and Release() accurately,
            // including negative-sentinel depth formats (D24_UNorm shadowmap & D32_SFloat_S8_UInt).
            ForceGcAndFinalizers();
            GpuHandleLease.DrainPendingReleases(flushStream: false);
            long beforeRtBytes = RenderTexture.TrackedGpuBytes;
            var rt = new RenderTexture(512, 512, 24);
            var shadowDesc = new RenderTextureDescriptor(512, 512, UnityEngine.Experimental.Rendering.GraphicsFormat.None, UnityEngine.Experimental.Rendering.GraphicsFormat.D24_UNorm);
            var shadowRt = new RenderTexture(shadowDesc);
            var d32s8Desc = new RenderTextureDescriptor(512, 512, UnityEngine.Experimental.Rendering.GraphicsFormat.None, UnityEngine.Experimental.Rendering.GraphicsFormat.D32_SFloat_S8_UInt);
            var d32s8Rt = new RenderTexture(d32s8Desc);
            try
            {
                Assert.True(rt.Create());
                long createdRtBytes = RenderTexture.TrackedGpuBytes;
                // 512*512*4 (RGBA8 color = 1 MiB) + 512*512*4 (24-bit depth = 1 MiB) = 2 MiB.
                Assert.True(createdRtBytes - beforeRtBytes >= 2L * mb,
                    $"Expected >= 2 MiB tracked RT bytes, got delta {createdRtBytes - beforeRtBytes}");
                Assert.True(ProfilerCore.SampleTrackedGpuBytes() >= createdRtBytes);

                Assert.True(shadowRt.Create());
                long afterShadowBytes = RenderTexture.TrackedGpuBytes;
                // D24_UNorm uses negative sentinel Depth24Bits (-24): must still track 512*512*4 = 1 MiB.
                Assert.Equal(mb, afterShadowBytes - createdRtBytes);

                Assert.True(d32s8Rt.Create());
                long afterD32S8Bytes = RenderTexture.TrackedGpuBytes;
                // D32_SFloat_S8_UInt uses negative sentinel Depth32StencilBits (-32): must track 512*512*8 = 2 MiB.
                Assert.Equal(2L * mb, afterD32S8Bytes - afterShadowBytes);

                rt.Release();
                shadowRt.Release();
                d32s8Rt.Release();
                Assert.Equal(beforeRtBytes, RenderTexture.TrackedGpuBytes);
            }
            finally
            {
                Object.DestroyImmediate(rt);
                Object.DestroyImmediate(shadowRt);
                Object.DestroyImmediate(d32s8Rt);
            }

            // Control: finalizing explicitly released RTs must not double-subtract TrackedGpuBytes,
            // while an abandoned RT dropped without Release() MUST subtract via ~GpuHandleLease().
            CreateAndAbandonRenderTexture(512, 512, 24);
            Assert.True(RenderTexture.TrackedGpuBytes >= beforeRtBytes + 2L * mb);
            ForceGcAndFinalizers();
            GpuHandleLease.DrainPendingReleases(flushStream: false);
            Assert.Equal(beforeRtBytes, RenderTexture.TrackedGpuBytes);
        }

        [Fact]
        public void FourthSingleSceneLoad_RunsGcAndNativeTrim_EvenWithoutDetachedAssets()
        {
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            var prevPressure = Resources.MobileUnloadPressureOverride;
            var prevCall = Native.CallOverride;
            int prevSinceGc = Resources.s_MobileSingleUnloadSinceGc;

            try
            {
                int trimCalls = 0;
                Native.CallOverride = (op, _) =>
                {
                    if (op == "bundle-trim-caches") trimCalls++;
                    return "{}";
                };
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                Resources.MobileUnloadPressureOverride = () => false;
                Resources.UnloadUnusedAssetsNow(forceGc: false);
                Resources.s_MobileSingleUnloadSinceGc = 0;
                trimCalls = 0;
                int gcBefore = Resources.s_UnloadGcCount;

                // Loads 1..3 skip GC and native cache trim on low-pressure mobile transitions.
                for (int i = 1; i < Resources.MobileUnloadGcInterval; i++)
                {
                    Resources.UnloadAfterSingleLoad();
                    Assert.Equal(gcBefore, Resources.s_UnloadGcCount);
                    Assert.Equal(0, trimCalls);
                }

                // Load 4 MUST run compacting Gen2 GC and native cache trim even with 0 detached assets.
                Resources.UnloadAfterSingleLoad();
                Assert.Equal(gcBefore + 1, Resources.s_UnloadGcCount);
                Assert.Equal(1, trimCalls);
                Assert.Equal(0, Resources.s_MobileSingleUnloadSinceGc);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                Resources.MobileUnloadPressureOverride = prevPressure;
                Native.CallOverride = prevCall;
                Resources.s_MobileSingleUnloadSinceGc = prevSinceGc;
            }
        }

        [Fact]
        public void PeriodicMobileMaintenance_PrunesDestroyedCaches_EnforcesCooldown_AndPurgesOnPressureOrGrowth()
        {
            var prevPressure = Resources.MobileUnloadPressureOverride;
            var prevCall = Native.CallOverride;
            var prevLog = AndroidEntry.OnMaintenanceLogForTest;

            try
            {
                int trimCalls = 0;
                int fontEvictCalls = 0;
                var logs = new List<string>();
                Native.CallOverride = (op, _) =>
                {
                    if (op == "bundle-trim-caches") trimCalls++;
                    else if (op == "font-evict-lru") fontEvictCalls++;
                    return "{}";
                };
                AndroidEntry.OnMaintenanceLogForTest = msg => logs.Add(msg);

                // Seed destroyed fallback text material and orphaned sprite material.
                var fallbackField = typeof(MaterialManager).GetField(
                    "s_FallbackMaterials",
                    BindingFlags.Static | BindingFlags.NonPublic);
                var spriteMatField = typeof(UnityEngine.TextCore.Text.TextGenerator).GetField(
                    "s_DefaultSpriteMaterials",
                    BindingFlags.Static | BindingFlags.NonPublic);
                Assert.NotNull(fallbackField);
                Assert.NotNull(spriteMatField);
                var fallbackDict = (Dictionary<long, Material>)fallbackField.GetValue(null);
                var spriteMatDict = (Dictionary<int, Material>)spriteMatField.GetValue(null);

                var deadFallbackMat = new Material();
                Object.DestroyImmediate(deadFallbackMat);
                const long testFallbackKey = 0x5A5A5A5A5A5A5A5AL;
                fallbackDict[testFallbackKey] = deadFallbackMat;

                var spriteAsset = ScriptableObject.CreateInstance<SpriteAsset>();
                int spriteAssetId = spriteAsset.GetInstanceID();
                var orphanSpriteMat = new Material { hideFlags = HideFlags.HideAndDontSave };
                spriteMatDict[spriteAssetId] = orphanSpriteMat;
                Object.DestroyImmediate(spriteAsset);

                // Control: a live SpriteAsset's default sprite material MUST be preserved.
                var liveSpriteAsset = ScriptableObject.CreateInstance<SpriteAsset>();
                int liveSpriteAssetId = liveSpriteAsset.GetInstanceID();
                var liveSpriteMat = new Material { hideFlags = HideFlags.HideAndDontSave };
                spriteMatDict[liveSpriteAssetId] = liveSpriteMat;

                // Seed a destroyed camera entry in FrameBuilder.s_MotionTextures so periodic
                // maintenance verifies FrameBuilder.PurgeDestroyedCaches() releases its RT too.
                var motionTexturesField = typeof(FrameBuilder).GetField(
                    "s_MotionTextures",
                    BindingFlags.Static | BindingFlags.NonPublic);
                var motionTextures = (Dictionary<Camera, RenderTexture>)motionTexturesField?.GetValue(null);
                var deadCamGo = new GameObject("DeadMotionCam");
                var deadCam = deadCamGo.AddComponent<Camera>();
                var deadCamMotionRt = new RenderTexture(64, 64, 0);
                deadCamMotionRt.Create();
                motionTextures?.Add(deadCam, deadCamMotionRt);
                Object.DestroyImmediate(deadCamGo);

                // Seed an idle temporary RT to verify periodic housekeeping releases it.
                var idleTemp = RenderTexture.GetTemporary(64, 64, 0);
                RenderTexture.ReleaseTemporary(idleTemp);

                long t0 = Stopwatch.GetTimestamp();
                long ticksPerSec = Stopwatch.Frequency;
                AndroidEntry.ResetPeriodicMaintenanceState(t0);

                // 1) Below pressure and without growth: runs cheap housekeeping + font-evict-lru, no full purge.
                Resources.MobileUnloadPressureOverride = () => false;
                var outcome1 = AndroidEntry.RunPeriodicMobileMaintenance(t0 + ticksPerSec * 15);
                Assert.Equal(AndroidEntry.PeriodicMaintenanceOutcome.HousekeepingOnly, outcome1);
                Assert.False(fallbackDict.ContainsKey(testFallbackKey));
                Assert.False(spriteMatDict.ContainsKey(spriteAssetId));
                Assert.True(orphanSpriteMat.m_Destroyed);
                Assert.True(spriteMatDict.ContainsKey(liveSpriteAssetId));
                Assert.False(liveSpriteMat.m_Destroyed);
                spriteMatDict.Remove(liveSpriteAssetId);
                Object.DestroyImmediate(liveSpriteMat);
                Object.DestroyImmediate(liveSpriteAsset);
                if (motionTextures != null)
                {
                    Assert.False(motionTextures.ContainsKey(deadCam));
                    Assert.True(deadCamMotionRt.m_Destroyed);
                }
                Assert.True(idleTemp.m_Destroyed);
                Assert.Equal(0, trimCalls);
                Assert.Equal(Native.IsReady ? 1 : 0, fontEvictCalls);

                // 2) Under pressure after cooldown: runs compacting GC + native trim + emits one concise log line.
                Resources.MobileUnloadPressureOverride = () => true;
                var outcome2 = AndroidEntry.RunPeriodicMobileMaintenance(t0 + ticksPerSec * 40);
                Assert.Equal(AndroidEntry.PeriodicMaintenanceOutcome.FullGcAndNativePurge, outcome2);
                Assert.Equal(1, trimCalls);
                Assert.Single(logs);
                Assert.Contains("periodic memory purge", logs[0]);

                // 3) Control (cooldown enforcement): 5s later even under pressure must NOT re-purge.
                var outcome3 = AndroidEntry.RunPeriodicMobileMaintenance(t0 + ticksPerSec * 45);
                Assert.Equal(AndroidEntry.PeriodicMaintenanceOutcome.HousekeepingOnly, outcome3);
                Assert.Equal(1, trimCalls);

                // 4) Pure RSS growth delta (>= 32 MiB) without managed pressure triggers native-only purge
                //    once the 20s cooldown has elapsed.
                Resources.MobileUnloadPressureOverride = () => false;
                long currentRss = ProfilerCore.SampleWorkingSetBytes();
                if (currentRss > AndroidEntry.PeriodicRssGrowthTriggerBytes + 1024 * 1024)
                {
                    AndroidEntry.s_LastPurgeRssBytes = currentRss - AndroidEntry.PeriodicRssGrowthTriggerBytes - 1024 * 1024;
                    AndroidEntry.s_LastPurgeManagedBytes = GC.GetTotalMemory(false);
                    var outcome4 = AndroidEntry.RunPeriodicMobileMaintenance(t0 + ticksPerSec * 70);
                    Assert.Equal(AndroidEntry.PeriodicMaintenanceOutcome.NativePurgeOnly, outcome4);
                    Assert.Equal(2, trimCalls);
                    Assert.Equal(2, logs.Count);
                }
            }
            finally
            {
                Resources.MobileUnloadPressureOverride = prevPressure;
                Native.CallOverride = prevCall;
                AndroidEntry.OnMaintenanceLogForTest = prevLog;
                AndroidEntry.ResetPeriodicMaintenanceState(long.MinValue);
            }
        }

        [Fact]
        public void PostBootCleanup_AndAdditiveSceneLoad_TrimNativeCachesBelowRssPressure()
        {
            var prevPressure = Resources.MobileUnloadPressureOverride;
            var prevCall = Native.CallOverride;
            var prevLog = AndroidEntry.OnMaintenanceLogForTest;
            int prevLastFullFrame = Resources.s_LastFullUnloadFrame;
            bool prevFirst = AndroidEntry.s_PendingPostFirstFrameCleanup;
            bool prevSingle = AndroidEntry.s_PendingPostSceneLoadCleanup;
            bool prevAdditive = AndroidEntry.s_PendingAdditiveSceneLoadCleanup;

            try
            {
                int trimCalls = 0;
                var logs = new List<string>();
                Native.CallOverride = (op, _) =>
                {
                    if (op == "bundle-trim-caches") trimCalls++;
                    return "{}";
                };
                AndroidEntry.OnMaintenanceLogForTest = msg => logs.Add(msg);
                Resources.MobileUnloadPressureOverride = () => false;
                Resources.s_LastFullUnloadFrame = -1;
                AndroidEntry.ResetPeriodicMaintenanceState(long.MinValue);

                // 1) Post-boot cleanup ALWAYS trims native caches even below RSS pressure threshold.
                AndroidEntry.s_PendingPostFirstFrameCleanup = true;
                Assert.True(AndroidEntry.RunPendingPostLoadCleanup());
                Assert.Equal(1, trimCalls);
                Assert.Single(logs);
                Assert.Contains("post-boot", logs[0]);

                // 2) Immediate additive load within 5s cooldown skips duplicate native trim.
                AndroidEntry.s_PendingAdditiveSceneLoadCleanup = true;
                Assert.False(AndroidEntry.RunPendingPostLoadCleanup());
                Assert.Equal(1, trimCalls);

                // 3) Additive load after cooldown runs lightweight native trim without blocking GC.
                AndroidEntry.s_LastPurgeTicks = Stopwatch.GetTimestamp() - Stopwatch.Frequency * 10;
                AndroidEntry.s_PendingAdditiveSceneLoadCleanup = true;
                Assert.True(AndroidEntry.RunPendingPostLoadCleanup());
                Assert.Equal(2, trimCalls);
                Assert.Equal(2, logs.Count);
                Assert.Contains("additive-load", logs[1]);
            }
            finally
            {
                Resources.MobileUnloadPressureOverride = prevPressure;
                Native.CallOverride = prevCall;
                AndroidEntry.OnMaintenanceLogForTest = prevLog;
                Resources.s_LastFullUnloadFrame = prevLastFullFrame;
                AndroidEntry.s_PendingPostFirstFrameCleanup = prevFirst;
                AndroidEntry.s_PendingPostSceneLoadCleanup = prevSingle;
                AndroidEntry.s_PendingAdditiveSceneLoadCleanup = prevAdditive;
                AndroidEntry.ResetPeriodicMaintenanceState(long.MinValue);
            }
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void CreateAndAbandonSkinnedMeshRenderer(ulong syntheticOutputId)
        {
            var smr = new SkinnedMeshRenderer();
            smr.AttachSkinOutputForTest(syntheticOutputId);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void CreateAndAbandonParticleSystemRenderer(ulong syntheticBufferId)
        {
            var psr = new ParticleSystemRenderer();
            psr.AttachParticleBufferForTest(syntheticBufferId);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static ulong CreateAndAbandonAudioClip()
        {
            var clip = AudioClip.Create("AbandonedClip", 256, 1, 44100, stream: false);
            return clip.m_Handle;
        }

        [Fact]
        public void FinalizerLeases_ReleaseNativeSkinParticleAndAudioHandles_WhenDroppedWithoutDestroy()
        {
            var prevSkinHook = SkinnedMeshRenderer.OnDrainSkinOutputReleaseForTest;
            var prevParticleHook = ParticleSystemRenderer.OnDrainParticleBufferReleaseForTest;
            var prevAudioHook = AudioClip.OnDrainClipReleaseForTest;

            try
            {
                // Flush any unrelated pending finalizers first.
                GpuHandleLease.DrainPendingReleases(flushStream: false);

                var drainedSkinIds = new List<ulong>();
                var drainedParticleIds = new List<ulong>();
                var drainedAudioHandles = new List<ulong>();
                SkinnedMeshRenderer.OnDrainSkinOutputReleaseForTest = id => drainedSkinIds.Add(id);
                ParticleSystemRenderer.OnDrainParticleBufferReleaseForTest = id => drainedParticleIds.Add(id);
                AudioClip.OnDrainClipReleaseForTest = handle => drainedAudioHandles.Add(handle);

                const ulong abandonedSkinId = 0x7001_0001UL;
                const ulong destroyedSkinId = 0x7001_0002UL;
                const ulong abandonedParticleId = 0x7002_0001UL;
                const ulong destroyedParticleId = 0x7002_0002UL;

                // Control: explicitly destroyed objects disarm their leases and MUST NOT queue finalizer releases.
                var destroyedSmrGo = new GameObject("DestroyedSmr");
                var destroyedSmr = destroyedSmrGo.AddComponent<SkinnedMeshRenderer>();
                destroyedSmr.AttachSkinOutputForTest(destroyedSkinId);
                Object.DestroyImmediate(destroyedSmrGo);

                var destroyedPsrGo = new GameObject("DestroyedPsr");
                var destroyedPsr = destroyedPsrGo.AddComponent<ParticleSystemRenderer>();
                destroyedPsr.AttachParticleBufferForTest(destroyedParticleId);
                Object.DestroyImmediate(destroyedPsrGo);

                var destroyedClip = AudioClip.Create("DestroyedClip", 128, 1, 44100, stream: false);
                ulong destroyedClipHandle = destroyedClip.m_Handle;
                Object.DestroyImmediate(destroyedClip);

                // Abandoned objects dropped without Destroy() MUST release via finalizer + main-thread drain.
                CreateAndAbandonSkinnedMeshRenderer(abandonedSkinId);
                CreateAndAbandonParticleSystemRenderer(abandonedParticleId);
                ulong abandonedClipHandle = CreateAndAbandonAudioClip();

                ForceGcAndFinalizers();
                GpuHandleLease.DrainPendingReleases(flushStream: false);

                Assert.Contains(abandonedSkinId, drainedSkinIds);
                Assert.DoesNotContain(destroyedSkinId, drainedSkinIds);

                Assert.Contains(abandonedParticleId, drainedParticleIds);
                Assert.DoesNotContain(destroyedParticleId, drainedParticleIds);

                Assert.Contains(abandonedClipHandle, drainedAudioHandles);
                Assert.DoesNotContain(destroyedClipHandle, drainedAudioHandles);
            }
            finally
            {
                SkinnedMeshRenderer.OnDrainSkinOutputReleaseForTest = prevSkinHook;
                ParticleSystemRenderer.OnDrainParticleBufferReleaseForTest = prevParticleHook;
                AudioClip.OnDrainClipReleaseForTest = prevAudioHook;
            }
        }
    }
}
