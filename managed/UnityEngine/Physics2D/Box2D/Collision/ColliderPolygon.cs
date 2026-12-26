using System;
using System.Diagnostics;
using System.Numerics;
using Unbound.Box2D.Collision.Collider;
using Unbound.Box2D.Collision.Shapes;
using Unbound.Box2D.Common;

namespace Unbound.Box2D.Collision
{
    /// <summary>
    ///     Collision Algorithm
    /// </summary>
    internal static partial class CollisionUtils
    {
        // Find the max separation between poly1 and poly2 using edge normals from poly1.
        public static float FindMaxSeparation(
            out int edgeIndex,
            PolygonShape poly1,
            in Transform xf1,
            PolygonShape poly2,
            in Transform xf2,
            float maxAllowed = Settings.MaxFloat)
        {
            var count1 = poly1.Count;
            var count2 = poly2.Count;

            var n1s = poly1.Normals;
            var v1s = poly1.Vertices;
            var v2s = poly2.Vertices;

            // var xf = MathUtils.MulT(xf2, xf1); // inline
            var subX = xf1.Position.X - xf2.Position.X;
            var subY = xf1.Position.Y - xf2.Position.Y;
            var x = xf2.Rotation.Cos * subX + xf2.Rotation.Sin * subY;
            var y = -xf2.Rotation.Sin * subX + xf2.Rotation.Cos * subY;
            var sin = xf2.Rotation.Cos * xf1.Rotation.Sin - xf2.Rotation.Sin * xf1.Rotation.Cos;
            var cos = xf2.Rotation.Cos * xf1.Rotation.Cos + xf2.Rotation.Sin * xf1.Rotation.Sin;

            var bestIndex = 0;
            var maxSeparation = -Settings.MaxFloat;
            float nX, nY, v1X, v1Y;
            float si;
            for (var i = 0; i < count1; ++i)
            {
                // Get poly1 normal in frame2.
                ref readonly var n1si = ref n1s[i];
                nX = cos * n1si.X - sin * n1si.Y;
                nY = sin * n1si.X + cos * n1si.Y;

                ref readonly var v1si = ref v1s[i];
                v1X = cos * v1si.X - sin * v1si.Y + x;
                v1Y = sin * v1si.X + cos * v1si.Y + y;

                // Find deepest point for normal i.
                si = Settings.MaxFloat;
                for (var j = 0; j < count2; ++j)
                {
                    ref readonly var v2sj = ref v2s[j];
                    var sij = nX * (v2sj.X - v1X) + nY * (v2sj.Y - v1Y);
                    if (sij < si)
                    {
                        si = sij;
                    }
                }

                if (si > maxSeparation)
                {
                    maxSeparation = si;
                    bestIndex = i;
                    if (si > maxAllowed)
                    {
                        edgeIndex = bestIndex;
                        return maxSeparation;
                    }
                }
            }

            edgeIndex = bestIndex;
            return maxSeparation;
        }

        static void FindIncidentEdge2(
            out ClipVertex c0,
            out ClipVertex c1,
            PolygonShape poly1,
            in Transform xf1,
            int edge1,
            PolygonShape poly2,
            in Transform xf2)
        {
            var normals1 = poly1.Normals;
            var count2 = poly2.Count;
            var vertices2 = poly2.Vertices;
            var normals2 = poly2.Normals;

            Debug.Assert(0 <= edge1 && edge1 < poly1.Count);

            ref readonly var n1 = ref normals1[edge1];
            var yX = xf1.Rotation.Cos * n1.X - xf1.Rotation.Sin * n1.Y;
            var yY = xf1.Rotation.Sin * n1.X + xf1.Rotation.Cos * n1.Y;
            var normal1X = xf2.Rotation.Cos * yX + xf2.Rotation.Sin * yY;
            var normal1Y = -xf2.Rotation.Sin * yX + xf2.Rotation.Cos * yY;

            int index = 0;
            float minDot = Settings.MaxFloat;
            for (int i = 0; i < count2; ++i)
            {
                ref readonly var n2 = ref normals2[i];
                float dot = normal1X * n2.X + normal1Y * n2.Y;
                if (dot < minDot)
                {
                    minDot = dot;
                    index = i;
                }
            }

            var i1 = index;
            var i2 = i1 + 1 < count2 ? i1 + 1 : 0;
            c0 = default;
            c0.Vector = MathUtils.Mul(xf2, vertices2[i1]);
            c0.Id.ContactFeature.IndexA = (byte)edge1;
            c0.Id.ContactFeature.IndexB = (byte)i1;
            c0.Id.ContactFeature.TypeA = (byte)ContactFeature.FeatureType.Face;
            c0.Id.ContactFeature.TypeB = (byte)ContactFeature.FeatureType.Vertex;

            c1 = default;
            c1.Vector = MathUtils.Mul(xf2, vertices2[i2]);
            c1.Id.ContactFeature.IndexA = (byte)edge1;
            c1.Id.ContactFeature.IndexB = (byte)i2;
            c1.Id.ContactFeature.TypeA = (byte)ContactFeature.FeatureType.Face;
            c1.Id.ContactFeature.TypeB = (byte)ContactFeature.FeatureType.Vertex;
        }

