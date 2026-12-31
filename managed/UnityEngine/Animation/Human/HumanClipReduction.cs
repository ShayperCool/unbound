using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using UnityEngine;

namespace Unbound.Runtime.Humanoid
{
    /// <summary>
    /// The keyframe reduction of a Humanoid model clip's curves under a reducing animation
    /// compression (Keyframe Reduction, Optimal). Matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/modelclips HumanReduced and HumanOptimal: every curve of the clip (body
    /// position and rotation components, goals, muscles) is reduced on its own as a float curve
    /// with the importer's Position Error; the Rotation and Scale Errors play no part. The rule
    /// is the model importer's float reduction (crates/unbound-assets/src/model/curves.rs
    /// `reduce` with `float_within`), here on the converted curves matching
    /// <see cref="KeyframeReduction"/>: a curve the constant at its first value holds becomes two
    /// keys with that value and zero slopes (the Editor's two-key curves have equal ends);
    /// otherwise a key is dropped while the Hermite segment from the last kept key to the next one
    /// holds the curve; kept keys keep their slopes.
    /// Unmeasured: a humanoid oversampling above one (the conversion samples once a frame),
    /// clips of fifty frames and more (the probe's have 21; the segment limit is the generic
    /// reduction's, tests/projects/modelaxis) and other frame rates than 30.
    /// </summary>
    internal static class HumanClipReduction
    {
        /// <summary>The cubic Hermite segment between two keys at <paramref name="time"/>.</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static float Hermite(float t0, float v0, float slope0, float t1, float v1, float slope1, float time)
        {
            float dt = t1 - t0;
            float s = (time - t0) / dt;
            float s2 = s * s, s3 = s * s * s;
            float h00 = 2f * s3 - 3f * s2 + 1f;
            float h10 = s3 - 2f * s2 + s;
            float h01 = -2f * s3 + 3f * s2;
            float h11 = s3 - s2;
            return h00 * v0 + h10 * slope0 * dt + h01 * v1 + h11 * slope1 * dt;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static float EvaluateAt(float[] times, float[] values, float[] slopes, float time, ref int seg)
        {
            int n = values.Length;
            if (time <= times[0]) return values[0];
            if (time >= times[n - 1]) return values[n - 1];
            int i = seg;
            if ((uint)i >= (uint)(n - 1) || times[i] > time)
            {
                int low = 0, high = n;
                while (low < high)
                {
                    int middle = (low + high) >> 1;
                    if (times[middle] <= time) low = middle + 1;
                    else high = middle;
                }
                i = Math.Max(low, 1) - 1;
            }
            else
            {
                while (i + 1 < n - 1 && times[i + 1] <= time) i++;
            }
            seg = i;
            return Hermite(times[i], values[i], slopes[i], times[i + 1], values[i + 1], slopes[i + 1], time);
        }

        static bool Holds(
            float[] times, float[] values, float[] slopes,
            int from, float t0, float v0, float slope0,
            int last, float t1, float v1, float slope1,
            int firstBetween, bool limited, float step, float error)
        {
            float span = t1 - t0;
            if (limited && !(span < step * KeyframeReduction.MaxReducedFrames)) return false;
            int frames = (int)(span / step);
            int seg = from;
            for (int i = 0; i <= frames; i++)
            {
                float t = (float)i * step + t0;
                float curve = EvaluateAt(times, values, slopes, t, ref seg);
                float reduced = Hermite(t0, v0, slope0, t1, v1, slope1, t);
                if (!KeyframeReduction.Within(curve, reduced, error)) return false;
            }
            float previous = t0;
            seg = from;
            for (int k = firstBetween; k < last; k++)
            {
                float time = times[k];
                float mid = (previous + time) * 0.5f;
                float c1 = EvaluateAt(times, values, slopes, time, ref seg);
                if (!KeyframeReduction.Within(c1, Hermite(t0, v0, slope0, t1, v1, slope1, time), error))
                    return false;
                // Midpoint is <= time, so evaluate with a cursor starting at k - 1 (or from).
                int midSeg = Math.Max(from, k - 1);
                float c2 = EvaluateAt(times, values, slopes, mid, ref midSeg);
                if (!KeyframeReduction.Within(c2, Hermite(t0, v0, slope0, t1, v1, slope1, mid), error))
                    return false;
                previous = time;
            }
            float lastMid = (previous + times[last]) * 0.5f;
            int lastMidSeg = Math.Max(from, last - 1);
            float cLast = EvaluateAt(times, values, slopes, lastMid, ref lastMidSeg);
            return KeyframeReduction.Within(cLast, Hermite(t0, v0, slope0, t1, v1, slope1, lastMid), error);
        }

        /// <summary>The keys of a converted curve keyed at <paramref name="times"/> (one key a
        /// frame of <paramref name="step"/> seconds) with one slope a key: every key without a
        /// reducing compression (<paramref name="kept"/> null), else the keys
        /// <see cref="Reduce"/> keeps with <paramref name="error"/> (<paramref name="kept"/> is
        /// the scratch list of their indices); a flat curve's two keys both take its first value
        /// with zero slopes. Unweighted keys with the default 1/3 weights, as imported muscle keys
        /// report them (tests/projects/humanfirstpose); they evaluate as plain Hermite
        /// segments.</summary>
        internal static Keyframe[] Keys(float[] times, float[] values, float[] slopes, float step, float error, List<int> kept)
        {
            bool flat = kept != null && Reduce(times, values, slopes, step, error, kept);
            var keys = new Keyframe[kept?.Count ?? values.Length];
            for (int k = 0; k < keys.Length; k++)
            {
                int source = kept != null ? kept[k] : k;
                float slope = flat ? 0f : slopes[source];
                float value = flat ? values[0] : values[source];
                keys[k] = Key(times[source], value, slope);
            }
            return keys;
        }

        static Keyframe Key(float time, float value, float slope)
        {
            var key = new Keyframe(time, value, slope, slope, 1f / 3f, 1f / 3f);
            key.weightedMode = WeightedMode.None;
            return key;
        }

        /// <summary>Reduces a curve keyed at <paramref name="times"/> (one key a frame of
        /// <paramref name="step"/> seconds) with one slope a key (<see cref="KeyframeReduction"/>):
        /// fills <paramref name="kept"/> with the indices of the keys that stay. True when the
        /// constant at the first key's value holds the curve: its two keys then both take the
        /// first key's value with zero slopes. Operates directly on the arrays with a monotonic
        /// segment cursor and zero per-curve scratch allocations.</summary>
        internal static bool Reduce(float[] times, float[] values, float[] slopes, float step, float error, List<int> kept)
        {
            kept.Clear();
            int n = values.Length;
            if (n < 3 || !(step > 0f))
            {
                for (int i = 0; i < n; i++) kept.Add(i);
                return false;
            }
            kept.Add(0);
            if (Holds(times, values, slopes, 0, times[0], values[0], 0f, n - 1, times[n - 1], values[0], 0f, 0, false, step, error))
            {
                kept.Add(n - 1);
                return true;
            }
            int from = 0;
            for (int i = 1; i < n - 1;)
            {
                if (!float.IsFinite(slopes[i]) && !float.IsFinite(slopes[i + 1]))
                {
                    if (KeyframeReduction.Within(values[i], values[i + 1], error))
                    {
                        i++;
                        continue;
                    }
                    kept.Add(i);
                    kept.Add(i + 1);
                    from = i + 1;
                    i += 2;
                    continue;
                }
                int next = i + 1;
                if (!Holds(times, values, slopes, from, times[from], values[from], slopes[from], next, times[next], values[next], slopes[next], from + 1, true, step, error))
                {
                    kept.Add(i);
                    from = i;
                }
                i++;
            }
            if (from != n - 1) kept.Add(n - 1);
            return false;
        }
    }
}
