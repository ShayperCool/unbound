using System;

namespace UnityEngine.Rendering
{
    /// <summary>
    /// Second order spherical harmonics, per color channel nine coefficients stored so that a
    /// direction n = (x, y, z) evaluates to c0 + c1 y + c2 z + c3 x + c4 xy + c5 yz + c6 (3z² − 1)
    /// + c7 xz + c8 (x² − y²) (the Editor's storage, measured: tests/projects/urp CapsProbe).
    /// Serialized as a built-in value (<see cref="Unbound.Runtime.Shape.SphericalHarmonicsL2"/>), not as
    /// a CLR serializable struct.
    /// </summary>
    public partial struct SphericalHarmonicsL2 : IEquatable<SphericalHarmonicsL2>
    {
        float shr0, shr1, shr2, shr3, shr4, shr5, shr6, shr7, shr8;
        float shg0, shg1, shg2, shg3, shg4, shg5, shg6, shg7, shg8;
        float shb0, shb1, shb2, shb3, shb4, shb5, shb6, shb7, shb8;

        internal const int CoefficientCount = 27;

        /// <summary>The serialized names of the coefficients, red then green then blue: "sh[ 0]" to
        /// "sh[26]" (matches the Unity 6000.0.71f1 Editor, tests/projects/builtinserial).</summary>
        internal static readonly string[] SerializedNames = BuildSerializedNames();

        static string[] BuildSerializedNames()
        {
            var names = new string[CoefficientCount];
            for (int i = 0; i < names.Length; i++) names[i] = $"sh[{i,2}]";
            return names;
        }

        /// <summary>A coefficient by its serialized index (channel × 9 + coefficient).</summary>
        internal float Coefficient(int index) => this[index / 9, index % 9];

        internal void SetCoefficient(int index, float value) => this[index / 9, index % 9] = value;

        public unsafe float this[int rgb, int coefficient]
        {
            get
            {
                int index = rgb * 9 + coefficient;
                if (rgb < 0 || rgb > 2 || coefficient < 0 || coefficient > 8) throw new IndexOutOfRangeException("Invalid index!");
                fixed (float* p = &shr0) return p[index];
            }
            set
            {
                int index = rgb * 9 + coefficient;
                if (rgb < 0 || rgb > 2 || coefficient < 0 || coefficient > 8) throw new IndexOutOfRangeException("Invalid index!");
                fixed (float* p = &shr0) p[index] = value;
            }
        }

        public void Clear() => this = default;

        public void AddAmbientLight(Color color)
        {
            shr0 += color.r;
            shg0 += color.g;
            shb0 += color.b;
        }

        // L2 real spherical harmonics basis scale factors and clamped-cosine normalization
        // constants (matches the Unity 6000.0.71f1 Editor, tests/projects/lightprobes).
        const float ShC0 = 0.282094806432724f;
        const float ShC1 = 0.48860251903533936f;
        const float ShC2 = 1.0925484895706177f;
        const float ShC2Z = 0.946174681186676f;
        const float ShC2ZOffset = -0.3333333432674408f;
        const float ShC2XY = 0.5462742447853088f;
        // pi * 16 / 17 in single precision.
        const float DirectionalIrradianceScale = 2.9567930698394775f;

        internal static ReadOnlySpan<float> NormalizationConstants => new float[]
        {
            0.2820947766304016f,
            -0.3257349729537964f,
            0.3257349729537964f,
            -0.3257349729537964f,
            0.27313709259033203f,
            -0.27313709259033203f,
            0.07884789258241653f,
            -0.27313709259033203f,
            0.13656854629516602f,
        };

        /// <summary>Evaluates the nine raw L2 spherical harmonics basis functions at direction
        /// (<paramref name="x"/>, <paramref name="y"/>, <paramref name="z"/>) into
        /// <paramref name="basis"/> without allocating.</summary>
        internal static void EvaluateBasis(float x, float y, float z, Span<float> basis)
        {
            basis[0] = ShC0;
            basis[1] = -y * ShC1;
            basis[2] = z * ShC1;
            basis[3] = -x * ShC1;
            basis[4] = (x * y) * ShC2;
            basis[5] = -(y * z) * ShC2;
            basis[6] = (z * z + ShC2ZOffset) * ShC2Z;
            basis[7] = -(x * z) * ShC2;
            basis[8] = (x * x - y * y) * ShC2XY;
        }