        static int ClipSegmentToLine2(
            out ClipVertex out0,
            out ClipVertex out1,
            in ClipVertex in0,
            in ClipVertex in1,
            in Vector2 normal,
            float offset,
            int vertexIndexA)
        {
            out0 = default;
            out1 = default;
            var count = 0;

            var distance0 = Vector2.Dot(normal, in0.Vector) - offset;
            var distance1 = Vector2.Dot(normal, in1.Vector) - offset;

            if (distance0 <= 0.0f)
            {
                out0 = in0;
                count = 1;
            }

            if (distance1 <= 0.0f)
            {
                if (count == 0) out0 = in1;
                else out1 = in1;
                ++count;
            }

            if (distance0 * distance1 < 0.0f)
            {
                var interp = distance0 / (distance0 - distance1);
                ClipVertex clipped = default;
                clipped.Vector = in0.Vector + interp * (in1.Vector - in0.Vector);
                clipped.Id.ContactFeature.IndexA = (byte)vertexIndexA;
                clipped.Id.ContactFeature.IndexB = in0.Id.ContactFeature.IndexB;
                clipped.Id.ContactFeature.TypeA = (byte)ContactFeature.FeatureType.Vertex;
                clipped.Id.ContactFeature.TypeB = (byte)ContactFeature.FeatureType.Face;
                if (count == 0) out0 = clipped;
                else out1 = clipped;
                ++count;
                Debug.Assert(count == 2);
            }

            return count;
        }

        public static void FindIncidentEdge(
            in Span<ClipVertex> c,
            PolygonShape poly1,
            in Transform xf1,
            int edge1,
            PolygonShape poly2,
            in Transform xf2)
        {
            var normals1 = poly1.Normals;
            var count2 = poly2.Count;
            var vertices2 = poly2.Vertices;
            var normals2 = poly2.Normals;

            Debug.Assert(0 <= edge1 && edge1 < poly1.Count);

            // Get the normal of the reference edge in poly2's frame.
            // var normal1 = MathUtils.MulT(xf2.Rotation, MathUtils.Mul(xf1.Rotation, normals1[edge1])); // inline
            ref readonly var n1 = ref normals1[edge1];
            var y = new Vector2(xf1.Rotation.Cos * n1.X - xf1.Rotation.Sin * n1.Y, xf1.Rotation.Sin * n1.X + xf1.Rotation.Cos * n1.Y);
            var normal1 = new Vector2(xf2.Rotation.Cos * y.X + xf2.Rotation.Sin * y.Y, -xf2.Rotation.Sin * y.X + xf2.Rotation.Cos * y.Y);

            var index = FindIncidentEdgeIndex(normals2.AsSpan(0, count2), normal1);

            // Build the clip vertices for the incident edge.
            var i1 = index;
            var i2 = i1 + 1 < count2 ? i1 + 1 : 0;
            ref var c0 = ref c[0];
            c0.Vector = MathUtils.Mul(xf2, vertices2[i1]);
            c0.Id.ContactFeature.IndexA = (byte)edge1;
            c0.Id.ContactFeature.IndexB = (byte)i1;
            c0.Id.ContactFeature.TypeA = (byte)ContactFeature.FeatureType.Face;
            c0.Id.ContactFeature.TypeB = (byte)ContactFeature.FeatureType.Vertex;

            ref var c1 = ref c[1];
            c1.Vector = MathUtils.Mul(xf2, vertices2[i2]);
            c1.Id.ContactFeature.IndexA = (byte)edge1;
            c1.Id.ContactFeature.IndexB = (byte)i2;
            c1.Id.ContactFeature.TypeA = (byte)ContactFeature.FeatureType.Face;
            c1.Id.ContactFeature.TypeB = (byte)ContactFeature.FeatureType.Vertex;
        }

