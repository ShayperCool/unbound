using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.AI;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Where the agent update falls in the frame and what scripts see between updates.
    /// Documented (Scripting API 6000.0, NavMeshAgent.nextPosition): the transform matches the
    /// simulated position when Update is called. Measured (tests/projects/navcost loop.*, Unity
    /// 6000.0.71f1): the whole agent update (paths, steering, motion, links, turning) runs once per
    /// frame before Update; SetDestination gives the path at once when it needs no search (the
    /// destination on the agent's polygon, or on the rest of its path), else at that update; a
    /// script's velocity, isStopped, Warp and nextPosition act as below. The level is a 12 m ground
    /// with a 2 m hole in the middle (several polygons), away from other tests' levels.</summary>
    [Collection("Frames")]
    public sealed class NavMeshAgentLoopTests : IDisposable
    {
        const float Dt = 0.02f;
        static readonly Vector3 Center = new Vector3(-40f, 0f, -40f);

        readonly float m_DeltaTime = Time.s_DeltaTime;
        readonly bool m_InFixedTimeStep = Time.s_InFixedTimeStep;
        readonly NavMeshDataInstance m_Data;
        readonly List<GameObject> m_Objects = new List<GameObject>();

        public NavMeshAgentLoopTests()
        {
            Time.s_DeltaTime = Dt;
            Time.s_InFixedTimeStep = false;
            var sources = new List<NavMeshBuildSource>
            {
                new NavMeshBuildSource
                {
                    shape = NavMeshBuildSourceShape.Box,
                    size = new Vector3(12f, 1f, 12f),
                    transform = Matrix4x4.Translate(Center + new Vector3(0f, -0.5f, 0f)),
                    area = 0,
                },
                new NavMeshBuildSource
                {
                    shape = NavMeshBuildSourceShape.Box,
                    size = new Vector3(2f, 2f, 2f),
                    transform = Matrix4x4.Translate(Center + new Vector3(0f, 1f, 0f)),
                    area = 1,
                },
            };
            var data = NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(0), sources,
                new Bounds(Center, new Vector3(14f, 4f, 14f)), Vector3.zero, Quaternion.identity);
            m_Data = NavMesh.AddNavMeshData(data);
        }

        public void Dispose()
        {
            foreach (var go in m_Objects) Object.DestroyImmediate(go);
            NavMesh.RemoveNavMeshData(m_Data);
            Time.s_DeltaTime = m_DeltaTime;
            Time.s_InFixedTimeStep = m_InFixedTimeStep;
        }

        NavMeshAgent Agent(Vector3 local)
        {
            var go = new GameObject("agent");
            m_Objects.Add(go);
            go.transform.position = Center + local;
            return go.AddComponent<NavMeshAgent>();
        }

        [Fact]
        public void PathRequestQueueDoesNotAllocateAcrossBursts()
        {
            // Inactive agents exercise the queue and its stale-head removal without
            // allocating paths or running the crowd simulation.
            var agents = new NavMeshAgent[1000];
            for (int i = 0; i < agents.Length; i++)
            {
                var go = new GameObject("inactive");
                m_Objects.Add(go);
                go.SetActive(false);
                agents[i] = go.AddComponent<NavMeshAgent>();
            }
            AgentSystem.RequestPath(agents[0]);
            AgentSystem.Step();
            for (int burst = 0; burst < 2; burst++)
            {
                long before = GC.GetAllocatedBytesForCurrentThread();
                foreach (var agent in agents) AgentSystem.RequestPath(agent);
                foreach (var agent in agents) AgentSystem.RequestPath(agent);
                AgentSystem.Step();
                Assert.Equal(0, GC.GetAllocatedBytesForCurrentThread() - before);
                foreach (var agent in agents)
                    Assert.False(AgentSystem.TryRetargetPendingPath(agent, 0, out _));
            }
        }

        [Fact]
        public void PathRequestQueueKeepsPartialSearchAndRequeuesChangedPolygonAtTail()
        {
            using var pinned = TestRelease.Pin(TestRelease.Measured);
            int budget = NavMesh.pathfindingIterationsPerFrame;
            try
            {
                NavMesh.pathfindingIterationsPerFrame = 1;
                var first = Agent(new Vector3(-5f, 0f, 0f));
                var removed = Agent(new Vector3(-5f, 0f, -1f));
                var resubmitted = Agent(new Vector3(-5f, 0f, 1f));
                var queued = Agent(new Vector3(-5f, 0f, 2f));
                var east = Center + new Vector3(5f, 0f, 0f);
                var north = Center + new Vector3(0f, 0f, 5f);
                Assert.NotEqual(PolygonOf(first, east), PolygonOf(first, north));
                foreach (var agent in new[] { first, removed, resubmitted, queued })
                {
                    agent.speed = 0f;
                    Assert.True(agent.SetDestination(east));
                    Assert.True(agent.pathPending);
                }

                AgentSystem.Step();
                Assert.True(AgentSystem.PathSearchStarted(first));
                Assert.True(first.SetDestination(east));
                AgentSystem.Step();
                Assert.True(AgentSystem.PathSearchStarted(first));
                Assert.False(AgentSystem.PathSearchStarted(removed));

                Object.DestroyImmediate(removed.gameObject);
                Assert.False(AgentSystem.TryRetargetPendingPath(removed, 0, out _));
                resubmitted.enabled = false;
                Assert.False(AgentSystem.TryRetargetPendingPath(resubmitted, 0, out _));
                resubmitted.enabled = true;
                Assert.True(resubmitted.SetDestination(east));
                // Updating a waiting request in place keeps its turn. Changing the
                // active search's polygon moves it behind the resubmitted request.
                var updated = east + new Vector3(0f, 0f, 0.5f);
                Assert.True(queued.SetDestination(north));
                Assert.True(queued.SetDestination(updated));
                Assert.True(first.SetDestination(north));
                Assert.False(AgentSystem.PathSearchStarted(first));

                foreach (var agent in new[] { queued, resubmitted, first })
                {
                    Assert.True(agent.pathPending);
                    AgentSystem.Step();
                    Assert.True(AgentSystem.PathSearchStarted(agent));
                    for (int i = 0; i < 32 && agent.pathPending; i++) AgentSystem.Step();
                    Assert.False(agent.pathPending);
                    Assert.True(agent.hasPath);
                    Assert.Equal(NavMeshPathStatus.PathComplete, agent.pathStatus);
                    var goal = agent == first ? north : agent == queued ? updated : east;
                    Assert.Equal(goal.x, agent.pathEndPosition.x, 3);
                    Assert.Equal(goal.z, agent.pathEndPosition.z, 3);
                }
            }
            finally { NavMesh.pathfindingIterationsPerFrame = budget; }
        }

        static long PolygonOf(NavMeshAgent agent, Vector3 position)
        {
            Assert.True(NavMesh.Nearest(agent.m_Surface, position, NavMesh.AgentExtents(0), agent.Filter, out var polyRef, out _));
            return polyRef;
        }

        /// <summary>An agent walking along z = <paramref name="z"/> towards x = 5, after
        /// <paramref name="steps"/> updates.</summary>
        NavMeshAgent Walking(int steps, float z = -4f)
        {
            var agent = Agent(new Vector3(-5f, 0f, z));
            Assert.True(agent.SetDestination(Center + new Vector3(5f, 0f, z)));
            for (int i = 0; i < steps; i++) AgentSystem.Step();
            Assert.True(agent.hasPath);
            return agent;
        }

        [Theory]
        [InlineData(0f)]
        [InlineData(2f)]
        public void BrakingTakesTheWholeSlowerPlanWhenItsHeadingChanges(float upward)
        {
            var agent = Agent(new Vector3(-4f, 0f, -4f));
            agent.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
            Assert.True(agent.SetDestination(Center + new Vector3(-3.4f, 0f, -4f)));
            AgentSystem.Step();
            agent.velocity = new Vector3(0f, upward, 4f);
            AgentSystem.Step();
            var plan = agent.desiredVelocity;
            var before = agent.nextPosition;
            Assert.True(plan.x > 3f);
            AgentSystem.Step();
            Assert.InRange(MathF.Abs(agent.nextPosition.x - before.x - plan.x * Dt), 0f, 1e-4f);
            Assert.InRange(MathF.Abs(agent.nextPosition.z - before.z - plan.z * Dt), 0f, 1e-4f);
        }

        [Theory]
        [InlineData(0f, 20f)]
        [InlineData(-20f, 0f)]
        public void ScriptedUnbrakedMotionDoesNotArriveByDistanceAlone(float x, float z)
        {
            var agent = Agent(new Vector3(-4f, 0f, -4f));
            agent.autoBraking = false;
            agent.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
            Assert.True(agent.SetDestination(Center + new Vector3(-3.65f, 0f, -4f)));
            AgentSystem.Step();
            var before = agent.nextPosition;
            agent.velocity = new Vector3(x, 0f, z);
            AgentSystem.Step();
            Assert.InRange(MathF.Abs(agent.nextPosition.x - before.x - x * Dt), 0f, 1e-3f);
            Assert.InRange(MathF.Abs(agent.nextPosition.z - before.z - z * Dt), 0f, 1e-3f);
            Assert.True(agent.hasPath);
            Assert.True(agent.remainingDistance > 0.3f);
        }

        [Fact]
        public void ReachingTheDestinationEndsAPathWithoutAutomaticBraking()
        {
            var agent = Agent(new Vector3(-4f, 0f, -4f));
            agent.autoBraking = false;
            agent.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
            Assert.True(agent.SetDestination(Center + new Vector3(-3.65f, 0f, -4f)));
            for (int i = 0; i < 100; i++) AgentSystem.Step();
            Assert.InRange(Vector3.Distance(agent.nextPosition, agent.destination), 0f, 1e-3f);
            Assert.Equal(Vector3.zero, agent.velocity);
            Assert.False(agent.hasPath);
        }

        [Fact]
        public void TheAgentUpdateRunsAtPreUpdatesAIUpdateAndNothingAfterTheScripts()
        {
            Agent(new Vector3(-5f, 0f, 4f));
            Assert.Contains((Action)AgentSystem.Step, PlayerLoopDriver.Registered(typeof(UnityEngine.PlayerLoop.PreUpdate.AIUpdate)));
            foreach (var action in PlayerLoopDriver.Registered(typeof(UnityEngine.PlayerLoop.PreLateUpdate.AIUpdatePostScript)))
            {
                // Methods and lambdas (declared in a nested compiler-made class) of the agents.
                Assert.NotEqual(typeof(AgentSystem), action.Method.DeclaringType);
                Assert.NotEqual(typeof(AgentSystem), action.Method.DeclaringType?.DeclaringType);
            }
        }

        [Fact]
        public void ADestinationOnTheRestOfThePathKeepsTheCorridorUpToIt()
        {
            var agent = Agent(new Vector3(-5f, 0f, 0f));
            Assert.True(agent.SetDestination(Center + new Vector3(5f, 0f, 0f)));
            AgentSystem.Step();
            var ag = agent.m_Crowd;
            int count = ag.corridor.GetPathCount();
            Assert.True(count > 2, $"corridor of {count}");
            var path = ag.corridor.GetPath().ToArray();
            // A destination on the corridor's next-to-last polygon: the corridor is cut there.
            var target = PointOn(agent, path[count - 2]);
            Assert.True(agent.SetDestination(target));
            Assert.False(agent.pathPending);
            Assert.Equal(count - 1, ag.corridor.GetPathCount());
            for (int i = 0; i < count - 1; i++) Assert.Equal(path[i], ag.corridor.GetPath()[i]);
            Assert.Equal(NavMeshPathStatus.PathComplete, agent.pathStatus);
            Assert.True(Vector2.Distance(new Vector2(target.x, target.z), new Vector2(agent.pathEndPosition.x, agent.pathEndPosition.z)) < 1e-3f);
            // The corners lead to the destination: the remaining distance is at least the straight line.
            float straight = Vector2.Distance(new Vector2(target.x, target.z), new Vector2(agent.nextPosition.x, agent.nextPosition.z));
            Assert.InRange(agent.remainingDistance, straight - 1e-3f, straight + 6f);
        }

        [Fact]
        public void AStalePathIsSearchedAnewEvenForADestinationOnIt()
        {
            var agent = Walking(5);
            agent.SetAreaCost(0, 2f);
            Assert.True(agent.isPathStale);
            Assert.True(agent.SetDestination(Center + new Vector3(4f, 0f, -4f)));
            Assert.True(agent.pathPending);
            AgentSystem.Step();
            Assert.False(agent.pathPending);
            Assert.False(agent.isPathStale);
        }

        /// <summary>A target off the NavMesh is mapped at once to the nearest NavMesh point within
        /// 20 agent radii across and 15 up and down (measured: tests/projects/navlinks targets, also
        /// for radius 1); the destination reports that point and the path leads to it.</summary>
        [Fact]
        public void ATargetBeyondTheEdgeIsMappedToTheNearestPoint()
        {
            var agent = Agent(new Vector3(-4f, 0f, -4f));
            // 5 m beyond the ground's edge (z = -6).
            Assert.True(agent.SetDestination(Center + new Vector3(-4f, 0f, -11f)));
            var mapped = agent.destination;
            Assert.InRange(mapped.z - Center.z, -6f, -5f);
            Assert.InRange(mapped.x - Center.x, -4.001f, -3.999f);
            Assert.Equal(agent.nextPosition.y, mapped.y, 3);
            AgentSystem.Step();
            Assert.False(agent.pathPending);
            Assert.True(agent.hasPath);
            Assert.Equal(NavMeshPathStatus.PathComplete, agent.pathStatus);
            Assert.Equal(mapped, agent.pathEndPosition);
        }

        [Fact]
        public void ATargetBeyondTheAgentsReachIsRefusedAndChangesNothing()
        {
            var agent = Walking(3);
            var destination = agent.destination;
            var end = agent.pathEndPosition;
            // 12 m beyond the edge: more than 20 radii of 0.5 m.
            Assert.False(agent.SetDestination(Center + new Vector3(-4f, 0f, -18f)));
            Assert.False(agent.pathPending);
            Assert.True(agent.hasPath);
            Assert.Equal(destination, agent.destination);
            Assert.Equal(end, agent.pathEndPosition);
            // 8 m above the ground: more than 15 radii.
            Assert.False(agent.SetDestination(Center + new Vector3(0f, 8f, -4f)));
            Assert.True(agent.SetDestination(Center + new Vector3(0f, 7f, -4f)));
            // A larger agent reaches farther (its own radius counts).
            agent.radius = 1f;
            Assert.True(agent.SetDestination(Center + new Vector3(-4f, 0f, -18f)));
        }

        /// <summary>While a new path is searched for, the agent goes on following its current path
        /// and reports it (measured: tests/projects/navlinks pendingold, offedge).</summary>
        [Fact]
        public void APendingPathKeepsReportingTheCurrentOne()
        {
            var agent = Walking(5);
            var corners = agent.path.corners;
            float remaining = agent.remainingDistance;
            var end = agent.pathEndPosition;
            // Behind the agent: it needs a search.
            Assert.True(agent.SetDestination(Center + new Vector3(-5f, 0f, -3f)));
            Assert.True(agent.pathPending);
            Assert.True(agent.hasPath);
            Assert.Equal(end, agent.pathEndPosition);
            Assert.Equal(remaining, agent.remainingDistance);
            Assert.Equal(corners, agent.path.corners);
            Assert.Equal(Center.x - 5f, agent.destination.x, 3);
            AgentSystem.Step();
            Assert.False(agent.pathPending);
            Assert.Equal(agent.destination, agent.pathEndPosition);
        }

        /// <summary>The centre of a polygon.</summary>
        static Vector3 PointOn(NavMeshAgent agent, long polyRef)
        {
            var mesh = agent.m_Surface.Query.GetAttachedNavMesh();
            mesh.GetTileAndPolyByRefUnsafe(polyRef, out var tile, out var poly);
            var c = Vector3.zero;
            for (int i = 0; i < poly.vertCount; i++)
                c += new Vector3(tile.data.verts[poly.verts[i] * 3], tile.data.verts[poly.verts[i] * 3 + 1], tile.data.verts[poly.verts[i] * 3 + 2]);
            return c / poly.vertCount;
        }

        [Fact]
        public void ADestinationOnTheAgentsPolygonHasItsPathAtOnce()
        {
            var agent = Agent(new Vector3(-5f, 0f, 4f));
            var target = Center + new Vector3(-4.8f, 0f, 4f);
            Assert.Equal(agent.m_Crowd.corridor.GetFirstPoly(), PolygonOf(agent, target));
            Assert.True(agent.SetDestination(target));
            Assert.False(agent.pathPending);
            // The path is there (its end, its corners), but hasPath counts it from the next agent
            // update (measured: tests/projects/navlinks targets, incall).
            Assert.False(agent.hasPath);
            Assert.True(Vector2.Distance(new Vector2(target.x, target.z), new Vector2(agent.pathEndPosition.x, agent.pathEndPosition.z)) < 1e-3f);
            Assert.Equal(2, agent.path.corners.Length);
            // Nothing steers until the agent update.
            Assert.Equal(Vector3.zero, agent.desiredVelocity);
            AgentSystem.Step();
            Assert.True(agent.hasPath);
        }

        [Fact]
        public void ADestinationNeedingASearchWaitsForTheAgentUpdate()
        {
            var agent = Agent(new Vector3(-5f, 0f, 0f));
            var target = Center + new Vector3(5f, 0f, 0f);
            Assert.NotEqual(agent.m_Crowd.corridor.GetFirstPoly(), PolygonOf(agent, target));
            Assert.True(agent.SetDestination(target));
            Assert.True(agent.pathPending);
            AgentSystem.Step();
            Assert.False(agent.pathPending);
            // The update that finds the path plans with it but does not move yet.
            Assert.Equal(agent.speed, agent.desiredVelocity.magnitude, 3);
            Assert.Equal(Vector3.zero, agent.velocity);
            AgentSystem.Step();
            Assert.Equal(agent.acceleration * Dt, agent.velocity.magnitude, 3);
        }

        [Fact]
        public void AWalkingAgentsNewDestinationOnItsPathIsAppliedAtOnceAndOneBehindItWaits()
        {
            var ahead = Walking(5);
            Assert.True(ahead.SetDestination(Center + new Vector3(4f, 0f, -4f)));
            Assert.False(ahead.pathPending);
            Assert.Equal(Center.x + 4f - ahead.nextPosition.x, ahead.remainingDistance, 2);

            // Its own lane, clear of the first agent.
            var behind = Walking(5, 4f);
            Assert.True(behind.SetDestination(Center + new Vector3(-5.3f, 0f, 4f)));
            Assert.True(behind.pathPending);
            AgentSystem.Step();
            Assert.False(behind.pathPending);
            Assert.True(behind.desiredVelocity.x < 0f);
        }

        [Fact]
        public void AnAgentBeginsToTurnInTheUpdateThatPlansItsFirstStep()
        {
            // Straight along z = -4, clear of the hole.
            var agent = Agent(new Vector3(-5f, 0f, -4f));
            Assert.True(agent.SetDestination(Center + new Vector3(5f, 0f, -4f)));
            AgentSystem.Step();
            Assert.Equal(Vector3.zero, agent.velocity);
            // (1 + the next step's speed) times the 90 degrees left, per second.
            float expected = (1f + agent.acceleration * Dt) * 90f * Dt;
            Assert.Equal(expected, agent.transform.eulerAngles.y, 3);
            // Never more than angularSpeed.
            agent.angularSpeed = 30f;
            float before = agent.transform.eulerAngles.y;
            AgentSystem.Step();
            Assert.Equal(before + 30f * Dt, agent.transform.eulerAngles.y, 3);
        }

        [Theory]
        [InlineData(89.9f, false)]
        [InlineData(90.1f, false)]
        [InlineData(359.9f, true)]
        public void SmallHeadingErrorsConvergeFromBothSidesAndAcrossZero(float yaw, bool north)
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.obstacleAvoidanceType = ObstacleAvoidanceType.NoObstacleAvoidance;
                agent.transform.rotation = Quaternion.Euler(0f, yaw, 0f);
                Assert.True(agent.SetDestination(Center + (north ? new Vector3(-5f, 0f, 4f) : new Vector3(5f, 0f, -4f))));
                for (int i = 0; i < 80; i++) AgentSystem.Step();
                Assert.InRange(Mathf.Abs(Mathf.DeltaAngle(agent.transform.eulerAngles.y, north ? 0f : 90f)), 0f, 0.005f);
            });
        }

        [Theory]
        [InlineData(0.02f, false)]
        [InlineData(0.05f, true)]
        public void TurningHasAMovementThreshold(float speed, bool turns)
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.speed = speed;
                agent.acceleration = 100f;
                agent.SetDestination(Center + new Vector3(5f, 0f, -4f));
                for (int i = 0; i < 40; i++) AgentSystem.Step();
                if (turns) Assert.True(agent.transform.eulerAngles.y > 1f);
                else Assert.Equal(Quaternion.identity, agent.transform.rotation);
            });
        }

        [Theory]
        [InlineData(false, false)]
        [InlineData(false, true)]
        [InlineData(true, false)]
        [InlineData(true, true)]
        public void UpAxisAlignmentIsIndependentOfTurning(bool align, bool turn)
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.updateUpAxis = align;
                agent.updateRotation = turn;
                agent.transform.rotation = Quaternion.Euler(25f, 40f, 15f);
                var before = agent.transform.up;
                agent.SetDestination(Center + new Vector3(5f, 0f, -4f));
                for (int i = 0; i < 40; i++) AgentSystem.Step();
                Assert.True((agent.transform.up - (align ? Vector3.up : before)).magnitude < 1e-4f);
            });
        }

        [Fact]
        public void OtherReleasesRetainTheirUnmeasuredHeadingInterpolation()
        {
            NavigationTestRelease.At("6000.3.0f1", () =>
            {
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.updateUpAxis = false;
                agent.transform.rotation = Quaternion.Euler(25f, 40f, 15f);
                var before = agent.transform.up;
                agent.SetDestination(Center + new Vector3(5f, 0f, -4f));
                for (int i = 0; i < 80; i++) AgentSystem.Step();
                Assert.True((agent.transform.up - before).magnitude > 0.01f);
            });
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void APlacedSurfaceSuppliesItsUpAxisWithoutTurning(bool align)
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var source = new NavMeshBuildSource { shape = NavMeshBuildSourceShape.Box,
                    size = new Vector3(12f, 1f, 8f), transform = Matrix4x4.Translate(new Vector3(0f, -0.5f, 0f)) };
                var data = NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(0), new List<NavMeshBuildSource> { source },
                    new Bounds(Vector3.zero, new Vector3(16f, 6f, 12f)), Vector3.zero, Quaternion.identity);
                var origin = new Vector3(0f, 0f, -300f);
                var rotation = Quaternion.Euler(25f, 0f, 15f);
                var instance = NavMesh.AddNavMeshData(data, origin, rotation);
                try
                {
                    var agent = Agent(origin - Center);
                    Assert.True(agent.isOnNavMesh);
                    agent.updateRotation = false;
                    agent.updateUpAxis = align;
                    agent.transform.rotation = Quaternion.identity;
                    AgentSystem.Step();
                    Assert.True((agent.transform.up - (align ? rotation * Vector3.up : Vector3.up)).magnitude < 1e-4f);
                }
                finally { NavMesh.RemoveNavMeshData(instance); Object.DestroyImmediate(data); }
            });
        }

        [Theory]
        [InlineData("6000.0.71f1", 0f, true)]
        [InlineData("6000.0.71f1", 0.6f, true)]
        [InlineData("6000.3.0f1", 0.6f, false)]
        public void EndpointReportingSurvivesArrivalInTheMeasuredProfile(string release, float stoppingDistance, bool keepsTarget)
        {
            NavigationTestRelease.At(release, () =>
            {
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.stoppingDistance = stoppingDistance;
                agent.SetDestination(Center + new Vector3(5f, 0f, -4f));
                AgentSystem.Step();
                var target = agent.pathEndPosition;
                for (int i = 0; i < 300 && agent.hasPath; i++) AgentSystem.Step();
                Assert.False(agent.hasPath);
                Assert.True((target - agent.nextPosition).magnitude > 0.001f);
                Assert.True((agent.pathEndPosition - (keepsTarget ? target : agent.nextPosition)).magnitude < 1e-4f);
                agent.ResetPath();
                Assert.Equal(agent.nextPosition, agent.pathEndPosition);
            });
        }

        [Theory]
        [InlineData(true, 1.5f)]
        [InlineData(false, 0.6f)]
        public void StoppingDistanceDeceleratesWithoutDroppingThePathAndCanResume(bool brake, float stoppingDistance)
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.speed = 2f;
                agent.stoppingDistance = stoppingDistance;
                agent.autoBraking = brake;
                agent.SetDestination(Center + new Vector3(5f, 0f, -4f));
                for (int i = 0; i < 300; i++) AgentSystem.Step();
                Assert.True(agent.hasPath);
                Assert.InRange(agent.remainingDistance, 0.05f, stoppingDistance);
                Assert.True(agent.velocity.magnitude < 1e-4f);
                var stoppedAt = agent.nextPosition;
                var end = agent.pathEndPosition;
                agent.stoppingDistance = 0f;
                for (int i = 0; i < 4; i++) AgentSystem.Step();
                Assert.True(agent.nextPosition.x > stoppedAt.x);
                Assert.Equal(end, agent.pathEndPosition);
                for (int i = 0; i < 300 && agent.hasPath; i++) AgentSystem.Step();
                Assert.False(agent.hasPath);
                Assert.True((agent.nextPosition - end).magnitude < 0.01f);
            });
        }

        [Fact]
        public void ResettingABrakingPathThenDeceleratesAtTheAccelerationLimit()
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var agent = Walking(1);
                for (int i = 0; i < 200 && !agent.m_Crowd.braking; i++) AgentSystem.Step();
                Assert.True(agent.m_Crowd.braking);
                agent.ResetPath();
                AgentSystem.Step();
                float before = agent.velocity.magnitude;
                Assert.True(before > agent.acceleration * Dt);
                AgentSystem.Step();
                Assert.Equal(before - agent.acceleration * Dt, agent.velocity.magnitude, 4);
            });
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void VerticalAndInvertedUpAxisAdjustmentsStayFinite(bool inverted)
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.updateRotation = false;
                agent.updateUpAxis = true;
                agent.transform.rotation = inverted ? new Quaternion(1f, 0f, 0f, 0f) : Quaternion.Euler(90f, 40f, 0f);
                AgentSystem.Step();
                var expected = inverted ? Quaternion.identity : Quaternion.Euler(0f, 40f, 0f);
                var actual = agent.transform.rotation;
                Assert.InRange(Mathf.Abs(expected.x - actual.x), 0f, 1e-4f);
                Assert.InRange(Mathf.Abs(expected.y - actual.y), 0f, 1e-4f);
                Assert.InRange(Mathf.Abs(expected.z - actual.z), 0f, 1e-4f);
                Assert.InRange(Mathf.Abs(expected.w - actual.w), 0f, 1e-4f);
            });
        }

        [Fact]
        public void ASingularParentedUpAdjustmentUsesIdentityInParentSpace()
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var parent = new GameObject("rotation parent");
                m_Objects.Add(parent);
                parent.transform.rotation = Quaternion.Euler(0f, 20f, 0f);
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.updateRotation = false;
                agent.transform.SetParent(parent.transform, true);
                agent.transform.localRotation = new Quaternion(1f, 0f, 0f, 0f);
                AgentSystem.Step();
                Assert.Equal(Quaternion.identity, agent.transform.localRotation);
                Assert.True((agent.transform.up - Vector3.up).magnitude < 1e-4f);
            });
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void UpAlignmentWritesOnlyWhenItChangesTheRotation(bool tilted)
        {
            NavigationTestRelease.At("6000.0.71f1", () =>
            {
                var agent = Agent(new Vector3(-5f, 0f, -4f));
                agent.updatePosition = false;
                agent.updateRotation = false;
                agent.transform.rotation = tilted ? Quaternion.Euler(25f, 40f, 15f) : Quaternion.identity;
                agent.transform.hasChanged = false;
                AgentSystem.Step();
                Assert.Equal(tilted, agent.transform.hasChanged);
                Assert.True((agent.transform.up - Vector3.up).magnitude < 1e-4f);
            });
        }

        [Fact]
        public void AStoppedAgentSlowsDownAtItsAcceleration()
        {
            var agent = Walking(10);
            float speed = agent.velocity.magnitude;
            agent.isStopped = true;
            Assert.Equal(speed, agent.velocity.magnitude, 4);
            // The step already planned is taken, then the agent slows down.
            AgentSystem.Step();
            Assert.Equal(speed + agent.acceleration * Dt, agent.velocity.magnitude, 3);
            AgentSystem.Step();
            Assert.Equal(speed, agent.velocity.magnitude, 3);
        }

        [Fact]
        public void AVelocitySetByScriptIsReportedFromTheNextUpdate()
        {
            var agent = Walking(10);
            var reported = agent.velocity;
            var p = agent.nextPosition;
            agent.velocity = new Vector3(0f, 0f, 2f);
            Assert.Equal(reported, agent.velocity);
            AgentSystem.Step();
            Assert.True((agent.velocity - new Vector3(0f, 0f, 2f)).magnitude < 1e-4f, $"velocity {agent.velocity}");
            Assert.Equal(p.z + 2f * Dt, agent.nextPosition.z, 4);
        }

        [Fact]
        public void WarpStopsTheAgentAtOnce()
        {
            var agent = Walking(10);
            Assert.NotEqual(Vector3.zero, agent.velocity);
            Assert.True(agent.Warp(Center + new Vector3(-5f, 0f, 4f)));
            Assert.Equal(Vector3.zero, agent.velocity);
            Assert.Equal(Vector3.zero, agent.desiredVelocity);
        }

        [Fact]
        public void SettingNextPositionMovesTheTransformAtOnce()
        {
            var agent = Walking(5);
            var moved = agent.nextPosition + new Vector3(0f, 0f, 0.4f);
            agent.nextPosition = moved;
            Assert.Equal(moved.z, agent.transform.position.z, 4);
            // With updatePosition off the transform stays.
            agent.updatePosition = false;
            var transform = agent.transform.position;
            agent.nextPosition = moved + new Vector3(0f, 0f, 0.4f);
            Assert.Equal(transform, agent.transform.position);
        }
    }
}
