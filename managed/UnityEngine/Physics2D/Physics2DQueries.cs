using System;
using System.Collections.Generic;
using Unbound.Box2D.Collision;
using Unbound.Box2D.Collision.Collider;
using Unbound.Box2D.Collision.Shapes;
using Unbound.Box2D.Dynamics;
using UnityEngine;
using B2 = System.Numerics.Vector2;
using B2Shape = Unbound.Box2D.Collision.Shapes.Shape;
using B2Settings = Unbound.Box2D.Common.Settings;
using B2Transform = Unbound.Box2D.Common.Transform;
using W = Unbound.Runtime.Physics2DWorld;

namespace Unbound.Runtime
{
    /// <summary>
    /// The 2D physics queries: ray casts, shape casts, overlaps and distances against the fixtures of
    /// the Box2D world. Results are one per collider (its nearest shape), ray and shape casts sorted
    /// by distance, overlaps by depth (Z); casts that start inside a collider report it at distance
    /// zero when Physics2D.queriesStartInColliders is set, and skip it otherwise.
    /// </summary>
    internal static class Physics2DQueries
    {
        /// <summary>The physics scene the queries search: the default one (the Physics2D queries), a
        /// PhysicsScene2D's own (<see cref="In"/>), or the one of the colliders a collider or body
        /// cast or overlap starts from (measured: tests/projects/localphysics `p2.query.*`).</summary>
        static W.Space s_Target;

        static World QueryWorld => W.WorldOf(s_Target ?? W.DefaultSpace);

        internal readonly struct Target : IDisposable
        {
            readonly W.Space m_Previous;
            internal Target(W.Space space)
            {
                m_Previous = s_Target;
                s_Target = space;
            }
            public void Dispose() => s_Target = m_Previous;
        }

        internal static Target In(W.Space space) => new Target(space);

        static Target InSpaceOf(Collider2D c) => new Target(c != null ? W.SpaceOfCollider(c) : s_Target);

        internal sealed class AabbQuery : IQueryCallback
        {
            internal readonly List<Fixture> Found = new List<Fixture>();
            internal readonly List<(int Order, Fixture Fixture, int Child)> Children = new List<(int, Fixture, int)>();
            readonly Dictionary<Fixture, int> order = new Dictionary<Fixture, int>();
            readonly bool retainChildren;

            internal AabbQuery(bool retainChildren = false) { this.retainChildren = retainChildren; }
            internal void Clear() { Found.Clear(); Children.Clear(); order.Clear(); }

            public bool QueryCallback(Fixture fixture, int childIndex)
            {
                if (!order.TryGetValue(fixture, out int index))
                {
                    index = Found.Count;
                    order.Add(fixture, index);
                    Found.Add(fixture);
                }
                if (retainChildren) Children.Add((index, fixture, childIndex));
                return true;
            }

            internal void OrderChildren() => Children.Sort(static (a, b) =>
                a.Order != b.Order ? a.Order.CompareTo(b.Order) : a.Child.CompareTo(b.Child));
        }

        internal readonly struct CastQueryView
        {
            internal readonly List<(Fixture Fixture, int Child, FixtureProxy Proxy)> Children;
            internal CastQueryView(List<(Fixture Fixture, int Child, FixtureProxy Proxy)> children) => Children = children;
        }

        internal sealed class CastScratch
        {
            internal readonly Dictionary<Collider2D, int> BestIndex = new Dictionary<Collider2D, int>(ReferenceComparer.Instance);
            internal readonly HashSet<Collider2D> Exclude = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly HashSet<Collider2D> Skipped = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly List<(Fixture Fixture, int Child, FixtureProxy Proxy)> Candidates = new List<(Fixture, int, FixtureProxy)>(32);
            internal readonly CastQueryView Query;
            internal readonly Dictionary<Fixture, int> FixtureOrder = new Dictionary<Fixture, int>();
            internal readonly List<(int Order, Fixture Fixture, int Child, FixtureProxy Proxy)> OrderedCandidates = new List<(int, Fixture, int, FixtureProxy)>(32);
            internal readonly List<RaycastHit2D> Hits = new List<RaycastHit2D>(16);
            internal readonly List<(float Distance, int Index, RaycastHit2D Hit)> Ordered = new List<(float, int, RaycastHit2D)>(32);

            internal CastScratch() => Query = new CastQueryView(Candidates);

            internal void Clear()
            {
                BestIndex.Clear();
                Exclude.Clear();
                Skipped.Clear();
                Candidates.Clear();
                FixtureOrder.Clear();
                OrderedCandidates.Clear();
                Hits.Clear();
                Ordered.Clear();
            }

            internal void ClearWork(bool clearCandidates = true)
            {
                BestIndex.Clear();
                Exclude.Clear();
                Skipped.Clear();
                if (clearCandidates) Candidates.Clear();
                FixtureOrder.Clear();
                OrderedCandidates.Clear();
                Ordered.Clear();
            }
        }

        sealed class QueryScratch
        {
            internal readonly CastScratch Cast = new CastScratch();
            internal readonly HashSet<Collider2D> Inside = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly HashSet<Fixture> SeenFixtures = new HashSet<Fixture>();
            internal readonly HashSet<Collider2D> SeenColliders = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly HashSet<Collider2D> ExcludeColliders = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly List<Collider2D> Colliders = new List<Collider2D>(16);
            internal readonly List<(float Z, int Index, Collider2D C)> DepthKeyed = new List<(float, int, Collider2D)>(32);
            internal readonly CircleShape Circle = new CircleShape();
            internal readonly PolygonShape Box = new PolygonShape();

            internal void ClearWork()
            {
                Cast.ClearWork();
                Inside.Clear();
                SeenFixtures.Clear();
                SeenColliders.Clear();
                ExcludeColliders.Clear();
                DepthKeyed.Clear();
            }
        }

        static readonly QueryScratch s_Scratch = new QueryScratch();
        static bool s_InQuery;
        [ThreadStatic] static B2[] s_SinglePoint;

        static QueryScratch AcquireScratch(out bool pooled)
        {
            if (!s_InQuery)
            {
                s_InQuery = true;
                pooled = true;
                return s_Scratch;
            }
            pooled = false;
            return new QueryScratch();
        }

        static void ReleaseScratch(QueryScratch scratch, bool pooled, bool clearResults = false)
        {
            scratch.ClearWork();
            if (clearResults)
            {
                scratch.Cast.Hits.Clear();
                scratch.Colliders.Clear();
            }
            if (pooled) s_InQuery = false;
        }

        internal static void ClearScratchResults()
        {
            if (s_InQuery) return;
            s_Scratch.ClearWork();
            s_Scratch.Cast.Hits.Clear();
            s_Scratch.Colliders.Clear();
        }

        internal static void ClearCaches()
        {
            s_SinglePoint = null;
            ClearScratchResults();
        }

        static CircleShape PrepareCircle(QueryScratch scratch, float radius)
        {
            var circle = scratch.Circle;
            circle.Position = default;
            circle.Radius = Mathf.Max(radius, 0f);
            return circle;
        }

        static PolygonShape PrepareBox(QueryScratch scratch, Vector2 size)
        {
            var box = scratch.Box;
            box.Radius = B2Settings.PolygonRadius;
            float min = B2Settings.LinearSlop;
            box.SetAsBox(Mathf.Max(Mathf.Abs(size.x) * 0.5f, min), Mathf.Max(Mathf.Abs(size.y) * 0.5f, min));
            return box;
        }

        static RaycastHit2D[] HitsToArray(List<RaycastHit2D> hits) => hits.Count > 0 ? hits.ToArray() : Array.Empty<RaycastHit2D>();

        static Collider2D[] CollidersToArray(List<Collider2D> colliders) => colliders.Count > 0 ? colliders.ToArray() : Array.Empty<Collider2D>();

        static RaycastHit2D FirstHit(List<RaycastHit2D> hits)
        {
            int count = hits.Count;
            if (count == 0) return default;
            var best = hits[0];
            float bestDist = best.distance;
            for (int i = 1; i < count; i++)
            {
                var h = hits[i];
                if (h.distance < bestDist)
                {
                    best = h;
                    bestDist = h.distance;
                }
            }
            return best;
        }

        static Collider2D FirstByDepth(List<Collider2D> colliders)
        {
            int count = colliders.Count;
            if (count == 0) return null;
            var best = colliders[0];
            if (count == 1) return best;
            float bestZ = best.m_GameObject.m_Transform.position.z;
            for (int i = 1; i < count; i++)
            {
                var c = colliders[i];
                float z = c.m_GameObject.m_Transform.position.z;
                if (z < bestZ || (float.IsNaN(z) && !float.IsNaN(bestZ)))
                {
                    best = c;
                    bestZ = z;
                }
            }
            return best;
        }