        // Find edge normal of max separation on A - return if separating axis is found
        // Find edge normal of max separation on B - return if separation axis is found
        // Choose reference edge as min(minA, minB)
        // Find incident edge
        // Clip

        // The normal points from 1 to 2
        /// Compute the collision manifold between two polygons.
        public static void CollidePolygons(
            ref Manifold manifold,
            PolygonShape polyA,
            in Transform xfA,
            PolygonShape polyB,
            in Transform xfB)
        {
            CollidePolygons(ref manifold, polyA, xfA, polyB, xfB,
                0.1f * Settings.LinearSlop, false, out _);
        }

        // Rounded segment contacts clip against the core's side bounds.
        // Public cast and simulation controls: tests/projects/solverpairorder/Sources/ManifoldControls.
        public static void CollidePolygons(
            ref Manifold manifold,
            PolygonShape polyA,
            in Transform xfA,
            PolygonShape polyB,
            in Transform xfB,
            float referenceEdgeTolerance,
            bool extendSegmentSides,
            out float coreSeparationSpread,
            bool rounded = false)
        {
            coreSeparationSpread = float.MaxValue;
            manifold.PointCount = 0;
            // Keep collapsed capsule vertices intact for public shape getters, but
            // use the shared point/circle narrowphase instead of a zero-length face.
            if (polyB.Count == 2 && polyB.Vertices[0] == polyB.Vertices[1])
            {
                CollidePolygonAndCircle(ref manifold, polyA, xfA, polyB.Vertices[0], polyB.Radius, xfB);
                return;
            }
            if (polyA.Count == 2 && polyA.Vertices[0] == polyA.Vertices[1])
            {
                CollidePolygonAndCircle(ref manifold, polyB, xfB, polyA.Vertices[0], polyA.Radius, xfA);
                if (manifold.Type == ManifoldType.FaceA) manifold.Type = ManifoldType.FaceB;
                else if (manifold.Type == ManifoldType.FaceB) manifold.Type = ManifoldType.FaceA;
                else if (manifold.PointCount > 0)
                {
                    var localA = manifold.Points.Value0.LocalPoint;
                    manifold.Points.Value0.LocalPoint = manifold.LocalPoint;
                    manifold.LocalPoint = localA;
                }
                for (int i = 0; i < manifold.PointCount; i++)
                {
                    ref var id = ref manifold.Points[i].Id.ContactFeature;
                    (id.IndexA, id.IndexB) = (id.IndexB, id.IndexA);
                    (id.TypeA, id.TypeB) = (id.TypeB, id.TypeA);
                }
                return;
            }
            var totalRadius = polyA.Radius + polyB.Radius;

            var separationA = FindMaxSeparation(
                out var edgeA,
                polyA,
                xfA,
                polyB,
                xfB,
                totalRadius);
            if (separationA > totalRadius)
            {
                return;
            }

            var separationB = FindMaxSeparation(
                out var edgeB,
                polyB,
                xfB,
                polyA,
                xfA,
                totalRadius);
            if (separationB > totalRadius)
            {
                return;
            }

            PolygonShape poly1; // reference polygon 
            PolygonShape poly2; // incident polygon 
            Transform xf1, xf2;
            int edge1; // reference edge
            byte flip;

            if (separationB > separationA + referenceEdgeTolerance)
            {
                poly1 = polyB;
                poly2 = polyA;
                xf1 = xfB;
                xf2 = xfA;
                edge1 = edgeB;
                manifold.Type = ManifoldType.FaceB;
                flip = 1;
            }
            else
            {
                poly1 = polyA;
                poly2 = polyB;
                xf1 = xfA;
                xf2 = xfB;
                edge1 = edgeA;
                manifold.Type = ManifoldType.FaceA;
                flip = 0;
            }

            FindIncidentEdge2(out var inc0, out var inc1, poly1, xf1, edge1, poly2, xf2);

            var count1 = poly1.Count;
            var vertices1 = poly1.Vertices;

            var iv1 = edge1;
            var iv2 = edge1 + 1 < count1 ? edge1 + 1 : 0;

            var v11 = vertices1[iv1];
            var v12 = vertices1[iv2];

            var localTangent = v12 - v11;
            localTangent.Normalize();

            var localNormal = MathUtils.Cross(localTangent, 1.0f);
            var planePoint = 0.5f * (v11 + v12);

            var tangent = MathUtils.Mul(xf1.Rotation, localTangent);
            var normal = MathUtils.Cross(tangent, 1.0f);

            v11 = MathUtils.Mul(xf1, v11);
            v12 = MathUtils.Mul(xf1, v12);

            // Face offset.
            var frontOffset = Vector2.Dot(normal, v11);

            // Side offsets, extended by polytope skin thickness.
            float sideRadius = extendSegmentSides || !rounded && poly1.Count > 2 && poly2.Count > 2 ? totalRadius : 0f;
            var sideOffset1 = -Vector2.Dot(tangent, v11) + sideRadius;
            var sideOffset2 = Vector2.Dot(tangent, v12) + sideRadius;

            // Measure the core overlap before skin extends the clipping sides.
            // Callers can use this spread to choose a representative contact.
            float s0 = Vector2.Dot(inc0.Vector, tangent);
            float s1 = Vector2.Dot(inc1.Vector, tangent);
            float width = Math.Min(Math.Max(s0, s1), Vector2.Dot(v12, tangent))
                - Math.Max(Math.Min(s0, s1), Vector2.Dot(v11, tangent));
            if (width >= 0f && s0 != s1)
                coreSeparationSpread = Math.Abs(Vector2.Dot(normal, inc1.Vector - inc0.Vector) / (s1 - s0)) * width;

            // Clip to box side 1
            var np = ClipSegmentToLine2(
                out var clip1_0,
                out var clip1_1,
                in inc0,
                in inc1,
                -tangent,
                sideOffset1,
                iv1);

            if (np < 2)
            {
                if (rounded)
                    CollideRadialEndpoints(ref manifold, v11, v12, inc0.Vector, inc1.Vector, xf1, xf2, totalRadius, flip != 0);
                else
                    CollideRoundedEndpoints(ref manifold, polyA, xfA, polyB, xfB);
                return;
            }

            // Clip to negative box side 1
            np = ClipSegmentToLine2(
                out var clip2_0,
                out var clip2_1,
                in clip1_0,
                in clip1_1,
                tangent,
                sideOffset2,
                iv2);

            if (np < 2)
            {
                if (rounded)
                    CollideRadialEndpoints(ref manifold, v11, v12, inc0.Vector, inc1.Vector, xf1, xf2, totalRadius, flip != 0);
                else
                    CollideRoundedEndpoints(ref manifold, polyA, xfA, polyB, xfB);
                return;
            }

            // Now clip2_0 / clip2_1 contain the clipped points.
            manifold.LocalNormal = localNormal;
            manifold.LocalPoint = planePoint;

            var pointCount = 0;
            for (var i = 0; i < Settings.MaxManifoldPoints; ++i)
            {
                ref readonly var clipPt = ref i == 0 ? ref clip2_0 : ref clip2_1;
                var separation = Vector2.Dot(normal, clipPt.Vector) - frontOffset;

                if (separation <= totalRadius)
                {
                    ref var cp = ref manifold.Points[pointCount];
                    cp.LocalPoint = MathUtils.MulT(xf2, clipPt.Vector);
                    cp.Id = clipPt.Id;
                    if (flip != default)
                    {
                        // Swap features
                        var cf = cp.Id.ContactFeature;
                        cp.Id.ContactFeature.IndexA = cf.IndexB;
                        cp.Id.ContactFeature.IndexB = cf.IndexA;
                        cp.Id.ContactFeature.TypeA = cf.TypeB;
                        cp.Id.ContactFeature.TypeB = cf.TypeA;
                    }

                    ++pointCount;
                }
            }

            manifold.PointCount = pointCount;
            if (rounded && pointCount == 0)
            {
                CollideRadialEndpoints(ref manifold, v11, v12, inc0.Vector, inc1.Vector, xf1, xf2, totalRadius, flip != 0);
            }
        }

