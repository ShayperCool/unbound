using System;
using System.Diagnostics;
using System.Numerics;
using Unbound.Box2D.Collision.Shapes;
using Unbound.Box2D.Common;
using Unbound.Box2D.Dynamics;

namespace Unbound.Box2D.Collision
{
    /// Input parameters for b2TimeOfImpact
    internal struct ToiInput
    {
        public DistanceProxy ProxyA;

        public DistanceProxy ProxyB;

        public Sweep SweepA;

        public Sweep SweepB;

        public float Tmax; // defines sweep interval [0, tMax]
    }

    /// Output parameters for b2TimeOfImpact.
    internal struct ToiOutput
    {
        public enum ToiState
        {
            Unknown,

            Failed,

            Overlapped,

            Touching,

            Separated
        }

        public ToiState State;

        public float Time;
    }

    internal class ToiProfile
    {
        public float ToiTime;

        public float ToiMaxTime;

        public int ToiCalls;

        public int ToiIters;

        public int ToiMaxIters;

        public int ToiRootIters;

        public int ToiMaxRootIters;

        public World World;
    }

    internal static class TimeOfImpact
    {
        static float TargetSeparation(in DistanceProxy a, in DistanceProxy b, float linearSlop) =>
            Math.Max(linearSlop, a.Radius + b.Radius - 3.0f * linearSlop);

        // Skin overlap alone need not start a cast inside: a shallow overlap can
        // still advance to its target separation.
        public static bool StartsInside(in DistanceProxy a, in DistanceProxy b, float coreDistance, float linearSlop) =>
            coreDistance <= a.Radius + b.Radius
            && coreDistance < TargetSeparation(a, b, linearSlop) + 0.25f * linearSlop;

        /// Sweep B linearly against fixed A, using the specialized translation-only TOI solver.
        public static bool LinearCast(out ShapeCastOutput output, in ShapeCastInput input, float linearSlop)
        {
            var distInput = new DistanceInput
            {
                ProxyA = input.ProxyA,
                ProxyB = input.ProxyB,
                TransformA = input.TransformA,
                TransformB = input.TransformB,
                UseRadii = false
            };
            var cache = new SimplexCache();
            DistanceAlgorithm.Distance(out var initialCore, ref cache, in distInput);
            return LinearCastFromInitial(out output, out _, out _, in input, in initialCore, ref cache, linearSlop);
        }

