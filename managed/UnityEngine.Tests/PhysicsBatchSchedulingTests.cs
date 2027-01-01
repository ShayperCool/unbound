using System;
using System.Threading;
using Unbound.Runtime;
using Unbound.Runtime.Jobs;
using Unity.Collections;
using Unity.Jobs;
using Unity.Jobs.LowLevel.Unsafe;
using UnityEngine.Jobs;
using Xunit;

namespace UnityEngine.Tests
{
    public partial class PhysicsCastBatchQueryTests
    {
        struct FlushFence : IJob
        {
            public void Execute() { }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void FlushDuringBatchPreparationCannotRunOrLoseCleanup(bool fail)
        {
            var commands = Native<RaycastCommand>(1);
            var results = Native<RaycastHit>(1);
            int workers = JobsUtility.JobWorkerCount;
            int main = PlayerLoopDriver.SetMainThreadToCurrent();
            int executions = 0, releases = 0;
            bool earlyFinish = false, cleanupInstalled = false;
            JobHandle batch = default;
            int Query(in RaycastCommand command, RaycastHit[] hits, bool closest, int capacity)
            {
                Interlocked.Increment(ref executions);
                return 0;
            }
            void BeforePrepare(JobHandle handle)
            {
                var record = JobSystem.RecordOf(handle);
                var cleanup = record.OnFinished;
                cleanupInstalled = cleanup != null;
                record.OnFinished = () =>
                {
                    Interlocked.Increment(ref releases);
                    cleanup?.Invoke();
                };

                // Schedule the fence behind the query on the main thread. The one FIFO
                // worker reaching it proves the background flush drained all earlier work.
                var fence = new FlushFence().Schedule();
                try
                {
                    var flush = new Thread(JobHandle.ScheduleBatchedJobs);
                    flush.Start();
                    Assert.True(flush.Join(TimeSpan.FromSeconds(20)));
                    Assert.True(SpinWait.SpinUntil(() => JobSystem.HasRun(fence), TimeSpan.FromSeconds(20)));
                    earlyFinish = record.Done || executions != 0 || releases != 0;
                }
                finally { fence.Complete(); }
                if (fail) throw new InvalidOperationException("world preparation failed");
            }
            void Schedule() => batch = PhysicsBatchQueries.Casts("test", commands, results, 1, 1, default, Query, BeforePrepare);
            try
            {
                JobsUtility.JobWorkerCount = 1;
                int active = JobSystem.ActiveRecordCountForTests;
                if (fail)
                    Assert.Equal("world preparation failed", Assert.Throws<InvalidOperationException>(Schedule).Message);
                else
                {
                    Schedule();
                    JobHandle.ScheduleBatchedJobs();
                    Assert.True(SpinWait.SpinUntil(() => JobSystem.HasRun(batch), TimeSpan.FromSeconds(20)));
                    batch.Complete();
                }
                Assert.False(earlyFinish, $"Batch ran before preparation (cleanup installed: {cleanupInstalled})");
                Assert.True(cleanupInstalled);
                Assert.Equal(fail ? 0 : 1, executions);
                Assert.Equal(1, releases);
                Assert.Equal(active, JobSystem.ActiveRecordCountForTests);
                commands[0] = default;
                results[0] = default;
            }
            finally
            {
                batch.Complete();
                JobsUtility.JobWorkerCount = workers;
                PlayerLoopDriver.RestoreMainThreadId(main);
            }
        }

        struct BatchCommandWriter : IJob
        {
            public NativeArray<RaycastCommand> Commands;
            public Vector3 Origin;
            public void Execute()
            {
                for(int i=0;i<Commands.Length;i++)
                    Commands[i]=new RaycastCommand(Origin+(i%3==1?Vector3.up*10:Vector3.zero),Vector3.forward,new QueryParameters(-1),20);
            }
        }
        struct BatchDistanceReader : IJob
        {
            [ReadOnly] public NativeArray<RaycastHit> Results;
            public NativeArray<float> Distances;
            public void Execute()
            {
                for(int i=0;i<Distances.Length;i++) Distances[i]=Results[i*2].distance;
            }
        }

        [Theory]
        [InlineData(-1)]
        [InlineData(0)]
        [InlineData(1)]
        [InlineData(7)]
        [InlineData(2048)]
        [InlineData(int.MaxValue)]
        public void ScheduledBatchesRetainOwnershipAndRunDependentWritersAndReaders(int min)
        {
            var at=Origin+new Vector3(0,0,230);
            var target=Box("Scheduled",at+Vector3.forward*4);
            var commands=Native<RaycastCommand>(1031);
            var results=Native<RaycastHit>(commands.Length*2);
            var distances=Native<float>(commands.Length);
            var writer=new BatchCommandWriter{Commands=commands,Origin=at}.Schedule();
            var batch=RaycastCommand.ScheduleBatch(commands,results,min,2,writer);
            try
            {
                Assert.Throws<InvalidOperationException>(()=>{var value=commands[0];});
                Assert.Throws<InvalidOperationException>(()=>{var value=results[0];});
                Assert.Throws<InvalidOperationException>(()=>commands[0]=default);
                Assert.Throws<InvalidOperationException>(()=>RaycastCommand.ScheduleBatch(commands,results,min,2));
                var alias=results;
                Assert.Throws<InvalidOperationException>(()=>alias.Dispose());
                var reader=new BatchDistanceReader{Results=results,Distances=distances}.Schedule(batch);
                reader.Complete();
                for(int i=0;i<commands.Length;i++)
                {
                    Assert.Equal(i%3==1?null:target,results[i*2].collider);
                    Assert.Null(results[i*2+1].collider);
                    Assert.Equal(i%3==1?0:3.5f,distances[i]);
                }
                commands[0]=commands[2];
            }
            finally { batch.Complete(); }
        }

