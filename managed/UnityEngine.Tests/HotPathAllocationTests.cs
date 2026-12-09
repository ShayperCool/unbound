using System;
using System.Collections.Generic;
using System.Reflection;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using UnityEngine.Animations;
using UnityEngine.Tilemaps;
using UnityEngine.UIElements;
using Xunit;
using static UnityEngine.Tests.AllocationMeasurement;

namespace UnityEngine.Tests
{
    /// <summary>Verifies correctness and steady-state zero managed allocation across hot per-frame
    /// paths: UQuery.Q, EventDispatcher queue processing, Input missing-axis/button lookup,
    /// Camera.allCamerasCount/GetAllCameras, AtomicSafetyHandle flag toggles, JobSystem
    /// scheduling/pooling/CombineDependencies, Physics/Physics2D single ray queries,
    /// Tilemap animated-cell updates, and ConstraintSystem updates.</summary>
    [Collection("Frames")]
    public sealed class HotPathAllocationTests
    {
        static long MeasureZeroAlloc(Action step, int warmup = 64, int iterations = 256)
        {
            for (int i = 0; i < warmup; i++) step();
            EmptyAllocationContext();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < iterations; i++) step();
            return GC.GetAllocatedBytesForCurrentThread() - before;
        }

        [Fact]
        public void UQueryQ_MatchesInPreOrderAndAllocatesZero()
        {
            var root = new VisualElement { name = "Root" };
            var branchA = new VisualElement { name = "BranchA" };
            branchA.AddToClassList("group");
            var labelA = new Label { name = "Target" };
            labelA.AddToClassList("hud");
            labelA.AddToClassList("active");
            var branchB = new VisualElement { name = "BranchB" };
            var labelB = new Label { name = "Target" };
            labelB.AddToClassList("hud");
            labelB.AddToClassList("secondary");

            branchA.Add(labelA);
            branchB.Add(labelB);
            root.Add(branchA);
            root.Add(branchB);

            // Edge cases & pre-order correctness.
            Assert.Throws<ArgumentNullException>(() => ((VisualElement)null).Q<VisualElement>("Root"));
            Assert.Throws<ArgumentNullException>(() => ((VisualElement)null).Q("Root", "hud"));
            Assert.Same(root, root.Q<VisualElement>(null, (string)null));
            Assert.Null(root.Q("", ""));
            Assert.Same(labelA, root.Q<Label>("Target"));
            Assert.Same(labelA, root.Q("Target", "hud"));
            Assert.Same(labelB, root.Q<Label>("Target", "secondary"));
            Assert.Same(labelA, root.Q<Label>("Target", "hud", "active"));
            Assert.Same(labelA, root.Q<Label>("Target", null, "active"));
            Assert.Null(root.Q<Label>("Target", "hud", "missing"));
            Assert.Null(root.Q<Button>("Target", "hud"));

            var classes = new[] { "hud", "active" };
            VisualElement found = null;
            long bytes = MeasureZeroAlloc(() =>
            {
                found = root.Q<Label>("Target", "active");
                found = root.Q("Target", "hud");
                found = root.Q<Label>("Target", classes);
                found = root.Q<Label>("DoesNotExist", "missing");
            });
            GC.KeepAlive(found);
            Assert.Equal(0, bytes);
        }

        sealed class ZeroAllocTestEvent : EventBase<ZeroAllocTestEvent>
        {
            protected override void Init()
            {
                base.Init();
                LocalInit();
            }

            void LocalInit()
            {
                bubbles = false;
                tricklesDown = false;
            }
        }

