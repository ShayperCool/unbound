using System;
using UnityEngine;
using UnityEngine.Animations;

namespace Unbound.Runtime
{
    internal sealed partial class ConstraintData
    {
        internal static Vector3 Mask(Vector3 original, Vector3 value, Axis axes) => new Vector3(
            (axes & Axis.X) != 0 ? value.x : original.x,
            (axes & Axis.Y) != 0 ? value.y : original.y,
            (axes & Axis.Z) != 0 ? value.z : original.z);

        Quaternion LocalRotation(Quaternion world)
        {
            var parent = Owner.transform.parent;
            if (parent == null) return world;
            var q = Quaternion.Inverse(parent.rotation) * world;
            var s = parent.lossyScale;
            return Transform.ReflectRotation(q, s);
        }

        Vector3 LocalPosition(Vector3 world) => Owner.transform.parent != null ? Owner.transform.parent.InverseTransformPoint(world) : world;

        Vector3 SourcePosition(bool parent)
        {
            Vector3 sum = Vector3.zero;
            float total = 0f;
            int count = 0;
            for (int i = 0; i < Sources.Count; i++)
            {
                var s = Sources[i]; if (s.sourceTransform == null) continue;
                count++;
                var p = s.sourceTransform.position;
                if (parent) p += (s.sourceTransform != null ? s.sourceTransform.rotation : Quaternion.identity) * GetOffset(TranslationOffsets, i);
                sum += p * s.weight; total += s.weight;
            }
            if (Mathf.Abs(total) < 1e-6f) return TranslationRest;
            return LocalPosition(count == 1 ? sum : sum / total) + (parent ? Vector3.zero : TranslationOffset);
        }

        Quaternion SourceRotation(bool parent)
        {
            var sum = new Quaternion(0, 0, 0, 0);
            Quaternion first = Quaternion.identity;
            bool found = false;
            float total = SourceTotal();
            if (Mathf.Abs(total) < 1e-6f) return Quaternion.Euler(RotationRest);
            for (int i = 0; i < Sources.Count; i++)
            {
                var s = Sources[i];
                float weight = s.weight / total;
                if (s.sourceTransform == null || weight <= 0) continue;
                var q = s.sourceTransform != null ? s.sourceTransform.rotation : Quaternion.identity;
                if (parent) q *= Quaternion.Euler(GetOffset(RotationOffsets, i));
                if (!found) { first = q; found = true; }
                float w = QuaternionMath.Dot(first, q) < 0 ? -weight : weight;
                sum.x += q.x * w; sum.y += q.y * w; sum.z += q.z * w; sum.w += q.w * w;
            }
            if (!found) return Quaternion.Euler(RotationRest);
            var value = LocalRotation(QuaternionMath.Normalize(sum));
            return parent ? value : value * Quaternion.Euler(RotationOffset);
        }

        Vector3 SourceScale()
        {
            Vector3 value = Vector3.one;
            float total = SourceTotal();
            if (Mathf.Abs(total) < 1e-6f) return ScaleRest;
            int count = 0;
            foreach (var s in Sources)
            {
                if (s.sourceTransform == null) continue;
                var scale = s.sourceTransform.lossyScale;
                float weight = s.weight / total;
                value = Vector3.Scale(value, new Vector3(
                    Mathf.Sign(scale.x * ScaleOffset.x) * ExpScale(LogScale(scale.x) * weight),
                    Mathf.Sign(scale.y * ScaleOffset.y) * ExpScale(LogScale(scale.y) * weight),
                    Mathf.Sign(scale.z * ScaleOffset.z) * ExpScale(LogScale(scale.z) * weight)));
                count++;
            }
            value = Vector3.Scale(value, new Vector3(ExpScale(LogScale(ScaleOffset.x) * count / total),
                ExpScale(LogScale(ScaleOffset.y) * count / total), ExpScale(LogScale(ScaleOffset.z) * count / total)));
            var parent = Owner.transform.parent;
            if (parent != null)
            {
                var p = parent.lossyScale;
                value = new Vector3(value.x / p.x, value.y / p.y, value.z / p.z);
            }
            return value;
        }

        // Mecanim scale blending uses a cubic mantissa logarithm and a quadratic exponential.
        // The coefficients and the per-source multiplicative offsets are measured by the
        // scale.log/scale.exp Editor probes; ordinary Pow differs by up to about 0.6 percent.
        static float LogScale(float value)
        {
            value = Mathf.Abs(value);
            if (value == 0) return -128f;
            int bits = BitConverter.SingleToInt32Bits(value);
            int exponent = ((bits >> 23) & 255) - 127;
            float m = BitConverter.Int32BitsToSingle((bits & 0x7fffff) | 0x3f800000) - 1f;
            return exponent + m * (1.437907f + m * (-0.6322878f + m * 0.1943807f));
        }