        /// Fast specialized linear sweep of B (pure translation, constant rotations) against fixed A,
        /// reusing the caller's precomputed t=0 GJK core distance and returning the hit-pose GJK state.
        public static bool LinearCastFromInitial(
            out ShapeCastOutput output,
            out DistanceOutput hitCore,
            out SimplexCache hitCache,
            in ShapeCastInput input,
            in DistanceOutput initialCore,
            ref SimplexCache initialCache,
            float linearSlop)
        {
            output = default;
            hitCore = default;
            hitCache = default;

            ref readonly var proxyA = ref input.ProxyA;
            ref readonly var proxyB = ref input.ProxyB;
            var xfA = input.TransformA;
            var xfB0 = input.TransformB;
            var translation = input.TranslationB;

            float target = TargetSeparation(proxyA, proxyB, linearSlop);
            float tolerance = 0.25f * linearSlop;
            float radiiSum = proxyA.Radius + proxyB.Radius;

            float t1 = 0.0f;
            const float tMax = 1.0f;
            const int maxIterations = 20;

            var cache = initialCache;
            var distanceInput = new DistanceInput
            {
                ProxyA = proxyA,
                ProxyB = proxyB,
                TransformA = xfA,
                UseRadii = false
            };

            for (int iter = 0; iter < maxIterations; ++iter)
            {
                DistanceOutput distanceOutput;
                if (iter == 0)
                {
                    distanceOutput = initialCore;
                }
                else
                {
                    distanceInput.TransformB = new Transform(xfB0.Position + t1 * translation, xfB0.Rotation);
                    cache = new SimplexCache();
                    DistanceAlgorithm.Distance(out distanceOutput, ref cache, in distanceInput);
                }

                if (distanceOutput.Distance <= 0.0f)
                {
                    return false;
                }

                if (distanceOutput.Distance < target + tolerance)
                {
                    if (distanceOutput.Distance > Settings.Epsilon && distanceOutput.Distance - radiiSum > Settings.Epsilon)
                    {
                        return false;
                    }

                    output.Lambda = t1;
                    hitCore = distanceOutput;
                    hitCache = cache;
                    return true;
                }

                // Pure-translation separating axis: rotations are constant, so support indices
                // do not depend on t and separation s(t) = s0 + t * ds is exact linear in t.
                int count = cache.Count;
                Debug.Assert(0 < count && count < 3);
                var av0 = cache.IndexA.Value0;
                var av1 = cache.IndexA.Value1;
                var bv0 = cache.IndexB.Value0;
                var bv1 = cache.IndexB.Value1;

                var xfB1 = new Transform(xfB0.Position + t1 * translation, xfB0.Rotation);
                double s1d, dsd;

                if (count == 1)
                {
                    var pointA = MathUtils.Mul(xfA, proxyA.GetVertex(av0));
                    var pointB = MathUtils.Mul(xfB1, proxyB.GetVertex(bv0));
                    var axis = pointB - pointA;
                    axis.Normalize();

                    int indexA = proxyA.GetSupport(MathUtils.MulT(xfA.Rotation, axis));
                    int indexB = proxyB.GetSupport(MathUtils.MulT(xfB0.Rotation, -axis));
                    var pA = MathUtils.Mul(xfA, proxyA.GetVertex(indexA));
                    var pB1 = MathUtils.Mul(xfB1, proxyB.GetVertex(indexB));

                    s1d = (double)(pB1.X - pA.X) * axis.X + (double)(pB1.Y - pA.Y) * axis.Y;
                    dsd = (double)translation.X * axis.X + (double)translation.Y * axis.Y;
                }
                else if (av0 == av1)
                {
                    var localPointB1 = proxyB.GetVertex(bv0);
                    var localPointB2 = proxyB.GetVertex(bv1);
                    var localAxis = MathUtils.Cross(localPointB2 - localPointB1, 1.0f);
                    localAxis.Normalize();
                    var normal = MathUtils.Mul(xfB0.Rotation, localAxis);

                    var localPointB = 0.5f * (localPointB1 + localPointB2);
                    var pointB1 = MathUtils.Mul(xfB1, localPointB);
                    var pointA1 = MathUtils.Mul(xfA, proxyA.GetVertex(av0));
                    if (Vector2.Dot(pointA1 - pointB1, normal) < 0.0f)
                    {
                        normal = -normal;
                    }

                    int indexA = proxyA.GetSupport(MathUtils.MulT(xfA.Rotation, -normal));
                    var pA = MathUtils.Mul(xfA, proxyA.GetVertex(indexA));

                    s1d = (double)(pA.X - pointB1.X) * normal.X + (double)(pA.Y - pointB1.Y) * normal.Y;
                    dsd = -((double)translation.X * normal.X + (double)translation.Y * normal.Y);
                }
                else
                {
                    var localPointA1 = proxyA.GetVertex(av0);
                    var localPointA2 = proxyA.GetVertex(av1);
                    var localAxis = MathUtils.Cross(localPointA2 - localPointA1, 1.0f);
                    localAxis.Normalize();
                    var normal = MathUtils.Mul(xfA.Rotation, localAxis);

                    var localPointA = 0.5f * (localPointA1 + localPointA2);
                    var pA = MathUtils.Mul(xfA, localPointA);
                    var pointB1 = MathUtils.Mul(xfB1, proxyB.GetVertex(bv0));
                    if (Vector2.Dot(pointB1 - pA, normal) < 0.0f)
                    {
                        normal = -normal;
                    }

                    int indexB = proxyB.GetSupport(MathUtils.MulT(xfB0.Rotation, -normal));
                    var pB1 = MathUtils.Mul(xfB1, proxyB.GetVertex(indexB));

                    s1d = (double)(pB1.X - pA.X) * normal.X + (double)(pB1.Y - pA.Y) * normal.Y;
                    dsd = (double)translation.X * normal.X + (double)translation.Y * normal.Y;
                }

                double targetD = target;
                double toleranceD = tolerance;
                double t1D = t1;
                double s2d = s1d + (1.0 - t1D) * dsd;
                if (s2d > targetD + toleranceD)
                {
                    return false;
                }

                if (s2d > targetD - toleranceD)
                {
                    t1 = tMax;
                    continue;
                }

                if (s1d < targetD - toleranceD)
                {
                    return false;
                }

                if (s1d <= targetD + toleranceD)
                {
                    distanceInput.TransformB = xfB1;
                    var contactCache = new SimplexCache();
                    DistanceAlgorithm.Distance(out var contactCore, ref contactCache, in distanceInput);
                    if (contactCore.Distance > Settings.Epsilon && contactCore.Distance - radiiSum > Settings.Epsilon)
                    {
                        return false;
                    }

                    output.Lambda = t1;
                    hitCore = contactCore;
                    hitCache = contactCache;
                    return true;
                }

                // Match Box2D's alternating bisection/secant root finder on linear s(t) = s1 + (t - t1) * ds.
                // Anchoring at xfB1 and evaluating in double avoids catastrophic cancellation on long casts.
                // Iteration 0 (bisection) preserves Unity's exact acceptance when midpoint is within
                // tolerance; iteration 1 (secant) is exact for linear s(t), so this finishes in <= 2 steps.
                double a1 = t1D, a2 = 1.0;
                double sa1 = s1d, sa2 = s2d;
                float tRoot = t1;
                bool converged = false;
                for (int rootIter = 0; rootIter < 50; ++rootIter)
                {
                    double t = (rootIter & 1) != 0
                        ? a1 + (targetD - sa1) * (a2 - a1) / (sa2 - sa1)
                        : 0.5 * (a1 + a2);
                    double s = s1d + (t - t1D) * dsd;
                    if (Math.Abs(s - targetD) < toleranceD)
                    {
                        tRoot = (float)t;
                        converged = true;
                        break;
                    }
                    if (s > targetD)
                    {
                        a1 = t;
                        sa1 = s;
                    }
                    else
                    {
                        a2 = t;
                        sa2 = s;
                    }
                }
                if (!converged)
                {
                    tRoot = (float)(0.5 * (a1 + a2));
                }
                if (!(tRoot > t1))
                {
                    // Guard against float32 rounding back onto t1 when 1 ULP of t exceeds tolerance.
                    tRoot = MathF.BitIncrement(t1);
                    if (tRoot > tMax)
                    {
                        return false;
                    }
                }
                t1 = tRoot;
            }

            return false;
        }