        [Fact]
        public void EventDispatcher_EmptyAndQueuedDispatchAllocatesZero()
        {
            var createDefault = typeof(EventDispatcher).GetMethod("CreateDefault", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static);
            var dispatcher = (EventDispatcher)createDefault.Invoke(null, null);
            var panelType = typeof(VisualElement).Assembly.GetType("UnityEngine.UIElements.Panel");
            using var panel = (Panel)Activator.CreateInstance(
                panelType,
                BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance,
                null,
                new object[] { null, ContextType.Player, dispatcher, null },
                null);

            var target = new VisualElement { name = "Target" };
            panel.visualTree.Add(target);
            int handled = 0;
            target.RegisterCallback<ZeroAllocTestEvent>(_ => handled++);

            // Verify empty gate close/open and context push/pop allocate nothing.
            long emptyBytes = MeasureZeroAlloc(() =>
            {
                dispatcher.CloseGate();
                dispatcher.OpenGate();
                dispatcher.PushDispatcherContext();
                dispatcher.PopDispatcherContext();
            });
            Assert.Equal(0, emptyBytes);

            // Verify queued pooled event dispatch reuses the pooled queue and drains properly.
            int beforeHandled = handled;
            long queuedBytes = MeasureZeroAlloc(() =>
            {
                dispatcher.CloseGate();
                using (var evt = ZeroAllocTestEvent.GetPooled())
                {
                    evt.target = target;
                    dispatcher.Dispatch(evt, panel, DispatchMode.Queued);
                }
                dispatcher.OpenGate();
            });
            Assert.Equal(beforeHandled + 64 + 256, handled);
            Assert.Equal(0, queuedBytes);
        }

        [Fact]
        public void Input_MissingAxisAndButtonQueriesDoNotThrowOrAllocate()
        {
            Input.ConfigureAxes(new[]
            {
                new Input.InputAxis { Name = "Jump", Positive = "space", AltPositive = "" },
            });
            try
            {
                Assert.Equal(0f, Input.GetAxisRawOrDefault("__MissingAxis_O052__"));
                Assert.False(Input.GetButtonDownOrDefault("__MissingButton_O052__"));

                float axisSum = 0f;
                bool btn = false;
                long bytes = MeasureZeroAlloc(() =>
                {
                    axisSum += Input.GetAxisRawOrDefault("__MissingAxis_O052__");
                    btn |= Input.GetButtonDownOrDefault("__MissingButton_O052__");
                    btn |= Input.GetButton("Jump");
                    btn |= Input.GetButtonDown("Jump");
                    btn |= Input.GetButtonUp("Jump");
                });
                GC.KeepAlive(axisSum);
                GC.KeepAlive(btn);
                Assert.Equal(0, bytes);
            }
            finally
            {
                Input.ConfigureAxes(Array.Empty<Input.InputAxis>());
            }
        }

        [Fact]
        public void Camera_AllCamerasCountAndGetAllCameras_DepthOrderAndZeroAlloc()
        {
            var goA = new GameObject("CamA");
            var camA = goA.AddComponent<Camera>();
            camA.depth = 10f;
            var goB = new GameObject("CamB");
            var camB = goB.AddComponent<Camera>();
            camB.depth = -5f;
            var goOff = new GameObject("CamOff");
            var camOff = goOff.AddComponent<Camera>();
            camOff.enabled = false;
            try
            {
                int count = Camera.allCamerasCount;
                Assert.True(count >= 2);

                var buf = new Camera[count];
                int written = Camera.GetAllCameras(buf);
                Assert.Equal(count, written);
                int idxB = Array.IndexOf(buf, camB);
                int idxA = Array.IndexOf(buf, camA);
                Assert.True(idxB >= 0 && idxA >= 0 && idxB < idxA, "expected lower-depth camera first");
                Assert.Equal(-1, Array.IndexOf(buf, camOff));

                // Smaller buffer returns only what fits without throwing.
                var small = new Camera[1];
                Assert.Equal(1, Camera.GetAllCameras(small));

                // Null buffer throws NullReferenceException (matching Unity) and leaves scratch empty.
                Assert.Throws<NullReferenceException>(() => Camera.GetAllCameras(null));
                var scratchField = typeof(Camera).GetField("s_ActiveScratch", BindingFlags.NonPublic | BindingFlags.Static);
                var scratch = (List<Camera>)scratchField.GetValue(null);
                Assert.Empty(scratch);

                int sink = 0;
                long bytes = MeasureZeroAlloc(() =>
                {
                    sink += Camera.allCamerasCount;
                    sink += Camera.GetAllCameras(buf);
                });
                GC.KeepAlive(sink);
                Assert.Equal(0, bytes);
            }
            finally
            {
                Object.DestroyImmediate(goA);
                Object.DestroyImmediate(goB);
                Object.DestroyImmediate(goOff);
            }
        }