        [Fact]
        public void FinishingExecutionDoesNotReleaseArraySafetyUntilComplete()
        {
            var at=Origin+new Vector3(0,0,240);
            var target=Box("Finished",at+Vector3.forward*4);
            var commands=Native(new RaycastCommand(at,Vector3.forward,All,20));
            var results=Native<RaycastHit>(1);
            var handle=RaycastCommand.ScheduleBatch(commands,results,1);
            try
            {
                // Read-only command access is permitted when no command writer is pending.
                Assert.Equal(at,commands[0].from);
                Assert.True(SpinWait.SpinUntil(()=>handle.IsCompleted,TimeSpan.FromSeconds(20)));
                Assert.Throws<InvalidOperationException>(()=>{var value=results[0];});
                Assert.Throws<InvalidOperationException>(()=>commands[0]=default);
            }
            finally { handle.Complete(); }
            Assert.Same(target,results[0].collider);
        }

        [Fact]
        public void RepeatedWarmBatchesRetainTheirLargeScratchBuffers()
        {
            var at=Origin+new Vector3(0,0,275);
            var target=Box("ScratchRetention",at+Vector3.forward*4);
            var commands=Native(new RaycastCommand(at,Vector3.forward,All,20));
            var results=Native<RaycastHit>(4096);
            RaycastCommand.ScheduleBatch(commands,results,1,results.Length).Complete();
            long before=GC.GetAllocatedBytesForCurrentThread();
            for(int i=0;i<8;i++) RaycastCommand.ScheduleBatch(commands,results,1,results.Length).Complete();
            long allocated=GC.GetAllocatedBytesForCurrentThread()-before;
            Assert.True(allocated<128*1024,$"Eight warm batches allocated {allocated} bytes");
            Assert.Same(target,results[0].collider);
            Assert.Null(results[1].collider);
        }

        [Fact]
        public void ClosestPointBatchAllocationDoesNotGrowWithUnrelatedColliderCount()
        {
            var at=Origin+new Vector3(0,0,280);
            var target=Box("ClosestAllocationTarget",at);
            var commands=Native(new ClosestPointCommand(at+Vector3.right*3,target,at,Quaternion.identity,Vector3.one));
            var results=Native<Vector3>(1);
            // Without workers every batch runs inside Complete on this thread, so the per-thread
            // count covers the job's allocations deterministically, whatever the machine load.
            int workers=Unity.Jobs.LowLevel.Unsafe.JobsUtility.JobWorkerCount;
            Unity.Jobs.LowLevel.Unsafe.JobsUtility.JobWorkerCount=0;
            try
            {
                ClosestPointCommand.ScheduleBatch(commands,results,1).Complete();
                long Measure()
                {
                    long before=GC.GetAllocatedBytesForCurrentThread();
                    for(int i=0;i<8;i++) ClosestPointCommand.ScheduleBatch(commands,results,1).Complete();
                    return GC.GetAllocatedBytesForCurrentThread()-before;
                }
                long small=Measure();
                for(int i=0;i<1024;i++) Box("Unrelated",at+new Vector3(i*2,20,0));
                Physics.SyncTransforms();
                ClosestPointCommand.ScheduleBatch(commands,results,1).Complete();
                long large=Measure();
                Assert.True(large<=small+4096,$"One collider={small}, unrelated colliders={large}");
            }
            finally { Unity.Jobs.LowLevel.Unsafe.JobsUtility.JobWorkerCount=workers; }
            Assert.Equal(at+Vector3.right*.5f,results[0]);
        }