        /// <summary>A length for an infinite query that reaches past every proxy.</summary>
        static float Reach(Vector2 origin, float distance, float extent)
        {
            if (!float.IsInfinity(distance) && distance < 1e6f) return Mathf.Max(0f, distance);
            if (!QueryWorld.ContactManager.BroadPhase.TryGetBounds(out var bounds)) return 1f;
            float far = (W.ToUnity(bounds.LowerBound) - origin).magnitude;
            far = Mathf.Max(far, (W.ToUnity(bounds.UpperBound) - origin).magnitude);
            far = Mathf.Max(far, (W.ToUnity(new B2(bounds.LowerBound.X, bounds.UpperBound.Y)) - origin).magnitude);
            far = Mathf.Max(far, (W.ToUnity(new B2(bounds.UpperBound.X, bounds.LowerBound.Y)) - origin).magnitude);
            return Mathf.Min(far + extent + 1f, distance);
        }

        static bool Passes(Collider2D c, ContactFilter2D filter) => c != null && !c.m_Destroyed && filter.Accepts(c);

        static void KeepHit(List<RaycastHit2D> hits, Dictionary<Collider2D, int> bestIndex, in RaycastHit2D hit)
        {
            var c = hit.collider;
            if (bestIndex.Count == 0)
            {
                int count = hits.Count;
                for (int i = 0; i < count; i++)
                {
                    if (ReferenceEquals(hits[i].collider, c))
                    {
                        if (hit.distance < hits[i].distance) hits[i] = hit;
                        return;
                    }
                }
                hits.Add(hit);
                if (count >= 8)
                {
                    for (int i = 0; i <= count; i++) bestIndex[hits[i].collider] = i;
                }
                return;
            }

            if (bestIndex.TryGetValue(c, out int idx))
            {
                if (hit.distance < hits[idx].distance) hits[idx] = hit;
            }
            else
            {
                bestIndex[c] = hits.Count;
                hits.Add(hit);
            }
        }

        static void RemoveHit(List<RaycastHit2D> hits, Dictionary<Collider2D, int> bestIndex, Collider2D c)
        {
            int idx = -1;
            if (bestIndex.Count > 0)
            {
                if (!bestIndex.TryGetValue(c, out idx)) return;
                bestIndex.Remove(c);
            }
            else
            {
                for (int i = 0; i < hits.Count; i++)
                {
                    if (ReferenceEquals(hits[i].collider, c)) { idx = i; break; }
                }
                if (idx < 0) return;
            }
            hits.RemoveAt(idx);
            if (bestIndex.Count > 0)
            {
                for (int i = idx; i < hits.Count; i++) bestIndex[hits[i].collider] = i;
            }
        }

        static void SortHitsStable(List<RaycastHit2D> hits, List<(float Distance, int Index, RaycastHit2D Hit)> scratchOrdered)
        {
            int count = hits.Count;
            if (count <= 1) return;
            if (count <= 16)
            {
                for (int i = 1; i < count; i++)
                {
                    var cur = hits[i];
                    float d = cur.distance;
                    int j = i - 1;
                    if (hits[j].distance <= d) continue;
                    while (j >= 0 && hits[j].distance > d)
                    {
                        hits[j + 1] = hits[j];
                        j--;
                    }
                    hits[j + 1] = cur;
                }
                return;
            }

            scratchOrdered.Clear();
            for (int i = 0; i < count; i++) scratchOrdered.Add((hits[i].distance, i, hits[i]));
            scratchOrdered.Sort(static (a, b) => a.Distance != b.Distance ? a.Distance.CompareTo(b.Distance) : a.Index.CompareTo(b.Index));
            for (int i = 0; i < count; i++) hits[i] = scratchOrdered[i].Hit;
            scratchOrdered.Clear();
        }

        static void OrderCandidates(
            List<(Fixture Fixture, int Child, FixtureProxy Proxy)> candidates,
            Dictionary<Fixture, int> fixtureOrder,
            List<(int Order, Fixture Fixture, int Child, FixtureProxy Proxy)> ordered)
        {
            fixtureOrder.Clear();
            ordered.Clear();
            int nextOrder = 0;
            for (int i = 0; i < candidates.Count; i++)
            {
                var item = candidates[i];
                if (!fixtureOrder.TryGetValue(item.Fixture, out int ord))
                {
                    ord = nextOrder++;
                    fixtureOrder.Add(item.Fixture, ord);
                }
                ordered.Add((ord, item.Fixture, item.Child, item.Proxy));
            }
            ordered.Sort(static (a, b) => a.Order != b.Order ? a.Order.CompareTo(b.Order) : a.Child.CompareTo(b.Child));
            candidates.Clear();
            for (int i = 0; i < ordered.Count; i++)
            {
                var o = ordered[i];
                candidates.Add((o.Fixture, o.Child, o.Proxy));
            }
            fixtureOrder.Clear();
            ordered.Clear();
        }

        // ------------------------------------------------------------------ rays

        struct RayOriginCallback : ITreeNodeCallback
        {
            public AABB PointBox;
            public B2 OriginB2;
            public Vector2 Origin;
            public Vector2 NegDir;
            public ContactFilter2D Filter;
            public Collider2D Exclude;
            public bool QueriesStartInColliders;
            public bool CheckNormalAngle;
            public bool NormalAngleRejected;
            public HashSet<Fixture> SeenFixtures;
            public HashSet<Collider2D> InsideSet;
            public Collider2D InsideFirst;
            public int InsideCount;
            public List<RaycastHit2D> Hits;
            public Dictionary<Collider2D, int> BestIndex;

            public bool OnLeaf(int proxyId, object userData)
            {
                var proxy = (FixtureProxy)userData;
                if (!CollisionUtils.TestOverlap(in proxy.AABB, in PointBox)) return true;
                var f = proxy.Fixture;
                var c = f.UserData as Collider2D;
                if (c == null) return true;
                if (f.ProxyCount > 1 && !SeenFixtures.Add(f)) return true;

                bool containsOrigin = f.Shape is ChainShape chain
                    ? chain.ContainsRayOrigin(f.Body.GetTransform(), OriginB2)
                    : f.TestPoint(OriginB2);
                if (!containsOrigin) return true;

                if (InsideCount == 0)
                {
                    InsideFirst = c;
                    InsideCount = 1;
                }
                else if (InsideCount == 1)
                {
                    if (!ReferenceEquals(InsideFirst, c))
                    {
                        InsideSet.Add(InsideFirst);
                        InsideSet.Add(c);
                        InsideCount = 2;
                    }
                }
                else
                {
                    InsideSet.Add(c);
                }

                if (ReferenceEquals(c, Exclude) || !QueriesStartInColliders || !Passes(c, Filter)) return true;
                if (CheckNormalAngle && NormalAngleRejected) return true;
                KeepHit(Hits, BestIndex, new RaycastHit2D(c, Origin, NegDir, 0f, 0f, Origin));
                return true;
            }
        }

        struct RayHitCallback : ITreeRayCallback
        {
            public AABB SegmentAABB;
            public B2 P1;
            public B2 AxisV;
            public B2 AbsAxisV;
            public Vector2 Origin;
            public Vector2 Dir;
            public float Length;
            public float InvFractionScale;
            public ContactFilter2D Filter;
            public Collider2D Exclude;
            public Collider2D InsideFirst;
            public int InsideCount;
            public HashSet<Collider2D> InsideSet;
            public List<RaycastHit2D> Hits;
            public Dictionary<Collider2D, int> BestIndex;

            public float OnLeaf(in RayCastInput subInput, int proxyId, object userData)
            {
                var proxy = (FixtureProxy)userData;
                var f = proxy.Fixture;
                var c = f.UserData as Collider2D;
                if (c == null || ReferenceEquals(c, Exclude)) return 1f;
                if (InsideCount > 0)
                {
                    if (InsideCount == 1)
                    {
                        if (ReferenceEquals(InsideFirst, c)) return 1f;
                    }
                    else if (InsideSet.Contains(c))
                    {
                        return 1f;
                    }
                }
                if (!Passes(c, Filter)) return 1f;

                // Tight proxy AABB pruning (tree node holds fattened AABB).
                if (!CollisionUtils.TestOverlap(in proxy.AABB, in SegmentAABB)) return 1f;
                var center = proxy.AABB.GetCenter();
                var extents = proxy.AABB.GetExtents();
                var delta = P1 - center;
                float margin = 1e-4f + 1e-6f * (MathF.Abs(delta.X) + MathF.Abs(delta.Y));
                float sep = MathF.Abs(B2.Dot(AxisV, delta)) - B2.Dot(AbsAxisV, extents);
                if (sep > margin) return 1f;

                if (!f.RayCast(out var output, in subInput, proxy.ChildIndex)) return 1f;

                var normal = W.ToUnity(output.Normal);
                if (Filter.IsFilteringNormalAngle(normal)) return 1f;
                float hitDistance = output.Fraction * Length;
                var point = Origin + Dir * hitDistance;
                KeepHit(Hits, BestIndex, new RaycastHit2D(c, point, normal, hitDistance, hitDistance * InvFractionScale, point));
                return 1f; // every hit, unclipped
            }
        }

