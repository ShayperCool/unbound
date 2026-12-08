using System;
using System.Collections;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>Weighted sums of sampled values per channel: what one layer (or one player) wants to
    /// write this frame. Object channels keep the value of the heaviest contribution.</summary>
    internal sealed class AnimationPose
    {
        internal float[] Value = Array.Empty<float>();
        internal float[] Weight = Array.Empty<float>();
        /// <summary>Weights of the states that do not animate a channel: Keep for motion states
        /// without write defaults (any channel), Fill for motion states with write defaults (the
        /// layer's channels) and for states without a motion and write defaults where the layer has
        /// no last value, Rest for states without a motion with write defaults (the layer's
        /// channels; see <see cref="PoseWriter.CombineLayers"/>).</summary>
        internal float[] Keep = Array.Empty<float>();
        internal float[] Fill = Array.Empty<float>();
        internal float[] Rest = Array.Empty<float>();
        internal Object[] Objects = Array.Empty<Object>();
        internal float[] ObjectWeight = Array.Empty<float>();
        /// <summary>The summed weight of the motions sampled, whatever channels they animate.</summary>
        internal float Total;

        /// <summary>Bindings may append channels during an animation callback after sampling.
        /// Keep the sampled values, held values and root-motion exclusions; new channels have
        /// no contribution in this sample.</summary>
        internal void Grow(int floats, int objects)
        {
            if (Value.Length < floats)
            {
                Array.Resize(ref Value, floats);
                Array.Resize(ref Weight, floats);
                Array.Resize(ref Keep, floats);
                Array.Resize(ref Fill, floats);
                Array.Resize(ref Rest, floats);
            }
            if (Objects.Length < objects)
            {
                Array.Resize(ref Objects, objects);
                Array.Resize(ref ObjectWeight, objects);
            }
        }

        internal void Reset(int floats, int objects)
        {
            Total = 0f;
            if (Value.Length < floats)
            {
                Value = new float[floats];
                Weight = new float[floats];
                Keep = new float[floats];
                Fill = new float[floats];
                Rest = new float[floats];
            }
            else
            {
                Array.Clear(Value, 0, floats);
                Array.Clear(Weight, 0, floats);
                Array.Clear(Keep, 0, floats);
                Array.Clear(Fill, 0, floats);
                Array.Clear(Rest, 0, floats);
            }
            if (Objects.Length < objects)
            {
                Objects = new Object[objects];
                ObjectWeight = new float[objects];
            }
            else
            {
                Array.Clear(Objects, 0, objects);
                Array.Clear(ObjectWeight, 0, objects);
            }
        }
    }

    /// <summary>One layer's pose and how it combines with the layers below it.</summary>
    internal struct LayerPose
    {
        internal AnimationPose AnimationPose;
        internal float Weight;
        /// <summary>Where an override layer's own values go when it is combined (null: nowhere).</summary>
        internal float[] Last;
        internal bool[] Held;
        internal bool Additive;
    }

    internal static class ClipSampling
    {
        /// <summary>The normalized time a clip reads at a time of <paramref name="seconds"/> on a clip
        /// of <paramref name="length"/>: seconds ÷ length rounded up to the next single (an exact
        /// quotient stays). Matches the Unity 6000.0.71f1 Editor, tests/projects/humanoid longState,
        /// longStateB (states) and longClipA/B (clip playables): at 2^14 cycles and more, where a
        /// single's step is a visible part of a cycle, the pose and the root motion sample the
        /// rounded-up time; below that it moves a time by at most one single's step.</summary>
        internal static float ClipNormalized(double seconds, float length)
        {
            if (!(length > 0f)) return (float)seconds;
            double x = seconds / length;
            float f = (float)x;
            return f < x ? MathF.BitIncrement(f) : f;
        }

        /// <summary>The normalized time a clip of a state reads at the state's
        /// <paramref name="normalized"/> time: the state's time in seconds on the clip (normalized ×
        /// length) in single precision, then <see cref="ClipNormalized"/> (tests/projects/humanoid
        /// longStateB, a clip of 2/3 s at 30000 cycles).</summary>
        internal static double StateClipNormalized(double normalized, float length) =>
            length > 0f ? ClipNormalized((float)normalized * length, length) : normalized;

        /// <summary>Adds the clip's values at <paramref name="time"/> (on the clip's own timeline) with
        /// a weight. <paramref name="mask"/>, when given, excludes channels (layer masks, mixing transforms).
        /// With a <paramref name="reference"/> pose (additive layers) the values are differences from it:
        /// v - reference, and for rotations reference⁻¹·q.
        /// <paramref name="loopPose"/>: the Animator's sampling, which applies the clip's loop pose.
        /// With <paramref name="goals"/>, a humanoid clip's body and IK goal curves go to it
        /// instead of the pose; the caller adds the body and the goals the clip's state blends
        /// (<see cref="Unbound.Runtime.Humanoid.HumanStateGoals"/>).</summary>
        internal static void Sample(BoundClip bound, float time, float weight, AnimationPose pose, bool[] mask = null, bool[] objectMask = null,
            float[] reference = null, bool loopPose = false, Unbound.Runtime.Humanoid.HumanStateGoals goals = null, bool rawQuaternions = false)
        {
            if (weight <= 0f) return;
            pose.Total += weight;
            var curves = bound.Clip.m_Curves;
            float phase = loopPose ? bound.Clip.LoopPosePhase(time) : -1f;
            var channels = bound.Float;
            int curveLimit = Math.Min(curves.Count, channels.Length);
            var cursors = bound.CurveCursors;
            if (cursors == null || cursors.Length < curveLimit)
                bound.CurveCursors = cursors = new int[curveLimit];
            var goalSlots = goals?.Slots(bound);
            var eulerRot = bound.EulerRotation;
            var stepped = bound.Stepped;
            var clip = bound.Clip;
            for (int i = 0; i < curveLimit; i++)
            {
                var curve = curves[i];
                if (curve.QuaternionStart && i + 3 < curves.Count)
                {
                    SampleQuaternion(bound, i, time, weight, pose, mask, reference, phase, rawQuaternions, cursors);
                    i += 3;
                    continue;
                }
                if (curve.EulerStart && eulerRot != null && i + 2 < curves.Count)
                {
                    int first = eulerRot[i];
                    if (first >= 0 && (mask == null || mask[first]))
                    {
                        var q = Quaternion.Euler(
                            clip.LoopPose(i, curve.Evaluate(time, ref cursors[i]), phase),
                            clip.LoopPose(i + 1, curves[i + 1].Evaluate(time, ref cursors[i + 1]), phase),
                            clip.LoopPose(i + 2, curves[i + 2].Evaluate(time, ref cursors[i + 2]), phase));
                        // Euler curves measure from the identity where the reference has no rotation.
                        if (reference != null) q = Difference(reference, first, first + 1, first + 2, first + 3, q.x, q.y, q.z, q.w, true);
                        AddQuaternion(pose, first, q.x, q.y, q.z, q.w, weight);
                    }
                    i += 2;
                    continue;
                }
                int ch = channels[i];
                if (ch < 0 || (mask != null && !mask[ch])) continue;
                // A discrete curve's value is an integer's bits: its last key's as they are.
                float value = stepped != null && stepped[i]
                    ? curve.EvaluateStepped(time, ref cursors[i])
                    : clip.LoopPose(i, curve.Evaluate(time, ref cursors[i]), phase);
                if (goalSlots != null && goalSlots[i] != BoundClip.NoSlot)
                {
                    if (goalSlots[i] >= 0) goals.Take(goalSlots[i], value);
                    else goals.TakeBody(BoundClip.BodySlot - goalSlots[i], value);
                    continue;
                }
                pose.Value[ch] += weight * (reference != null ? value - reference[ch] : value);
                pose.Weight[ch] += weight;
            }
            var objectCurves = clip.m_ObjectCurves;
            int objLimit = Math.Min(objectCurves.Count, bound.Object.Length);
            if (objLimit > 0)
            {
                var objCursors = bound.ObjectCursors;
                if (objCursors == null || objCursors.Length < objLimit)
                    bound.ObjectCursors = objCursors = new int[objLimit];
                for (int i = 0; i < objLimit; i++)
                {
                    int ch = bound.Object[i];
                    if (ch < 0 || (objectMask != null && !objectMask[ch])) continue;
                    if (weight > pose.ObjectWeight[ch])
                    {
                        pose.Objects[ch] = objectCurves[i].Evaluate(time, ref objCursors[i]);
                        pose.ObjectWeight[ch] = weight;
                    }
                }
            }
        }

        /// <summary>Evaluates only the curves of <paramref name="bound"/> targeting the root transform's
        /// position, rotation, or euler channels (avoids sampling every non-root bone curve for root motion).</summary>
        internal static (Vector3 Position, Quaternion Rotation) SampleRootPose(BoundClip bound, float time, int pos, int rot, int euler,
            out bool hasPos, out bool hasRot)
        {
            hasPos = false;
            hasRot = false;
            var entries = bound.GetRootCurves(pos, rot, euler);
            if (entries.Length == 0) return (Vector3.zero, Quaternion.identity);
            var curves = bound.Clip.m_Curves;
            var stepped = bound.Stepped;
            var hints = bound.RootHints;
            float px = 0f, py = 0f, pz = 0f, pw0 = 0f, pw1 = 0f, pw2 = 0f;
            float rx = 0f, ry = 0f, rz = 0f, rw = 0f, rwx = 0f;
            float ex = 0f, ey = 0f, ez = 0f, ew0 = 0f, ew1 = 0f, ew2 = 0f;
            for (int k = 0; k < entries.Length; k++)
            {
                var entry = entries[k];
                int i = entry.CurveIndex;
                int h = k * 4;
                if (entry.Kind == BoundClip.RootCurveKind.Quaternion)
                {
                    float x = curves[i].Evaluate(time, ref hints[h]);
                    float y = curves[i + 1].Evaluate(time, ref hints[h + 1]);
                    float z = curves[i + 2].Evaluate(time, ref hints[h + 2]);
                    float w = curves[i + 3].Evaluate(time, ref hints[h + 3]);
                    float m = MathF.Sqrt(x * x + y * y + z * z + w * w);
                    if (m < 1e-6f) continue;
                    x /= m; y /= m; z /= m; w /= m;
                    if (entry.Slot == 3)
                    {
                        float dot = rx * x + ry * y + rz * z + rw * w;
                        if (dot < 0f) { x = -x; y = -y; z = -z; w = -w; }
                        rx += x; ry += y; rz += z; rw += w;
                        rwx += 1f;
                    }
                    else
                    {
                        // Non-consecutive rotation channel fallback (rare).
                        int cx = bound.Float[i], cy = bound.Float[i + 1], cz = bound.Float[i + 2], cw = bound.Float[i + 3];
                        float dot = (cx == rot ? rx * x : 0f) + (cy == rot + 1 ? ry * y : 0f) + (cz == rot + 2 ? rz * z : 0f) + (cw == rot + 3 ? rw * w : 0f);
                        if (dot < 0f) { x = -x; y = -y; z = -z; w = -w; }
                        if (cx == rot) { rx += x; rwx += 1f; }
                        if (cy == rot + 1) ry += y;
                        if (cz == rot + 2) rz += z;
                        if (cw == rot + 3) rw += w;
                    }
                    continue;
                }
                if (entry.Kind == BoundClip.RootCurveKind.Euler)
                {
                    var q = Quaternion.Euler(
                        curves[i].Evaluate(time, ref hints[h]),
                        curves[i + 1].Evaluate(time, ref hints[h + 1]),
                        curves[i + 2].Evaluate(time, ref hints[h + 2]));
                    float dot = rx * q.x + ry * q.y + rz * q.z + rw * q.w;
                    if (dot < 0f) { q.x = -q.x; q.y = -q.y; q.z = -q.z; q.w = -q.w; }
                    rx += q.x; ry += q.y; rz += q.z; rw += q.w;
                    rwx += 1f;
                    continue;
                }
                float v = stepped != null && stepped[i]
                    ? curves[i].EvaluateStepped(time, ref hints[h])
                    : curves[i].Evaluate(time, ref hints[h]);
                switch (entry.Slot)
                {
                    case 0: px += v; pw0 += 1f; break;
                    case 1: py += v; pw1 += 1f; break;
                    case 2: pz += v; pw2 += 1f; break;
                    case 3: rx += v; rwx += 1f; break;
                    case 4: ry += v; break;
                    case 5: rz += v; break;
                    case 6: rw += v; break;
                    case 7: ex += v; ew0 += 1f; break;
                    case 8: ey += v; ew1 += 1f; break;
                    case 9: ez += v; ew2 += 1f; break;
                }
            }
            var p = Vector3.zero;
            if (pos >= 0 && pw0 > 0f)
            {
                hasPos = true;
                p = new Vector3(px / pw0, py / Math.Max(pw1, 1e-6f), pz / Math.Max(pw2, 1e-6f));
            }
            var r = Quaternion.identity;
            if (rot >= 0 && rwx > 0f)
            {
                hasRot = true;
                float n = MathF.Sqrt(rx * rx + ry * ry + rz * rz + rw * rw);
                r = n > 1e-6f ? new Quaternion(rx / n, ry / n, rz / n, rw / n) : Quaternion.identity;
            }
            else if (euler >= 0 && (ew0 > 0f || ew1 > 0f || ew2 > 0f))
            {
                r = Quaternion.Euler(
                    ew0 > 0f ? ex / ew0 : 0f,
                    ew1 > 0f ? ey / ew1 : 0f,
                    ew2 > 0f ? ez / ew2 : 0f);
            }
            return (p, r);
        }

        /// <summary>A humanoid clip is a whole human pose: the muscle and translation curves it
        /// lacks join <paramref name="pose"/> at rest (their default values) with the clip's
        /// weight, as if the clip had them, so the clip blends them towards rest wherever it
        /// blends (matches the Unity 6000.0.71f1 Editor, tests/projects/humanoid
        /// body.partialOverride and bodyGraph.layerPartial: an override layer of weight 0.5 whose
        /// clip has four muscle curves halves every other muscle of the layer below). Only for
        /// clips with a goal, muscle or translation curve (AnimationClip.humanMotion); a clip
        /// with body curves alone leaves the muscles as they are (unmeasured). The body and the
        /// IK goals are completed by their states
        /// (<see cref="Unbound.Runtime.Humanoid.HumanStateGoals"/>) or streams.</summary>
        internal static void CompleteHuman(BoundClip bound, AnimationBindings bindings, float weight, AnimationPose pose, bool[] mask = null)
        {
            if (weight <= 0f) return;
            var rest = bound.HumanRest(bindings);
            var defaults = bindings.Defaults;
            for (int i = 0; i < rest.Length; i++)
            {
                int ch = rest[i];
                if (ch >= pose.Weight.Length || (mask != null && !mask[ch])) continue;
                pose.Value[ch] += weight * defaults[ch];
                pose.Weight[ch] += weight;
            }
        }

        /// <summary>A rotation's four curves, normalized unless <paramref name="raw"/> (legacy
        /// Animation blends and differences the curves' values as they are: an additive state's
        /// rotation between two keys turns by less than the normalized difference, matches the Unity
        /// 6000.0.71f1 Editor, tests/projects/animpartial legacy.additive).</summary>
        static void SampleQuaternion(BoundClip bound, int first, float time, float weight, AnimationPose pose, bool[] mask, float[] reference, float phase,
            bool raw, int[] cursors)
        {
            var curves = bound.Clip.m_Curves;
            int cx = bound.Float[first], cy = bound.Float[first + 1], cz = bound.Float[first + 2], cw = bound.Float[first + 3];
            if (cx < 0 || cy < 0 || cz < 0 || cw < 0) return;
            if (mask != null && !mask[cx]) return;
            float x = curves[first].Evaluate(time, ref cursors[first]);
            float y = curves[first + 1].Evaluate(time, ref cursors[first + 1]);
            float z = curves[first + 2].Evaluate(time, ref cursors[first + 2]);
            float w = curves[first + 3].Evaluate(time, ref cursors[first + 3]);
            float m = MathF.Sqrt(x * x + y * y + z * z + w * w);
            if (m < 1e-6f) return;
            if (!raw) { x /= m; y /= m; z /= m; w /= m; }
            if (phase >= 0f)
            {
                var looped = bound.Clip.LoopPose(first, new Quaternion(x, y, z, w), phase);
                x = looped.x; y = looped.y; z = looped.z; w = looped.w;
            }
            if (reference != null)
            {
                var d = Difference(reference, cx, cy, cz, cw, x, y, z, w, false);
                x = d.x; y = d.y; z = d.z; w = d.w;
            }
            if (cy == cx + 1 && cz == cx + 2 && cw == cx + 3)
            {
                AddQuaternion(pose, cx, x, y, z, w, weight);
                return;
            }
            // Blend in the same hemisphere as what is accumulated already.
            float dot = pose.Value[cx] * x + pose.Value[cy] * y + pose.Value[cz] * z + pose.Value[cw] * w;
            if (dot < 0f) { x = -x; y = -y; z = -z; w = -w; }
            pose.Value[cx] += weight * x; pose.Weight[cx] += weight;
            pose.Value[cy] += weight * y; pose.Weight[cy] += weight;
            pose.Value[cz] += weight * z; pose.Weight[cz] += weight;
            pose.Value[cw] += weight * w; pose.Weight[cw] += weight;
        }

        /// <summary>r⁻¹·q for the reference rotation r in the given channels. A zero reference (the
        /// reference clip does not rotate the object) gives the zero quaternion, which leaves the
        /// object unrotated, or q for Euler curves when <paramref name="zeroIsIdentity"/>.</summary>
        static Quaternion Difference(float[] reference, int cx, int cy, int cz, int cw, float x, float y, float z, float w, bool zeroIsIdentity)
        {
            var r = new Quaternion(reference[cx], reference[cy], reference[cz], reference[cw]);
            float m = MathF.Sqrt(r.x * r.x + r.y * r.y + r.z * r.z + r.w * r.w);
            if (m < 1e-6f) return zeroIsIdentity ? new Quaternion(x, y, z, w) : new Quaternion(0f, 0f, 0f, 0f);
            r = new Quaternion(-r.x / m, -r.y / m, -r.z / m, r.w / m);
            return r * new Quaternion(x, y, z, w);
        }

        /// <summary>Adds a unit quaternion to four consecutive channels, in the hemisphere of what
        /// they hold already.</summary>
        static void AddQuaternion(AnimationPose pose, int c, float x, float y, float z, float w, float weight)
        {
            float dot = pose.Value[c] * x + pose.Value[c + 1] * y + pose.Value[c + 2] * z + pose.Value[c + 3] * w;
            if (dot < 0f) { x = -x; y = -y; z = -z; w = -w; }
            pose.Value[c] += weight * x; pose.Weight[c] += weight;
            pose.Value[c + 1] += weight * y; pose.Weight[c + 1] += weight;
            pose.Value[c + 2] += weight * z; pose.Weight[c + 2] += weight;
            pose.Value[c + 3] += weight * w; pose.Weight[c + 3] += weight;
        }

        /// <summary>The time on a clip's own curves for a normalized time of a state (already
        /// read through <see cref="StateClipNormalized"/>).</summary>
        internal static float ClipTime(AnimationClip clip, double normalized, bool loop)
        {
            float length = clip.length;
            double t = loop ? normalized - Math.Floor(normalized) : Math.Clamp(normalized, 0.0, 1.0);
            return clip.StartTime + (float)(t * length);
        }

        static readonly ConditionalWeakTable<GameObject, AnimationBindings> s_SampleBindings = new ConditionalWeakTable<GameObject, AnimationBindings>();
        [ThreadStatic] static Stack<AnimationPose> t_SamplePoses;
        [ThreadStatic] static Stack<LayerPose[]> t_SampleLayers;

        internal static void ClearDomainCaches() => s_SampleBindings.Clear();

        /// <summary>AnimationClip.SampleAnimation: the clip alone, at full weight.</summary>
        internal static void SampleOnce(AnimationClip clip, GameObject go, float time)
        {
            var bindings = s_SampleBindings.GetValue(go, g => new AnimationBindings(g, curvesOnly: true));
            var bound = bindings.Bind(clip);
            t_SamplePoses ??= new Stack<AnimationPose>();
            t_SampleLayers ??= new Stack<LayerPose[]>();
            var pose = t_SamplePoses.Count > 0 ? t_SamplePoses.Pop() : new AnimationPose();
            var layers = t_SampleLayers.Count > 0 ? t_SampleLayers.Pop() : new LayerPose[1];
            try
            {
                pose.Reset(bindings.FloatCount, bindings.ObjectCount);
                Sample(bound, clip.StartTime + time, 1f, pose);
                layers[0] = new LayerPose { AnimationPose = pose, Weight = 1f };
                PoseWriter.WriteLayers(bindings, layers, 1);
            }
            finally
            {
                layers[0] = default;
                Array.Clear(pose.Objects, 0, pose.Objects.Length);
                t_SampleLayers.Push(layers);
                t_SamplePoses.Push(pose);
            }
        }
    }

    /// <summary>Combines layer poses and writes the result to the animated objects.</summary>
    internal static class PoseWriter
    {
        /// <summary>Buffers of one write. Writing runs game code (OnEnable through SetActive,
        /// OnDidApplyAnimationProperties) that may evaluate animation again, so every write rents
        /// its own and computes all values before the first one is written.</summary>
        sealed class Scratch
        {
            internal float[] Current = Array.Empty<float>();
            internal float[] Result = Array.Empty<float>();
            internal float[] Kept = Array.Empty<float>();
            internal bool[] Touched = Array.Empty<bool>();
            /// <summary>Touched by the blend of the states (legacy: before additive states).</summary>
            internal bool[] Blended = Array.Empty<bool>();
            internal Object[] Objects = Array.Empty<Object>();
            internal bool[] ObjectTouched = Array.Empty<bool>();
            internal readonly List<MonoBehaviour> Scripts = new List<MonoBehaviour>();

            internal void Ensure(int floats, int objects)
            {
                if (Current.Length < floats)
                {
                    int size = Math.Max(floats, 64);
                    Current = new float[size];
                    Result = new float[size];
                    Kept = new float[size];
                    Touched = new bool[size];
                    Blended = new bool[size];
                }
                if (Objects.Length < objects)
                {
                    int size = Math.Max(objects, 8);
                    Objects = new Object[size];
                    ObjectTouched = new bool[size];
                }
                Array.Clear(Touched, 0, floats);
                Array.Clear(ObjectTouched, 0, objects);
            }
        }

        [ThreadStatic] static Stack<Scratch> t_Free;

        static Scratch Rent(AnimationBindings b)
        {
            t_Free ??= new Stack<Scratch>();
            var s = t_Free.Count > 0 ? t_Free.Pop() : new Scratch();
            s.Ensure(b.FloatCount, b.ObjectCount);
            return s;
        }

        static void Return(Scratch s)
        {
            Array.Clear(s.Objects, 0, s.Objects.Length);
            s.Scripts.Clear();
            t_Free.Push(s);
        }

        /// <summary>
        /// The Animator's rule: layers apply in order over the current values (see <see cref="CombineLayers"/>).
        /// </summary>
        /// <summary>Writes the layers over the current values. With <paramref name="written"/>, what
        /// states without write defaults keep is the value it holds (where <paramref name="held"/>)
        /// instead of the current one, and it receives what is written. With
        /// <paramref name="humanBodyInRootMotion"/>, additive layers leave a humanoid body's curves to
        /// the root motion pass and with <paramref name="placedGoals"/> the body's and the IK
        /// goals' rotations combine as rotations (see <see cref="CombineLayers"/>). With
        /// <paramref name="skipTransforms"/>, Transforms and humanoid curves are left as they are
        /// (an Animator culled by CullUpdateTransforms), except <paramref name="rootDuringCull"/>
        /// when an attached controller restores its output-bound root pose. With <paramref name="stream"/>, captures
        /// the same composed result and bookkeeping without writing the scene.</summary>
        internal static void WriteLayers(AnimationBindings b, LayerPose[] layers, int count, float[] written = null, bool[] held = null,
            bool humanBodyInRootMotion = false, bool skipTransforms = false, Unbound.Runtime.Playables.AnimStream stream = null,
            Transform rootDuringCull = null, bool placedGoals = false)
        {
            var s = Rent(b);
            try
            {
                int n = b.FloatCount;
                var touched = s.Touched;
                var needsCurrent = s.Blended;
                Array.Clear(needsCurrent, 0, n);
                bool anyNeedsCurrent = false;
                if (count == 1)
                {
                    var p0 = layers[0].AnimationPose;
                    var w0 = p0.Weight;
                    var k0 = p0.Keep;
                    var f0 = p0.Fill;
                    var r0 = p0.Rest;
                    for (int c = 0; c < n; c++)
                    {
                        float k = k0[c];
                        if (k > 0f)
                        {
                            touched[c] = true;
                            if (written == null || c >= held.Length || !held[c])
                            {
                                needsCurrent[c] = true;
                                anyNeedsCurrent = true;
                            }
                        }
                        else if (w0[c] > 0f || f0[c] > 0f || r0[c] > 0f)
                        {
                            touched[c] = true;
                        }
                    }
                }
                else
                {
                    for (int c = 0; c < n; c++)
                    {
                        bool t = false;
                        bool keep = false;
                        for (int l = 0; l < count; l++)
                        {
                            var p = layers[l].AnimationPose;
                            if (p.Keep[c] > 0f) { t = true; keep = true; }
                            else if (p.Weight[c] > 0f || p.Fill[c] > 0f || p.Rest[c] > 0f) t = true;
                        }
                        touched[c] = t;
                        if (keep && (written == null || c >= held.Length || !held[c]))
                        {
                            needsCurrent[c] = true;
                            anyNeedsCurrent = true;
                        }
                    }
                }
                ReadCurrentForLayers(b, s, anyNeedsCurrent);
                Array.Copy(s.Current, s.Result, n);
                float[] kept = null;
                if (written != null)
                {
                    kept = s.Kept;
                    int heldLen = held.Length;
                    for (int c = 0; c < n; c++) kept[c] = c < heldLen && held[c] ? written[c] : s.Current[c];
                }
                CombineLayers(b, layers, count, s.Result, null, overDefaults: true, kept, humanBodyInRootMotion, placedGoals);
                if (written != null)
                {
                    for (int c = 0; c < n && c < written.Length; c++)
                    {
                        if (!touched[c]) continue;
                        written[c] = s.Result[c];
                        held[c] = true;
                    }
                }
                for (int c = 0; c < b.ObjectCount; c++)
                {
                    for (int l = count - 1; l >= 0; l--)
                    {
                        if (layers[l].AnimationPose.ObjectWeight[c] > 0f && layers[l].Weight > 0f)
                        {
                            s.Objects[c] = layers[l].AnimationPose.Objects[c];
                            s.ObjectTouched[c] = true;
                            break;
                        }
                    }
                }
                if (stream == null) Write(b, s, skipTransforms, rootDuringCull);
                else
                {
                    Array.Copy(s.Result, stream.Values, n);
                    Array.Copy(s.Touched, stream.Animated, n);
                    Array.Copy(s.Objects, stream.Objects, b.ObjectCount);
                    Array.Copy(s.ObjectTouched, stream.ObjectAnimated, b.ObjectCount);
                }
            }
            finally
            {
                Return(s);
            }
        }

        /// <summary>
        /// Combines layer poses in place of <paramref name="values"/> (the current values), for the
        /// channels a layer pose has weight in (marked in <paramref name="animated"/> when given).
        /// Each layer applies over the result of the layers below it; where none of them writes, over
        /// the default values (<paramref name="overDefaults"/>, else over <paramref name="values"/>).
        /// Within an override layer, the states that do not animate a channel complete its weighted
        /// sum: motion states without write defaults (for any channel of the controller) with the
        /// value below, or where no layer below writes it the value the Animator last wrote
        /// (<paramref name="kept"/>, else the current value); motion states with
        /// write defaults (for the layer's channels), and states without a motion and write defaults
        /// where the layer has no last value, with the default value while another state has the
        /// channel. The rest up to full weight is the value below, which the layer does not keep as
        /// its own. The layer then blends over the value below by its weight, rotations normalized
        /// first unless the rest completed them.
        /// An additive layer's pose holds differences from its clips' reference poses; what a motion
        /// does not animate counts as no difference (a zero quaternion for rotations, so that their
        /// normalized sum leaves it out). Positions, scales and floats add weight × difference,
        /// rotations multiply by the normalized difference whose vector part is scaled by the layer
        /// weight times the weight of the motions sampled (<see cref="AdditiveRotation"/>). With
        /// <paramref name="humanBodyInRootMotion"/>, a humanoid body's curves (RootT, RootQ) take no
        /// additive differences here: the Animator's root motion pass composes them onto the body
        /// (<see cref="Unbound.Runtime.Humanoid.HumanRootMotion.AdditiveBody"/>). With
        /// <paramref name="placedGoals"/>, the poses hold humanoid bodies and IK goals that their
        /// states wrote whole, every curve of a body or goal with one weight
        /// (<see cref="Unbound.Runtime.Humanoid.HumanStateGoals"/>): the body's and a goal's
        /// rotation combine as rotations. Without, each of their curves combines on its own.
        /// </summary>
        internal static void CombineLayers(AnimationBindings b, LayerPose[] layers, int count, float[] values, bool[] animated, bool overDefaults,
            float[] kept = null, bool humanBodyInRootMotion = false, bool placedGoals = false)
        {
            int n = Math.Min(b.FloatCount, values.Length);
            for (int c = 0; c < n; c++)
            {
                var owner = b.FloatOwner[c];
                // A humanoid body's and a placed IK goal's rotation blend as rotations too
                // (6000.0.71f1, tests/projects/humanoid goals.override*, body.negOverride,
                // body.partialOverride: an override layer turns the body and the goals of the
                // layers below towards its own by its weight).
                if (owner != null && c + 3 < n
                    && (owner.IsQuaternion && owner.First == c && owner.Width == 4
                        || placedGoals && owner.HumanCurve >= 0 && b.HumanRotationStart(c)))
                {
                    CombineRotation(b, layers, count, values, animated, c, overDefaults, kept, skipAdditive: humanBodyInRootMotion && owner.HumanBody);
                    c += 3;
                    continue;
                }
                float current = kept != null ? kept[c] : values[c], r = overDefaults ? b.Defaults[c] : values[c];
                bool any = false, written = false;
                for (int l = 0; l < count; l++)
                {
                    var layer = layers[l];
                    var pose = layer.AnimationPose;
                    float w = pose.Weight[c], keep = pose.Keep[c];
                    if (w <= 0f && keep <= 0f && pose.Fill[c] <= 0f && pose.Rest[c] <= 0f) continue;
                    any = true;
                    float lw = layer.Weight;
                    if (lw <= 0f) continue;
                    float v = pose.Value[c];
                    if (layer.Additive)
                    {
                        // A humanoid body's differences compose in the root motion pass.
                        if (humanBodyInRootMotion && owner != null && owner.HumanBody) continue;
                        r += lw * v;
                        written = true;
                        continue;
                    }
                    float fill = w > 0f || keep > 0f ? pose.Fill[c] : 0f;
                    v += keep * (written ? r : current) + fill * b.Defaults[c];
                    w += keep + fill;
                    float lv = w >= 1f ? v / w : v + (1f - w) * r;
                    // Only the value below: the layer has no value of its own to keep.
                    bool own = w > 0f || pose.Rest[c] > 0f;
                    if (own && layer.Last != null && c < layer.Last.Length) { layer.Last[c] = lv; layer.Held[c] = true; }
                    r = lw >= 1f ? lv : r + (lv - r) * lw;
                    written = true;
                }
                if (!any) continue;
                values[c] = r;
                if (animated != null) animated[c] = true;
            }
        }

        /// <summary>An additive pose's rotation difference at a weight: the normalized sum, its vector
        /// part scaled by the weight times the pose's motion weight, normalized again. False for a
        /// zero difference.</summary>
        internal static bool AdditiveRotation(AnimationPose pose, int c, float weight, out Quaternion d)
        {
            float dx = pose.Value[c], dy = pose.Value[c + 1], dz = pose.Value[c + 2], dw = pose.Value[c + 3];
            float dm = MathF.Sqrt(dx * dx + dy * dy + dz * dz + dw * dw);
            if (dm < 1e-6f) { d = default; return false; }
            float s = weight * pose.Total / dm;
            dx *= s; dy *= s; dz *= s; dw /= dm;
            dm = MathF.Sqrt(dx * dx + dy * dy + dz * dz + dw * dw);
            d = new Quaternion(dx / dm, dy / dm, dz / dm, dw / dm);
            return true;
        }

        static Quaternion Normalized(float x, float y, float z, float w)
        {
            float m = MathF.Sqrt(x * x + y * y + z * z + w * w);
            return m < 1e-6f ? new Quaternion(0f, 0f, 0f, 0f) : new Quaternion(x / m, y / m, z / m, w / m);
        }

        /// <summary>Adds a part of a layer's weight to its rotation sum: <paramref name="q"/> in
        /// the sum's hemisphere, times the part.</summary>
        static void Complete(ref float x, ref float y, ref float z, ref float qw, ref float w, float part, Quaternion q)
        {
            if (part <= 0f) return;
            float k = x * q.x + y * q.y + z * q.z + qw * q.w < 0f ? -part : part;
            x += k * q.x; y += k * q.y; z += k * q.z; qw += k * q.w;
            w += part;
        }

        static void CombineRotation(AnimationBindings b, LayerPose[] layers, int count, float[] values, bool[] animated, int c, bool overDefaults,
            float[] kept, bool skipAdditive = false)
        {
            var k0 = kept ?? values;
            var current = new Quaternion(k0[c], k0[c + 1], k0[c + 2], k0[c + 3]);
            var src = overDefaults ? b.Defaults : values;
            var r = Normalized(src[c], src[c + 1], src[c + 2], src[c + 3]);
            var defaults = new Quaternion(b.Defaults[c], b.Defaults[c + 1], b.Defaults[c + 2], b.Defaults[c + 3]);
            bool any = false, written = false;
            for (int l = 0; l < count; l++)
            {
                var layer = layers[l];
                var pose = layer.AnimationPose;
                float w = pose.Weight[c], keep = pose.Keep[c];
                if (w <= 0f && keep <= 0f && pose.Fill[c] <= 0f && pose.Rest[c] <= 0f) continue;
                any = true;
                float lw = layer.Weight;
                if (lw <= 0f) continue;
                if (layer.Additive)
                {
                    // A humanoid body's differences compose in the root motion pass.
                    if (skipAdditive) continue;
                    written = true;
                    if (!AdditiveRotation(pose, c, lw, out var d)) { r = new Quaternion(0f, 0f, 0f, 0f); continue; }
                    if (r.x * r.x + r.y * r.y + r.z * r.z + r.w * r.w < 1e-12f) continue;
                    r = Normalized(r.x, r.y, r.z, r.w) * d;
                    continue;
                }
                // The layer's own rotation: its states' sum completed to full weight, normalized.
                float x = pose.Value[c], y = pose.Value[c + 1], z = pose.Value[c + 2], qw = pose.Value[c + 3];
                float fill = w > 0f || keep > 0f ? pose.Fill[c] : 0f;
                Complete(ref x, ref y, ref z, ref qw, ref w, keep, written ? r : current);
                Complete(ref x, ref y, ref z, ref qw, ref w, fill, defaults);
                written = true;
                bool partial = w < 1f;
                if (partial)
                {
                    float f = (x * r.x + y * r.y + z * r.z + qw * r.w < 0f ? -1f : 1f) * (1f - w);
                    x += f * r.x; y += f * r.y; z += f * r.z; qw += f * r.w;
                }
                var lv = Normalized(x, y, z, qw);
                if ((w > 0f || pose.Rest[c] > 0f) && layer.Last != null && c + 3 < layer.Last.Length)
                {
                    layer.Last[c] = lv.x; layer.Last[c + 1] = lv.y; layer.Last[c + 2] = lv.z; layer.Last[c + 3] = lv.w;
                    for (int i = 0; i < 4; i++) layer.Held[c + i] = true;
                }
                if (lw >= 1f || r.x * r.x + r.y * r.y + r.z * r.z + r.w * r.w < 1e-12f) { r = lv; continue; }
                // Completed with the value below, the sum blends over it unnormalized: one
                // normalization of below·(1 - weight·w) + weight·sum (measured in a transition
                // to a state without a motion with write defaults, at half layer weight).
                if (partial) lv = new Quaternion(x, y, z, qw);
                if (QuaternionMath.Dot(r, lv) < 0f) lv = new Quaternion(-lv.x, -lv.y, -lv.z, -lv.w);
                r = Normalized(r.x + (lv.x - r.x) * lw, r.y + (lv.y - r.y) * lw, r.z + (lv.z - r.z) * lw, r.w + (lv.w - r.w) * lw);
            }
            if (!any) return;
            // A zero quaternion (a difference from a missing reference rotation) leaves the object unrotated.
            if (r.x * r.x + r.y * r.y + r.z * r.z + r.w * r.w < 1e-12f) r = Quaternion.identity;
            values[c] = r.x; values[c + 1] = r.y; values[c + 2] = r.z; values[c + 3] = r.w;
            if (animated != null) for (int i = 0; i < 4; i++) animated[c + i] = true;
        }

        /// <summary>
        /// The legacy Animation rule, per channel, over the states that animate it (layer poses
        /// hold their states' weighted sums, highest layer first): a layer's states share what the
        /// layers above leave, its sum counting as at most 1 (remaining × w / max(sum, 1) each), and
        /// leave the rest times (1 − sum) to the layers below; the result is the sum of the shares
        /// normalized to full weight. A channel no state animates is not written. Additive states
        /// then add their differences from their clips' first keys to the result (or to the current
        /// value), by their weight up to 1, on a Transform's position, rotation and scale only:
        /// rotations by the difference turned towards the identity by the weight. (Matches the
        /// Unity 6000.0.71f1 Editor, tests/projects/animpartial legacy.*.)
        /// </summary>
        internal static void WriteLegacy(AnimationBindings b, AnimationPose[] layersHighFirst, int count,
            List<(AnimationPose Pose, float Weight)> additives)
        {
            var s = Rent(b);
            try
            {
                int n = b.FloatCount;
                Array.Clear(s.Blended, 0, n);
                for (int c = 0; c < n; c++)
                {
                    var owner = b.FloatOwner[c];
                    if (owner != null && owner.IsQuaternion && owner.First == c && owner.Width == 4 && c + 3 < n)
                    {
                        LegacyRotation(layersHighFirst, count, s, c);
                        c += 3;
                        continue;
                    }
                    float remaining = 1f, acc = 0f, total = 0f;
                    for (int l = 0; l < count && remaining > 0f; l++)
                    {
                        float w = layersHighFirst[l].Weight[c];
                        if (w <= 0f) continue;
                        float share = remaining / Math.Max(w, 1f);
                        acc += layersHighFirst[l].Value[c] * share;
                        total += w * share;
                        remaining = Math.Max(0f, remaining - w * remaining);
                    }
                    if (!(total > AnimationState.WeightEpsilon)) continue;
                    s.Result[c] = acc / total;
                    s.Touched[c] = s.Blended[c] = true;
                }
                for (int c = 0; c < b.ObjectCount; c++)
                {
                    for (int l = 0; l < count; l++)
                    {
                        if (layersHighFirst[l].ObjectWeight[c] > 0f)
                        {
                            s.Objects[c] = layersHighFirst[l].Objects[c];
                            s.ObjectTouched[c] = true;
                            break;
                        }
                    }
                }
                // The additive states' channels start from the blend or the current value.
                foreach (var (pose, _) in additives)
                    for (int c = 0; c < n; c++)
                        if (pose.Weight[c] > 0f && b.FloatOwner[c] is { IsTransformTrs: true } trs)
                            for (int i = 0; i < trs.Width; i++) s.Touched[trs.First + i] = true;
                ReadCurrent(b, s);
                for (int c = 0; c < n; c++)
                    if (s.Touched[c] && !s.Blended[c]) s.Result[c] = s.Current[c];
                foreach (var (pose, weight) in additives) AddLegacyAdditive(b, s, pose, weight);
                Write(b, s);
            }
            finally
            {
                Return(s);
            }
        }

        /// <summary><see cref="WriteLegacy"/> for a rotation's four channels: the layers' weighted
        /// quaternion sums (each in the hemisphere of the sum so far), normalized.</summary>
        static void LegacyRotation(AnimationPose[] layersHighFirst, int count, Scratch s, int c)
        {
            float remaining = 1f, total = 0f, x = 0f, y = 0f, z = 0f, w = 0f;
            for (int l = 0; l < count && remaining > 0f; l++)
            {
                var pose = layersHighFirst[l];
                float lw = pose.Weight[c];
                if (lw <= 0f) continue;
                float share = remaining / Math.Max(lw, 1f);
                float qx = pose.Value[c], qy = pose.Value[c + 1], qz = pose.Value[c + 2], qw = pose.Value[c + 3];
                if (x * qx + y * qy + z * qz + w * qw < 0f) share = -share;
                x += qx * share; y += qy * share; z += qz * share; w += qw * share;
                total += lw * Math.Abs(share);
                remaining = Math.Max(0f, remaining - lw * remaining);
            }
            if (!(total > AnimationState.WeightEpsilon)) return;
            float m = MathF.Sqrt(x * x + y * y + z * z + w * w);
            if (m < 1e-6f) return;
            s.Result[c] = x / m; s.Result[c + 1] = y / m; s.Result[c + 2] = z / m; s.Result[c + 3] = w / m;
            for (int i = 0; i < 4; i++) s.Touched[c + i] = s.Blended[c + i] = true;
        }

        /// <summary>Adds one legacy additive state's differences (<paramref name="pose"/>, sampled at
        /// weight 1 against its clip's first keys) to a Transform's position, rotation and scale.</summary>
        static void AddLegacyAdditive(AnimationBindings b, Scratch s, AnimationPose pose, float weight)
        {
            int n = b.FloatCount;
            for (int c = 0; c < n; c++)
            {
                if (!(pose.Weight[c] > 0f) || b.FloatOwner[c] is not { IsTransformTrs: true } owner) continue;
                if (owner.IsQuaternion && owner.First == c && owner.Width == 4 && c + 3 < n)
                {
                    var current = new Quaternion(s.Result[c], s.Result[c + 1], s.Result[c + 2], s.Result[c + 3]);
                    float dx = pose.Value[c], dy = pose.Value[c + 1], dz = pose.Value[c + 2], dw = pose.Value[c + 3];
                    if (dw < 0f) { dx = -dx; dy = -dy; dz = -dz; dw = -dw; }
                    float qx = dx * weight, qy = dy * weight, qz = dz * weight, qw = 1f + (dw - 1f) * weight;
                    float m = MathF.Sqrt(qx * qx + qy * qy + qz * qz + qw * qw);
                    if (m < 1e-6f) { c += 3; continue; }
                    var r = current * new Quaternion(qx / m, qy / m, qz / m, qw / m);
                    s.Result[c] = r.x; s.Result[c + 1] = r.y; s.Result[c + 2] = r.z; s.Result[c + 3] = r.w;
                    c += 3;
                    continue;
                }
                if (owner.IsQuaternion) continue;
                s.Result[c] += weight * pose.Value[c];
            }
        }

        /// <summary>Writes the channels an animation stream animates (playable outputs): their
        /// values as they are, the other channels of their properties as they were. With
        /// <paramref name="onlyRoot"/> only that Transform's channels, with <paramref name="skipRoot"/>
        /// all but its channels; with <paramref name="skipTransforms"/> no Transform or humanoid
        /// curve.</summary>
        internal static void WriteStream(AnimationBindings b, float[] values, bool[] animated, Object[] objects, bool[] objectAnimated,
            Transform onlyRoot = null, Transform skipRoot = null, bool skipTransforms = false) =>
            WriteStream(b, values, animated, Math.Min(b.FloatCount, values.Length), objects, objectAnimated,
                Math.Min(b.ObjectCount, objects.Length), onlyRoot, skipRoot, skipTransforms);

        /// <summary><see cref="WriteStream(AnimationBindings, float[], bool[], Object[], bool[], Transform, Transform, bool)"/>
        /// for a stream's own channels (bindings added since it was composed stay as they are).</summary>
        internal static void WriteStream(Unbound.Runtime.Playables.AnimStream stream, Transform onlyRoot = null, Transform skipRoot = null,
            bool skipTransforms = false)
        {
            var b = stream.Bindings;
            WriteStream(b, stream.Values, stream.Animated, Math.Min(stream.FloatCount, b.FloatCount),
                stream.Objects, stream.ObjectAnimated, Math.Min(stream.ObjectCount, b.ObjectCount), onlyRoot, skipRoot, skipTransforms);
            // Generic Euler root curves blend in quaternion space across mixers/offsets; write the
            // quaternion-blended root rotation when the root is written without a quaternion channel.
            if (!skipTransforms && Compat.AnimationStreamVelocityWrites && stream.HasRootPoseRotation && b.Root != null)
            {
                var root = b.Root.transform;
                if ((onlyRoot == null || ReferenceEquals(onlyRoot, root))
                    && (skipRoot == null || !ReferenceEquals(skipRoot, root)))
                {
                    int rot = b.ChannelOf(root, "rotation");
                    int euler = b.ChannelOf(root, "euler");
                    bool rotWritten = rot >= 0 && rot + 3 < stream.FloatCount && stream.Animated[rot];
                    bool eulerWritten = euler >= 0 && euler + 2 < stream.FloatCount
                        && (stream.Animated[euler] || stream.Animated[euler + 1] || stream.Animated[euler + 2]);
                    if (!rotWritten && eulerWritten) root.localRotation = stream.RootPoseRotation;
                }
            }
        }

        static void WriteStream(AnimationBindings b, float[] values, bool[] animated, int n, Object[] objects, bool[] objectAnimated, int m,
            Transform onlyRoot, Transform skipRoot, bool skipTransforms)
        {
            if (onlyRoot != null && skipRoot == null)
            {
                WriteStreamOnlyRoot(b, values, animated, n, objects, objectAnimated, m, onlyRoot, skipTransforms);
                return;
            }
            var s = Rent(b);
            try
            {
                Array.Copy(animated, s.Touched, n);
                Array.Copy(values, s.Result, n);
                if (m > 0)
                {
                    Array.Copy(objectAnimated, s.ObjectTouched, m);
                    Array.Copy(objects, s.Objects, m);
                }
                if (onlyRoot != null || skipRoot != null)
                {
                    var groups = b.Groups;
                    for (int k = 0; k < groups.Count; k++)
                    {
                        var group = groups[k];
                        if ((onlyRoot == null || ReferenceEquals(group.Target, onlyRoot))
                            && (skipRoot == null || !ReferenceEquals(group.Target, skipRoot))) continue;
                        if (group.IsObject) { if (group.First < m) s.ObjectTouched[group.First] = false; }
                        else
                        {
                            int end = Math.Min(group.First + group.Width, n);
                            for (int c = group.First; c < end; c++) s.Touched[c] = false;
                        }
                    }
                }
                ReadCurrentPartialOnly(b, s, skipTransforms);
                Write(b, s, skipTransforms);
            }
            finally
            {
                Return(s);
            }
        }

        static void WriteStreamOnlyRoot(AnimationBindings b, float[] values, bool[] animated, int n, Object[] objects, bool[] objectAnimated, int m,
            Transform onlyRoot, bool skipTransforms)
        {
            var rootGroups = b.GroupsForTarget(onlyRoot);
            if (rootGroups.Length == 0) return;
            if (skipTransforms) return; // onlyRoot is a Transform, skipped when skipTransforms is set
            bool anyGroup = false;
            for (int k = 0; k < rootGroups.Length; k++)
            {
                var g = rootGroups[k];
                if (!g.Alive) continue;
                if (g.IsObject)
                {
                    if (g.First < m && objectAnimated[g.First]) { anyGroup = true; break; }
                }
                else
                {
                    int end = Math.Min(g.First + g.Width, n);
                    for (int c = g.First; c < end; c++)
                        if (animated[c]) { anyGroup = true; break; }
                    if (anyGroup) break;
                }
            }
            if (!anyGroup) return;
            var s = Rent(b);
            try
            {
                // Snapshot current values only for partially-touched root groups.
                for (int k = 0; k < rootGroups.Length; k++)
                {
                    var g = rootGroups[k];
                    if (g.IsObject || !g.Alive) continue;
                    int end = Math.Min(g.First + g.Width, n);
                    bool any = false, all = end == g.First + g.Width;
                    for (int c = g.First; c < end; c++)
                    {
                        if (animated[c]) any = true;
                        else all = false;
                    }
                    if (!any || all) continue;
                    try { g.Read(s.Current, g.First); }
                    catch (Exception e) { Debug.LogException(e); }
                }
                using var physics = AnimatedPhysicsWrites.Begin(b.Owner);
                for (int k = 0; k < rootGroups.Length; k++)
                {
                    var g = rootGroups[k];
                    if (!g.Alive) continue;
                    try
                    {
                        bool changed;
                        if (g.IsObject)
                        {
                            if (g.First >= m || !objectAnimated[g.First]) continue;
                            changed = g.WriteObject(objects[g.First]);
                        }
                        else
                        {
                            int end = Math.Min(g.First + g.Width, n);
                            bool any = false;
                            for (int c = g.First; c < end; c++)
                            {
                                if (animated[c])
                                {
                                    s.Current[c] = values[c];
                                    any = true;
                                }
                            }
                            if (!any) continue;
                            changed = g.Write(s.Current, g.First);
                        }
                        if (changed && g.Script != null && !IdentityLists.Contains(s.Scripts, g.Script)) s.Scripts.Add(g.Script);
                    }
                    catch (Exception e) { Debug.LogException(e); }
                }
                NotifyScripts(s.Scripts);
            }
            finally
            {
                Return(s);
            }
        }

        /// <summary>Current values of every group with a touched channel (also the base of what is written).</summary>
        static void ReadCurrent(AnimationBindings b, Scratch s)
        {
            var groups = b.Groups;
            for (int k = 0; k < groups.Count; k++)
            {
                var g = groups[k];
                if (g.IsObject || !AnyTouched(g, s.Touched) || !g.Alive) continue;
                try { g.Read(s.Current, g.First); }
                catch (Exception e) { Debug.LogException(e); }
            }
        }

        /// <summary>Reads current values for WriteLayers: skips groups where every channel is touched
        /// and no channel needs the unheld current value (overDefaults overwrites all channels).</summary>
        static void ReadCurrentForLayers(AnimationBindings b, Scratch s, bool anyNeedsCurrent)
        {
            var groups = b.Groups;
            var touched = s.Touched;
            var needsCurrent = s.Blended;
            for (int k = 0; k < groups.Count; k++)
            {
                var g = groups[k];
                if (g.IsObject || !g.Alive) continue;
                int first = g.First, width = g.Width;
                bool any = false, all = true, need = false;
                for (int i = 0; i < width; i++)
                {
                    int c = first + i;
                    if (touched[c]) any = true;
                    else all = false;
                    if (anyNeedsCurrent && needsCurrent[c]) need = true;
                }
                if (!any || (all && !need)) continue;
                try { g.Read(s.Current, first); }
                catch (Exception e) { Debug.LogException(e); }
            }
        }

        /// <summary>Reads current values for WriteStream: only partially-touched groups need their
        /// untouched channels preserved; fully-touched groups overwrite every channel before Write.</summary>
        static void ReadCurrentPartialOnly(AnimationBindings b, Scratch s, bool skipTransforms)
        {
            var groups = b.Groups;
            var touched = s.Touched;
            for (int k = 0; k < groups.Count; k++)
            {
                var g = groups[k];
                if (g.IsObject || !g.Alive) continue;
                if (skipTransforms && (g.Target is Transform || g is SkeletonGroup || g.HumanCurve >= 0)) continue;
                int first = g.First, width = g.Width;
                if (width <= 1) continue; // width-1 touched group overwrites its only channel
                bool any = false, all = true;
                for (int i = 0; i < width; i++)
                {
                    if (touched[first + i]) any = true;
                    else all = false;
                }
                if (!any || all) continue;
                try { g.Read(s.Current, first); }
                catch (Exception e) { Debug.LogException(e); }
            }
        }

        static bool AnyTouched(PropertyGroup g, bool[] touched)
        {
            for (int i = 0; i < g.Width; i++)
                if (touched[g.First + i]) return true;
            return false;
        }

        static void Write(AnimationBindings b, Scratch s, bool skipTransforms = false, Transform rootDuringCull = null)
        {
            using var physics = AnimatedPhysicsWrites.Begin(b.Owner);
            // The group list may grow (it is only appended to) while game code runs: iterate
            // what exists now.
            var groups = b.Groups;
            int count = groups.Count;
            for (int k = 0; k < count; k++)
            {
                var g = groups[k];
                if (!g.Alive || skipTransforms && ((g.Target is Transform && !ReferenceEquals(g.Target, rootDuringCull)) || g is SkeletonGroup || g.HumanCurve >= 0)) continue;
                try
                {
                    bool changed;
                    if (g.IsObject)
                    {
                        if (!s.ObjectTouched[g.First]) continue;
                        changed = g.WriteObject(s.Objects[g.First]);
                    }
                    else
                    {
                        if (!AnyTouched(g, s.Touched)) continue;
                        for (int i = 0; i < g.Width; i++)
                            if (s.Touched[g.First + i]) s.Current[g.First + i] = s.Result[g.First + i];
                        changed = g.Write(s.Current, g.First);
                    }
                    if (changed && g.Script != null && !IdentityLists.Contains(s.Scripts, g.Script)) s.Scripts.Add(g.Script);
                }
                catch (Exception e)
                {
                    Debug.LogException(e);
                }
            }
            b.Skeleton?.Apply();
            NotifyScripts(s.Scripts);
        }

        static readonly ConcurrentDictionary<Type, MethodInfo> s_DidApply = new ConcurrentDictionary<Type, MethodInfo>();

        internal static void ClearDomainCaches()
        {
            s_DidApply.Clear();
            FieldGroup.ClearDomainCaches();
        }

        /// <summary>Scripts whose fields animation changed get OnDidApplyAnimationProperties, as in
        /// Unity (uGUI graphics mark themselves dirty there).</summary>
        // A callback can write animation again reentrantly: each call copies into its own list.
        static readonly Stack<List<MonoBehaviour>> s_NotifyLists = new Stack<List<MonoBehaviour>>();

        static void NotifyScripts(List<MonoBehaviour> scripts)
        {
            if (scripts.Count == 0) return;
            var copy = s_NotifyLists.Count > 0 ? s_NotifyLists.Pop() : new List<MonoBehaviour>();
            copy.AddRange(scripts);
            try
            {
                foreach (var mb in copy)
                {
                    if (mb == null) continue;
                    var method = s_DidApply.GetOrAdd(mb.GetType(), static t => ScriptMessages.Find(t, "OnDidApplyAnimationProperties", Type.EmptyTypes));
                    if (method == null) continue;
                    try { method.Invoke(mb, null); }
                    catch (TargetInvocationException e) { Debug.LogException(e.InnerException ?? e, mb); }
                }
            }
            finally
            {
                copy.Clear();
                s_NotifyLists.Push(copy);
            }
        }
    }

    /// <summary>Animation events: which ones a step of time crosses, and calling them on scripts.</summary>
    internal static class AnimationEvents
    {
        internal interface IAnimationEventSink
        {
            void Fire(AnimationEvent e);
        }

        readonly struct ActionEventSink : IAnimationEventSink
        {
            readonly Action<AnimationEvent> m_Fire;
            internal ActionEventSink(Action<AnimationEvent> fire) => m_Fire = fire;
            public void Fire(AnimationEvent e) => m_Fire(e);
        }

        [ThreadStatic] static Stack<List<AnimationEvent>> t_EventBatches;
        [ThreadStatic] static Stack<List<Component>> t_ComponentSnapshots;
        [ThreadStatic] static Stack<object[]> t_SingleArgPool;

        static List<AnimationEvent> RentEventBatch()
        {
            t_EventBatches ??= new Stack<List<AnimationEvent>>();
            return t_EventBatches.Count > 0 ? t_EventBatches.Pop() : new List<AnimationEvent>(4);
        }

        static void ReturnEventBatch(List<AnimationEvent> batch)
        {
            batch.Clear();
            t_EventBatches.Push(batch);
        }

        /// <summary>
        /// Fires the events of <paramref name="clip"/> whose times a state crossed going from
        /// normalized time <paramref name="from"/> to <paramref name="to"/> (unwrapped: the integer part
        /// counts loops). <paramref name="includeStart"/> also fires events exactly at
        /// <paramref name="from"/> (the state just started).
        /// </summary>
        internal static void FireCrossed(AnimationClip clip, double from, double to, bool loop, bool includeStart, Action<AnimationEvent> fire)
        {
            var sink = new ActionEventSink(fire);
            FireCrossed(clip, from, to, loop, includeStart, ref sink);
        }

        internal static void FireCrossed<TSink>(AnimationClip clip, double from, double to, bool loop, bool includeStart, ref TSink sink)
            where TSink : struct, IAnimationEventSink
        {
            var events = clip.m_Events;
            int count = events.Count;
            if (count == 0) return;
            float length = clip.length;
            float start = clip.StartTime;
            List<AnimationEvent> batch = null;
            if (to >= from)
            {
                if (!loop)
                {
                    if (from > 1.0 && !includeStart) return;
                    double hi = Math.Min(to, 1.0);
                    for (int i = 0; i < count; i++)
                    {
                        var e = events[i];
                        double n = Normalized(e, start, length);
                        if ((includeStart ? n >= from : n > from) && n <= hi)
                            (batch ??= RentEventBatch()).Add(e);
                    }
                }
                else
                {
                    long first = (long)Math.Floor(from), last = (long)Math.Floor(to);
                    if (last - first > 64) first = last - 64; // a huge step does not replay hundreds of loops
                    for (long k = first; k <= last; k++)
                    {
                        for (int i = 0; i < count; i++)
                        {
                            var e = events[i];
                            double t = k + Normalized(e, start, length);
                            if ((includeStart ? t >= from : t > from) && t <= to)
                                (batch ??= RentEventBatch()).Add(e);
                        }
                    }
                }
            }
            else
            {
                // Playing backwards: events in [to, from).
                if (!loop)
                {
                    double lo = Math.Max(to, 0.0);
                    for (int i = count - 1; i >= 0; i--)
                    {
                        var e = events[i];
                        double n = Normalized(e, start, length);
                        if (n >= lo && (includeStart ? n <= from : n < from))
                            (batch ??= RentEventBatch()).Add(e);
                    }
                }
                else
                {
                    long first = (long)Math.Floor(from), last = (long)Math.Floor(to);
                    if (first - last > 64) last = first - 64;
                    for (long k = first; k >= last; k--)
                    {
                        for (int i = count - 1; i >= 0; i--)
                        {
                            var e = events[i];
                            double t = k + Normalized(e, start, length);
                            if (t >= to && (includeStart ? t <= from : t < from))
                                (batch ??= RentEventBatch()).Add(e);
                        }
                    }
                }
            }
            if (batch == null) return;
            try
            {
                for (int i = 0; i < batch.Count; i++) sink.Fire(batch[i]);
            }
            finally
            {
                ReturnEventBatch(batch);
            }
        }

        static double Normalized(AnimationEvent e, float start, float length) =>
            length > 0f ? (e.m_Time - start) / length : 0.0;

        readonly struct CachedEventMethod
        {
            internal readonly MethodInfo Method;
            internal readonly Type ParamType;

            internal CachedEventMethod(MethodInfo method, Type paramType)
            {
                Method = method;
                ParamType = paramType;
            }
        }

        static readonly ConcurrentDictionary<(Type, string), CachedEventMethod> s_Methods =
            new ConcurrentDictionary<(Type, string), CachedEventMethod>();

        internal static void ClearDomainCaches() => s_Methods.Clear();

        /// <summary>Calls the event's function on every script of the GameObject that has it, with the
        /// argument its parameter asks for (none, float, int, string, object reference, enum or the
        /// AnimationEvent itself).</summary>
        internal static void Dispatch(GameObject go, AnimationEvent e, AnimationClip clip)
        {
            Destruction.ImmediateForbiddenDepth++;
            try { DispatchCore(go, e, clip); }
            finally { Destruction.ImmediateForbiddenDepth--; }
        }

        static void DispatchCore(GameObject go, AnimationEvent e, AnimationClip clip)
        {
            if (go == null || string.IsNullOrEmpty(e.m_FunctionName)) return;
            bool received = false;
            t_ComponentSnapshots ??= new Stack<List<Component>>();
            var snapshot = t_ComponentSnapshots.Count > 0 ? t_ComponentSnapshots.Pop() : new List<Component>(8);
            snapshot.AddRange(go.m_Components);
            try
            {
                for (int i = 0; i < snapshot.Count; i++)
                {
                    if (!(snapshot[i] is MonoBehaviour mb) || mb.m_Destroyed) continue;
                    var cached = s_Methods.GetOrAdd((mb.GetType(), e.m_FunctionName), static key => FindMethod(key.Item1, key.Item2));
                    if (cached.Method == null) continue;
                    received = true;
                    object[] args = null;
                    if (cached.ParamType != null)
                    {
                        var p = cached.ParamType;
                        object arg;
                        if (p == typeof(float)) arg = e.m_FloatParameter;
                        else if (p == typeof(int)) arg = e.m_IntParameter;
                        else if (p == typeof(string)) arg = e.m_StringParameter;
                        else if (p == typeof(AnimationEvent)) arg = e;
                        else if (p.IsEnum) arg = Enum.ToObject(p, e.m_IntParameter);
                        else arg = e.m_ObjectReferenceParameter != null && p.IsInstanceOfType(e.m_ObjectReferenceParameter) ? e.m_ObjectReferenceParameter : null;
                        t_SingleArgPool ??= new Stack<object[]>();
                        args = t_SingleArgPool.Count > 0 ? t_SingleArgPool.Pop() : new object[1];
                        args[0] = arg;
                    }
                    object result = null;
                    try
                    {
                        result = cached.Method.Invoke(mb, args);
                    }
                    catch (TargetInvocationException ex)
                    {
                        Debug.LogException(ex.InnerException ?? ex, mb);
                    }
                    finally
                    {
                        if (args != null)
                        {
                            args[0] = null;
                            t_SingleArgPool.Push(args);
                        }
                    }
                    if (result is IEnumerator routine && mb.IsActiveAndEnabledNoThrow)
                        Coroutines.Start(mb, routine, e.m_FunctionName);
                }
            }
            finally
            {
                snapshot.Clear();
                t_ComponentSnapshots.Push(snapshot);
            }
            if (!received && e.messageOptions == SendMessageOptions.RequireReceiver)
                Debug.LogError($"'{go.name}' AnimationEvent '{e.m_FunctionName}' on animation '{clip?.name}' has no receiver! Are you missing a component?", go);
        }

        static CachedEventMethod FindMethod(Type type, string name)
        {
            const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
            MethodInfo best = null;
            Type bestParam = null;
            for (var t = type; t != null && t != typeof(MonoBehaviour); t = t.BaseType)
            {
                foreach (var m in t.GetMethods(flags))
                {
                    if (m.Name != name || m.IsGenericMethodDefinition) continue;
                    var parameters = m.GetParameters();
                    if (parameters.Length > 1) continue;
                    if (parameters.Length == 1)
                    {
                        var p = parameters[0].ParameterType;
                        if (!Supported(p)) continue;
                        // A method with a parameter wins over a parameterless overload; first derived match wins ties.
                        return new CachedEventMethod(m, p);
                    }
                    best ??= m;
                }
            }
            return new CachedEventMethod(best, bestParam);
        }

        static bool Supported(Type p) =>
            p == typeof(float) || p == typeof(int) || p == typeof(string) || p == typeof(AnimationEvent) || p.IsEnum ||
            typeof(Object).IsAssignableFrom(p) || p == typeof(object);
    }
}