        /// Compute the upper bound on time before two shapes penetrate. Time is represented as
        /// a fraction between [0,tMax]. This uses a swept separating axis and may miss some intermediate,
        /// non-tunneling collisions. If you change the time interval, you should call this function
        /// again.
        /// Note: use b2Distance to compute the contact point and normal at the time of impact.
        public static void ComputeTimeOfImpact(out ToiOutput output, in ToiInput input, ToiProfile toiProfile = null, GJkProfile gjkProfile = null)
        {
            ComputeTimeOfImpact(out output, input, Settings.LinearSlop, toiProfile, gjkProfile);
        }

        // The swept-axis/root algorithm is shared by continuous simulation and
        // linear queries. Its precision belongs to the operation, not the release.
        public static void ComputeTimeOfImpact(out ToiOutput output, in ToiInput input, float linearSlop,
            ToiProfile toiProfile = null, GJkProfile gjkProfile = null)
        {
            var beginTime = toiProfile == null ? 0 : Stopwatch.GetTimestamp();
            output = new ToiOutput();

            if (toiProfile != null)
            {
                ++toiProfile.ToiCalls;
            }

            output.State = ToiOutput.ToiState.Unknown;
            output.Time = input.Tmax;

            ref readonly var proxyA = ref input.ProxyA;
            ref readonly var proxyB = ref input.ProxyB;

            var sweepA = input.SweepA;
            var sweepB = input.SweepB;

            // Large rotations can make the root finder fail, so we normalize the
            // sweep angles.
            sweepA.Normalize();
            sweepB.Normalize();

            var tMax = input.Tmax;

            var target = TargetSeparation(proxyA, proxyB, linearSlop);
            var tolerance = 0.25f * linearSlop;
            Debug.Assert(target > tolerance);

            var t1 = 0.0f;
            const int maxIterations = 20; // TODO_ERIN b2Settings
            var iter = 0;

            // Prepare input for distance query.
            var cache = new SimplexCache();
            var distanceInput = new DistanceInput
            {
                ProxyA = input.ProxyA,
                ProxyB = input.ProxyB,
                UseRadii = false
            };

            // The outer loop progressively attempts to compute new separating axes.
            // This loop terminates when an axis is repeated (no progress is made).
            for (;;)
            {
                sweepA.GetTransform(out var xfA, t1);
                sweepB.GetTransform(out var xfB, t1);

                // Get the distance between shapes. We can also use the results
                // to get a separating axis.
                distanceInput.TransformA = xfA;
                distanceInput.TransformB = xfB;

                DistanceAlgorithm.Distance(out var distanceOutput, ref cache, distanceInput, gjkProfile);

                // If the shapes are overlapped, we give up on continuous collision.
                if (distanceOutput.Distance <= 0.0f)
                {
                    // Failure!
                    output.State = ToiOutput.ToiState.Overlapped;
                    output.Time = 0.0f;
                    break;
                }

                if (distanceOutput.Distance < target + tolerance)
                {
                    // Victory!
                    output.State = ToiOutput.ToiState.Touching;
                    output.Time = t1;
                    break;
                }

                // Initialize the separating axis.
                var fcn = new SeparationFunction();
                fcn.Initialize(ref cache, proxyA, sweepA, proxyB, sweepB, t1);

                // Compute the TOI on the separating axis. We do this by successively
                // resolving the deepest point. This loop is bounded by the number of vertices.
                var done = false;
                var t2 = tMax;
                var pushBackIter = 0;
                for (;;)
                {
                    // Find the deepest point at t2. Store the witness point indices.

                    var s2 = fcn.FindMinSeparation(out var indexA, out var indexB, t2);

                    // Is the final configuration separated?
                    if (s2 > target + tolerance)
                    {
                        // Victory!
                        output.State = ToiOutput.ToiState.Separated;
                        output.Time = tMax;
                        done = true;
                        break;
                    }

                    // Has the separation reached tolerance?
                    if (s2 > target - tolerance)
                    {
                        // Advance the sweeps
                        t1 = t2;
                        break;
                    }

                    // Compute the initial separation of the witness points.
                    var s1 = fcn.Evaluate(indexA, indexB, t1);

                    // Check for initial overlap. This might happen if the root finder
                    // runs out of iterations.
                    if (s1 < target - tolerance)
                    {
                        output.State = ToiOutput.ToiState.Failed;
                        output.Time = t1;
                        done = true;
                        break;
                    }

                    // Check for touching
                    if (s1 <= target + tolerance)
                    {
                        // Victory! t1 should hold the TOI (could be 0.0).
                        output.State = ToiOutput.ToiState.Touching;
                        output.Time = t1;
                        done = true;
                        break;
                    }

                    // Compute 1D root of: f(x) - target = 0
                    var rootIterCount = 0;
                    float a1 = t1, a2 = t2;
                    for (;;)
                    {
                        // Use a mix of the secant rule and bisection.
                        float t;
                        if ((rootIterCount & 1) != 0)
                        {
                            // Secant rule to improve convergence.
                            t = a1 + (target - s1) * (a2 - a1) / (s2 - s1);
                        }
                        else
                        {
                            // Bisection to guarantee progress.
                            t = 0.5f * (a1 + a2);
                        }

                        ++rootIterCount;
                        if (toiProfile != null)
                        {
                            ++toiProfile.ToiRootIters;
                        }

                        var s = fcn.Evaluate(indexA, indexB, t);

                        if (Math.Abs(s - target) < tolerance)
                        {
                            // t2 holds a tentative value for t1
                            t2 = t;
                            break;
                        }

                        // Ensure we continue to bracket the root.
                        if (s > target)
                        {
                            a1 = t;
                            s1 = s;
                        }
                        else
                        {
                            a2 = t;
                            s2 = s;
                        }

                        if (rootIterCount == 50)
                        {
                            break;
                        }
                    }

                    if (toiProfile != null)
                    {
                        toiProfile.ToiMaxRootIters = Math.Max(toiProfile.ToiMaxRootIters, rootIterCount);
                    }

                    ++pushBackIter;

                    if (pushBackIter == Settings.MaxPolygonVertices)
                    {
                        break;
                    }
                }

                ++iter;
                if (toiProfile != null)
                {
                    ++toiProfile.ToiIters;
                }

                if (done)
                {
                    break;
                }

                if (iter == maxIterations)
                {
                    // Root finder got stuck. Semi-victory.
                    output.State = ToiOutput.ToiState.Failed;
                    output.Time = t1;
                    break;
                }
            }

            if (toiProfile == null)
            {
                return;
            }

            var endTime = Stopwatch.GetTimestamp();
            var time = (endTime - beginTime) / 10000f;
            toiProfile.ToiMaxIters = Math.Max(toiProfile.ToiMaxIters, iter);
            toiProfile.ToiMaxTime = Math.Max(toiProfile.ToiMaxTime, time);
            toiProfile.ToiTime += time;
        }
    }

