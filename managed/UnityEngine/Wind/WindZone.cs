using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    public enum WindZoneMode
    {
        Directional = 0,
        Spherical = 1,
    }

    /// <summary>A wind zone: it pushes particles whose external forces module it influences
    /// (measured: tests/projects/wind). A directional zone blows along its forward axis everywhere;
    /// a spherical one away from its center, fading to nothing at its radius.</summary>
    [ClassId(182)]
    public partial class WindZone : Component
    {
        static readonly List<WindZone> s_All = new List<WindZone>();

        public WindZone() { }

        public WindZoneMode mode { get; set; } = WindZoneMode.Directional;
        public float radius { get; set; } = 20f;
        public float windMain { get; set; } = 1f;
        public float windTurbulence { get; set; } = 1f;
        public float windPulseMagnitude { get; set; } = 0.5f;
        public float windPulseFrequency { get; set; } = 0.01f;

        internal static List<WindZone> All => s_All;

        // Nature tree wind pulse and bend constants (measured on Unity 6000.0.71f1, tests/projects/treewind).
        const float WindSpatialPhaseScale = 0.1f;
        const float WindPulseFreqMid = 0.375f;
        const float WindPulseFreqLow = 0.05f;
        const float WindPulseThird = 0.333f;
        const float WindSphericalHeightOffset = 0.5f; // +0.25 * (2 * extents.y) = +0.5 * extents.y
        const float TreeBendMinHorizontal = 1e-5f;
        const float TreeBendLeanDegrees = 7.0f;
        const float TreeBendNoisePosScale = 0.22f;
        const float TreeBendNoiseSeedScale = 9.005f;
        const float TreeBendNoiseTimeX = -4.7f;
        const float TreeBendNoiseTimeZ = -4.3f;
        const float TreeBendTurbScaleX = 0.7f;
        const float TreeBendTurbScaleZ = 0.5f;

        /// <summary>The pulse at a time: around 1, by the magnitude, as the sum of three cosines of
        /// the frequency times the time (measured, exact).</summary>
        internal float Pulse(float time)
        {
            float x = windPulseFrequency * time;
            return 1f + windPulseMagnitude * WindPulseThird * (Mathf.Cos(Mathf.PI * x) + Mathf.Cos(Mathf.PI * WindPulseFreqMid * x) + Mathf.Cos(Mathf.PI * WindPulseFreqLow * x));
        }

        /// <summary>The Nature-tree wind vector <c>_Wind</c> (xyz = directional force, w = turbulence)
        /// contributed by this zone at <paramref name="worldBounds"/> and <paramref name="time"/>
        /// (measured on Unity 6000.0.71f1, <c>tests/projects/treewind</c>).</summary>
        internal Vector4 ComputeForce(Bounds worldBounds, float time)
        {
            float phase = time * Mathf.PI * windPulseFrequency
                + WindSpatialPhaseScale * worldBounds.center.x
                + WindSpatialPhaseScale * worldBounds.center.z;
            float pulse = 1f + (Mathf.Cos(phase) + Mathf.Cos(WindPulseFreqMid * phase) + Mathf.Cos(WindPulseFreqLow * phase))
                * WindPulseThird * windPulseMagnitude;

            Vector3 dir;
            if (mode == WindZoneMode.Directional)
            {
                dir = SpeedTreeDirection();
            }
            else
            {
                float r = radius;
                if (!(r > 0f)) return Vector4.zero;
                Vector3 pos = transform.position;
                float atten = 1f - worldBounds.SqrDistanceUnchecked(pos) / (r * r);
                if (!(atten > 0f)) return Vector4.zero;
                pulse *= atten;
                var target = new Vector3(
                    worldBounds.center.x,
                    worldBounds.center.y + WindSphericalHeightOffset * worldBounds.extents.y,
                    worldBounds.center.z);
                Vector3 d = target - pos;
                float len = d.magnitude;
                if (!(len > 0f)) return Vector4.zero;
                dir = d / len;
            }

            float main = windMain * pulse;
            return new Vector4(dir.x * main, dir.y * main, dir.z * main, windTurbulence * pulse);
        }

        /// <summary>Sum of <see cref="ComputeForce"/> across all active <see cref="WindZone"/>s.</summary>
        internal static Vector4 ComputeWindForce(Bounds worldBounds, float time)
        {
            if (s_All.Count == 0) return Vector4.zero;
            Vector4 sum = Vector4.zero;
            for (int i = 0; i < s_All.Count; i++)
                sum += s_All[i].ComputeForce(worldBounds, time);
            return sum;
        }

        /// <summary>Computes <c>_TerrainEngineBendTree</c> and <c>_Wind</c> for a Terrain legacy tree
        /// at <paramref name="worldBounds"/> (measured on Unity 6000.0.71f1,
        /// <c>tests/projects/treewind</c>).</summary>
        internal static void CalculateTreeBend(Bounds worldBounds, float bendFactor, float time, out Matrix4x4 bendMatrix, out Vector4 wind)
        {
            wind = ComputeWindForce(worldBounds, time);
            float hLen = Mathf.Sqrt(wind.x * wind.x + wind.z * wind.z);
            Vector3 axis;
            if (hLen > TreeBendMinHorizontal)
            {
                axis = new Vector3(wind.z / hLen, 0f, -wind.x / hLen);
            }
            else
            {
                axis = Vector3.right;
                hLen = 0f;
            }

            float safeBend = float.IsFinite(bendFactor) ? bendFactor : 0f;
            if (safeBend == 0f || (hLen == 0f && wind.w == 0f))
            {
                bendMatrix = Matrix4x4.identity;
                return;
            }

            float tx = Mathf.PerlinNoise(time * TreeBendNoiseTimeX + worldBounds.center.x * TreeBendNoisePosScale,
                worldBounds.center.x * TreeBendNoiseSeedScale) * TreeBendTurbScaleX;
            float tz = Mathf.PerlinNoise(time * TreeBendNoiseTimeZ + worldBounds.center.z * TreeBendNoisePosScale,
                worldBounds.center.z * TreeBendNoiseSeedScale) * TreeBendTurbScaleZ;
            float turbDeg = safeBend * wind.w;
            Quaternion qTurb = Quaternion.Euler(tx * turbDeg, 0f, tz * turbDeg);

            float halfAngle = safeBend * TreeBendLeanDegrees * Mathf.Deg2Rad * hLen * 0.5f;
            float s = Mathf.Sin(halfAngle);
            float c = Mathf.Cos(halfAngle);
            var qLean = new Quaternion(axis.x * s, 0f, axis.z * s, c);

            bendMatrix = Matrix4x4.TRS(Vector3.zero, qLean * qTurb, Vector3.one);
        }

        /// <summary>The wind's acceleration on a particle at a world position (turbulence moves no
        /// particles: measured).</summary>
        internal Vector3 Acceleration(Vector3 world, float time)
        {
            var t = transform;
            float strength = windMain * Pulse(time);
            if (mode == WindZoneMode.Directional) return t.forward * strength;
            var d = world - t.position;
            float r2 = radius * radius, d2 = d.sqrMagnitude;
            if (d2 >= r2 || d2 <= 0f) return Vector3.zero;
            return d / Mathf.Sqrt(d2) * (strength * (1f - d2 / r2));
        }

        /// <summary>The zone's forward as the SpeedTree wind takes it: rotated by the zone's
        /// rotation, then by each parent's after the parent's scale signs, normalized.</summary>
        internal Vector3 SpeedTreeDirection()
        {
            var t = transform;
            var v = Transform.RotateHierarchyPoint(t.localRotation, Vector3.forward);
            for (var p = t.parent; p != null; p = p.parent)
            {
                var s = p.localScale;
                v = Transform.RotateHierarchyPoint(p.localRotation, new Vector3(Signed(v.x, s.x), Signed(v.y, s.y), Signed(v.z, s.z)));
            }
            float length = MathF.Sqrt((v.y * v.y + v.x * v.x) + v.z * v.z);
            return new Vector3(v.x / length, v.y / length, v.z / length);
        }

        /// <summary><paramref name="v"/> with its sign flipped where <paramref name="scale"/> is negative.</summary>
        static float Signed(float v, float scale) => scale < 0f ? -v : v;

        internal override void OnEngineEnable()
        {
            if (!s_All.Contains(this)) s_All.Add(this);
        }

        internal override void OnEngineDisable() => s_All.Remove(this);

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (WindZone)source;
            mode = s.mode;
            radius = s.radius;
            windMain = s.windMain;
            windTurbulence = s.windTurbulence;
            windPulseMagnitude = s.windPulseMagnitude;
            windPulseFrequency = s.windPulseFrequency;
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            mode = (WindZoneMode)body.Int("m_Mode", (int)WindZoneMode.Directional);
            radius = body.Float("m_Radius", 20f);
            windMain = body.Float("m_WindMain", 1f);
            windTurbulence = body.Float("m_WindTurbulence", 1f);
            windPulseMagnitude = body.Float("m_WindPulseMagnitude", 0.5f);
            windPulseFrequency = body.Float("m_WindPulseFrequency", 0.01f);
        }
    }
}