        // Rounded polygon fallback when core side clipping yields no face points:
        // check the four endpoint pairs of the reference and incident edges and emit a
        // single Circles contact for the closest pair within totalRadius (Unity 6000.0.71f1,
        // tests/projects/nonboxskin2d).
        static void CollideRadialEndpoints(ref Manifold manifold,
            in Vector2 v11, in Vector2 v12, in Vector2 i0, in Vector2 i1,
            in Transform xf1, in Transform xf2, float totalRadius, bool flip)
        {
            float d00 = Vector2.DistanceSquared(i0, v11);
            float d01 = Vector2.DistanceSquared(i0, v12);
            float d10 = Vector2.DistanceSquared(i1, v11);
            float d11 = Vector2.DistanceSquared(i1, v12);

            float min0 = Math.Min(d00, d10);
            float min1 = Math.Min(d01, d11);
            float maxDistSq = totalRadius * totalRadius;

            Vector2 refPoint, incPoint;
            if (min1 > min0)
            {
                if (min0 > maxDistSq) return;
                refPoint = v11;
                incPoint = d10 > d00 ? i0 : i1;
            }
            else
            {
                if (min1 > maxDistSq) return;
                refPoint = v12;
                incPoint = d01 < d11 ? i0 : i1;
            }

            var local1 = MathUtils.MulT(xf1, refPoint);
            var local2 = MathUtils.MulT(xf2, incPoint);

            manifold.Type = ManifoldType.Circles;
            manifold.LocalNormal = Vector2.Zero;
            manifold.PointCount = 1;
            if (flip)
            {
                manifold.LocalPoint = local2;
                manifold.Points.Value0.LocalPoint = local1;
            }
            else
            {
                manifold.LocalPoint = local1;
                manifold.Points.Value0.LocalPoint = local2;
            }
            manifold.Points.Value0.Id.Key = 0;
        }