        [Fact]
        public void AtomicSafetyHandle_FlagAccessorsRoundTripAndAllocateZero()
        {
            var handle = AtomicSafetyHandle.Create();
            try
            {
                var secondary = handle;
                AtomicSafetyHandle.UseSecondaryVersion(ref secondary);
                AtomicSafetyHandle.SetAllowSecondaryVersionWriting(handle, false);
                Assert.True(Unbound.Runtime.Safety.IsReadOnlyView(secondary));
                AtomicSafetyHandle.SetAllowSecondaryVersionWriting(handle, true);
                Assert.False(Unbound.Runtime.Safety.IsReadOnlyView(secondary));

                AtomicSafetyHandle.SetAllowReadOrWriteAccess(handle, false);
                Assert.False(AtomicSafetyHandle.GetAllowReadOrWriteAccess(handle));
                AtomicSafetyHandle.SetAllowReadOrWriteAccess(handle, true);
                Assert.True(AtomicSafetyHandle.GetAllowReadOrWriteAccess(handle));

                AtomicSafetyHandle.SetNestedContainer(handle, true);
                Assert.True(AtomicSafetyHandle.GetNestedContainer(handle));
                AtomicSafetyHandle.SetNestedContainer(handle, false);
                Assert.False(AtomicSafetyHandle.GetNestedContainer(handle));

                AtomicSafetyHandle.SetBumpSecondaryVersionOnScheduleWrite(handle, true);
                AtomicSafetyHandle.SetBumpSecondaryVersionOnScheduleWrite(handle, false);

                bool sink = false;
                long bytes = MeasureZeroAlloc(() =>
                {
                    AtomicSafetyHandle.SetAllowSecondaryVersionWriting(handle, false);
                    AtomicSafetyHandle.SetAllowSecondaryVersionWriting(handle, true);
                    AtomicSafetyHandle.SetAllowReadOrWriteAccess(handle, false);
                    sink ^= AtomicSafetyHandle.GetAllowReadOrWriteAccess(handle);
                    AtomicSafetyHandle.SetAllowReadOrWriteAccess(handle, true);
                    AtomicSafetyHandle.SetNestedContainer(handle, true);
                    sink ^= AtomicSafetyHandle.GetNestedContainer(handle);
                    AtomicSafetyHandle.SetNestedContainer(handle, false);
                    AtomicSafetyHandle.SetBumpSecondaryVersionOnScheduleWrite(handle, true);
                    AtomicSafetyHandle.SetBumpSecondaryVersionOnScheduleWrite(handle, false);
                });
                GC.KeepAlive(sink);
                Assert.Equal(0, bytes);
            }
            finally
            {
                AtomicSafetyHandle.Release(handle);
            }
        }

        struct WriteSingleJob : IJob
        {
            public NativeArray<int> Out;
            public int Value;
            public void Execute() => Out[0] = Value;
        }

        struct DependentSumJob : IJob
        {
            [ReadOnly] public NativeArray<int> A;
            [ReadOnly] public NativeArray<int> B;
            public NativeArray<int> Out;
            public void Execute() => Out[0] = A[0] + B[0];
        }