        static void CollectRaycast(QueryScratch scratch, Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter, Collider2D exclude = null)
        {
            W.PrepareQuery();
            var hits = scratch.Cast.Hits;
            hits.Clear();
            var world = QueryWorld;
            if (world.ProxyCount == 0) return;
            if (float.IsNaN(distance) || distance < 0f) distance = 0f;
            var dir = direction.normalized;
            float length = Reach(origin, distance, 0f);
            float fractionScale = float.IsInfinity(distance) ? length : distance;
            var originB2 = W.ToB2(origin);
            var negDir = -dir;

            // Colliders the ray starts in.
            var pointBox = new AABB(originB2 - new B2(1e-4f), originB2 + new B2(1e-4f));
            var originCb = new RayOriginCallback
            {
                PointBox = pointBox,
                OriginB2 = originB2,
                Origin = origin,
                NegDir = negDir,
                Filter = filter,
                Exclude = exclude,
                QueriesStartInColliders = Physics2D.s_QueriesStartInColliders,
                CheckNormalAngle = filter.useNormalAngle,
                NormalAngleRejected = filter.useNormalAngle && filter.IsFilteringNormalAngle(negDir),
                SeenFixtures = scratch.SeenFixtures,
                InsideSet = scratch.Inside,
                Hits = hits,
                BestIndex = scratch.Cast.BestIndex
            };
            world.QueryAABB(ref originCb, in pointBox);

            if (dir != Vector2.zero && length > 0f)
            {
                var p2 = W.ToB2(origin + dir * length);
                var segAABB = new AABB(B2.Min(originB2, p2), B2.Max(originB2, p2));
                var axisV = new B2(-dir.y, dir.x);
                var rayCb = new RayHitCallback
                {
                    SegmentAABB = segAABB,
                    P1 = originB2,
                    AxisV = axisV,
                    AbsAxisV = B2.Abs(axisV),
                    Origin = origin,
                    Dir = dir,
                    Length = length,
                    InvFractionScale = fractionScale > 0f ? 1f / fractionScale : 0f,
                    Filter = filter,
                    Exclude = exclude,
                    InsideFirst = originCb.InsideFirst,
                    InsideCount = originCb.InsideCount,
                    InsideSet = scratch.Inside,
                    Hits = hits,
                    BestIndex = scratch.Cast.BestIndex
                };
                world.RayCast(ref rayCb, originB2, p2);
            }
        }

        internal static List<RaycastHit2D> Raycast(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectRaycast(scratch, origin, direction, distance, filter);
                SortHitsStable(scratch.Cast.Hits, scratch.Cast.Ordered);
                return scratch.Cast.Hits;
            }
            finally
            {
                ReleaseScratch(scratch, pooled);
            }
        }

        internal static RaycastHit2D RaycastFirst(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectRaycast(scratch, origin, direction, distance, filter);
                return FirstHit(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static RaycastHit2D[] RaycastToArray(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectRaycast(scratch, origin, direction, distance, filter);
                SortHitsStable(scratch.Cast.Hits, scratch.Cast.Ordered);
                return HitsToArray(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int RaycastNonAlloc(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results, Collider2D exclude = null)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectRaycast(scratch, origin, direction, distance, filter, exclude);
                SortHitsStable(scratch.Cast.Hits, scratch.Cast.Ordered);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int RaycastInto(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results, Collider2D exclude = null)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectRaycast(scratch, origin, direction, distance, filter, exclude);
                SortHitsStable(scratch.Cast.Hits, scratch.Cast.Ordered);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        struct RayIntersectionFirstCallback : ITreeNodeCallback
        {
            public AABB QueryBox;
            public Vector3 Origin;
            public Vector3 Dir;
            public float Length;
            public int LayerMask;
            public bool HitTriggers;
            public Vector2 Normal2D;
            public HashSet<Collider2D> Seen;
            public bool HasBest;
            public float BestDist;
            public RaycastHit2D Best;

            public bool OnLeaf(int proxyId, object userData)
            {
                var proxy = (FixtureProxy)userData;
                if (!CollisionUtils.TestOverlap(in proxy.AABB, in QueryBox)) return true;
                var c = proxy.Fixture.UserData as Collider2D;
                if (c == null || c.m_Destroyed || !Seen.Add(c)) return true;
                if ((LayerMask & (1 << c.m_GameObject.m_Layer)) == 0) return true;
                if (c.m_IsTrigger && !HitTriggers) return true;
                float z = c.m_GameObject.m_Transform.position.z;
                float t;
                if (Mathf.Abs(Dir.z) < 1e-6f)
                {
                    if (Mathf.Abs(Origin.z - z) > 1e-4f) return true;
                    t = 0f;
                }
                else
                {
                    t = (z - Origin.z) / Dir.z;
                }
                if (t < 0f || t > Length || (HasBest && t >= BestDist)) return true;
                var p = Origin + Dir * t;
                var p2 = new B2(p.x, p.y);
                bool hit = false;
                var fixtures = c.m_Fixtures;
                for (int j = 0; j < fixtures.Count; j++)
                    if (fixtures[j].TestPoint(p2)) { hit = true; break; }
                if (!hit) return true;
                HasBest = true;
                BestDist = t;
                var pt = new Vector2(p.x, p.y);
                Best = new RaycastHit2D(c, pt, Normal2D, t, Length > 0f ? t / Length : 0f, pt);
                return true;
            }
        }

        /// <summary>Closest hit of a 3D ray against 2D colliders, without per-call allocations.</summary>
        internal static RaycastHit2D GetRayIntersectionFirst(Ray ray, float distance, int layerMask)
        {
            W.PrepareQuery();
            var world = QueryWorld;
            if (world.BodyCount == 0 || float.IsNaN(distance) || distance < 0f || layerMask == 0) return default;
            var dir = ray.direction.normalized;
            var origin = ray.origin;
            float length = float.IsInfinity(distance) ? 1e5f : distance;
            var end = origin + dir * length;
            var lower = new Vector2(Mathf.Min(origin.x, end.x), Mathf.Min(origin.y, end.y));
            var upper = new Vector2(Mathf.Max(origin.x, end.x), Mathf.Max(origin.y, end.y));
            var box = new AABB(W.ToB2(lower), W.ToB2(upper));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                var cb = new RayIntersectionFirstCallback
                {
                    QueryBox = box,
                    Origin = origin,
                    Dir = dir,
                    Length = length,
                    LayerMask = layerMask,
                    HitTriggers = Physics2D.s_QueriesHitTriggers,
                    Normal2D = -new Vector2(dir.x, dir.y).normalized,
                    Seen = scratch.SeenColliders,
                    BestDist = float.PositiveInfinity
                };
                world.QueryAABB(ref cb, in box);
                return cb.Best;
            }
            finally
            {
                ReleaseScratch(scratch, pooled);
            }
        }

        struct RayIntersectionAllCallback : ITreeNodeCallback
        {
            public AABB QueryBox;
            public Vector3 Origin;
            public Vector3 Dir;
            public float Length;
            public int LayerMask;
            public bool HitTriggers;
            public Vector2 Normal2D;
            public HashSet<Collider2D> Seen;
            public List<RaycastHit2D> Hits;

            public bool OnLeaf(int proxyId, object userData)
            {
                var proxy = (FixtureProxy)userData;
                if (!CollisionUtils.TestOverlap(in proxy.AABB, in QueryBox)) return true;
                var c = proxy.Fixture.UserData as Collider2D;
                if (c == null || c.m_Destroyed || !Seen.Add(c)) return true;
                if ((LayerMask & (1 << c.m_GameObject.m_Layer)) == 0) return true;
                if (c.m_IsTrigger && !HitTriggers) return true;
                float z = c.m_GameObject.m_Transform.position.z;
                float t;
                if (Mathf.Abs(Dir.z) < 1e-6f)
                {
                    if (Mathf.Abs(Origin.z - z) > 1e-4f) return true;
                    t = 0f;
                }
                else
                {
                    t = (z - Origin.z) / Dir.z;
                }
                if (t < 0f || t > Length) return true;
                var p = Origin + Dir * t;
                var p2 = new B2(p.x, p.y);
                bool hit = false;
                var fixtures = c.m_Fixtures;
                for (int j = 0; j < fixtures.Count; j++)
                    if (fixtures[j].TestPoint(p2)) { hit = true; break; }
                if (!hit) return true;
                var pt = new Vector2(p.x, p.y);
                Hits.Add(new RaycastHit2D(c, pt, Normal2D, t, Length > 0f ? t / Length : 0f, pt));
                return true;
            }
        }

        static void PopulateRayIntersection(QueryScratch scratch, Ray ray, float distance, int layerMask)
        {
            W.PrepareQuery();
            var hits = scratch.Cast.Hits;
            hits.Clear();
            var world = QueryWorld;
            if (world.BodyCount == 0 || float.IsNaN(distance) || distance < 0f || layerMask == 0) return;
            var dir = ray.direction.normalized;
            var origin = ray.origin;
            float length = float.IsInfinity(distance) ? 1e5f : distance;
            var end = origin + dir * length;
            var lower = new Vector2(Mathf.Min(origin.x, end.x), Mathf.Min(origin.y, end.y));
            var upper = new Vector2(Mathf.Max(origin.x, end.x), Mathf.Max(origin.y, end.y));
            var box = new AABB(W.ToB2(lower), W.ToB2(upper));
            var cb = new RayIntersectionAllCallback
            {
                QueryBox = box,
                Origin = origin,
                Dir = dir,
                Length = length,
                LayerMask = layerMask,
                HitTriggers = Physics2D.s_QueriesHitTriggers,
                Normal2D = -new Vector2(dir.x, dir.y).normalized,
                Seen = scratch.SeenColliders,
                Hits = hits
            };
            world.QueryAABB(ref cb, in box);
            if (hits.Count > 1)
            {
                hits.Sort(static (a, b) => a.distance.CompareTo(b.distance));
            }
        }

        /// <summary>A 3D ray against the colliders, each in the XY plane at its own depth: the hits
        /// in order along the ray.</summary>
        internal static List<RaycastHit2D> GetRayIntersection(Ray ray, float distance, int layerMask)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateRayIntersection(scratch, ray, distance, layerMask);
                return scratch.Cast.Hits;
            }
            finally
            {
                ReleaseScratch(scratch, pooled);
            }
        }

        internal static RaycastHit2D[] GetRayIntersectionToArray(Ray ray, float distance, int layerMask)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateRayIntersection(scratch, ray, distance, layerMask);
                return HitsToArray(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int GetRayIntersectionNonAlloc(Ray ray, RaycastHit2D[] results, float distance, int layerMask)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateRayIntersection(scratch, ray, distance, layerMask);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int GetRayIntersectionInto(Ray ray, float distance, List<RaycastHit2D> results, int layerMask)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateRayIntersection(scratch, ray, distance, layerMask);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        // ------------------------------------------------------------------ shape casts

        static void PopulateShapeCast(QueryScratch scratch, B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter, bool sort)
        {
            W.PrepareQuery();
            var castScratch = scratch.Cast;
            castScratch.Hits.Clear();
            if (QueryWorld.ProxyCount == 0) return;
            CastShape(shape, pose, direction, distance, filter, castScratch, null, null, null, 0, null);
            if (sort) SortHitsStable(castScratch.Hits, castScratch.Ordered);
        }

        /// <summary>Casts a shape placed at <paramref name="pose"/> along a direction.</summary>
        internal static List<RaycastHit2D> ShapeCast(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, shape, pose, direction, distance, filter, sort: true);
                return scratch.Cast.Hits;
            }
            finally
            {
                ReleaseScratch(scratch, pooled);
            }
        }

