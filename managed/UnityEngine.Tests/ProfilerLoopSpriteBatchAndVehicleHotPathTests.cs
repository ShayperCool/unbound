using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unbound.Runtime.Profiling;
using Unity.Profiling;
using UnityEngine.LowLevel;
using UnityEngine.Profiling;
using Xunit;
using PL = UnityEngine.PlayerLoop;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed unsafe class ProfilerLoopSpriteBatchAndVehicleHotPathTests
    {
        static readonly FieldInfo s_NativeApi = typeof(Native).GetField("s_Api", BindingFlags.NonPublic | BindingFlags.Static);
        static readonly FieldInfo s_NativeReady = typeof(Native).GetField("s_Ready", BindingFlags.NonPublic | BindingFlags.Static);

        static int s_MockSpriteBatchEndFrameCalls;

        [UnmanagedCallersOnly]
        static void MockSpriteBatchEndFrame(int releaseAll) => s_MockSpriteBatchEndFrameCalls++;

        [UnmanagedCallersOnly]
        static void NoSubmit(byte* commands, long length) { }

        [UnmanagedCallersOnly]
        static void NoSubmitEx(byte* commands, long length, int endFrames, uint flags) { }

        [Fact]
        public void ProfilerCoreZeroRecorderEndFrameIsZeroAllocAndMemoryReadsDeduplicateAndThrottle()
        {
            bool prevDetailed = ProfilerCore.DetailedTimingEnabled;
            int prevFrame = Time.s_FrameCount;
            ProfilerCore.DetailedTimingEnabled = false;
            try
            {
                // 1. Parser unit check & malformed input control.
                Assert.True(ProfilerCore.TryParseProcStatm("4446 1910 1566 1232 0 139 0\n"u8, 4096, out long parsedWs, out long parsedRes));
                Assert.Equal(1910L * 4096L, parsedWs);
                Assert.Equal(4446L * 4096L, parsedRes);
                Assert.False(ProfilerCore.TryParseProcStatm(ReadOnlySpan<byte>.Empty, 4096, out _, out _));
                Assert.False(ProfilerCore.TryParseProcStatm("4446\n"u8, 4096, out _, out _));
                Assert.False(ProfilerCore.TryParseProcStatm("abc def"u8, 4096, out _, out _));

                // 2. 0-recorder ProfilerCore.EndFrame() early-out allocates 0 bytes.
                Assert.Equal(0, ProfilerCore.ActiveRecorderCount);
                ProfilerCore.EndFrame(); // warm up
                long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 64; i++)
                    ProfilerCore.EndFrame();
                long allocAfter = GC.GetAllocatedBytesForCurrentThread();
                Assert.Equal(0L, allocAfter - allocBefore);

                // 3. Control: starting "GC Allocated In Frame" baselines and captures per-frame allocations.
                // Allocate on the LOH (> 85 KiB) so GC.GetTotalAllocatedBytes(precise: false) reflects it immediately.
                using (var gcRec = ProfilerRecorder.StartNew(ProfilerCategory.Memory, "GC Allocated In Frame"))
                {
                    Assert.Equal(1, ProfilerCore.ActiveRecorderCount);
                    var scratch = new byte[131072];
                    GC.KeepAlive(scratch);
                    ProfilerCore.EndFrame();
                    Assert.True(gcRec.LastValue >= 131072L, $"Expected >= 131072 bytes allocated in frame, got {gcRec.LastValue}");
                }
                Assert.Equal(0, ProfilerCore.ActiveRecorderCount);

                // 3b. Starting a disposed recorder (including racing SetRecorderRunning on a
                // previously resolved Recorder reference) must never resurrect ActiveRecorderCount.
                ulong disposedHandle = ProfilerCore.CreateRecorder(0, ushort.MaxValue, "GC Allocated In Frame", 1, ProfilerRecorderOptions.StartImmediately);
                var disposedObj = ProfilerCore.RecorderOf(disposedHandle);
                Assert.NotNull(disposedObj);
                Assert.Equal(1, ProfilerCore.ActiveRecorderCount);
                ProfilerCore.ReleaseRecorder(disposedHandle);
                Assert.Equal(0, ProfilerCore.ActiveRecorderCount);
                ProfilerCore.SetRecorderRunning(disposedObj, true);
                Assert.Equal(0, ProfilerCore.ActiveRecorderCount);
                Assert.False(disposedObj.Running);

                // 4. OS memory sampling deduplicates across all 3 memory stats + Profiler getters in one frame.
                Time.s_FrameCount = prevFrame + 10;
                ProfilerCore.InvalidateOsMemoryCache();
                long readsBefore = ProfilerCore.OsMemoryReadCount;

                using var sysUsed = ProfilerRecorder.StartNew(ProfilerCategory.Memory, "System Used Memory");
                using var totalUsed = ProfilerRecorder.StartNew(ProfilerCategory.Memory, "Total Used Memory");
                using var totalReserved = ProfilerRecorder.StartNew(ProfilerCategory.Memory, "Total Reserved Memory");

                ProfilerCore.EndFrame();
                long allocMem = Profiler.GetTotalAllocatedMemoryLong();
                long resMem = Profiler.GetTotalReservedMemoryLong();
                long unusedMem = Profiler.GetTotalUnusedReservedMemoryLong();

                Assert.Equal(readsBefore + 1, ProfilerCore.OsMemoryReadCount);
                Assert.True(allocMem > 0);
                Assert.True(resMem >= allocMem);
                Assert.Equal(allocMem, sysUsed.LastValue);
                Assert.Equal(allocMem, totalUsed.LastValue);
                Assert.Equal(resMem, totalReserved.LastValue);
                Assert.Equal(Math.Max(0L, resMem - allocMem), unusedMem);

                // 5. Throttle across consecutive frames within the 250 ms TTL.
                Time.s_FrameCount++;
                ProfilerCore.EndFrame();
                Assert.Equal(readsBefore + 1, ProfilerCore.OsMemoryReadCount);

                // 6. On Linux/Android, even an uncached /proc/self/statm read allocates 0 bytes.
                if (OperatingSystem.IsLinux() || OperatingSystem.IsAndroid())
                {
                    ProfilerCore.InvalidateOsMemoryCache();
                    long memAllocBefore = GC.GetAllocatedBytesForCurrentThread();
                    long ws = Profiler.GetTotalAllocatedMemoryLong();
                    long rv = Profiler.GetTotalReservedMemoryLong();
                    long uv = Profiler.GetTotalUnusedReservedMemoryLong();
                    long memAllocAfter = GC.GetAllocatedBytesForCurrentThread();
                    Assert.True(ws > 0 && rv >= ws && uv >= 0);
                    Assert.Equal(0L, memAllocAfter - memAllocBefore);
                    Assert.Equal(readsBefore + 2, ProfilerCore.OsMemoryReadCount);
                }
            }
            finally
            {
                Time.s_FrameCount = prevFrame;
                ProfilerCore.DetailedTimingEnabled = prevDetailed;
            }
        }

        struct CacheTestNode { }

        [Fact]
        public void PlayerLoopCompiledPlanCachesSteadyStateAndInvalidatesOnCallbackMutationOrReflectionRestore()
        {
            const BindingFlags StaticPrivate = BindingFlags.Static | BindingFlags.NonPublic;
            var savedLoop = UnityEngine.LowLevel.PlayerLoop.GetCurrentPlayerLoop();
            var engineDict = (Dictionary<Type, List<Action>>)typeof(PlayerLoopDriver).GetField("s_Engine", StaticPrivate).GetValue(null);
            var bootedField = typeof(PlayerLoopDriver).GetField("s_Booted", StaticPrivate);
            bool savedBooted = (bool)bootedField.GetValue(null);
            double savedTime = Time.s_Time;
            double savedFixed = Time.s_FixedTime;
            bool savedFixedStarted = Time.s_FixedStarted;
            int hitsA = 0;
            int hitsB = 0;
            try
            {
                PlayerLoopDriver.Register(typeof(CacheTestNode), () => hitsA++);
                var originalList = engineDict[typeof(CacheTestNode)];

                var customLoop = new PlayerLoopSystem
                {
                    subSystemList = new[]
                    {
                        new PlayerLoopSystem
                        {
                            type = typeof(PL.Update),
                            subSystemList = new[]
                            {
                                new PlayerLoopSystem { type = typeof(CacheTestNode) }
                            }
                        }
                    }
                };

                UnityEngine.LowLevel.PlayerLoop.SetPlayerLoop(customLoop);
                bootedField.SetValue(null, true);
                Time.s_FixedStarted = true;

                var input = new FrameInput { RealDeltaTime = 0.016f, FixedStep = 0.016, Focused = 1 };

                // First tick compiles the plan once.
                long compilesBefore = PlayerLoopDriver.s_PlanCompileCount;
                PlayerLoopDriver.Tick(&input);
                long compilesAfterFirst = PlayerLoopDriver.s_PlanCompileCount;
                Assert.Equal(compilesBefore + 1, compilesAfterFirst);
                Assert.Equal(1, hitsA);

                // Steady-state ticks reuse the compiled plan with 0 recompiles.
                for (int i = 0; i < 10; i++)
                    PlayerLoopDriver.Tick(&input);
                Assert.Equal(compilesAfterFirst, PlayerLoopDriver.s_PlanCompileCount);
                Assert.Equal(11, hitsA);

                // Control 1: Registering an additional engine callback invalidates the version and recompiles.
                PlayerLoopDriver.Register(typeof(CacheTestNode), () => hitsB++);
                PlayerLoopDriver.Tick(&input);
                Assert.Equal(compilesAfterFirst + 1, PlayerLoopDriver.s_PlanCompileCount);
                Assert.Equal(12, hitsA);
                Assert.Equal(1, hitsB);

                // Control 2: Structural mutation of s_Engine (Remove/Add) invalidates via Dictionary._version.
                engineDict.Remove(typeof(CacheTestNode));
                PlayerLoopDriver.Tick(&input);
                Assert.Equal(compilesAfterFirst + 2, PlayerLoopDriver.s_PlanCompileCount);
                Assert.Equal(12, hitsA);
                Assert.Equal(1, hitsB);

                // Control 3: Re-inserting original callback list via indexer + InvalidateCompiledPlan
                // invalidates and restores original callbacks immediately.
                engineDict[typeof(CacheTestNode)] = originalList;
                PlayerLoopDriver.InvalidateCompiledPlan();
                PlayerLoopDriver.Tick(&input);
                Assert.Equal(compilesAfterFirst + 3, PlayerLoopDriver.s_PlanCompileCount);
                Assert.Equal(13, hitsA);
                Assert.Equal(1, hitsB);
            }
            finally
            {
                engineDict.Remove(typeof(CacheTestNode));
                bootedField.SetValue(null, savedBooted);
                Time.s_Time = savedTime;
                Time.s_FixedTime = savedFixed;
                Time.s_FixedStarted = savedFixedStarted;
                UnityEngine.LowLevel.PlayerLoop.SetPlayerLoop(savedLoop);
            }
        }

        [Fact]
        public void CommandStreamSkipsSpriteBatchEndFrameWhenNoSpritesBatchedAndCallsWhenTouched()
        {
            object prevApi = s_NativeApi.GetValue(null);
            object prevReady = s_NativeReady.GetValue(null);
            s_MockSpriteBatchEndFrameCalls = 0;
            try
            {
                GfxStream.Flush();
                GfxStream.ClearDomainState();
                var api = new NativeApi
                {
                    Version = NativeApi.CurrentVersion,
                    SubmitCommands = &NoSubmit,
                    SubmitCommandsEx = &NoSubmitEx,
                    SpriteBatchEndFrame = &MockSpriteBatchEndFrame,
                };
                Native.Initialize(&api);

                // Frame 1: pure 3D mesh draw -> zero batched sprites -> SpriteBatchEndFrame is skipped.
                GfxStream.BeginFrame(320, 180, ColorSpace.Gamma);
                GfxStream.DrawFastNoProps(42UL, 0, 7UL, 0, Matrix4x4.identity, flipWinding: false);
                Assert.False(GfxStream.SpriteBatchTouchedThisFrame);
                GfxStream.EndFrame();
                Assert.Equal(0, s_MockSpriteBatchEndFrameCalls);

                // Frame 2: sprite batch handle (>= SpriteBatchHandleBase) arms the idle drain window
                // so SpriteBatchPool::end_frame ticks on the active frame and across the full
                // DYNAMIC_HANDLE_IDLE_FRAMES window for 2D-to-3D transitions, then goes silent.
                GfxStream.BeginFrame(320, 180, ColorSpace.Gamma);
                GfxStream.DrawFastNoProps(GfxStream.SpriteBatchHandleBase + 1UL, 0, 7UL, 0, Matrix4x4.identity, flipWinding: false);
                Assert.Equal(GfxStream.SpriteBatchIdleDrainFrames, GfxStream.SpriteBatchIdleFramesRemaining);
                GfxStream.EndFrame();
                Assert.Equal(1, s_MockSpriteBatchEndFrameCalls);
                Assert.Equal(GfxStream.SpriteBatchIdleDrainFrames - 1, GfxStream.SpriteBatchIdleFramesRemaining);

                // Subsequent pure-3D frames drain the remaining idle window so retained sprite
                // caches and excess GPU dynamic handles are evicted.
                for (int i = 1; i < GfxStream.SpriteBatchIdleDrainFrames; i++)
                {
                    GfxStream.BeginFrame(320, 180, ColorSpace.Gamma);
                    GfxStream.DrawFastNoProps(99UL, 0, 7UL, 0, Matrix4x4.identity, flipWinding: false);
                    GfxStream.EndFrame();
                }
                Assert.Equal(GfxStream.SpriteBatchIdleDrainFrames, s_MockSpriteBatchEndFrameCalls);
                Assert.Equal(0, GfxStream.SpriteBatchIdleFramesRemaining);
                Assert.False(GfxStream.SpriteBatchTouchedThisFrame);

                // Once the drain window elapses, pure-3D frames skip SpriteBatchEndFrame completely.
                for (int i = 0; i < 5; i++)
                {
                    GfxStream.BeginFrame(320, 180, ColorSpace.Gamma);
                    GfxStream.DrawFastNoProps(99UL, 0, 7UL, 0, Matrix4x4.identity, flipWinding: false);
                    GfxStream.EndFrame();
                }
                Assert.Equal(GfxStream.SpriteBatchIdleDrainFrames, s_MockSpriteBatchEndFrameCalls);
            }
            finally
            {
                GfxStream.Flush();
                GfxStream.ClearDomainState();
                s_NativeApi.SetValue(null, prevApi);
                s_NativeReady.SetValue(null, prevReady);
            }
        }

        [Fact]
        public void VehiclesFindRigidbodyCacheSkipsSteadyStateWalksAndInvalidatesOnReparentAndRigidbodyChange()
        {
            var carA = new GameObject("VehicleCacheA");
            var carB = new GameObject("VehicleCacheB");
            var mid = new GameObject("VehicleCacheMid");
            var wheelGo = new GameObject("VehicleCacheWheel");
            try
            {
                var rbA = carA.AddComponent<Rigidbody>();
                var rbB = carB.AddComponent<Rigidbody>();
                wheelGo.transform.SetParent(carA.transform, false);
                var wheel = wheelGo.AddComponent<WheelCollider>();
                PhysicsWorld.Flush();

                // Warm up initial lookup and vehicle update.
                Assert.Same(rbA, Vehicles.FindRigidbodyCached(wheel));
                Vehicles.Update(0.02f);
                wheel.GetWorldPose(out _, out _);

                // Steady-state calls must perform zero additional W.FindRigidbody parent walks.
                long walksBefore = Vehicles.s_FindRigidbodyFullWalks;
                for (int i = 0; i < 20; i++)
                {
                    Vehicles.Update(0.02f);
                    Assert.Same(rbA, Vehicles.FindRigidbodyCached(wheel));
                    wheel.GetWorldPose(out _, out _);
                }
                Assert.Equal(walksBefore, Vehicles.s_FindRigidbodyFullWalks);

                // Control 1: reparenting wheel to carB invalidates cache and resolves to rbB.
                wheelGo.transform.SetParent(carB.transform, false);
                Assert.Same(rbB, Vehicles.FindRigidbodyCached(wheel));
                Assert.True(Vehicles.s_FindRigidbodyFullWalks > walksBefore);

                // Control 2: detaching wheel to root invalidates cache and resolves to null.
                wheelGo.transform.SetParent(null, false);
                Assert.Null(Vehicles.FindRigidbodyCached(wheel));

                // Control 3: adding and removing a Rigidbody on an intermediate parent invalidates cache without reparenting.
                mid.transform.SetParent(carA.transform, false);
                wheelGo.transform.SetParent(mid.transform, false);
                Assert.Same(rbA, Vehicles.FindRigidbodyCached(wheel));
                var rbMid = mid.AddComponent<Rigidbody>();
                PhysicsWorld.Flush();
                Assert.Same(rbMid, Vehicles.FindRigidbodyCached(wheel));
                Object.DestroyImmediate(rbMid);
                PhysicsWorld.Flush();
                Assert.Same(rbA, Vehicles.FindRigidbodyCached(wheel));
            }
            finally
            {
                Object.DestroyImmediate(wheelGo);
                Object.DestroyImmediate(mid);
                Object.DestroyImmediate(carA);
                Object.DestroyImmediate(carB);
                PhysicsWorld.Flush();
            }
        }
    }
}