        [Fact]
        public void JobSystem_PooledRecordsHandleEarlyDependencyCompletionAndAllocateZero()
        {
            var a = new NativeArray<int>(1, Allocator.TempJob);
            var b = new NativeArray<int>(1, Allocator.TempJob);
            var c = new NativeArray<int>(1, Allocator.TempJob);
            var sum = new NativeArray<int>(1, Allocator.TempJob);
            try
            {
                // Control: complete dependency handles BEFORE completing their dependent job so
                // ref-counted pooled JobRecords stay alive until the dependent finishes.
                for (int r = 0; r < 64; r++)
                {
                    var hA = new WriteSingleJob { Out = a, Value = 10 + r }.Schedule();
                    var hB = new WriteSingleJob { Out = b, Value = 20 + r }.Schedule();
                    var combined = JobHandle.CombineDependencies(hA, hB);
                    var hSum = new DependentSumJob { A = a, B = b, Out = sum }.Schedule(combined);
                    hA.Complete();
                    hB.Complete();
                    combined.Complete();
                    hSum.Complete();
                    Assert.Equal(30 + 2 * r, sum[0]);
                }

                // NativeArray<JobHandle> CombineDependencies correctness (>2 inputs).
                var handles = new NativeArray<JobHandle>(3, Allocator.Temp);
                try
                {
                    handles[0] = new WriteSingleJob { Out = a, Value = 3 }.Schedule();
                    handles[1] = new WriteSingleJob { Out = b, Value = 4 }.Schedule();
                    handles[2] = new WriteSingleJob { Out = c, Value = 5 }.Schedule();
                    var all = JobHandle.CombineDependencies(handles);
                    var finalJob = new DependentSumJob { A = a, B = b, Out = sum }.Schedule(all);
                    finalJob.Complete();
                    Assert.Equal(7, sum[0]);
                    Assert.Equal(5, c[0]);
                }
                finally
                {
                    handles.Dispose();
                }

                // EnforceAllBufferJobsHaveCompleted + SetBeforeStart completed before Flush + concurrent Complete.
                var setBeforeStart = typeof(JobHandle).Assembly
                    .GetType("Unbound.Runtime.Jobs.JobSystem")
                    .GetMethod("SetBeforeStart", BindingFlags.NonPublic | BindingFlags.Static);
                int beforeStartRuns = 0;
                for (int r = 0; r < 32; r++)
                {
                    var jBefore = new WriteSingleJob { Out = a, Value = 100 + r }.Schedule();
                    setBeforeStart.Invoke(null, new object[] { jBefore, (Action)(() => beforeStartRuns++) });
                    // Complete before Flush: s_BeforeStart must drop its entry cleanly so a later
                    // recycled JobRecord does not inherit stale BeforeStart state on Flush.
                    jBefore.Complete();
                    var jReuse = new WriteSingleJob { Out = b, Value = 200 + r }.Schedule();
                    JobHandle.ScheduleBatchedJobs();
                    jReuse.Complete();
                    Assert.Equal(100 + r, a[0]);
                    Assert.Equal(200 + r, b[0]);
                }
                Assert.Equal(32, beforeStartRuns);

                // EnforceAllBufferJobsHaveCompleted must sync unfinished jobs without re-entrant Sync issues.
                var jEnforce = new WriteSingleJob { Out = a, Value = 777 }.Schedule();
                var safety = NativeArrayUnsafeUtility.GetAtomicSafetyHandle(a);
                Assert.Equal(EnforceJobResult.DidSyncRunningJobs, AtomicSafetyHandle.EnforceAllBufferJobsHaveCompleted(safety));
                Assert.Equal(777, a[0]);
                jEnforce.Complete();

                // Concurrent Complete on the same JobHandle from two threads must not double-free or double-pool.
                for (int r = 0; r < 64; r++)
                {
                    var j1 = new WriteSingleJob { Out = a, Value = r }.Schedule();
                    var j2 = new WriteSingleJob { Out = b, Value = r + 1 }.Schedule(j1);
                    JobHandle.ScheduleBatchedJobs();
                    using var barrier = new System.Threading.Barrier(2);
                    Exception workerError = null;
                    var t = new System.Threading.Thread(() =>
                    {
                        try { barrier.SignalAndWait(); j2.Complete(); }
                        catch (Exception ex) { workerError = ex; }
                    }) { IsBackground = true };
                    t.Start();
                    barrier.SignalAndWait();
                    j2.Complete();
                    t.Join();
                    Assert.Null(workerError);
                    Assert.Equal(r, a[0]);
                    Assert.Equal(r + 1, b[0]);
                }

                // Steady-state zero allocation for schedule + dependency + 2/3-way combine + complete.
                long bytes = MeasureZeroAlloc(() =>
                {
                    var j1 = new WriteSingleJob { Out = a, Value = 1 }.Schedule();
                    var j2 = new WriteSingleJob { Out = b, Value = 2 }.Schedule();
                    var j3 = new WriteSingleJob { Out = c, Value = 3 }.Schedule();
                    var c2 = JobHandle.CombineDependencies(j1, j2);
                    var c3 = JobHandle.CombineDependencies(j1, j2, j3);
                    var dep = new DependentSumJob { A = a, B = b, Out = sum }.Schedule(c3);
                    c2.Complete();
                    dep.Complete();
                });
                Assert.Equal(0, bytes);
            }
            finally
            {
                a.Dispose();
                b.Dispose();
                c.Dispose();
                sum.Dispose();
            }
        }