        internal static RaycastHit2D ShapeCastFirst(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, shape, pose, direction, distance, filter, sort: false);
                return FirstHit(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static RaycastHit2D[] ShapeCastToArray(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, shape, pose, direction, distance, filter, sort: true);
                return HitsToArray(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int ShapeCastNonAlloc(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, shape, pose, direction, distance, filter, sort: true);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int ShapeCastInto(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, shape, pose, direction, distance, filter, sort: true);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static RaycastHit2D CircleCastFirst(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(origin), 0f), direction, distance, filter, sort: false);
                return FirstHit(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static RaycastHit2D[] CircleCastToArray(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(origin), 0f), direction, distance, filter, sort: true);
                return HitsToArray(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int CircleCastNonAlloc(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(origin), 0f), direction, distance, filter, sort: true);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int CircleCastInto(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(origin), 0f), direction, distance, filter, sort: true);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static RaycastHit2D BoxCastFirst(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(origin), angle * Mathf.Deg2Rad), direction, distance, filter, sort: false);
                return FirstHit(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static RaycastHit2D[] BoxCastToArray(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(origin), angle * Mathf.Deg2Rad), direction, distance, filter, sort: true);
                return HitsToArray(scratch.Cast.Hits);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int BoxCastNonAlloc(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(origin), angle * Mathf.Deg2Rad), direction, distance, filter, sort: true);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int BoxCastInto(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateShapeCast(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(origin), angle * Mathf.Deg2Rad), direction, distance, filter, sort: true);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        static void PopulateCastSingleCollider(QueryScratch scratch, Collider2D collider, B2Transform? pose, Vector2 direction, float distance, ContactFilter2D filter, Rigidbody2D ignoreBody, bool ignoreSameBody)
        {
            using var target = InSpaceOf(collider);
            W.PrepareQuery();
            var castScratch = scratch.Cast;
            castScratch.Clear();
            if (QueryWorld.ProxyCount == 0) return;
            castScratch.Exclude.Add(collider);
            var fixtures = collider.m_Fixtures;
            for (int fIdx = 0; fIdx < fixtures.Count; fIdx++)
            {
                var f = fixtures[fIdx];
                var xf = pose ?? f.Body.GetTransform();
                var ignoreB2Body = ignoreSameBody && W.MeasuredCastContacts ? f.Body : null;
                int childCount = f.Shape.GetChildCount();
                for (int child = 0; child < childCount; child++)
                    CastShape(f.Shape, xf, direction, distance, filter, castScratch, castScratch.Exclude, ignoreBody, castScratch.Skipped, child, ignoreB2Body);
            }
            SortHitsStable(castScratch.Hits, castScratch.Ordered);
        }

        internal static int CastColliderNonAlloc(Collider2D collider, B2Transform? pose, Vector2 direction, float distance, ContactFilter2D filter, Rigidbody2D ignoreBody, bool ignoreSameBody, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateCastSingleCollider(scratch, collider, pose, direction, distance, filter, ignoreBody, ignoreSameBody);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int CastColliderInto(Collider2D collider, B2Transform? pose, Vector2 direction, float distance, ContactFilter2D filter, Rigidbody2D ignoreBody, bool ignoreSameBody, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateCastSingleCollider(scratch, collider, pose, direction, distance, filter, ignoreBody, ignoreSameBody);
                return CopyHits(scratch.Cast.Hits, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        /// <summary>Casts the shapes of colliders (at their bodies, or at <paramref name="pose"/>):
        /// the colliders themselves and those of <paramref name="ignoreBody"/> are not hit.</summary>
        internal static List<RaycastHit2D> CastColliders(IReadOnlyList<Collider2D> colliders, B2Transform? pose, Vector2 direction, float distance, ContactFilter2D filter, Rigidbody2D ignoreBody, CastScratch scratch = null, bool ignoreSameBody = false)
        {
            using var target = InSpaceOf(colliders.Count > 0 ? colliders[0] : null);
            W.PrepareQuery();
            bool pooled = false;
            QueryScratch ownedQueryScratch = null;
            if (scratch == null)
            {
                ownedQueryScratch = AcquireScratch(out pooled);
                scratch = ownedQueryScratch.Cast;
            }
            scratch.Clear();
            try
            {
                if (QueryWorld.ProxyCount == 0) return scratch.Hits;
                for (int i = 0; i < colliders.Count; i++) scratch.Exclude.Add(colliders[i]);
                for (int i = 0; i < colliders.Count; i++)
                {
                    var c = colliders[i];
                    var fixtures = c.m_Fixtures;
                    for (int fi = 0; fi < fixtures.Count; fi++)
                    {
                        var f = fixtures[fi];
                        var xf = pose ?? f.Body.GetTransform();
                        var ignoreB2Body = ignoreSameBody && W.MeasuredCastContacts ? f.Body : null;
                        int childCount = f.Shape.GetChildCount();
                        for (int child = 0; child < childCount; child++)
                            CastShape(f.Shape, xf, direction, distance, filter, scratch, scratch.Exclude, ignoreBody, scratch.Skipped, child, ignoreB2Body);
                    }
                }
                SortHitsStable(scratch.Hits, scratch.Ordered);
                return scratch.Hits;
            }
            finally
            {
                if (ownedQueryScratch != null)
                {
                    ReleaseScratch(ownedQueryScratch, pooled);
                }
                else
                {
                    scratch.ClearWork(clearCandidates: false);
                }
            }
        }

        // The cast reference-face bias stays fixed when contact offset changes;
        // contact-selection controls: tests/projects/query2dparity.
        const float CastReferenceEdgeTolerance = .0005f;

        struct SweptCastCallback : ITreeNodeCallback
        {
            public AABB Swept;
            public B2 StartCenter;
            public B2 HalfExtents;
            public B2 AxisV;
            public B2 AbsAxisV;
            public bool UseSeparatingAxis;
            public ContactFilter2D Filter;
            public HashSet<Collider2D> Exclude;
            public Rigidbody2D IgnoreBody;
            public Unbound.Box2D.Dynamics.Body IgnoreB2Body;
            public HashSet<Collider2D> Skipped;
            public List<(Fixture Fixture, int Child, FixtureProxy Proxy)> Candidates;
            public bool HasMultiChild;

            public bool OnLeaf(int proxyId, object userData)
            {
                var proxy = (FixtureProxy)userData;
                var f = proxy.Fixture;
                var c = f.UserData as Collider2D;
                if (c == null || !Passes(c, Filter)) return true;
                if (Exclude != null && Exclude.Contains(c)) return true;
                if (IgnoreB2Body != null && ReferenceEquals(f.Body, IgnoreB2Body)) return true;
                if (IgnoreBody != null && ReferenceEquals(c.m_AttachedBody, IgnoreBody)) return true;
                if (Skipped != null && Skipped.Count > 0 && Skipped.Contains(c)) return true;

                // Tight proxy AABB pruning (tree node holds fattened AABB).
                if (!CollisionUtils.TestOverlap(in proxy.AABB, in Swept)) return true;
                if (UseSeparatingAxis)
                {
                    var center = proxy.AABB.GetCenter();
                    var h = proxy.AABB.GetExtents() + HalfExtents;
                    var delta = StartCenter - center;
                    float margin = 1e-4f + 1e-6f * (MathF.Abs(delta.X) + MathF.Abs(delta.Y));
                    float sep = MathF.Abs(B2.Dot(AxisV, delta)) - B2.Dot(AbsAxisV, h);
                    if (sep > margin) return true;
                }

                if (f.ProxyCount > 1) HasMultiChild = true;
                Candidates.Add((f, proxy.ChildIndex, proxy));
                return true;
            }
        }

        static void CastShape(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter,
            CastScratch scratch, HashSet<Collider2D> exclude, Rigidbody2D ignoreBody, HashSet<Collider2D> skipped, int childIndex = 0, Unbound.Box2D.Dynamics.Body ignoreB2Body = null)
        {
            if (float.IsNaN(distance) || distance < 0f) distance = 0f;
            var dir = direction.normalized;
            shape.ComputeAABB(out var start, pose, childIndex);
            var origin = W.ToUnity(pose.Position);
            float extent = (W.ToUnity(start.UpperBound) - W.ToUnity(start.LowerBound)).magnitude;
            float length = Reach(origin, distance, extent);
            float fractionScale = float.IsInfinity(distance) ? length : distance;
            var translation = W.ToB2(dir * length);
            var endPose = new B2Transform(pose.Position + translation, pose.Rotation);
            shape.ComputeAABB(out var end, endPose, childIndex);
            var swept = new AABB();
            swept.Combine(start, end);

            var startCenter = start.GetCenter();
            var halfExtents = start.GetExtents();
            float transLenSq = translation.LengthSquared();
            bool useAxis = transLenSq > 0f && translation.X != 0f && translation.Y != 0f;
            B2 axisV = default, absAxisV = default;
            if (useAxis)
            {
                float invLen = 1f / MathF.Sqrt(transLenSq);
                axisV = new B2(-translation.Y * invLen, translation.X * invLen);
                absAxisV = B2.Abs(axisV);
            }

            var candidates = scratch.Candidates;
            candidates.Clear();
            var cb = new SweptCastCallback
            {
                Swept = swept,
                StartCenter = startCenter,
                HalfExtents = halfExtents,
                AxisV = axisV,
                AbsAxisV = absAxisV,
                UseSeparatingAxis = useAxis,
                Filter = filter,
                Exclude = exclude,
                IgnoreBody = ignoreBody,
                IgnoreB2Body = ignoreB2Body,
                Skipped = skipped,
                Candidates = candidates
            };
            QueryWorld.QuerySweptAABB(ref cb, in swept, in startCenter, in halfExtents, in translation);
            if (candidates.Count == 0) return;

            // Keep fixture encounter order and ascending child order for equal-distance hits.
            if (cb.HasMultiChild)
            {
                OrderCandidates(candidates, scratch.FixtureOrder, scratch.OrderedCandidates);
            }

            var proxyB = new DistanceProxy();
            proxyB.Set(shape, childIndex);
            var hits = scratch.Hits;
            var bestIndex = scratch.BestIndex;
            bool canMove = length > 0f && dir != Vector2.zero;
            float invFractionScale = fractionScale > 0f ? 1f / fractionScale : 0f;
            bool measuredCast = W.MeasuredCastContacts;
            bool queriesStartInColliders = Physics2D.s_QueriesStartInColliders;
            float minRadius = measuredCast ? 0f : B2Settings.PolygonRadius;
            float faceTolerance = measuredCast ? B2Settings.CastContactSeparationTolerance : B2Settings.Epsilon;
            var polyB = shape as PolygonShape;

            for (int i = 0; i < candidates.Count; i++)
            {
                var cand = candidates[i];
                var f = cand.Fixture;
                int child = cand.Child;
                var c = (Collider2D)f.UserData;
                if (skipped != null && skipped.Count > 0 && skipped.Contains(c)) continue;

                bool startOverlapsAabb = CollisionUtils.TestOverlap(in cand.Proxy.AABB, in start);
                if (!canMove && !startOverlapsAabb) continue;

                var xfA = f.Body.GetTransform();
                var proxyA = new DistanceProxy();
                proxyA.Set(f.Shape, child);

                // Single t=0 GJK solve: checks StartsInside and seeds LinearCastFromInitial.
                var distInput = new DistanceInput { ProxyA = proxyA, ProxyB = proxyB, TransformA = xfA, TransformB = pose, UseRadii = false };
                var cache = new SimplexCache();
                DistanceAlgorithm.Distance(out var separation, ref cache, in distInput);
                if (startOverlapsAabb && TimeOfImpact.StartsInside(proxyA, proxyB, separation.Distance, B2Settings.LinearCastSlop))
                {
                    if (!queriesStartInColliders)
                    {
                        // In Unity 6000.0.71f1 (tests/projects/nonboxskin2d), skipping an initially
                        // overlapping proxy removes only that proxy, leaving remaining chain children
                        // and other fixtures on the same collider castable.
                        if (!measuredCast && skipped != null)
                        {
                            skipped.Add(c);
                            RemoveHit(hits, bestIndex, c);
                        }
                        continue;
                    }
                    // Unity's hit is the contact's: the normal that separates the shapes
                    // (from the collider to the cast shape) and the point between them.
                    var normal = -dir;
                    var point = W.ToUnity(0.5f * (separation.PointA + separation.PointB));
                    if (StartContact(f.Shape, child, xfA, shape, childIndex, pose, out var startNormal, out var startPoint))
                    {
                        normal = W.ToUnity(startNormal);
                        point = W.ToUnity(startPoint);
                    }
                    if (filter.IsFilteringNormalAngle(normal)) continue;
                    KeepHit(hits, bestIndex, new RaycastHit2D(c, point, normal, 0f, 0f, origin));
                    continue;
                }
                if (!canMove) continue;

                var cast = new ShapeCastInput { ProxyA = proxyA, ProxyB = proxyB, TransformA = xfA, TransformB = pose, TranslationB = translation };
                // Unity's casts stop a linear slop deeper than Box2D's target separation.
                if (!TimeOfImpact.LinearCastFromInitial(out var output, out var hitCore, out var hitCache, in cast, in separation, ref cache, B2Settings.LinearCastSlop)) continue;

                var hitPose = new B2Transform(pose.Position + output.Lambda * translation, pose.Rotation);
                var (b2Point, b2Normal) = DistanceAlgorithm.SurfaceContactFromCore(
                    in proxyA, in xfA, in proxyB, in hitPose, in hitCore, in hitCache,
                    output.Point, output.Normal, minRadius, faceTolerance);
                if (polyB != null && f.Shape is PolygonShape polygonA
                    && (measuredCast || (polygonA.Count == 2 || polygonA.Radius <= B2Settings.PolygonRadius
                        || c is BoxCollider2D box && box.edgeRadius == 0f)
                        && (polyB.Count == 2 || polyB.Radius <= B2Settings.PolygonRadius)))
                {
                    var manifold = new Manifold();
                    bool rounded = measuredCast &&
                        (polygonA.Radius > B2Settings.PolygonRadius || polyB.Radius > B2Settings.PolygonRadius);
                    CollisionUtils.CollidePolygons(ref manifold, polyB, hitPose, polygonA, xfA,
                        CastReferenceEdgeTolerance, false, out float coreSpread, rounded);
                    if (manifold.PointCount > 0)
                    {
                        var world = new WorldManifold();
                        world.Initialize(manifold, hitPose, shape.Radius, xfA, f.Shape.Radius);
                        b2Normal = -world.Normal;
                        float spread = measuredCast
                            ? Math.Abs(world.Separations[0] - world.Separations[1]) : coreSpread;
                        b2Point = world.GetRepresentativePoint(manifold.PointCount, spread,
                            B2Settings.CastContactSeparationTolerance);
                    }
                }
                var hitNormal = W.ToUnity(b2Normal);
                if (filter.IsFilteringNormalAngle(hitNormal)) continue;
                float hitDistance = output.Lambda * length;
                KeepHit(hits, bestIndex, new RaycastHit2D(c, W.ToUnity(b2Point), hitNormal, hitDistance,
                    hitDistance * invFractionScale, origin + dir * hitDistance));
            }
        }

        /// <summary>The contact of two overlapping shapes (Box2D's manifold): its normal from A to
        /// B and its deepest point; false when Box2D finds no contact point.</summary>
        static bool StartContact(B2Shape a, int childA, B2Transform xfA, B2Shape b, int childB, B2Transform xfB, out B2 normal, out B2 point)
        {
            normal = default;
            point = default;
            if (a is ChainShape chainA)
            {
                if (W.MeasuredCastContacts && b is PolygonShape pb0
                    && (chainA.Radius > B2Settings.PolygonRadius || pb0.Radius > B2Settings.PolygonRadius))
                    a = chainA.QuerySegment(childA);
                else
                    a = chainA.QueryChild(childA);
            }
            if (b is ChainShape chainB)
            {
                if (W.MeasuredCastContacts && a is PolygonShape pa0
                    && (chainB.Radius > B2Settings.PolygonRadius || pa0.Radius > B2Settings.PolygonRadius))
                    b = chainB.QuerySegment(childB, true);
                else
                    b = chainB.QueryChild(childB, true);
            }
            var manifold = new Manifold();
            bool flip = false;
            switch (a, b)
            {
                // Query shape first also fixes the otherwise ambiguous normal when
                // the two centers coincide, without changing noncoincident contacts.
                case (CircleShape ca, CircleShape cb): CollisionUtils.CollideCircles(ref manifold, cb, xfB, ca, xfA); flip = true; break;
                case (PolygonShape pa, CircleShape cb): CollisionUtils.CollidePolygonAndCircle(ref manifold, pa, xfA, cb, xfB); break;
                // A segment query against a circle fixture has its own coincident-core
                // face convention. Fixture segments retain the common manifold rule.
                case (CircleShape ca, PolygonShape pb): CollisionUtils.CollidePolygonAndCircle(ref manifold, pb, xfB, ca, xfA, querySegmentCoincidence: true); flip = true; break;
                case (PolygonShape pa, CapsuleShape cb) when pa is not CapsuleShape:
                    CollisionUtils.CollidePolygons(ref manifold, pa, xfA, cb, xfB); break;
                case (PolygonShape pa, PolygonShape pb):
                {
                    bool rounded = W.MeasuredCastContacts &&
                        (pa.Radius > B2Settings.PolygonRadius || pb.Radius > B2Settings.PolygonRadius);
                    CollisionUtils.CollidePolygons(ref manifold, pb, xfB, pa, xfA,
                        0.1f * B2Settings.LinearSlop, false, out _, rounded);
                    flip = true;
                    break;
                }
                case (EdgeShape ea, CircleShape cb): CollisionUtils.CollideEdgeAndCircle(ref manifold, ea, xfA, cb, xfB); break;
                case (EdgeShape ea, PolygonShape pb): CollisionUtils.CollideEdgeAndPolygon(ref manifold, ea, xfA, pb, xfB); break;
                case (CircleShape ca, EdgeShape eb): CollisionUtils.CollideEdgeAndCircle(ref manifold, eb, xfB, ca, xfA); flip = true; break;
                case (PolygonShape pa, EdgeShape eb): CollisionUtils.CollideEdgeAndPolygon(ref manifold, eb, xfB, pa, xfA); flip = true; break;
                default: return false;
            }
            if (manifold.PointCount == 0) return false;
            var world = new WorldManifold();
            if (flip) world.Initialize(manifold, xfB, b.Radius, xfA, a.Radius);
            else world.Initialize(manifold, xfA, a.Radius, xfB, b.Radius);
            normal = flip ? -world.Normal : world.Normal;
            point = world.GetRepresentativePoint(manifold.PointCount,
                Math.Abs(world.Separations[0] - world.Separations[1]), B2Settings.CastContactSeparationTolerance);
            return true;
        }

        static B2 Mul(B2Transform xf, B2 v) => Unbound.Box2D.Common.MathUtils.Mul(xf, v);

        // ------------------------------------------------------------------ overlaps

        static List<Collider2D> ByDepth(List<Collider2D> colliders, List<(float Z, int Index, Collider2D C)> scratchKeyed)
        {
            int count = colliders.Count;
            if (count <= 1) return colliders;

            float prevZ = colliders[0].m_GameObject.m_Transform.position.z;
            bool sorted = true;
            bool hasNaN = float.IsNaN(prevZ);
            for (int i = 1; i < count; i++)
            {
                float z = colliders[i].m_GameObject.m_Transform.position.z;
                if (float.IsNaN(z)) { hasNaN = true; sorted = false; break; }
                if (!(z >= prevZ)) { sorted = false; break; }
                prevZ = z;
            }
            if (sorted && !hasNaN) return colliders;

            if (count <= 16 && !hasNaN)
            {
                Span<float> zs = stackalloc float[16];
                for (int i = 0; i < count; i++)
                {
                    float z = colliders[i].m_GameObject.m_Transform.position.z;
                    if (float.IsNaN(z)) { hasNaN = true; break; }
                    zs[i] = z;
                }
                if (!hasNaN)
                {
                    for (int i = 1; i < count; i++)
                    {
                        float z = zs[i];
                        var c = colliders[i];
                        int j = i - 1;
                        if (zs[j] <= z) continue;
                        while (j >= 0 && zs[j] > z)
                        {
                            zs[j + 1] = zs[j];
                            colliders[j + 1] = colliders[j];
                            j--;
                        }
                        zs[j + 1] = z;
                        colliders[j + 1] = c;
                    }
                    return colliders;
                }
            }

            scratchKeyed.Clear();
            for (int i = 0; i < count; i++) scratchKeyed.Add((colliders[i].m_GameObject.m_Transform.position.z, i, colliders[i]));
            scratchKeyed.Sort(static (a, b) => a.Z != b.Z ? a.Z.CompareTo(b.Z) : a.Index.CompareTo(b.Index));
            for (int i = 0; i < count; i++) colliders[i] = scratchKeyed[i].C;
            scratchKeyed.Clear();
            return colliders;
        }

        static bool HasSeenCollider(List<Collider2D> result, HashSet<Collider2D> seen, Collider2D c)
        {
            if (seen.Count > 0) return seen.Contains(c);
            for (int i = 0; i < result.Count; i++)
                if (ReferenceEquals(result[i], c)) return true;
            return false;
        }

        static void AddSeenCollider(List<Collider2D> result, HashSet<Collider2D> seen, Collider2D c)
        {
            int count = result.Count;
            result.Add(c);
            if (seen.Count > 0)
            {
                seen.Add(c);
            }
            else if (count >= 8)
            {
                for (int i = 0; i <= count; i++) seen.Add(result[i]);
            }
        }

        struct OverlapPointCallback : ITreeNodeCallback
        {
            public AABB PointBox;
            public B2 Point;
            public ContactFilter2D Filter;
            public HashSet<Collider2D> Seen;
            public List<Collider2D> Result;

            public bool OnLeaf(int proxyId, object userData)
            {
                var proxy = (FixtureProxy)userData;
                if (!CollisionUtils.TestOverlap(in proxy.AABB, in PointBox)) return true;
                var f = proxy.Fixture;
                var c = f.UserData as Collider2D;
                if (c == null || HasSeenCollider(Result, Seen, c) || !Passes(c, Filter) || !f.TestPoint(Point)) return true;
                AddSeenCollider(Result, Seen, c);
                return true;
            }
        }

        static void CollectOverlapPoint(QueryScratch scratch, Vector2 point, ContactFilter2D filter)
        {
            W.PrepareQuery();
            var result = scratch.Colliders;
            result.Clear();
            var world = QueryWorld;
            if (world.ProxyCount == 0) return;
            var p = W.ToB2(point);
            var box = new AABB(p - new B2(1e-4f), p + new B2(1e-4f));
            var cb = new OverlapPointCallback
            {
                PointBox = box,
                Point = p,
                Filter = filter,
                Seen = scratch.SeenColliders,
                Result = result
            };
            world.QueryAABB(ref cb, in box);
        }

        internal static List<Collider2D> OverlapPoint(Vector2 point, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                return ByDepth(scratch.Colliders, scratch.DepthKeyed);
            }
            finally
            {
                ReleaseScratch(scratch, pooled);
            }
        }

        internal static Collider2D OverlapPointFirst(Vector2 point, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                return FirstByDepth(scratch.Colliders);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static Collider2D[] OverlapPointToArray(Vector2 point, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                ByDepth(scratch.Colliders, scratch.DepthKeyed);
                return CollidersToArray(scratch.Colliders);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapPointNonAlloc(Vector2 point, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                ByDepth(scratch.Colliders, scratch.DepthKeyed);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapPointInto(Vector2 point, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                ByDepth(scratch.Colliders, scratch.DepthKeyed);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        static void PopulateOverlapShape(QueryScratch scratch, B2Shape shape, B2Transform pose, ContactFilter2D filter, bool sort)
        {
            W.PrepareQuery();
            var result = scratch.Colliders;
            result.Clear();
            if (QueryWorld.ProxyCount == 0) return;
            Overlap(shape, pose, filter, scratch, result, null, null);
            if (sort) ByDepth(result, scratch.DepthKeyed);
        }

        internal static List<Collider2D> OverlapShape(B2Shape shape, B2Transform pose, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, shape, pose, filter, sort: true);
                return scratch.Colliders;
            }
            finally
            {
                ReleaseScratch(scratch, pooled);
            }
        }

        internal static Collider2D OverlapShapeFirst(B2Shape shape, B2Transform pose, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, shape, pose, filter, sort: false);
                return FirstByDepth(scratch.Colliders);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static Collider2D[] OverlapShapeToArray(B2Shape shape, B2Transform pose, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, shape, pose, filter, sort: true);
                return CollidersToArray(scratch.Colliders);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapShapeNonAlloc(B2Shape shape, B2Transform pose, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, shape, pose, filter, sort: true);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapShapeInto(B2Shape shape, B2Transform pose, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, shape, pose, filter, sort: true);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static Collider2D OverlapCircleFirst(Vector2 point, float radius, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(point), 0f), filter, sort: false);
                return FirstByDepth(scratch.Colliders);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static Collider2D[] OverlapCircleToArray(Vector2 point, float radius, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(point), 0f), filter, sort: true);
                return CollidersToArray(scratch.Colliders);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapCircleNonAlloc(Vector2 point, float radius, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(point), 0f), filter, sort: true);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapCircleInto(Vector2 point, float radius, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(point), 0f), filter, sort: true);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static Collider2D OverlapBoxFirst(Vector2 point, Vector2 size, float angle, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(point), angle * Mathf.Deg2Rad), filter, sort: false);
                return FirstByDepth(scratch.Colliders);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static Collider2D[] OverlapBoxToArray(Vector2 point, Vector2 size, float angle, ContactFilter2D filter)
        {
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(point), angle * Mathf.Deg2Rad), filter, sort: true);
                return CollidersToArray(scratch.Colliders);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapBoxNonAlloc(Vector2 point, Vector2 size, float angle, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(point), angle * Mathf.Deg2Rad), filter, sort: true);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapBoxInto(Vector2 point, Vector2 size, float angle, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapShape(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(point), angle * Mathf.Deg2Rad), filter, sort: true);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        static void PopulateOverlapSingleCollider(QueryScratch scratch, Collider2D collider, B2Transform? pose, ContactFilter2D filter)
        {
            using var target = InSpaceOf(collider);
            W.PrepareQuery();
            var result = scratch.Colliders;
            result.Clear();
            if (QueryWorld.ProxyCount == 0) return;
            var exclude = scratch.ExcludeColliders;
            exclude.Add(collider);
            var fixtures = collider.m_Fixtures;
            for (int fIdx = 0; fIdx < fixtures.Count; fIdx++)
            {
                var f = fixtures[fIdx];
                var xf = pose ?? f.Body.GetTransform();
                int childCount = f.Shape.GetChildCount();
                for (int child = 0; child < childCount; child++)
                    Overlap(f.Shape, xf, filter, scratch, result, exclude, collider.m_AttachedBody, child);
            }
            ByDepth(result, scratch.DepthKeyed);
        }

        internal static int OverlapColliderNonAlloc(Collider2D collider, B2Transform? pose, ContactFilter2D filter, Collider2D[] results)
        {
            if (collider == null) throw new ArgumentNullException(nameof(collider));
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapSingleCollider(scratch, collider, pose, filter);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static int OverlapColliderInto(Collider2D collider, B2Transform? pose, ContactFilter2D filter, List<Collider2D> results)
        {
            if (collider == null) throw new ArgumentNullException(nameof(collider));
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = AcquireScratch(out bool pooled);
            try
            {
                PopulateOverlapSingleCollider(scratch, collider, pose, filter);
                return CopyColliders(scratch.Colliders, results);
            }
            finally
            {
                ReleaseScratch(scratch, pooled, clearResults: true);
            }
        }

        internal static List<Collider2D> OverlapColliders(IEnumerable<Collider2D> colliders, B2Transform? pose, ContactFilter2D filter, Rigidbody2D ignoreBody)
        {
            Collider2D first = null;
            foreach (var c in colliders) { first = c; break; }
            using var target = InSpaceOf(first);
            W.PrepareQuery();
            var scratch = AcquireScratch(out bool pooled);
            var result = scratch.Colliders;
            result.Clear();
            try
            {
                if (QueryWorld.ProxyCount == 0) return result;
                var exclude = scratch.ExcludeColliders;
                foreach (var c in colliders) exclude.Add(c);
                foreach (var c in colliders)
                {
                    var fixtures = c.m_Fixtures;
                    for (int fi = 0; fi < fixtures.Count; fi++)
                    {
                        var f = fixtures[fi];
                        var xf = pose ?? f.Body.GetTransform();
                        int childCount = f.Shape.GetChildCount();
                        for (int child = 0; child < childCount; child++)
                            Overlap(f.Shape, xf, filter, scratch, result, exclude, c.m_AttachedBody ?? ignoreBody, child);
                    }
                }
                return ByDepth(result, scratch.DepthKeyed);
            }
            finally
            {
                ReleaseScratch(scratch, pooled);
            }
        }

        struct OverlapShapeCallback : ITreeNodeCallback
        {
            public AABB QueryBox;
            public ContactFilter2D Filter;
            public HashSet<Collider2D> Exclude;
            public Rigidbody2D IgnoreBody;
            public HashSet<Collider2D> Seen;
            public List<Collider2D> Result;
            public List<(Fixture Fixture, int Child, FixtureProxy Proxy)> Candidates;
            public bool HasMultiChild;

            public bool OnLeaf(int proxyId, object userData)
            {
                var proxy = (FixtureProxy)userData;
                if (!CollisionUtils.TestOverlap(in proxy.AABB, in QueryBox)) return true;
                var f = proxy.Fixture;
                var c = f.UserData as Collider2D;
                if (c == null || HasSeenCollider(Result, Seen, c) || !Passes(c, Filter)) return true;
                if (Exclude != null && Exclude.Contains(c)) return true;
                if (IgnoreBody != null && ReferenceEquals(c.m_AttachedBody, IgnoreBody)) return true;
                if (f.ProxyCount > 1) HasMultiChild = true;
                Candidates.Add((f, proxy.ChildIndex, proxy));
                return true;
            }
        }

        static void Overlap(B2Shape shape, B2Transform pose, ContactFilter2D filter, QueryScratch scratch, List<Collider2D> result,
            HashSet<Collider2D> exclude, Rigidbody2D ignoreBody, int childIndex = 0)
        {
            shape.ComputeAABB(out var aabb, pose, childIndex);
            var candidates = scratch.Cast.Candidates;
            candidates.Clear();
            var cb = new OverlapShapeCallback
            {
                QueryBox = aabb,
                Filter = filter,
                Exclude = exclude,
                IgnoreBody = ignoreBody,
                Seen = scratch.SeenColliders,
                Result = result,
                Candidates = candidates
            };
            QueryWorld.QueryAABB(ref cb, in aabb);
            if (candidates.Count == 0) return;

            if (cb.HasMultiChild)
            {
                OrderCandidates(candidates, scratch.Cast.FixtureOrder, scratch.Cast.OrderedCandidates);
            }

            var seen = scratch.SeenColliders;
            for (int i = 0; i < candidates.Count; i++)
            {
                var cand = candidates[i];
                var f = cand.Fixture;
                var c = (Collider2D)f.UserData;
                if (HasSeenCollider(result, seen, c)) continue;
                var xf = f.Body.GetTransform();
                if (!CollisionUtils.TestOverlap(f.Shape, cand.Child, shape, childIndex, xf, pose, null)) continue;
                AddSeenCollider(result, seen, c);
            }
        }

        // ------------------------------------------------------------------ distance

        /// <summary>The distance between two colliders (at their bodies, or at the given poses).</summary>
        internal static ColliderDistance2D Distance(Collider2D a, B2Transform? poseA, Collider2D b, B2Transform? poseB, bool overrideB)
        {
            W.PrepareQuery();
            var best = new ColliderDistance2D { isValid = false };
            if (a == null || b == null || ReferenceEquals(a, b)) return best;
            foreach (var fa in a.m_Fixtures)
            {
                var xfA = poseA ?? fa.Body.GetTransform();
                foreach (var fb in b.m_Fixtures)
                {
                    var xfB = overrideB && poseB.HasValue ? poseB.Value : fb.Body.GetTransform();
                    for (int ia = 0; ia < fa.Shape.GetChildCount(); ia++)
                        for (int ib = 0; ib < fb.Shape.GetChildCount(); ib++)
                        {
                            var d = ShapeDistance(fa.Shape, ia, xfA, fb.Shape, ib, xfB);
                            if (!best.isValid || d.distance < best.distance) best = d;
                        }
                }
            }
            return best;
        }

        static ColliderDistance2D ShapeDistance(B2Shape shapeA, int indexA, B2Transform xfA, B2Shape shapeB, int indexB, B2Transform xfB)
        {
            var input = new DistanceInput { TransformA = xfA, TransformB = xfB, UseRadii = false };
            input.ProxyA.Set(shapeA, indexA);
            input.ProxyB.Set(shapeB, indexB);
            var cache = new SimplexCache();
            DistanceAlgorithm.Distance(out var output, ref cache, input);
            // Keep the core normal before moving the witnesses onto the radii.
            // Dividing the rounded witness delta by a tiny surface gap loses it
            // at touching boundaries, and a positive gap must not become overlap.
            var coreNormal = output.Distance > 0f ? (output.PointB - output.PointA) / output.Distance : B2.Zero;
            var pointA = W.ToUnity(output.PointA);
            var pointB = W.ToUnity(output.PointB);
            float distance = output.Distance - (input.ProxyA.Radius + input.ProxyB.Radius);
            if (distance > 0f)
                return new ColliderDistance2D(pointA + input.ProxyA.Radius * W.ToUnity(coreNormal),
                    pointB - input.ProxyB.Radius * W.ToUnity(coreNormal), -W.ToUnity(coreNormal), distance);

            // Overlapping: use the mean contact witnesses, rather than the deepest
            // solver point. The distance normal follows pointA - pointB, so its
            // orientation reverses at overlap while the witnesses stay on A and B.
            if (TryManifold(shapeA, indexA, xfA, shapeB, indexB, xfB, out var normalAB, out var separation, out var point))
            {
                var cA = point - 0.5f * separation * normalAB;
                var cB = point + 0.5f * separation * normalAB;
                return new ColliderDistance2D(cA, cB, normalAB, separation);
            }
            // Preserve the GJK fallback for shape pairs with no contact manifold.
            if (output.Distance < B2Settings.Epsilon) pointA = pointB = 0.5f * (pointA + pointB);
            else
            {
                var unitNormal = W.ToUnity(coreNormal);
                pointA += input.ProxyA.Radius * unitNormal;
                pointB -= input.ProxyB.Radius * unitNormal;
                if (W.MeasuredCastContacts)
                    return new ColliderDistance2D(pointA, pointB, -unitNormal, distance);
            }
            var away = pointA - W.ToUnity(xfB.Position);
            return new ColliderDistance2D(pointA, pointB, away.sqrMagnitude > 0f ? away.normalized : Vector2.up, 0f);
        }

        /// <summary>The distance query's mean contact point and separation, with the
        /// normal from A to B. This does not select a solver contact.</summary>
        static bool TryManifold(B2Shape shapeA, int indexA, B2Transform xfA, B2Shape shapeB, int indexB, B2Transform xfB,
            out Vector2 normalAB, out float separation, out Vector2 point)
        {
            normalAB = default;
            separation = 0f;
            point = default;
            B2Shape first = shapeA, second = shapeB;
            B2Transform xfFirst = xfA, xfSecond = xfB;
            int indexFirst = indexA;
            bool swapped = false;
            // Box2D's functions take the shape kinds in a fixed order.
            if (Rank(shapeA) < Rank(shapeB))
            {
                first = shapeB; second = shapeA; xfFirst = xfB; xfSecond = xfA; indexFirst = indexB;
                swapped = true;
            }
            var manifold = new Manifold();
            switch (first)
            {
                case CircleShape ca when second is CircleShape cb:
                    CollisionUtils.CollideCircles(ref manifold, ca, xfFirst, cb, xfSecond);
                    break;
                case PolygonShape pa when second is CircleShape cb:
                    CollisionUtils.CollidePolygonAndCircle(ref manifold, pa, xfFirst, cb, xfSecond);
                    break;
                case PolygonShape pa when second is PolygonShape pb:
                {
                    bool rounded = W.MeasuredCastContacts &&
                        (pa.Radius > B2Settings.PolygonRadius || pb.Radius > B2Settings.PolygonRadius);
                    CollisionUtils.CollidePolygons(ref manifold, pa, xfFirst, pb, xfSecond,
                        0.1f * B2Settings.LinearSlop, false, out _, rounded);
                    break;
                }
                case EdgeShape ea when second is CircleShape cb:
                    CollisionUtils.CollideEdgeAndCircle(ref manifold, ea, xfFirst, cb, xfSecond);
                    break;
                case EdgeShape ea when second is PolygonShape pb:
                    CollisionUtils.CollideEdgeAndPolygon(ref manifold, ea, xfFirst, pb, xfSecond);
                    break;
                case ChainShape chain when second is CircleShape cb:
                {
                    var edge = chain.QueryChild(indexFirst);
                    CollisionUtils.CollideEdgeAndCircle(ref manifold, edge, xfFirst, cb, xfSecond);
                    break;
                }
                case ChainShape chain when second is PolygonShape pb:
                {
                    if (W.MeasuredCastContacts && (chain.Radius > B2Settings.PolygonRadius || pb.Radius > B2Settings.PolygonRadius))
                    {
                        var segment = chain.QuerySegment(indexFirst);
                        CollisionUtils.CollidePolygons(ref manifold, segment, xfFirst, pb, xfSecond,
                            0.1f * B2Settings.LinearSlop, false, out _, rounded: true);
                    }
                    else
                    {
                        var edge = chain.QueryChild(indexFirst);
                        CollisionUtils.CollideEdgeAndPolygon(ref manifold, edge, xfFirst, pb, xfSecond);
                    }
                    break;
                }
                default:
                    return false;
            }
            if (manifold.PointCount == 0) return false;
            var world = new WorldManifold();
            world.Initialize(manifold, xfFirst, first.Radius, xfSecond, second.Radius);
            var n = W.ToUnity(world.Normal);
            separation = world.Separations[0];
            point = W.ToUnity(world.Points[0]);
            if (manifold.PointCount == 2)
            {
                separation = 0.5f * (separation + world.Separations[1]);
                point = 0.5f * (point + W.ToUnity(world.Points[1]));
            }
            normalAB = swapped ? -n : n;
            return true;
        }

        /// <summary>Box2D's collide functions take edges and chains first, then polygons, then circles.</summary>
        static int Rank(B2Shape s) => s switch
        {
            ChainShape _ => 3,
            EdgeShape _ => 3,
            PolygonShape _ => 2,
            _ => 1,
        };

        internal static Vector2 ClosestPoint(Vector2 position, Collider2D collider)
        {
            W.PrepareQuery();
            var p = W.ToB2(position);
            float best = float.PositiveInfinity;
            var result = position;
            var ptBuf = s_SinglePoint ??= new B2[1];
            ptBuf[0] = p;
            var proxyB = new DistanceProxy();
            proxyB.Set(ptBuf, 1, 0f);
            var fixtures = collider.m_Fixtures;
            for (int i = 0; i < fixtures.Count; i++)
            {
                var f = fixtures[i];
                if (f.TestPoint(p)) return position;
                var xf = f.Body.GetTransform();
                for (int child = 0; child < f.Shape.GetChildCount(); child++)
                {
                    var input = new DistanceInput { ProxyB = proxyB, TransformA = xf, TransformB = new B2Transform(B2.Zero, 0f), UseRadii = true };
                    input.ProxyA.Set(f.Shape, child);
                    var cache = new SimplexCache();
                    DistanceAlgorithm.Distance(out var output, ref cache, input);
                    if (output.Distance < best)
                    {
                        best = output.Distance;
                        result = W.ToUnity(output.PointA);
                    }
                }
            }
            return result;
        }

        internal static Vector2 ClosestPoint(Vector2 position, IEnumerable<Collider2D> colliders)
        {
            W.PrepareQuery();
            var p = W.ToB2(position);
            float best = float.PositiveInfinity;
            var result = position;
            var ptBuf = s_SinglePoint ??= new B2[1];
            ptBuf[0] = p;
            var proxyB = new DistanceProxy();
            proxyB.Set(ptBuf, 1, 0f);
            foreach (var c in colliders)
            {
                foreach (var f in c.m_Fixtures)
                {
                    if (f.TestPoint(p)) return position;
                    var xf = f.Body.GetTransform();
                    for (int child = 0; child < f.Shape.GetChildCount(); child++)
                    {
                        var input = new DistanceInput { ProxyB = proxyB, TransformA = xf, TransformB = new B2Transform(B2.Zero, 0f), UseRadii = true };
                        input.ProxyA.Set(f.Shape, child);
                        var cache = new SimplexCache();
                        DistanceAlgorithm.Distance(out var output, ref cache, input);
                        if (output.Distance < best)
                        {
                            best = output.Distance;
                            result = W.ToUnity(output.PointA);
                        }
                    }
                }
            }
            return result;
        }

        // ------------------------------------------------------------------ results

        internal static int CopyHits(List<RaycastHit2D> hits, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            int count = Math.Min(hits.Count, results.Length);
            for (int i = 0; i < count; i++) results[i] = hits[i];
            return count;
        }

        internal static int CopyHits(List<RaycastHit2D> hits, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            results.Clear();
            results.AddRange(hits);
            return results.Count;
        }

        internal static int CopyColliders(List<Collider2D> found, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            int count = Math.Min(found.Count, results.Length);
            for (int i = 0; i < count; i++) results[i] = found[i];
            return count;
        }

        internal static int CopyColliders(List<Collider2D> found, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            results.Clear();
            results.AddRange(found);
            return results.Count;
        }

        /// <summary>Colliders by identity (a destroyed collider equals null under Unity's equality).</summary>
        internal sealed class ReferenceComparer : IEqualityComparer<Collider2D>
        {
            internal static readonly ReferenceComparer Instance = new ReferenceComparer();

            public bool Equals(Collider2D x, Collider2D y) => ReferenceEquals(x, y);

            public int GetHashCode(Collider2D obj) => System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(obj);
        }
    }
}