        [Theory]
        [InlineData("convex")]
        [InlineData("disable")]
        [InlineData("destroy")]
        public void ClosestPointBatchesMatchMeasuredColliderMutationOrder(string mutation)
        {
            var previous=ProjectInfo.UnityVersion;ProjectInfo.UnityVersion="6000.0.71f1";
            var go=new GameObject("ClosestMutation");m_Made.Add(go);
            var mesh=new Mesh();
            try
            {
                var at=Origin+new Vector3(0,0,290);go.transform.position=at;
                mesh.vertices=new[]{new Vector3(1,0,0),new Vector3(0,1,0),new Vector3(0,0,1),new Vector3(-1,-1,-1)};
                mesh.triangles=new[]{0,2,1,0,1,3,1,2,3,2,0,3};
                var collider=go.AddComponent<MeshCollider>();collider.sharedMesh=mesh;collider.convex=true;
                Physics.SyncTransforms();
                var commands=Native(new ClosestPointCommand(at+Vector3.right*3,collider,at,Quaternion.identity,Vector3.one));
                var results=Native<Vector3>(1);
                var handle=ClosestPointCommand.ScheduleBatch(commands,results,1);
                if(mutation=="convex")collider.convex=false;
                if(mutation=="disable")collider.enabled=false;
                if(mutation=="destroy")Object.DestroyImmediate(go);
                handle.Complete();
                Assert.Equal(at+Vector3.right*(mutation=="convex"?3:1),results[0]);
            }
            finally
            {
                if(go!=null)Object.DestroyImmediate(go);
                Object.DestroyImmediate(mesh);ProjectInfo.UnityVersion=previous;
            }
        }

        struct QueryTransformWriter : IJobParallelForTransform
        {
            public Vector3 Position;
            public void Execute(int index, TransformAccess transform) { transform.position=Position; }
        }

        [Fact]
        public void BatchQueriesRetainTheLastSyncedPoseWithPendingTransformJobs()
        {
            var previous=ProjectInfo.UnityVersion;
            ProjectInfo.UnityVersion="6000.0.71f1";
            try
            {
                var at=Origin+new Vector3(0,0,255);
                var target=Box("TransformWriter",at+Vector3.forward*4);
                Physics.SyncTransforms();
                using var transforms=new TransformAccessArray(new[]{target.transform});
                var writer=new QueryTransformWriter{Position=at+Vector3.forward*6}.Schedule(transforms);
                var commands=Native(new RaycastCommand(at,Vector3.forward,All,20));
                var results=Native<RaycastHit>(1);
                var query=RaycastCommand.ScheduleBatch(commands,results,1);
                query.Complete();writer.Complete();
                Assert.Same(target,results[0].collider);
                Assert.Equal(3.5f,results[0].distance);
                Physics.SyncTransforms();
                RaycastCommand.ScheduleBatch(commands,results,1).Complete();
                Assert.Equal(5.5f,results[0].distance);
            }
            finally { ProjectInfo.UnityVersion=previous; }
        }

        [Fact]
        public void TerrainHeightHitsDoNotExposeMeshTriangleIndices()
        {
            var go=new GameObject("QueryHeightmap");m_Made.Add(go);
            go.transform.position=Origin+new Vector3(0,0,260);
            var terrain=go.AddComponent<TerrainCollider>();
            var data=new TerrainData{heightmapResolution=33,size=new Vector3(8,4,8)};
            terrain.terrainData=data;
            var at=go.transform.position+new Vector3(2,3,2);
            Physics.SyncTransforms();
            Assert.True(Physics.Raycast(at,Vector3.down,out var single,10));
            Assert.Same(terrain,single.collider);
            Assert.Equal(-1,single.triangleIndex);
            var commands=Native(new RaycastCommand(at,Vector3.down,All,10));
            var results=Native<RaycastHit>(1);
            RaycastCommand.ScheduleBatch(commands,results,1).Complete();
            Assert.Same(terrain,results[0].collider);
            Assert.Equal(-1,results[0].triangleIndex);
            Object.DestroyImmediate(data);
        }

        [Fact]
        public void IndependentReadersKeepCommandOwnershipUntilBothHandlesComplete()
        {
            var at=Origin+new Vector3(0,0,245);
            var target=Box("SharedCommands",at+Vector3.forward*4);
            var commands=Native(new RaycastCommand(at,Vector3.forward,All,20));
            var first=Native<RaycastHit>(1);
            var second=Native<RaycastHit>(1);
            var a=RaycastCommand.ScheduleBatch(commands,first,1);
            var b=RaycastCommand.ScheduleBatch(commands,second,1);
            try
            {
                b.Complete();
                Assert.Same(target,second[0].collider);
                Assert.Throws<InvalidOperationException>(()=>{var value=first[0];});
                Assert.Throws<InvalidOperationException>(()=>commands[0]=default);
            }
            finally { a.Complete();b.Complete(); }
            Assert.Same(target,first[0].collider);
            commands[0]=default;
        }

        [Fact]
        public void QueryReadsFinishBeforeGeometryIsRemovedAndKeepTheirResultIdentity()
        {
            var at=Origin+new Vector3(0,0,250);
            var target=Box("RemovedAfterSchedule",at+Vector3.forward*4);
            var commands=Native(new RaycastCommand(at,Vector3.forward,All,20));
            var results=Native<RaycastHit>(1);
            var handle=RaycastCommand.ScheduleBatch(commands,results,1);
            Object.DestroyImmediate(target.gameObject);
            Assert.Throws<InvalidOperationException>(()=>{var value=results[0];});
            handle.Complete();
            Assert.Null(results[0].collider);
            Assert.Equal(3.5f,results[0].distance);
        }
    }
}