        [Fact]
        public void PhysicsSingleRaycastAndPhysics2DRayIntersection_ReturnClosestAndAllocateZero()
        {
            var far3d = new GameObject("Box3DFar");
            far3d.transform.position = new Vector3(500f, 0f, 20f);
            far3d.AddComponent<BoxCollider>();

            var near3d = new GameObject("Box3DNear");
            near3d.transform.position = new Vector3(500f, 0f, 10f);
            var nearCol3d = near3d.AddComponent<BoxCollider>();

            var far2d = new GameObject("Box2DFar");
            far2d.transform.position = new Vector3(-500f, 0f, 20f);
            far2d.AddComponent<BoxCollider2D>();

            var near2d = new GameObject("Box2DNear");
            near2d.transform.position = new Vector3(-500f, 0f, 10f);
            var nearCol2d = near2d.AddComponent<BoxCollider2D>();

            try
            {
                Physics.SyncTransforms();
                Physics2D.SyncTransforms();

                var ray3dHit = new Ray(new Vector3(500f, 0f, 0f), Vector3.forward);
                var ray3dMiss = new Ray(new Vector3(500f, 50f, 0f), Vector3.forward);
                Assert.True(Physics.Raycast(ray3dHit, out var hit3d, 100f));
                Assert.Same(nearCol3d, hit3d.collider);
                Assert.InRange(hit3d.distance, 9.4f, 9.6f);
                Assert.False(Physics.Raycast(ray3dMiss, out _, 100f));

                var ray2dHit = new Ray(new Vector3(-500f, 0f, 0f), Vector3.forward);
                var ray2dMiss = new Ray(new Vector3(-500f, 50f, 0f), Vector3.forward);
                var hit2d = Physics2D.GetRayIntersection(ray2dHit, 100f);
                Assert.Same(nearCol2d, hit2d.collider);
                Assert.Null(Physics2D.GetRayIntersection(ray2dMiss, 100f).collider);

                bool any = false;
                long bytes = MeasureZeroAlloc(() =>
                {
                    any ^= Physics.Raycast(ray3dHit, out var h, 100f);
                    any ^= Physics.Raycast(ray3dMiss, out h, 100f);
                    any ^= Physics2D.GetRayIntersection(ray2dHit, 100f).collider != null;
                    any ^= Physics2D.GetRayIntersection(ray2dMiss, 100f).collider != null;
                });
                GC.KeepAlive(any);
                Assert.Equal(0, bytes);
            }
            finally
            {
                Object.DestroyImmediate(far3d);
                Object.DestroyImmediate(near3d);
                Object.DestroyImmediate(far2d);
                Object.DestroyImmediate(near2d);
            }
        }

        sealed class StaticTestTile : TileBase
        {
            public Sprite Sprite;
            public override void GetTileData(Vector3Int position, ITilemap tilemap, ref TileData tileData) => tileData.sprite = Sprite;
        }

        sealed class AnimatedTestTile : TileBase
        {
            public Sprite[] Frames;
            public override void GetTileData(Vector3Int position, ITilemap tilemap, ref TileData tileData)
            {
                if (Frames != null && Frames.Length > 0) tileData.sprite = Frames[0];
            }
            public override bool GetTileAnimationData(Vector3Int position, ITilemap tilemap, ref TileAnimationData tileAnimationData)
            {
                tileAnimationData.animatedSprites = Frames;
                tileAnimationData.animationSpeed = 10f;
                tileAnimationData.animationStartTime = 0f;
                return true;
            }
        }