        static float ExpScale(float value)
        {
            if (value <= -126) return 0f;
            if (value >= 128) return float.PositiveInfinity;
            int exponent = (int)Mathf.Floor(value);
            float m = value - exponent;
            float mantissa = 1f + m * (0.6822699f + m * 0.3177301f);
            return mantissa * BitConverter.Int32BitsToSingle((exponent + 127) << 23);
        }

        Quaternion SourceAim()
        {
            Vector3 sum = Vector3.zero; float total = 0f; int count = 0;
            foreach (var s in Sources)
            {
                if (s.sourceTransform == null) continue;
                sum += s.sourceTransform.position * s.weight; total += s.weight; count++;
            }
            if (Mathf.Abs(total) < 1e-6f) return Quaternion.Euler(RotationRest);
            Vector3 forward = (count == 1 ? sum : sum / total) - Owner.transform.position;
            if (forward.sqrMagnitude < 1e-12f) return Quaternion.Euler(RotationRest);
            Vector3 up = Vector3.up;
            if (Kind == ConstraintKind.LookAt)
            {
                if (UseUpObject) up = (UpObject != null ? UpObject.position : Vector3.zero) - Owner.transform.position;
                var look = QuaternionMath.LookRotation(forward, up) * QuaternionMath.AngleAxis(-Roll, Vector3.forward);
                return LocalRotation(look) * Quaternion.Euler(RotationOffset);
            }
            switch (UpType)
            {
                case AimConstraint.WorldUpType.ObjectUp: up = (UpObject != null ? UpObject.position : Vector3.zero) - Owner.transform.position; break;
                case AimConstraint.WorldUpType.ObjectRotationUp: up = UpObject != null ? UpObject.rotation * WorldUp : WorldUp; break;
                case AimConstraint.WorldUpType.Vector: up = WorldUp; break;
                case AimConstraint.WorldUpType.None:
                    return LocalRotation(Quaternion.FromToRotation(Aim, forward)) * Quaternion.Euler(RotationOffset);
            }
            return LocalRotation(QuaternionMath.LookRotation(forward, up) * Quaternion.Inverse(QuaternionMath.LookRotation(Aim, Up))) * Quaternion.Euler(RotationOffset);
        }

        float SourceTotal()
        {
            float total = 0f;
            foreach (var source in Sources)
                if (source.sourceTransform != null) total += source.weight;
            return total;
        }

        internal void Evaluate()
        {
            if (Sources.Count == 0) return;
            var t = Owner.transform;
            float weight = Kind == ConstraintKind.LookAt ? Weight : Mathf.Clamp01(Weight);
            if (Kind == ConstraintKind.Position || Kind == ConstraintKind.Parent)
            {
                var curPos = t.localPosition;
                var candidate = weight == 0 ? TranslationRest : Vector3.LerpUnclamped(TranslationRest, SourcePosition(Kind == ConstraintKind.Parent), weight);
                var nextPos = Mathf.Abs(SourceTotal()) < 1e-6f ? TranslationRest : Mask(curPos, candidate, TranslationAxis);
                if (!FloatBits.Same(nextPos, curPos)) t.localPosition = nextPos;
            }
            if (Kind == ConstraintKind.Scale)
            {
                var curScale = t.localScale;
                var nextScale = Mathf.Abs(SourceTotal()) < 1e-6f ? ScaleRest
                    : Mask(curScale, (weight == 0 ? ScaleRest : Vector3.LerpUnclamped(ScaleRest, SourceScale(), weight)), ScaleAxis);
                if (!FloatBits.Same(nextScale, curScale)) t.localScale = nextScale;
            }
            if (Kind == ConstraintKind.Rotation || Kind == ConstraintKind.Parent || Kind == ConstraintKind.Aim || Kind == ConstraintKind.LookAt)
            {
                var curRot = t.localRotation;
                Quaternion nextRaw;
                if (Mathf.Abs(SourceTotal()) < 1e-6f)
                {
                    nextRaw = Quaternion.Euler(RotationRest);
                }
                else
                {
                    var candidate = Kind == ConstraintKind.Aim || Kind == ConstraintKind.LookAt ? SourceAim() : SourceRotation(Kind == ConstraintKind.Parent);
                    candidate = QuaternionMath.LerpUnclamped(Quaternion.Euler(RotationRest), candidate, weight);
                    var axes = Kind == ConstraintKind.LookAt ? (Axis)7 : RotationAxis;
                    var angles = Quaternion.ToEulerRad(candidate) * Mathf.Rad2Deg;
                    var current = Quaternion.ToEulerRad(curRot) * Mathf.Rad2Deg;
                    nextRaw = Quaternion.Euler(Mask(current, angles, axes));
                }
                var normalized = Transform.NormalizeParentingRotation(nextRaw);
                if (!AnimationBindings.SameQuat(normalized, curRot)) t.localRotation = nextRaw;
            }
        }

        // In play mode these Editor-facing commands lock/activate the existing settings.
        // Offset and rest recomputation belongs to edit mode, measured separately from runtime.
        internal void Activate(bool preserve) { Active = Locked = true; }
        internal void UpdateOffset() { Locked = true; }
    }
}
