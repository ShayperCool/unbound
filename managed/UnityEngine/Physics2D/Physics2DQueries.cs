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

        internal sealed class CastScratch
        {
            internal readonly Dictionary<Collider2D, RaycastHit2D> Best = new Dictionary<Collider2D, RaycastHit2D>(ReferenceComparer.Instance);
            internal readonly HashSet<Collider2D> Exclude = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly HashSet<Collider2D> Skipped = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly AabbQuery Query = new AabbQuery(true);
            internal readonly List<RaycastHit2D> Hits = new List<RaycastHit2D>();
            internal readonly List<(float Distance, int Index, RaycastHit2D Hit)> Ordered = new List<(float, int, RaycastHit2D)>();

            internal void Clear()
            {
                Best.Clear(); Exclude.Clear(); Skipped.Clear(); Query.Clear(); Hits.Clear(); Ordered.Clear();
            }
        }

        sealed class RayQuery : IRayCastCallback
        {
            internal readonly List<(Fixture Fixture, float Fraction, B2 Normal)> Hits = new List<(Fixture, float, B2)>();

            public float RayCastCallback(Fixture fixture, in B2 point, in B2 normal, float fraction)
            {
                Hits.Add((fixture, fraction, normal));
                return 1f; // every hit, unclipped
            }
        }

        static readonly Comparison<(float Distance, int Index, RaycastHit2D Hit)> s_CompareOrderedHit =
            static (a, b) => a.Distance != b.Distance ? a.Distance.CompareTo(b.Distance) : a.Index.CompareTo(b.Index);
        static readonly Comparison<(float Z, int Index, Collider2D C)> s_CompareOrderedCollider =
            static (a, b) => a.Z != b.Z ? a.Z.CompareTo(b.Z) : a.Index.CompareTo(b.Index);
        static readonly Comparison<RaycastHit2D> s_CompareHitDistance =
            static (a, b) => a.distance.CompareTo(b.distance);

        sealed class QueryScratch
        {
            internal readonly AabbQuery Aabb = new AabbQuery();
            internal readonly AabbQuery AabbWithChildren = new AabbQuery(true);
            internal readonly RayQuery Ray = new RayQuery();
            internal readonly Dictionary<Collider2D, RaycastHit2D> Best = new Dictionary<Collider2D, RaycastHit2D>(ReferenceComparer.Instance);
            internal readonly HashSet<Collider2D> Seen = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly HashSet<Collider2D> Exclude = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly HashSet<Collider2D> Skipped = new HashSet<Collider2D>(ReferenceComparer.Instance);
            internal readonly List<RaycastHit2D> Hits = new List<RaycastHit2D>();
            internal readonly List<(float Distance, int Index, RaycastHit2D Hit)> OrderedHits = new List<(float, int, RaycastHit2D)>();
            internal readonly List<Collider2D> Colliders = new List<Collider2D>();
            internal readonly List<(float Z, int Index, Collider2D C)> OrderedColliders = new List<(float, int, Collider2D)>();
            internal readonly CircleShape Circle = new CircleShape();
            internal readonly PolygonShape Box = new PolygonShape();

            internal void Clear()
            {
                Aabb.Clear();
                AabbWithChildren.Clear();
                Ray.Hits.Clear();
                Best.Clear();
                Seen.Clear();
                Exclude.Clear();
                Skipped.Clear();
                Hits.Clear();
                OrderedHits.Clear();
                Colliders.Clear();
                OrderedColliders.Clear();
            }
        }

        [ThreadStatic] static Stack<QueryScratch> s_ScratchPool;
        [ThreadStatic] static B2[] s_SinglePoint;

        static QueryScratch RentScratch()
        {
            var pool = s_ScratchPool;
            if (pool != null && pool.Count > 0) return pool.Pop();
            return new QueryScratch();
        }

        static void ReturnScratch(QueryScratch scratch)
        {
            scratch.Clear();
            var pool = s_ScratchPool ??= new Stack<QueryScratch>(4);
            if (pool.Count < 8) pool.Push(scratch);
        }

        internal static void ClearCaches()
        {
            s_ScratchPool = null;
            s_SinglePoint = null;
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

        static List<Fixture> FixturesIn(AabbQuery query, AABB aabb)
        {
            query.Clear();
            QueryWorld.QueryAABB(query, aabb);
            return query.Found;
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

        static void Keep(Dictionary<Collider2D, RaycastHit2D> best, RaycastHit2D hit)
        {
            if (!best.TryGetValue(hit.collider, out var current) || hit.distance < current.distance) best[hit.collider] = hit;
        }

        static void SortBestInto(Dictionary<Collider2D, RaycastHit2D> best, List<(float Distance, int Index, RaycastHit2D Hit)> ordered, List<RaycastHit2D> into)
        {
            into.Clear();
            int count = best.Count;
            if (count == 0) return;
            if (count == 1)
            {
                foreach (var hit in best.Values) into.Add(hit);
                return;
            }
            ordered.Clear();
            int index = 0;
            foreach (var hit in best.Values) ordered.Add((hit.distance, index++, hit));
            ordered.Sort(s_CompareOrderedHit);
            for (int i = 0; i < ordered.Count; i++) into.Add(ordered[i].Hit);
        }

        static RaycastHit2D BestFirst(Dictionary<Collider2D, RaycastHit2D> best)
        {
            RaycastHit2D closest = default;
            bool has = false;
            foreach (var hit in best.Values)
            {
                if (!has || hit.distance < closest.distance)
                {
                    closest = hit;
                    has = true;
                }
            }
            return closest;
        }

        static RaycastHit2D[] HitsToArray(List<RaycastHit2D> hits) => hits.Count > 0 ? hits.ToArray() : Array.Empty<RaycastHit2D>();

        static Collider2D[] CollidersToArray(List<Collider2D> colliders) => colliders.Count > 0 ? colliders.ToArray() : Array.Empty<Collider2D>();

        // ------------------------------------------------------------------ rays

        static void CollectRaycastBest(QueryScratch scratch, Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter, Collider2D exclude = null)
        {
            W.PrepareQuery();
            var best = scratch.Best;
            if (float.IsNaN(distance) || distance < 0f) distance = 0f;
            var dir = direction.normalized;
            float length = Reach(origin, distance, 0f);
            float fractionScale = float.IsInfinity(distance) ? length : distance;

            // Colliders the ray starts in.
            var inside = scratch.Seen;
            var pointBox = new AABB(W.ToB2(origin) - new B2(1e-4f), W.ToB2(origin) + new B2(1e-4f));
            var found = FixturesIn(scratch.Aabb, pointBox);
            for (int i = 0; i < found.Count; i++)
            {
                var f = found[i];
                var c = f.UserData as Collider2D;
                if (c == null) continue;
                bool containsOrigin = f.Shape is ChainShape chain
                    ? chain.ContainsRayOrigin(f.Body.GetTransform(), W.ToB2(origin)) : f.TestPoint(W.ToB2(origin));
                if (!containsOrigin) continue;
                inside.Add(c);
                if (ReferenceEquals(c, exclude) || !Physics2D.s_QueriesStartInColliders || !Passes(c, filter)) continue;
                var normal = -dir;
                if (filter.IsFilteringNormalAngle(normal)) continue;
                Keep(best, new RaycastHit2D(c, origin, normal, 0f, 0f, origin));
            }

            if (dir != Vector2.zero && length > 0f)
            {
                var query = scratch.Ray;
                query.Hits.Clear();
                QueryWorld.RayCast(query, W.ToB2(origin), W.ToB2(origin + dir * length));
                var rayHits = query.Hits;
                for (int i = 0; i < rayHits.Count; i++)
                {
                    var (fixture, fraction, b2Normal) = rayHits[i];
                    var c = fixture.UserData as Collider2D;
                    if (c == null || ReferenceEquals(c, exclude) || inside.Contains(c) || !Passes(c, filter)) continue;
                    var normal = W.ToUnity(b2Normal);
                    if (filter.IsFilteringNormalAngle(normal)) continue;
                    float hitDistance = fraction * length;
                    var point = origin + dir * hitDistance;
                    Keep(best, new RaycastHit2D(c, point, normal, hitDistance, fractionScale > 0f ? hitDistance / fractionScale : 0f, point));
                }
            }
        }

        internal static RaycastHit2D RaycastFirst(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                CollectRaycastBest(scratch, origin, direction, distance, filter);
                return BestFirst(scratch.Best);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static RaycastHit2D[] RaycastToArray(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                CollectRaycastBest(scratch, origin, direction, distance, filter);
                SortBestInto(scratch.Best, scratch.OrderedHits, scratch.Hits);
                return HitsToArray(scratch.Hits);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int RaycastNonAlloc(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results, Collider2D exclude = null)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                CollectRaycastBest(scratch, origin, direction, distance, filter, exclude);
                SortBestInto(scratch.Best, scratch.OrderedHits, scratch.Hits);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int RaycastInto(Vector2 origin, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results, Collider2D exclude = null)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                CollectRaycastBest(scratch, origin, direction, distance, filter, exclude);
                SortBestInto(scratch.Best, scratch.OrderedHits, scratch.Hits);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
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
            var scratch = RentScratch();
            try
            {
                var found = FixturesIn(scratch.Aabb, new AABB(W.ToB2(lower), W.ToB2(upper)));
                if (found.Count == 0) return default;
                var seen = scratch.Seen;
                RaycastHit2D best = default;
                bool hasBest = false;
                float bestDist = float.PositiveInfinity;
                Vector2 normal2D = -new Vector2(dir.x, dir.y).normalized;
                for (int i = 0; i < found.Count; i++)
                {
                    var c = found[i].UserData as Collider2D;
                    if (c == null || c.m_Destroyed || !seen.Add(c)) continue;
                    if ((layerMask & (1 << c.m_GameObject.m_Layer)) == 0) continue;
                    if (c.m_IsTrigger && !Physics2D.s_QueriesHitTriggers) continue;
                    float z = c.m_GameObject.m_Transform.position.z;
                    float t;
                    if (Mathf.Abs(dir.z) < 1e-6f)
                    {
                        if (Mathf.Abs(origin.z - z) > 1e-4f) continue;
                        t = 0f;
                    }
                    else
                    {
                        t = (z - origin.z) / dir.z;
                    }
                    if (t < 0f || t > length || (hasBest && t >= bestDist)) continue;
                    var p = origin + dir * t;
                    bool hit = false;
                    var fixtures = c.m_Fixtures;
                    for (int j = 0; j < fixtures.Count; j++)
                        if (fixtures[j].TestPoint(new B2(p.x, p.y))) { hit = true; break; }
                    if (!hit) continue;
                    hasBest = true;
                    bestDist = t;
                    var pt = new Vector2(p.x, p.y);
                    best = new RaycastHit2D(c, pt, normal2D, t, length > 0f ? t / length : 0f, pt);
                }
                return best;
            }
            finally { ReturnScratch(scratch); }
        }

        static void PopulateRayIntersection(QueryScratch scratch, Ray ray, float distance, int layerMask)
        {
            W.PrepareQuery();
            var hits = scratch.Hits;
            var world = QueryWorld;
            if (world.BodyCount == 0 || float.IsNaN(distance) || distance < 0f || layerMask == 0) return;
            var dir = ray.direction.normalized;
            var origin = ray.origin;
            float length = float.IsInfinity(distance) ? 1e5f : distance;
            var end = origin + dir * length;
            var lower = new Vector2(Mathf.Min(origin.x, end.x), Mathf.Min(origin.y, end.y));
            var upper = new Vector2(Mathf.Max(origin.x, end.x), Mathf.Max(origin.y, end.y));
            var seen = scratch.Seen;
            var found = FixturesIn(scratch.Aabb, new AABB(W.ToB2(lower), W.ToB2(upper)));
            Vector2 normal2D = -new Vector2(dir.x, dir.y).normalized;
            for (int i = 0; i < found.Count; i++)
            {
                var c = found[i].UserData as Collider2D;
                if (c == null || c.m_Destroyed || !seen.Add(c)) continue;
                if ((layerMask & (1 << c.m_GameObject.m_Layer)) == 0) continue;
                if (c.m_IsTrigger && !Physics2D.s_QueriesHitTriggers) continue;
                float z = c.m_GameObject.m_Transform.position.z;
                float t;
                if (Mathf.Abs(dir.z) < 1e-6f)
                {
                    if (Mathf.Abs(origin.z - z) > 1e-4f) continue;
                    t = 0f;
                }
                else
                {
                    t = (z - origin.z) / dir.z;
                }
                if (t < 0f || t > length) continue;
                var p = origin + dir * t;
                bool hit = false;
                var fixtures = c.m_Fixtures;
                for (int j = 0; j < fixtures.Count; j++)
                    if (fixtures[j].TestPoint(new B2(p.x, p.y))) { hit = true; break; }
                if (!hit) continue;
                var pt = new Vector2(p.x, p.y);
                hits.Add(new RaycastHit2D(c, pt, normal2D, t, length > 0f ? t / length : 0f, pt));
            }
            if (hits.Count > 1) hits.Sort(s_CompareHitDistance);
        }

        internal static RaycastHit2D[] GetRayIntersectionToArray(Ray ray, float distance, int layerMask)
        {
            var scratch = RentScratch();
            try
            {
                PopulateRayIntersection(scratch, ray, distance, layerMask);
                return HitsToArray(scratch.Hits);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int GetRayIntersectionNonAlloc(Ray ray, RaycastHit2D[] results, float distance, int layerMask)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateRayIntersection(scratch, ray, distance, layerMask);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int GetRayIntersectionInto(Ray ray, float distance, List<RaycastHit2D> results, int layerMask)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateRayIntersection(scratch, ray, distance, layerMask);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        // ------------------------------------------------------------------ shape casts

        static void PopulateShapeCast(QueryScratch scratch, B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter)
        {
            W.PrepareQuery();
            CastShape(shape, pose, direction, distance, filter, scratch.Best, null, null, scratch.Skipped, 0, scratch.AabbWithChildren);
            SortBestInto(scratch.Best, scratch.OrderedHits, scratch.Hits);
        }

        internal static RaycastHit2D ShapeCastFirst(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                CastShape(shape, pose, direction, distance, filter, scratch.Best, null, null, scratch.Skipped, 0, scratch.AabbWithChildren);
                return BestFirst(scratch.Best);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static RaycastHit2D[] ShapeCastToArray(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, shape, pose, direction, distance, filter);
                return HitsToArray(scratch.Hits);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int ShapeCastNonAlloc(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, shape, pose, direction, distance, filter);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int ShapeCastInto(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, shape, pose, direction, distance, filter);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static RaycastHit2D CircleCastFirst(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                CastShape(PrepareCircle(scratch, radius), new B2Transform(W.ToB2(origin), 0f), direction, distance, filter, scratch.Best, null, null, scratch.Skipped, 0, scratch.AabbWithChildren);
                return BestFirst(scratch.Best);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static RaycastHit2D[] CircleCastToArray(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(origin), 0f), direction, distance, filter);
                return HitsToArray(scratch.Hits);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int CircleCastNonAlloc(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(origin), 0f), direction, distance, filter);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int CircleCastInto(Vector2 origin, float radius, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, PrepareCircle(scratch, radius), new B2Transform(W.ToB2(origin), 0f), direction, distance, filter);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static RaycastHit2D BoxCastFirst(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                CastShape(PrepareBox(scratch, size), new B2Transform(W.ToB2(origin), angle * Mathf.Deg2Rad), direction, distance, filter, scratch.Best, null, null, scratch.Skipped, 0, scratch.AabbWithChildren);
                return BestFirst(scratch.Best);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static RaycastHit2D[] BoxCastToArray(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(origin), angle * Mathf.Deg2Rad), direction, distance, filter);
                return HitsToArray(scratch.Hits);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int BoxCastNonAlloc(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(origin), angle * Mathf.Deg2Rad), direction, distance, filter);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int BoxCastInto(Vector2 origin, Vector2 size, float angle, Vector2 direction, float distance, ContactFilter2D filter, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateShapeCast(scratch, PrepareBox(scratch, size), new B2Transform(W.ToB2(origin), angle * Mathf.Deg2Rad), direction, distance, filter);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        static void PopulateCastSingleCollider(QueryScratch scratch, Collider2D collider, B2Transform? pose, Vector2 direction, float distance, ContactFilter2D filter, Rigidbody2D ignoreBody, bool ignoreSameBody)
        {
            using var target = InSpaceOf(collider);
            W.PrepareQuery();
            scratch.Exclude.Add(collider);
            var fixtures = collider.m_Fixtures;
            for (int fIdx = 0; fIdx < fixtures.Count; fIdx++)
            {
                var f = fixtures[fIdx];
                var xf = pose ?? f.Body.GetTransform();
                var ignoreB2Body = ignoreSameBody && W.MeasuredCastContacts ? f.Body : null;
                for (int child = 0; child < f.Shape.GetChildCount(); child++)
                    CastShape(f.Shape, xf, direction, distance, filter, scratch.Best, scratch.Exclude, ignoreBody, scratch.Skipped, child, scratch.AabbWithChildren, ignoreB2Body);
            }
            SortBestInto(scratch.Best, scratch.OrderedHits, scratch.Hits);
        }

        internal static int CastColliderNonAlloc(Collider2D collider, B2Transform? pose, Vector2 direction, float distance, ContactFilter2D filter, Rigidbody2D ignoreBody, bool ignoreSameBody, RaycastHit2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateCastSingleCollider(scratch, collider, pose, direction, distance, filter, ignoreBody, ignoreSameBody);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int CastColliderInto(Collider2D collider, B2Transform? pose, Vector2 direction, float distance, ContactFilter2D filter, Rigidbody2D ignoreBody, bool ignoreSameBody, List<RaycastHit2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateCastSingleCollider(scratch, collider, pose, direction, distance, filter, ignoreBody, ignoreSameBody);
                return CopyHits(scratch.Hits, results);
            }
            finally { ReturnScratch(scratch); }
        }

        /// <summary>Casts the shapes of colliders (at their bodies, or at <paramref name="pose"/>):
        /// the colliders themselves and those of <paramref name="ignoreBody"/> are not hit.</summary>
        internal static List<RaycastHit2D> CastColliders(IReadOnlyList<Collider2D> colliders, B2Transform? pose, Vector2 direction, float distance, ContactFilter2D filter, Rigidbody2D ignoreBody, CastScratch scratch = null, bool ignoreSameBody = false)
        {
            using var target = InSpaceOf(colliders.Count > 0 ? colliders[0] : null);
            W.PrepareQuery();
            scratch ??= new CastScratch();
            scratch.Clear();
            for (int i = 0; i < colliders.Count; i++) scratch.Exclude.Add(colliders[i]);
            for (int i = 0; i < colliders.Count; i++)
            {
                var c = colliders[i];
                foreach (var f in c.m_Fixtures)
                {
                    var xf = pose ?? f.Body.GetTransform();
                    var ignoreB2Body = ignoreSameBody && W.MeasuredCastContacts ? f.Body : null;
                    for (int child = 0; child < f.Shape.GetChildCount(); child++)
                        CastShape(f.Shape, xf, direction, distance, filter, scratch.Best, scratch.Exclude, ignoreBody, scratch.Skipped, child, scratch.Query, ignoreB2Body);
                }
            }
            SortBestInto(scratch.Best, scratch.Ordered, scratch.Hits);
            return scratch.Hits;
        }

        // The cast reference-face bias stays fixed when contact offset changes;
        // contact-selection controls: tests/projects/query2dparity.
        const float CastReferenceEdgeTolerance = .0005f;

        static void CastShape(B2Shape shape, B2Transform pose, Vector2 direction, float distance, ContactFilter2D filter,
            Dictionary<Collider2D, RaycastHit2D> best, HashSet<Collider2D> exclude, Rigidbody2D ignoreBody, HashSet<Collider2D> skipped, int childIndex = 0, AabbQuery query = null, Unbound.Box2D.Dynamics.Body ignoreB2Body = null)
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

            var proxyB = new DistanceProxy();
            proxyB.Set(shape, childIndex);
            query ??= new AabbQuery(true);
            query.Clear();
            QueryWorld.QueryAABB(query, swept);
            // Keep fixture encounter order and ascending child order for equal-distance hits.
            query.OrderChildren();
            foreach (var candidate in query.Children)
            {
                var f = candidate.Fixture;
                int child = candidate.Child;
                var c = f.UserData as Collider2D;
                if (c == null || !Passes(c, filter)) continue;
                if (exclude != null && exclude.Contains(c)) continue;
                if (ignoreB2Body != null && ReferenceEquals(f.Body, ignoreB2Body)) continue;
                if (ignoreBody != null && ReferenceEquals(c.m_AttachedBody, ignoreBody)) continue;
                if (skipped.Contains(c)) continue;
                var xfA = f.Body.GetTransform();
                var proxyA = new DistanceProxy();
                proxyA.Set(f.Shape, child);

                // Starting in the collider?
                var input = new DistanceInput { ProxyA = proxyA, ProxyB = proxyB, TransformA = xfA, TransformB = pose, UseRadii = false };
                var cache = new SimplexCache();
                DistanceAlgorithm.Distance(out var separation, ref cache, input);
                if (TimeOfImpact.StartsInside(proxyA, proxyB, separation.Distance, B2Settings.LinearCastSlop))
                {
                    if (!Physics2D.s_QueriesStartInColliders)
                    {
                        // In Unity 6000.0.71f1 (tests/projects/nonboxskin2d), skipping an initially
                        // overlapping proxy removes only that proxy, leaving remaining chain children
                        // and other fixtures on the same collider castable.
                        if (!W.MeasuredCastContacts)
                        {
                            skipped.Add(c);
                            best.Remove(c);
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
                    Keep(best, new RaycastHit2D(c, point, normal, 0f, 0f, origin));
                    continue;
                }
                if (length <= 0f || dir == Vector2.zero) continue;
                var cast = new ShapeCastInput { ProxyA = proxyA, ProxyB = proxyB, TransformA = xfA, TransformB = pose, TranslationB = translation };
                // Unity's casts stop a linear slop deeper than Box2D's target separation.
                if (!TimeOfImpact.LinearCast(out var output, cast, B2Settings.LinearCastSlop)) continue;
                var hitPose = new B2Transform(pose.Position + output.Lambda * translation, pose.Rotation);
                float minRadius = W.MeasuredCastContacts ? 0f : B2Settings.PolygonRadius;
                float faceTolerance = W.MeasuredCastContacts ? B2Settings.CastContactSeparationTolerance : B2Settings.Epsilon;
                var (b2Point, b2Normal) = DistanceAlgorithm.SurfaceContact(proxyA, xfA, proxyB, hitPose, output.Point, output.Normal, minRadius, faceTolerance);
                if (f.Shape is PolygonShape polygonA && shape is PolygonShape polygonB
                    && (W.MeasuredCastContacts || (polygonA.Count == 2 || polygonA.Radius <= B2Settings.PolygonRadius
                        || c is BoxCollider2D box && box.edgeRadius == 0f)
                        && (polygonB.Count == 2 || polygonB.Radius <= B2Settings.PolygonRadius)))
                {
                    var manifold = new Manifold();
                    bool rounded = W.MeasuredCastContacts &&
                        (polygonA.Radius > B2Settings.PolygonRadius || polygonB.Radius > B2Settings.PolygonRadius);
                    CollisionUtils.CollidePolygons(ref manifold, polygonB, hitPose, polygonA, xfA,
                        CastReferenceEdgeTolerance, false, out float coreSpread, rounded);
                    if (manifold.PointCount > 0)
                    {
                        var world = new WorldManifold();
                        world.Initialize(manifold, hitPose, shape.Radius, xfA, f.Shape.Radius);
                        b2Normal = -world.Normal;
                        float spread = W.MeasuredCastContacts
                            ? Math.Abs(world.Separations[0] - world.Separations[1]) : coreSpread;
                        b2Point = world.GetRepresentativePoint(manifold.PointCount, spread,
                            B2Settings.CastContactSeparationTolerance);
                    }
                }
                var hitNormal = W.ToUnity(b2Normal);
                if (filter.IsFilteringNormalAngle(hitNormal)) continue;
                float hitDistance = output.Lambda * length;
                Keep(best, new RaycastHit2D(c, W.ToUnity(b2Point), hitNormal, hitDistance,
                    fractionScale > 0f ? hitDistance / fractionScale : 0f, origin + dir * hitDistance));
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

        static void SortByDepth(List<Collider2D> colliders, List<(float Z, int Index, Collider2D C)> ordered)
        {
            int count = colliders.Count;
            if (count <= 1) return;
            ordered.Clear();
            for (int i = 0; i < count; i++) ordered.Add((colliders[i].m_GameObject.m_Transform.position.z, i, colliders[i]));
            ordered.Sort(s_CompareOrderedCollider);
            for (int i = 0; i < count; i++) colliders[i] = ordered[i].C;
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
                if (z < bestZ) { best = c; bestZ = z; }
            }
            return best;
        }

        static void CollectOverlapPoint(QueryScratch scratch, Vector2 point, ContactFilter2D filter)
        {
            W.PrepareQuery();
            var result = scratch.Colliders;
            var seen = scratch.Seen;
            var p = W.ToB2(point);
            var found = FixturesIn(scratch.Aabb, new AABB(p - new B2(1e-4f), p + new B2(1e-4f)));
            for (int i = 0; i < found.Count; i++)
            {
                var f = found[i];
                var c = f.UserData as Collider2D;
                if (c == null || seen.Contains(c) || !Passes(c, filter) || !f.TestPoint(p)) continue;
                seen.Add(c);
                result.Add(c);
            }
        }

        internal static Collider2D OverlapPointFirst(Vector2 point, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                return FirstByDepth(scratch.Colliders);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static Collider2D[] OverlapPointToArray(Vector2 point, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CollidersToArray(scratch.Colliders);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapPointNonAlloc(Vector2 point, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapPointInto(Vector2 point, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                CollectOverlapPoint(scratch, point, filter);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static Collider2D OverlapShapeFirst(B2Shape shape, B2Transform pose, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(shape, pose, filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                return FirstByDepth(scratch.Colliders);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static Collider2D[] OverlapShapeToArray(B2Shape shape, B2Transform pose, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(shape, pose, filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CollidersToArray(scratch.Colliders);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapShapeNonAlloc(B2Shape shape, B2Transform pose, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(shape, pose, filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapShapeInto(B2Shape shape, B2Transform pose, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(shape, pose, filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static Collider2D OverlapCircleFirst(Vector2 point, float radius, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(PrepareCircle(scratch, radius), new B2Transform(W.ToB2(point), 0f), filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                return FirstByDepth(scratch.Colliders);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static Collider2D[] OverlapCircleToArray(Vector2 point, float radius, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(PrepareCircle(scratch, radius), new B2Transform(W.ToB2(point), 0f), filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CollidersToArray(scratch.Colliders);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapCircleNonAlloc(Vector2 point, float radius, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(PrepareCircle(scratch, radius), new B2Transform(W.ToB2(point), 0f), filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapCircleInto(Vector2 point, float radius, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(PrepareCircle(scratch, radius), new B2Transform(W.ToB2(point), 0f), filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static Collider2D OverlapBoxFirst(Vector2 point, Vector2 size, float angle, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(PrepareBox(scratch, size), new B2Transform(W.ToB2(point), angle * Mathf.Deg2Rad), filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                return FirstByDepth(scratch.Colliders);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static Collider2D[] OverlapBoxToArray(Vector2 point, Vector2 size, float angle, ContactFilter2D filter)
        {
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(PrepareBox(scratch, size), new B2Transform(W.ToB2(point), angle * Mathf.Deg2Rad), filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CollidersToArray(scratch.Colliders);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapBoxNonAlloc(Vector2 point, Vector2 size, float angle, ContactFilter2D filter, Collider2D[] results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(PrepareBox(scratch, size), new B2Transform(W.ToB2(point), angle * Mathf.Deg2Rad), filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapBoxInto(Vector2 point, Vector2 size, float angle, ContactFilter2D filter, List<Collider2D> results)
        {
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                W.PrepareQuery();
                Overlap(PrepareBox(scratch, size), new B2Transform(W.ToB2(point), angle * Mathf.Deg2Rad), filter, scratch.Seen, scratch.Colliders, null, null, 0, scratch.AabbWithChildren);
                SortByDepth(scratch.Colliders, scratch.OrderedColliders);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        static void PopulateOverlapSingleCollider(QueryScratch scratch, Collider2D collider, B2Transform? pose, ContactFilter2D filter)
        {
            using var target = InSpaceOf(collider);
            W.PrepareQuery();
            scratch.Exclude.Add(collider);
            var fixtures = collider.m_Fixtures;
            for (int fIdx = 0; fIdx < fixtures.Count; fIdx++)
            {
                var f = fixtures[fIdx];
                var xf = pose ?? f.Body.GetTransform();
                for (int child = 0; child < f.Shape.GetChildCount(); child++)
                    Overlap(f.Shape, xf, filter, scratch.Seen, scratch.Colliders, scratch.Exclude, collider.m_AttachedBody, child, scratch.AabbWithChildren);
            }
            SortByDepth(scratch.Colliders, scratch.OrderedColliders);
        }

        internal static int OverlapColliderNonAlloc(Collider2D collider, B2Transform? pose, ContactFilter2D filter, Collider2D[] results)
        {
            if (collider == null) throw new ArgumentNullException(nameof(collider));
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateOverlapSingleCollider(scratch, collider, pose, filter);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static int OverlapColliderInto(Collider2D collider, B2Transform? pose, ContactFilter2D filter, List<Collider2D> results)
        {
            if (collider == null) throw new ArgumentNullException(nameof(collider));
            if (results == null) throw new ArgumentNullException(nameof(results));
            var scratch = RentScratch();
            try
            {
                PopulateOverlapSingleCollider(scratch, collider, pose, filter);
                return CopyColliders(scratch.Colliders, results);
            }
            finally { ReturnScratch(scratch); }
        }

        internal static List<Collider2D> OverlapColliders(IEnumerable<Collider2D> colliders, B2Transform? pose, ContactFilter2D filter, Rigidbody2D ignoreBody)
        {
            Collider2D first = null;
            foreach (var c in colliders) { first = c; break; }
            using var target = InSpaceOf(first);
            W.PrepareQuery();
            var result = new List<Collider2D>();
            var scratch = RentScratch();
            try
            {
                foreach (var c in colliders) scratch.Exclude.Add(c);
                foreach (var c in colliders)
                    foreach (var f in c.m_Fixtures)
                    {
                        var xf = pose ?? f.Body.GetTransform();
                        for (int child = 0; child < f.Shape.GetChildCount(); child++)
                            Overlap(f.Shape, xf, filter, scratch.Seen, result, scratch.Exclude, c.m_AttachedBody ?? ignoreBody, child, scratch.AabbWithChildren);
                    }
                SortByDepth(result, scratch.OrderedColliders);
                return result;
            }
            finally { ReturnScratch(scratch); }
        }

        static void Overlap(B2Shape shape, B2Transform pose, ContactFilter2D filter, HashSet<Collider2D> seen, List<Collider2D> result,
            HashSet<Collider2D> exclude, Rigidbody2D ignoreBody, int childIndex = 0, AabbQuery query = null)
        {
            shape.ComputeAABB(out var aabb, pose, childIndex);
            query ??= new AabbQuery(true);
            query.Clear();
            QueryWorld.QueryAABB(query, aabb);
            query.OrderChildren();
            var children = query.Children;
            for (int i = 0; i < children.Count; i++)
            {
                var candidate = children[i];
                var f = candidate.Fixture;
                var c = f.UserData as Collider2D;
                if (c == null || seen.Contains(c) || !Passes(c, filter)) continue;
                if (exclude != null && exclude.Contains(c)) continue;
                if (ignoreBody != null && ReferenceEquals(c.m_AttachedBody, ignoreBody)) continue;
                var xf = f.Body.GetTransform();
                if (!CollisionUtils.TestOverlap(f.Shape, candidate.Child, shape, childIndex, xf, pose, null)) continue;
                seen.Add(c);
                result.Add(c);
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