    //
    internal struct SeparationFunction
    {
        public enum FunctionType
        {
            Points,

            FaceA,

            FaceB
        }

        public Vector2 Axis;

        public Vector2 LocalPoint;

        public DistanceProxy ProxyA;

        public DistanceProxy ProxyB;

        public Sweep SweepA;

        public Sweep SweepB;

        public FunctionType Type;

        // TODO_ERIN might not need to return the separation

        public float Initialize(
            ref SimplexCache cache,
            DistanceProxy proxyA,
            in Sweep sweepA,
            DistanceProxy proxyB,
            in Sweep sweepB,
            float t1)
        {
            ProxyA = proxyA;
            ProxyB = proxyB;
            int count = cache.Count;
            Debug.Assert(0 < count && count < 3);
            var av0 = cache.IndexA.Value0;
            var av1 = cache.IndexA.Value1;
            var bv0 = cache.IndexB.Value0;
            var bv1 = cache.IndexB.Value1;
            SweepA = sweepA;
            SweepB = sweepB;

            SweepA.GetTransform(out var xfA, t1);
            SweepB.GetTransform(out var xfB, t1);

            if (count == 1)
            {
                Type = FunctionType.Points;
                var localPointA = ProxyA.GetVertex(av0);
                var localPointB = ProxyB.GetVertex(bv0);
                var pointA = MathUtils.Mul(xfA, localPointA);
                var pointB = MathUtils.Mul(xfB, localPointB);
                Axis = pointB - pointA;
                var s = Axis.Normalize();
                return s;
            }

            if (av0 == av1)
            {
                // Two points on B and one on A.
                Type = FunctionType.FaceB;
                var localPointB1 = proxyB.GetVertex(bv0);
                var localPointB2 = proxyB.GetVertex(bv1);

                Axis = MathUtils.Cross(localPointB2 - localPointB1, 1.0f);
                Axis.Normalize();
                var normal = MathUtils.Mul(xfB.Rotation, Axis);

                LocalPoint = 0.5f * (localPointB1 + localPointB2);
                var pointB = MathUtils.Mul(xfB, LocalPoint);

                var localPointA = proxyA.GetVertex(av0);
                var pointA = MathUtils.Mul(xfA, localPointA);

                var s = Vector2.Dot(pointA - pointB, normal);
                if (s < 0.0f)
                {
                    Axis = -Axis;
                    s = -s;
                }

                return s;
            }
            else
            {
                // Two points on A and one or two points on B.
                Type = FunctionType.FaceA;
                var localPointA1 = ProxyA.GetVertex(av0);
                var localPointA2 = ProxyA.GetVertex(av1);

                Axis = MathUtils.Cross(localPointA2 - localPointA1, 1.0f);
                Axis.Normalize();
                var normal = MathUtils.Mul(xfA.Rotation, Axis);

                LocalPoint = 0.5f * (localPointA1 + localPointA2);
                var pointA = MathUtils.Mul(xfA, LocalPoint);

                var localPointB = ProxyB.GetVertex(bv0);
                var pointB = MathUtils.Mul(xfB, localPointB);

                var s = Vector2.Dot(pointB - pointA, normal);
                if (s < 0.0f)
                {
                    Axis = -Axis;
                    s = -s;
                }

                return s;
            }
        }