        /// <summary>A directional light's irradiance (the clamped cosine's bands π, 2π/3, π/4),
        /// normalized by 16/17 as Unity's are; the color counts twice its intensity.</summary>
        public void AddDirectionalLight(Vector3 direction, Color color, float intensity)
        {
            float scale = intensity * 2f;
            float cr = (color.r * scale) * DirectionalIrradianceScale;
            float cg = (color.g * scale) * DirectionalIrradianceScale;
            float cb = (color.b * scale) * DirectionalIrradianceScale;
            Span<float> basis = stackalloc float[9];
            EvaluateBasis(direction.x, direction.y, direction.z, basis);
            ReadOnlySpan<float> norm = NormalizationConstants;
            shr0 += cr * (basis[0] * norm[0]);
            shr1 += cr * (basis[1] * norm[1]);
            shr2 += cr * (basis[2] * norm[2]);
            shr3 += cr * (basis[3] * norm[3]);
            shr4 += cr * (basis[4] * norm[4]);
            shr5 += cr * (basis[5] * norm[5]);
            shr6 += cr * (basis[6] * norm[6]);
            shr7 += cr * (basis[7] * norm[7]);
            shr8 += cr * (basis[8] * norm[8]);
            shg0 += cg * (basis[0] * norm[0]);
            shg1 += cg * (basis[1] * norm[1]);
            shg2 += cg * (basis[2] * norm[2]);
            shg3 += cg * (basis[3] * norm[3]);
            shg4 += cg * (basis[4] * norm[4]);
            shg5 += cg * (basis[5] * norm[5]);
            shg6 += cg * (basis[6] * norm[6]);
            shg7 += cg * (basis[7] * norm[7]);
            shg8 += cg * (basis[8] * norm[8]);
            shb0 += cb * (basis[0] * norm[0]);
            shb1 += cb * (basis[1] * norm[1]);
            shb2 += cb * (basis[2] * norm[2]);
            shb3 += cb * (basis[3] * norm[3]);
            shb4 += cb * (basis[4] * norm[4]);
            shb5 += cb * (basis[5] * norm[5]);
            shb6 += cb * (basis[6] * norm[6]);
            shb7 += cb * (basis[7] * norm[7]);
            shb8 += cb * (basis[8] * norm[8]);
        }

        public void Evaluate(Vector3[] directions, Color[] results)
        {
            if (directions == null) throw new ArgumentNullException(nameof(directions));
            if (results == null) throw new ArgumentNullException(nameof(results));
            if (directions.Length == 0) return;
            if (directions.Length != results.Length) throw new ArgumentException("Length of the directions array and the results array must match.");
            for (int d = 0; d < directions.Length; d++)
            {
                var n = directions[d];
                float b1 = n.y, b2 = n.z, b3 = n.x;
                float b4 = n.x * n.y, b5 = n.y * n.z, b6 = 3f * n.z * n.z - 1f, b7 = n.x * n.z, b8 = n.x * n.x - n.y * n.y;
                float r = shr0 + shr1 * b1 + shr2 * b2 + shr3 * b3 + shr4 * b4 + shr5 * b5 + shr6 * b6 + shr7 * b7 + shr8 * b8;
                float g = shg0 + shg1 * b1 + shg2 * b2 + shg3 * b3 + shg4 * b4 + shg5 * b5 + shg6 * b6 + shg7 * b7 + shg8 * b8;
                float b = shb0 + shb1 * b1 + shb2 * b2 + shb3 * b3 + shb4 * b4 + shb5 * b5 + shb6 * b6 + shb7 * b7 + shb8 * b8;
                results[d] = new Color(r, g, b, 1f);
            }
        }

        public override int GetHashCode()
        {
            var hash = new HashCode();
            for (int c = 0; c < 3; c++) for (int i = 0; i < 9; i++) hash.Add(this[c, i]);
            return hash.ToHashCode();
        }

        public override bool Equals(object other) => other is SphericalHarmonicsL2 sh && Equals(sh);

        public bool Equals(SphericalHarmonicsL2 other)
        {
            for (int c = 0; c < 3; c++) for (int i = 0; i < 9; i++) if (this[c, i] != other[c, i]) return false;
            return true;
        }

        public static SphericalHarmonicsL2 operator *(SphericalHarmonicsL2 lhs, float rhs)
        {
            var r = new SphericalHarmonicsL2();
            for (int c = 0; c < 3; c++) for (int i = 0; i < 9; i++) r[c, i] = lhs[c, i] * rhs;
            return r;
        }

        public static SphericalHarmonicsL2 operator *(float lhs, SphericalHarmonicsL2 rhs) => rhs * lhs;

        public static SphericalHarmonicsL2 operator +(SphericalHarmonicsL2 lhs, SphericalHarmonicsL2 rhs)
        {
            var r = new SphericalHarmonicsL2();
            for (int c = 0; c < 3; c++) for (int i = 0; i < 9; i++) r[c, i] = lhs[c, i] + rhs[c, i];
            return r;
        }

        public static bool operator ==(SphericalHarmonicsL2 lhs, SphericalHarmonicsL2 rhs) => lhs.Equals(rhs);
        public static bool operator !=(SphericalHarmonicsL2 lhs, SphericalHarmonicsL2 rhs) => !lhs.Equals(rhs);

        /// <summary>The shader constants of ShadeSH9 (unity_SHAr..unity_SHC): SHA·(n, 1) +
        /// SHB·(xy, yz, z², xz) + SHC·(x² − y²).</summary>
        internal void ShaderConstants(out Vector4 shAr, out Vector4 shAg, out Vector4 shAb, out Vector4 shBr, out Vector4 shBg, out Vector4 shBb, out Vector4 shC)
        {
            var sh = this;
            Vector4 A(int c) => new Vector4(sh[c, 3], sh[c, 1], sh[c, 2], sh[c, 0] - sh[c, 6]);
            Vector4 B(int c) => new Vector4(sh[c, 4], sh[c, 5], 3f * sh[c, 6], sh[c, 7]);
            shAr = A(0); shAg = A(1); shAb = A(2);
            shBr = B(0); shBg = B(1); shBb = B(2);
            shC = new Vector4(sh[0, 8], sh[1, 8], sh[2, 8], 1f);
        }
    }
}
