using System;
using System.Collections.Generic;
using System.Threading;
using Unbound.Runtime;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class AsyncAssetTests : IDisposable
    {
        const string Guid = "70ed739abdf5466e88a706674cd7f265";
        const string File = "CAB-async";
        const string Path = "Assets/Resources/stone.mat";
        readonly IDisposable m_Release = TestRelease.Pin(TestRelease.Measured);
        readonly bool m_Playing = EditorSession.IsPlaying;
        readonly int m_Frame = Time.s_FrameCount;
        readonly Func<string, List<YDocument>> m_Loader = Native.DocumentLoaderOverride;
        readonly Func<string, AssetDatabaseRuntime.AssetInfo> m_Info = AssetDatabaseRuntime.InfoOverride;
        readonly Func<string, bool, List<(string, string)>> m_Find = Resources.PackedFinder;
        readonly int m_Main = Environment.CurrentManagedThreadId;
        readonly ManualResetEventSlim m_Entered = new(), m_Resume = new();
        readonly AssetBundle m_Bundle = new() { m_NativeId = 57, m_AssetFile = File };
        int m_Reads, m_Reader;
        string m_Key;

        public AsyncAssetTests()
        {
            SceneManagerInternal.ResetPending();
            EditorSession.IsPlaying = true;
            m_Bundle.m_Files.Add(File);
            m_Bundle.m_Container.Add(("assets/stone.mat", 0, 0, 42));
            BundleFiles.Register(m_Bundle, File);
            Resources.PackedFinder = (path, _) => path == "stone" ? new() { (Guid, Path) } : new();
            AssetDatabaseRuntime.InfoOverride = guid => new() { Guid = guid, Path = Path, Kind = "yaml", MainFileId = 42 };
            Native.DocumentLoaderOverride = key =>
            {
                Interlocked.Increment(ref m_Reads);
                m_Reader = Environment.CurrentManagedThreadId;
                m_Key = key;
                m_Entered.Set();
                if (m_Reader != m_Main && !m_Resume.Wait(TimeSpan.FromSeconds(10))) throw new TimeoutException();
                return new() { Document(42) };
            };
        }

        static YDocument Document(long id) => new()
        {
            FileId = id, TypeName = "Material", ClassId = 21,
            Body = new YNode
            {
                Kind = YKind.Map, Keys = new[] { "m_Name" },
                Values = new[] { YNode.MakeScalar("stone") }
            }
        };

        public void Dispose()
        {
            m_Resume.Set();
            SceneManagerInternal.ResetPending();
            if (m_Bundle != null) m_Bundle.Unload(true);
            AssetDatabaseRuntime.Invalidate(Guid);
            AssetDatabaseRuntime.ForgetPersistentIds(Guid);
            AssetDatabaseRuntime.InvalidateMissingInfo();
            Native.DocumentLoaderOverride = m_Loader;
            AssetDatabaseRuntime.InfoOverride = m_Info;
            Resources.PackedFinder = m_Find;
            EditorSession.IsPlaying = m_Playing;
            Time.s_FrameCount = m_Frame;
            m_Release.Dispose();
        }

        static void Frame()
        {
            Time.s_FrameCount++;
            SceneManagerInternal.PreparePending();
            SceneManagerInternal.ProcessPending();
        }

        static void Pump(AsyncOperation op)
        {
            Assert.True(SpinWait.SpinUntil(() => { Frame(); return op.isDone; }, TimeSpan.FromSeconds(10)));
        }

        ResourceRequest Start(string kind) => kind switch
        {
            "resource" => Resources.LoadAsync<Material>("stone"),
            "single" => m_Bundle.LoadAssetAsync<Material>("stone"),
            "all" => m_Bundle.LoadAllAssetsAsync<Material>(),
            _ => m_Bundle.LoadAssetWithSubAssetsAsync<Material>("stone")
        };

        void WhileBlocked(ResourceRequest request)
        {
            Assert.True(m_Entered.Wait(TimeSpan.FromSeconds(10)));
            Assert.NotEqual(m_Main, m_Reader);
            Assert.Equal(request is AssetBundleRequest ? "bundle:prepare:57/CAB-async#42" : "offmain:" + Guid, m_Key);
            Frame(); // Must return while the worker is still at the barrier.
            Assert.False(request.isDone);
            Assert.False(AssetDatabaseRuntime.IsFileLoaded(Guid));
            Assert.False(BundleFiles.TryGetLoaded("bundle:" + File, 42, out _));
        }

        [Theory]
        [InlineData("resource")]
        [InlineData("single")]
        [InlineData("all")]
        [InlineData("sub")]
        public void WorkerReadsMainIntegratesAndDuplicateSharesObject(string kind)
        {
            var first = Start(kind);
            var duplicate = Start(kind);
            int callback = 0, calls = 0;
            first.completed += _ => { callback = Environment.CurrentManagedThreadId; calls++; };
            WhileBlocked(first);
            Assert.Equal(0, calls);
            Assert.Equal(1, m_Reads);
            m_Resume.Set();
            Pump(first);
            Pump(duplicate);
            Assert.Equal(m_Main, callback);
            Assert.Equal(1f, first.progress);
            Assert.Equal(1, calls);
            first.completed += _ => calls++;
            Assert.Equal(2, calls);
            var value = Assert.IsType<Material>(first.asset);
            Assert.Same(value, duplicate.asset);
            Assert.Same(value, kind == "resource" ? Resources.Load<Material>("stone") : m_Bundle.LoadAsset<Material>("stone"));
            Assert.Equal(1, m_Reads);
        }

        [Theory]
        [InlineData("resource")]
        [InlineData("single")]
        [InlineData("all")]
        [InlineData("sub")]
        public void SynchronousGetterWaitsForPreparation(string kind)
        {
            var request = Start(kind);
            int calls = 0;
            request.completed += _ => calls++;
            WhileBlocked(request);
            using var release = new Timer(_ => m_Resume.Set(), null, 20, Timeout.Infinite);
            var value = kind is "all" or "sub" ? Assert.Single(((AssetBundleRequest)request).allAssets) : request.asset;
            Assert.True(m_Resume.IsSet);
            Assert.IsType<Material>(value);
            Assert.Equal(1f, request.progress);
            Assert.Equal(kind != "resource", request.isDone);
            Assert.Equal(kind == "resource" ? 0 : 1, calls);
            Pump(request);
            Assert.Equal(1, calls);
            Assert.Same(value, request.asset);
        }

        [Theory]
        [InlineData("resource")]
        [InlineData("single")]
        public void ResetDuringWorkerRejectsLatePublicationAndDetachesBundle(string kind)
        {
            var old = Start(kind);
            var queued = Start(kind);
            int stale = 0;
            old.completed += _ => stale++;
            queued.completed += _ => stale++;
            WhileBlocked(old);
            SceneManagerInternal.ResetPending();
            Assert.Null(old.asset);
            Assert.Null(queued.asset);
            m_Bundle.Unload(true);
            m_Resume.Set();
            var fresh = Resources.LoadAsync<Material>("stone");
            Pump(fresh);
            Assert.IsType<Material>(fresh.asset);
            Assert.False(old.isDone);
            Assert.False(queued.isDone);
            Assert.Null(old.asset);
            Assert.Equal(0, stale);
            Assert.Equal(2, m_Reads);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void GracefulExitDrainsTheOriginalAssetPrefixUntilReset(bool resetInCallback)
        {
            var first = Start("resource");
            var second = Start("single");
            WhileBlocked(first);
            var events = new List<string>();
            ResourceRequest nested = null;
            first.completed += _ =>
            {
                events.Add("first");
                nested = Resources.LoadAsync("missing");
                nested.priority = int.MaxValue;
                nested.completed += _ => events.Add("nested");
                Frame();
                if (resetInCallback) SceneManagerInternal.ResetPending();
            };
            second.completed += _ => events.Add("second");
            m_Resume.Set();
            SceneManagerInternal.CompleteAssetsOnPlayExit();
            Assert.True(first.isDone);
            Assert.Equal(!resetInCallback, second.isDone);
            Assert.NotNull(nested);
            SceneManagerInternal.ResetPending();
            Frame();
            Assert.False(nested.isDone);
            Assert.Equal(resetInCallback ? new[] { "first" } : new[] { "first", "second" }, events);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void UnloadDrainsBeforeDestroy(bool destroy)
        {
            var request = m_Bundle.LoadAssetAsync("stone");
            WhileBlocked(request);
            bool live = false;
            request.completed += _ => live = request.asset != null;
            m_Resume.Set();
            m_Bundle.Unload(destroy);
            Assert.True(live);
            Assert.True(request.isDone);
            Assert.Equal(!destroy, request.asset != null);
            Assert.Equal(destroy ? 0 : 1, request.allAssets.Length);
            if (!destroy) Object.DestroyImmediate(request.asset, true);
            Frame();
        }

        sealed class WarmPreparation : AssetPreparation
        {
            protected override bool NeedsWorker() => false;
            protected override void Prepare() => throw new InvalidOperationException();
            protected override bool Integrate(AsyncOperationState state) => true;
        }

        [Fact]
        public void WarmBurstCanUseTheWholePreloadingPass()
        {
            var queue = new SceneOperationQueue(() => 0);
            int callbacks = 0;
            for (int i = 0; i < 256; i++)
            {
                var op = AsyncOperation.BindState(new ResourceRequest(), new ResourceRequestState
                {
                    Preparation = new WarmPreparation()
                });
                queue.Enqueue(op, null, () => { }, SceneOperationQueue.Kind.Asset, true, 0);
                op.completed += _ => callbacks++;
            }
            queue.Prepare(1);
            queue.Process(1);
            Assert.Equal(256, callbacks);
            Assert.False(queue.HasWork);
        }

        [Fact]
        public void WaitingForTheSlotDoesNotFreezeQueuedPriority()
        {
            var first = Start("resource");
            WhileBlocked(first);
            var order = new List<string>();
            var low = Resources.LoadAsync("missing");
            var high = Resources.LoadAsync("missing");
            low.completed += _ => order.Add("low");
            high.completed += _ => order.Add("high");
            m_Resume.Set();
            Assert.True(SpinWait.SpinUntil(() => first.RequireState().Preparation.Poll(), 10000));
            Time.s_FrameCount++;
            SceneManagerInternal.PreparePending();
            high.priority = int.MaxValue;
            low.priority = int.MinValue;
            Pump(low);
            Assert.Equal(new[] { "high", "low" }, order);
        }

        [Fact]
        public void MissingRequestsRespectQueuedPriorityAndDeliverEmptyResults()
        {
            var order = new List<string>();
            var gate = Resources.UnloadUnusedAssets();
            gate.completed += _ => order.Add("gate");
            var low = Resources.LoadAsync("missing");
            low.priority = -10;
            low.completed += _ => order.Add("low");
            var high = m_Bundle.LoadAssetAsync("missing");
            high.priority = 10;
            high.completed += _ => order.Add("high");
            Pump(low);
            Assert.Equal(new[] { "gate", "high", "low" }, order);
            Assert.Null(low.asset);
            Assert.Null(high.asset);
            Assert.Empty(high.allAssets);
            Assert.Equal(0, m_Reads);
        }

        [Fact]
        public void ResetDuringSynchronousLookupReleasesSlot()
        {
            var finder = Resources.PackedFinder;
            Resources.PackedFinder = (_, _) =>
            {
                SceneManagerInternal.ResetPending();
                return new();
            };
            var stale = Resources.LoadAsync("missing");
            Resources.PackedFinder = finder;
            m_Resume.Set();
            var fresh = Resources.LoadAsync("stone");
            Pump(fresh);
            Assert.IsType<Material>(fresh.asset);
            Assert.False(stale.isDone);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void SourceChangedDuringReadIsPreparedAgain(bool singleFile)
        {
            var request = Resources.LoadAsync<Material>("stone");
            WhileBlocked(request);
            if (singleFile) AssetDatabaseRuntime.InvalidateInfo(Guid, Path);
            else AssetDatabaseRuntime.SeedFromAssetList(0, _ => { });
            m_Resume.Set();
            Pump(request);
            Assert.Equal(2, m_Reads);
            Assert.NotEqual(m_Main, m_Reader);
            Assert.IsType<Material>(request.asset);
        }

        [Fact]
        public void BakedScriptedArtifactSurvivesFileRemovalAfterPreparation()
        {
            string root = System.IO.Path.Combine(Environment.GetEnvironmentVariable("XDG_CACHE_HOME")
                ?? System.IO.Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".cache"),
                "unbound", "validation", "assetasync");
            System.IO.Directory.CreateDirectory(root);
            string file = System.IO.Path.Combine(root, System.IO.Path.GetRandomFileName());
            try
            {
                System.IO.File.WriteAllBytes(file, LoadingSerializationGcRamTests.BuildSiczMeshTexturePayload(128, 384, 16, 16));
                AssetDatabaseRuntime.InfoOverride = guid => new()
                {
                    Guid = guid, Path = "Assets/Resources/stone.sico", File = file, Kind = "sico", MainFileId = 100
                };
                var op = Resources.LoadAsync<Mesh>("stone");
                Assert.True(SpinWait.SpinUntil(() => op.RequireState().Preparation.Poll(), 10000));
                System.IO.File.Delete(file);
                Assert.Equal(128, Assert.IsType<Mesh>(op.asset).vertexCount);
            }
            finally { System.IO.File.Delete(file); }
        }

        [Theory]
        [InlineData("prefab", true)]
        [InlineData("prefab", false)]
        [InlineData("model", false)]
        public void AsyncPrefabConsumesPreparedHierarchyEvenWithAnExistingStub(string kind, bool createStub)
        {
            var saved = (AssetDatabaseRuntime.s_AllowDeferredPrefabsForTests, Native.CallOverride);
            try
            {
                AssetDatabaseRuntime.s_AllowDeferredPrefabsForTests = true;
                if (kind == "model")
                    Native.CallOverride = (method, _) => method == "model-messages" ? "{\"errors\":[]}" : null;
                AssetDatabaseRuntime.InfoOverride = guid => new()
                {
                    Guid = guid, Path = "Assets/Resources/stone." + kind, Kind = kind,
                    MainFileId = 42, MainName = "EnemyBoss"
                };
                Native.DocumentLoaderOverride = key =>
                {
                    m_Reads++;
                    m_Reader = Environment.CurrentManagedThreadId;
                    return DeferredPrefabHydrationTests.BuildSyntheticPrefabDocs(42, 43, 44, 45, 46);
                };
                var stub = createStub ? Resources.Load<GameObject>("stone") : null;
                Assert.Equal(0, m_Reads);
                var op = Resources.LoadAsync<GameObject>("stone");
                Pump(op);
                var prefab = Assert.IsType<GameObject>(op.asset);
                if (createStub) Assert.Same(stub, prefab);
                Assert.Equal(1, prefab.transform.childCount);
                Assert.Equal(1, m_Reads);
                Assert.NotEqual(m_Main, m_Reader);
            }
            finally { (AssetDatabaseRuntime.s_AllowDeferredPrefabsForTests, Native.CallOverride) = saved; }
        }

        [Fact]
        public void TypedShortNamePreparesOnlyThroughFirstMatchingCandidate()
        {
            m_Bundle.m_Container.Add(("assets/other/stone.mat", 0, 0, 43));
            m_Bundle.m_Container.Add(("assets/last/stone.mat", 0, 0, 44));
            var reads = new List<(string, int)>();
            Native.DocumentLoaderOverride = key =>
            {
                reads.Add((key, Environment.CurrentManagedThreadId));
                var doc = Document(long.Parse(key.Split('#')[1]));
                if (doc.FileId == 42) (doc.ClassId, doc.TypeName) = (49, "TextAsset");
                return new() { doc };
            };
            var op = m_Bundle.LoadAssetAsync<Material>("stone");
            Pump(op);
            Assert.IsType<Material>(op.asset);
            Assert.Equal(2, reads.Count);
            Assert.EndsWith("#42", reads[0].Item1);
            Assert.EndsWith("#43", reads[1].Item1);
            Assert.All(reads, read => Assert.NotEqual(m_Main, read.Item2));
        }

        [Fact]
        public void WarmFirstBatchCannotLoseItsSlotToALaterColdRequest()
        {
            for (int i = 43; i < 106; i++) m_Bundle.m_Container.Add(($"assets/{i}.mat", 0, 0, i));
            Native.DocumentLoaderOverride = key =>
            {
                var docs = new List<YDocument>();
                if (key.Contains('#'))
                    foreach (string id in key.Split('#')[1].Split(',')) docs.Add(Document(long.Parse(id)));
                else docs.Add(Document(42));
                return docs;
            };
            var warm = m_Bundle.LoadAllAssetsAsync<Material>();
            Pump(warm);
            Assert.Equal(64, warm.allAssets.Length);
            m_Bundle.m_Container.Add(("assets/tail.mat", 0, 0, 106));
            var all = m_Bundle.LoadAllAssetsAsync<Material>();
            var later = Resources.LoadAsync<Material>("stone");
            Pump(all);
            Pump(later);
            Assert.Equal(65, all.allAssets.Length);
            Assert.IsType<Material>(later.asset);
        }

        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void MultiBatchLoadsRetainOrderAndYieldBetweenGroups(bool subAssets)
        {
            for (int i = 43; i < 142; i++) m_Bundle.m_Container.Add(($"assets/{i}/stone.mat", 0, 0, i));
            var reads = new List<(int, int)>();
            Native.DocumentLoaderOverride = key =>
            {
                var docs = new List<YDocument>();
                foreach (string id in key.Split('#')[1].Split(',')) docs.Add(Document(long.Parse(id)));
                reads.Add((docs.Count, Environment.CurrentManagedThreadId));
                return docs;
            };
            var op = subAssets ? m_Bundle.LoadAssetWithSubAssetsAsync<Material>("stone")
                : m_Bundle.LoadAllAssetsAsync<Material>();
            Assert.True(SpinWait.SpinUntil(() => { Frame(); return BundleFiles.TryGetLoaded("bundle:" + File, 42, out _); }, 10000));
            Assert.False(op.isDone);
            Pump(op);
            Assert.Equal(2, reads.Count);
            Assert.Equal((64, 36), (reads[0].Item1, reads[1].Item1));
            Assert.All(reads, read => Assert.NotEqual(m_Main, read.Item2));
            Assert.Equal(100, op.allAssets.Length);
            Assert.Equal(subAssets ? m_Bundle.LoadAssetWithSubAssets("stone") : m_Bundle.LoadAllAssets(), op.allAssets);
        }

        [Fact]
        public void BoundedConcurrentPreparationsRunInParallelForDistinctBundlesAndIntegrateInOrder()
        {
            const string fileA = "CAB-conc-a";
            const string fileB = "CAB-conc-b";
            const string fileC = "CAB-conc-c";
            var bundleA = new AssetBundle { m_NativeId = 157, m_AssetFile = fileA };
            var bundleB = new AssetBundle { m_NativeId = 158, m_AssetFile = fileB };
            var bundleC = new AssetBundle { m_NativeId = 159, m_AssetFile = fileC };
            bundleA.m_Files.Add(fileA);
            bundleB.m_Files.Add(fileB);
            bundleC.m_Files.Add(fileC);
            bundleA.m_Container.Add(("assets/a.mat", 0, 0, 101));
            bundleB.m_Container.Add(("assets/b.mat", 0, 0, 102));
            bundleC.m_Container.Add(("assets/c.mat", 0, 0, 103));
            BundleFiles.Register(bundleA, fileA);
            BundleFiles.Register(bundleB, fileB);
            BundleFiles.Register(bundleC, fileC);

            using var bothEntered = new CountdownEvent(2);
            using var releaseA = new ManualResetEventSlim(false);
            using var releaseB = new ManualResetEventSlim(false);
            var integrationOrder = new List<string>();
            int activePeak = 0;

            Native.DocumentLoaderOverride = key =>
            {
                int current = AssetPreparation.ActiveCount;
                int prev;
                do { prev = Volatile.Read(ref activePeak); }
                while (current > prev && Interlocked.CompareExchange(ref activePeak, current, prev) != prev);

                if (key.Contains(fileA, StringComparison.Ordinal))
                {
                    bothEntered.Signal();
                    Assert.True(bothEntered.Wait(TimeSpan.FromSeconds(5)), "bundleA and bundleB must enter Prepare concurrently");
                    Assert.True(releaseA.Wait(TimeSpan.FromSeconds(5)));
                    return new() { Document(101) };
                }
                if (key.Contains(fileB, StringComparison.Ordinal))
                {
                    bothEntered.Signal();
                    Assert.True(bothEntered.Wait(TimeSpan.FromSeconds(5)), "bundleA and bundleB must enter Prepare concurrently");
                    Assert.True(releaseB.Wait(TimeSpan.FromSeconds(5)));
                    return new() { Document(102) };
                }
                if (key.Contains(fileC, StringComparison.Ordinal))
                    return new() { Document(103) };
                return new();
            };

            try
            {
                // Exercise the real measured PlayMode SceneOperationQueue path:
                // reqA claims slot 0, reqB speculatively pre-starts on slot 1, and reqC waits
                // until a slot frees up while integration preserves deterministic A -> B -> C order.
                var reqA = bundleA.LoadAssetAsync<Material>("assets/a.mat");
                var reqB = bundleB.LoadAssetAsync<Material>("assets/b.mat");
                var reqC = bundleC.LoadAssetAsync<Material>("assets/c.mat");
                reqA.completed += _ => integrationOrder.Add("A");
                reqB.completed += _ => integrationOrder.Add("B");
                reqC.completed += _ => integrationOrder.Add("C");

                Assert.True(bothEntered.Wait(TimeSpan.FromSeconds(5)), "2 distinct bundles must prepare concurrently");
                Assert.Equal(AssetPreparation.MaxConcurrent, AssetPreparation.ActiveCount);
                Assert.True(AssetPreparation.Busy);
                // 3rd bundle must be held out of the 2-slot pool until one finishes.
                Assert.False(reqC.RequireState().Preparation.Poll());

                // Finish B BEFORE A on the worker thread; main-thread frames must NOT integrate B ahead of A.
                releaseB.Set();
                Assert.True(SpinWait.SpinUntil(() => reqB.RequireState().Preparation.IsReady, TimeSpan.FromSeconds(5)));
                Frame();
                Assert.False(reqA.isDone);
                Assert.False(reqB.isDone);
                Assert.Empty(integrationOrder);

                releaseA.Set();
                Pump(reqC);
                Assert.True(reqA.isDone);
                Assert.True(reqB.isDone);
                Assert.True(reqC.isDone);
                Assert.IsType<Material>(reqA.asset);
                Assert.IsType<Material>(reqB.asset);
                Assert.IsType<Material>(reqC.asset);
                Assert.Equal(new[] { "A", "B", "C" }, integrationOrder);
                Assert.Equal(AssetPreparation.MaxConcurrent, Volatile.Read(ref activePeak));
                Assert.Equal(0, AssetPreparation.ActiveCount);
                Assert.False(AssetPreparation.Busy);
            }
            finally
            {
                releaseA.Set();
                releaseB.Set();
                bundleA.Unload(true);
                bundleB.Unload(true);
                bundleC.Unload(true);
            }
        }

        [Fact]
        public void SpeculativeSecondBundleDoesNotDeadlockWhenHigherPrioritySameBundleOvertakes()
        {
            const string fileA = "CAB-prio-a";
            const string fileB = "CAB-prio-b";
            var bundleA = new AssetBundle { m_NativeId = 160, m_AssetFile = fileA };
            var bundleB = new AssetBundle { m_NativeId = 161, m_AssetFile = fileB };
            bundleA.m_Files.Add(fileA);
            bundleB.m_Files.Add(fileB);
            bundleA.m_Container.Add(("assets/a.mat", 0, 0, 201));
            bundleB.m_Container.Add(("assets/b.mat", 0, 0, 202));
            bundleB.m_Container.Add(("assets/c.mat", 0, 0, 203));
            BundleFiles.Register(bundleA, fileA);
            BundleFiles.Register(bundleB, fileB);

            using var bothEntered = new CountdownEvent(2);
            using var releaseA = new ManualResetEventSlim(false);
            using var releaseB = new ManualResetEventSlim(false);
            var order = new List<string>();

            Native.DocumentLoaderOverride = key =>
            {
                if (key.Contains(fileA, StringComparison.Ordinal))
                {
                    bothEntered.Signal();
                    Assert.True(bothEntered.Wait(TimeSpan.FromSeconds(5)));
                    Assert.True(releaseA.Wait(TimeSpan.FromSeconds(5)));
                    return new() { Document(201) };
                }
                if (key.Contains("#202", StringComparison.Ordinal))
                {
                    bothEntered.Signal();
                    Assert.True(bothEntered.Wait(TimeSpan.FromSeconds(5)));
                    Assert.True(releaseB.Wait(TimeSpan.FromSeconds(5)));
                    return new() { Document(202) };
                }
                if (key.Contains("#203", StringComparison.Ordinal))
                    return new() { Document(203) };
                return new();
            };

            try
            {
                var reqA = bundleA.LoadAssetAsync<Material>("assets/a.mat");
                var reqB = bundleB.LoadAssetAsync<Material>("assets/b.mat");
                var reqC = bundleB.LoadAssetAsync<Material>("assets/c.mat");
                reqC.priority = 10;
                reqA.completed += _ => order.Add("A");
                reqB.completed += _ => order.Add("B");
                reqC.completed += _ => order.Add("C");

                // reqA holds queue slot 0 and reqB speculatively holds slot 1 on bundleB.
                Assert.True(bothEntered.Wait(TimeSpan.FromSeconds(5)));

                // Release A while B is still preparing or ready; SortEligible moves higher-priority
                // reqC (same bundleB) ahead of reqB. reqC must NOT deadlock on reqB's speculative slot.
                releaseA.Set();
                releaseB.Set();
                Pump(reqB);
                Assert.True(reqA.isDone);
                Assert.True(reqC.isDone);
                Assert.True(reqB.isDone);
                Assert.IsType<Material>(reqA.asset);
                Assert.IsType<Material>(reqC.asset);
                Assert.IsType<Material>(reqB.asset);
                Assert.Equal(new[] { "A", "C", "B" }, order);
                Assert.Equal(0, AssetPreparation.ActiveCount);
                Assert.False(AssetPreparation.Busy);
            }
            finally
            {
                releaseA.Set();
                releaseB.Set();
                bundleA.Unload(true);
                bundleB.Unload(true);
            }
        }

        [Fact]
        public void WarmSpeculativeRequestReleasesSpareSlotForColdBundle()
        {
            const string fileA = "CAB-warm-a";
            const string fileB = "CAB-warm-b";
            const string fileC = "CAB-warm-c";
            var bundleA = new AssetBundle { m_NativeId = 162, m_AssetFile = fileA };
            var bundleB = new AssetBundle { m_NativeId = 163, m_AssetFile = fileB };
            var bundleC = new AssetBundle { m_NativeId = 164, m_AssetFile = fileC };
            bundleA.m_Files.Add(fileA);
            bundleB.m_Files.Add(fileB);
            bundleC.m_Files.Add(fileC);
            bundleA.m_Container.Add(("assets/a.mat", 0, 0, 301));
            bundleC.m_Container.Add(("assets/c.mat", 0, 0, 303));
            BundleFiles.Register(bundleA, fileA);
            BundleFiles.Register(bundleB, fileB);
            BundleFiles.Register(bundleC, fileC);

            using var bothColdEntered = new CountdownEvent(2);
            using var release = new ManualResetEventSlim(false);
            Native.DocumentLoaderOverride = key =>
            {
                if (key.Contains(fileA, StringComparison.Ordinal) || key.Contains(fileC, StringComparison.Ordinal))
                {
                    bothColdEntered.Signal();
                    Assert.True(bothColdEntered.Wait(TimeSpan.FromSeconds(5)));
                    Assert.True(release.Wait(TimeSpan.FromSeconds(5)));
                    return new() { Document(key.Contains(fileA, StringComparison.Ordinal) ? 301 : 303) };
                }
                return new();
            };

            try
            {
                var reqA = bundleA.LoadAssetAsync<Material>("assets/a.mat");
                // Missing/warm request on bundleB must NOT retain slot 1 while queued.
                var reqMissing = bundleB.LoadAssetAsync<Material>("assets/missing.mat");
                var reqC = bundleC.LoadAssetAsync<Material>("assets/c.mat");

                Assert.True(bothColdEntered.Wait(TimeSpan.FromSeconds(5)), "missing speculative request must release slot 1 for cold bundleC");
                release.Set();
                Pump(reqC);
                Assert.True(reqA.isDone);
                Assert.True(reqMissing.isDone);
                Assert.Null(reqMissing.asset);
                Assert.IsType<Material>(reqC.asset);
                Assert.Equal(0, AssetPreparation.ActiveCount);
            }
            finally
            {
                release.Set();
                bundleA.Unload(true);
                bundleB.Unload(true);
                bundleC.Unload(true);
            }
        }
    }
}