        //
        public float FindMinSeparation(out int indexA, out int indexB, float t)
        {
            SweepA.GetTransform(out var xfA, t);
            SweepB.GetTransform(out var xfB, t);

            switch (Type)
            {
            case FunctionType.Points:
            {
                var axisA = MathUtils.MulT(xfA.Rotation, Axis);
                var axisB = MathUtils.MulT(xfB.Rotation, -Axis);

                indexA = ProxyA.GetSupport(axisA);
                indexB = ProxyB.GetSupport(axisB);

                var localPointA = ProxyA.GetVertex(indexA);
                var localPointB = ProxyB.GetVertex(indexB);

                var pointA = MathUtils.Mul(xfA, localPointA);
                var pointB = MathUtils.Mul(xfB, localPointB);

                var separation = Vector2.Dot(pointB - pointA, Axis);
                return separation;
            }

            case FunctionType.FaceA:
            {
                var normal = MathUtils.Mul(xfA.Rotation, Axis);
                var pointA = MathUtils.Mul(xfA, LocalPoint);

                var axisB = MathUtils.MulT(xfB.Rotation, -normal);

                indexA = -1;
                indexB = ProxyB.GetSupport(axisB);

                var localPointB = ProxyB.GetVertex(indexB);
                var pointB = MathUtils.Mul(xfB, localPointB);

                var separation = Vector2.Dot(pointB - pointA, normal);
                return separation;
            }

            case FunctionType.FaceB:
            {
                var normal = MathUtils.Mul(xfB.Rotation, Axis);
                var pointB = MathUtils.Mul(xfB, LocalPoint);

                var axisA = MathUtils.MulT(xfA.Rotation, -normal);

                indexB = -1;
                indexA = ProxyA.GetSupport(axisA);

                var localPointA = ProxyA.GetVertex(indexA);
                var pointA = MathUtils.Mul(xfA, localPointA);

                var separation = Vector2.Dot(pointA - pointB, normal);
                return separation;
            }

            default:
                Debug.Assert(false);
                indexA = -1;
                indexB = -1;
                return 0.0f;
            }
        }