        static void CollideRoundedEndpoints(ref Manifold manifold,
            PolygonShape a, in Transform xfA, PolygonShape b, in Transform xfB)
        {
            if (a.Count != 2 && b.Count != 2) return;
            var input = new DistanceInput { TransformA = xfA, TransformB = xfB, UseRadii = false };
            input.ProxyA.Set(a, 0);
            input.ProxyB.Set(b, 0);
            var cache = new SimplexCache();
            DistanceAlgorithm.Distance(out var closest, ref cache, input);
            if (closest.Distance > a.Radius + b.Radius) return;

            // The side clip has no interval, but the rounded core endpoints can
            // still overlap. Reuse GJK's actual core witnesses for one contact.
            manifold.Type = ManifoldType.Circles;
            manifold.LocalPoint = cache.Count == 1 || cache.Count == 2 && cache.IndexA[0] == cache.IndexA[1]
                ? a.Vertices[cache.IndexA[0]] : MathUtils.MulT(xfA, closest.PointA);
            manifold.LocalNormal = Vector2.Zero;
            manifold.PointCount = 1;
            ref var point = ref manifold.Points.Value0;
            point.LocalPoint = cache.Count == 1 || cache.Count == 2 && cache.IndexB[0] == cache.IndexB[1]
                ? b.Vertices[cache.IndexB[0]] : MathUtils.MulT(xfB, closest.PointB);
            point.Id.Key = 0;
            point.Id.ContactFeature.IndexA = cache.IndexA[0];
            point.Id.ContactFeature.IndexB = cache.IndexB[0];
            if (cache.Count == 2)
            {
                if (cache.IndexA[0] != cache.IndexA[1])
                    point.Id.ContactFeature.TypeA = (byte)ContactFeature.FeatureType.Face;
                if (cache.IndexB[0] != cache.IndexB[1])
                    point.Id.ContactFeature.TypeB = (byte)ContactFeature.FeatureType.Face;
            }
        }
    }
}