        [Fact]
        public void TilemapAdvanceAnimations_RefreshesCacheAndAllocatesZero()
        {
            var gridGo = new GameObject("Grid");
            gridGo.AddComponent<Grid>();
            var tmGo = new GameObject("Tilemap");
            tmGo.transform.SetParent(gridGo.transform, false);
            var tm = tmGo.AddComponent<Tilemap>();
            tmGo.AddComponent<TilemapRenderer>();

            var tex = new Texture2D(4, 4);
            var s0 = Sprite.Create(tex, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f));
            var s1 = Sprite.Create(tex, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f));
            var staticTile = ScriptableObject.CreateInstance<StaticTestTile>();
            staticTile.Sprite = s0;
            var animTile = ScriptableObject.CreateInstance<AnimatedTestTile>();
            animTile.Frames = new[] { s0, s1 };

            var tilemapUpdate = (Action)typeof(Tilemap).Assembly
                .GetType("Unbound.Runtime.TilemapSystem")
                .GetMethod("Update", BindingFlags.NonPublic | BindingFlags.Static)
                .CreateDelegate(typeof(Action));

            try
            {
                // Static-only tilemap: 0 animated cells, 0 allocations.
                tm.SetTile(new Vector3Int(0, 0, 0), staticTile);
                long staticBytes = MeasureZeroAlloc(() =>
                {
                    tm.AdvanceAnimations(0.016f, 0.016f);
                    tilemapUpdate();
                });
                Assert.Equal(0, staticBytes);

                // Adding an animated tile invalidates the cache and advances frames.
                var animPos = new Vector3Int(1, 0, 0);
                tm.SetTile(animPos, animTile);
                tm.AdvanceAnimations(0f, 0f);
                tm.AdvanceAnimations(0.15f, 0.15f);
                Assert.Equal(1, tm.GetAnimationFrame(animPos));

                long animBytes = MeasureZeroAlloc(() =>
                {
                    tm.AdvanceAnimations(0.016f, 0.016f);
                    tilemapUpdate();
                });
                Assert.Equal(0, animBytes);

                // Overwriting with static / removing / clearing all invalidate the animated-cell cache.
                tm.SetTile(animPos, staticTile);
                tm.AdvanceAnimations(0.15f, 0.15f);
                Assert.Equal(0, tm.GetAnimationFrame(animPos));

                tm.SetTile(animPos, animTile);
                tm.ClearAllTiles();
                long clearedBytes = MeasureZeroAlloc(() => tm.AdvanceAnimations(0.016f, 0.016f));
                Assert.Equal(0, clearedBytes);
            }
            finally
            {
                Object.DestroyImmediate(gridGo);
                Object.DestroyImmediate(staticTile);
                Object.DestroyImmediate(animTile);
                Object.DestroyImmediate(s0);
                Object.DestroyImmediate(s1);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void ConstraintSystemUpdate_UpdatesTransformAndAllocatesZero()
        {
            var srcGo = new GameObject("ConstraintSource");
            srcGo.transform.position = new Vector3(3f, 4f, 5f);
            var dstGo = new GameObject("ConstraintTarget");
            var constraint = dstGo.AddComponent<PositionConstraint>();
            constraint.AddSource(new ConstraintSource { sourceTransform = srcGo.transform, weight = 1f });
            constraint.constraintActive = true;

            var constraintUpdate = (Action)typeof(PositionConstraint).Assembly
                .GetType("Unbound.Runtime.ConstraintSystem")
                .GetMethod("Update", BindingFlags.NonPublic | BindingFlags.Static)
                .CreateDelegate(typeof(Action));

            try
            {
                constraintUpdate();
                Assert.Equal(new Vector3(3f, 4f, 5f), dstGo.transform.position);

                // Per-frame dictionaries must be cleared at end of Update so no Transform/ConstraintData stays rooted.
                var sysType = typeof(PositionConstraint).Assembly.GetType("Unbound.Runtime.ConstraintSystem");
                var byTransform = (System.Collections.IDictionary)sysType.GetField("s_ByTransform", BindingFlags.NonPublic | BindingFlags.Static).GetValue(null);
                var visited = (System.Collections.IDictionary)sysType.GetField("s_Visited", BindingFlags.NonPublic | BindingFlags.Static).GetValue(null);
                Assert.Empty(byTransform);
                Assert.Empty(visited);

                long bytes = MeasureZeroAlloc(constraintUpdate);
                Assert.Equal(0, bytes);
            }
            finally
            {
                Object.DestroyImmediate(srcGo);
                Object.DestroyImmediate(dstGo);
            }
        }
    }
}