        //
        public float Evaluate(int indexA, int indexB, float t)
        {
            SweepA.GetTransform(out var xfA, t);
            SweepB.GetTransform(out var xfB, t);

            switch (Type)
            {
            case FunctionType.Points:
            {
                var localPointA = ProxyA.GetVertex(indexA);
                var localPointB = ProxyB.GetVertex(indexB);

                var pointA = MathUtils.Mul(xfA, localPointA);
                var pointB = MathUtils.Mul(xfB, localPointB);
                var separation = Vector2.Dot(pointB - pointA, Axis);

                return separation;
            }

            case FunctionType.FaceA:
            {
                var normal = MathUtils.Mul(xfA.Rotation, Axis);
                var pointA = MathUtils.Mul(xfA, LocalPoint);

                var localPointB = ProxyB.GetVertex(indexB);
                var pointB = MathUtils.Mul(xfB, localPointB);

                var separation = Vector2.Dot(pointB - pointA, normal);
                return separation;
            }

            case FunctionType.FaceB:
            {
                var normal = MathUtils.Mul(xfB.Rotation, Axis);
                var pointB = MathUtils.Mul(xfB, LocalPoint);

                var localPointA = ProxyA.GetVertex(indexA);
                var pointA = MathUtils.Mul(xfA, localPointA);

                var separation = Vector2.Dot(pointA - pointB, normal);
                return separation;
            }

            default:
                Debug.Assert(false);
                return 0.0f;
            }
        }
    }
}