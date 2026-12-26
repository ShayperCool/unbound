using System;
using System.Runtime.CompilerServices;
using System.Runtime.Intrinsics;
using System.Runtime.Intrinsics.X86;
using Xunit;
namespace UnityEngine.Tests
{
    public class TransformParentingParityTests
    {
        static System.Runtime.InteropServices.Architecture Architecture => System.Runtime.InteropServices.RuntimeInformation.ProcessArchitecture;
        static bool MacArm64 => OperatingSystem.IsMacOS() && Architecture == System.Runtime.InteropServices.Architecture.Arm64;
        static bool LinuxX64 => OperatingSystem.IsLinux() && Architecture == System.Runtime.InteropServices.Architecture.X64;

        [Fact]
        public void SetRotationsNormalizeAsTheLinuxEditor()
        {
            // tests/projects/solverpairorder --transform-inputs raw/6 and circle-scale/18/rotated: the
            // Linux x86_64 Editor's normalization, on every host (the macOS arm64 Editor's last bits
            // differ and are not reproduced). Euler angles take the platform library's sine and cosine.
            if (!MacArm64 && !LinuxX64) return;
            var o = new GameObject("rotation");
            try
            {
                o.transform.localRotation = new Quaternion(.23f, -.17f, .31f, .9f);
                Assert.Equal(new Quaternion(.231404275f, -.171037927f, .311892718f, .905494869f), o.transform.localRotation, Exact);
                // Euler's half-angle sines and cosines, separate: on macOS they give the Linux values
                // here (y, z, w one bit off the macOS Editor's, not reproduced).
                o.transform.localRotation = Quaternion.Euler(30f, 16f, 38f);
                Assert.Equal(new Quaternion(.28610307f, .0436637066f, .2773561f, .9161398f), o.transform.localRotation, Exact);
            }
            finally { Object.DestroyImmediate(o); }
        }

        static readonly System.Collections.Generic.IEqualityComparer<Quaternion> Exact = new BitsComparer();

        sealed class BitsComparer : System.Collections.Generic.IEqualityComparer<Quaternion>
        {
            public bool Equals(Quaternion a, Quaternion b) => a.x.Equals(b.x) && a.y.Equals(b.y) && a.z.Equals(b.z) && a.w.Equals(b.w);
            public int GetHashCode(Quaternion q) => 0;
        }

        [Fact]
        public void TiltedLossyScaleKeepsTheMeasuredAccumulationOrder()
        {
            var o = new GameObject("scale");
            try
            {
                o.transform.localRotation = new Quaternion(.236167312f,.2592456f,.0951197743f,.931648552f);
                o.transform.localScale = new Vector3(.5f,-.8f,1.3f);
                Assert.Equal(new Vector3(.50000006f,-.8f,1.30000007f),o.transform.lossyScale);
            }
            finally { Object.DestroyImmediate(o); }
        }
        [Fact]
        public void DetachingRetainsTheCapturedScale()
        {
            var parent = new GameObject("parent"); var child = new GameObject("child");
            try
            {
                child.transform.rotation = Quaternion.Euler(0f,0f,12f);
                child.transform.localScale = new Vector3(.5f,-.8f,1.3f);
                child.transform.SetParent(parent.transform,false);
                parent.transform.localScale = new Vector3(1.17f,.73f,-.8f);
                child.transform.SetParent(null,true);
                Assert.Equal(new Vector3(.575489998f,-.599216044f,-1.04f),child.transform.localScale);
            }
            finally { Object.DestroyImmediate(child); Object.DestroyImmediate(parent); }
        }
        [Fact]
        public void DetachingNormalizesQuaternionComponentsInMeasuredOrder()
        {
            var parent = new GameObject("parent"); var child = new GameObject("child");
            try
            {
                var q = new Quaternion(.2488692105f,.1409349144f,-.9571540356f,.0453629345f);
                // This is the measured world rotation entering pose preservation,
                // after hierarchy composition, rather than a local setter input.
                child.transform.KeepWorldPose(Vector3.zero,q,Vector3.one,null);
                var actual = child.transform.localRotation;
                Assert.Equal(q.x,actual.x); Assert.Equal(q.y,actual.y);
                Assert.Equal(q.z,actual.z); Assert.Equal(q.w,actual.w);
            }
            finally { Object.DestroyImmediate(child); Object.DestroyImmediate(parent); }
        }
        [Fact]
        public void LocalSetterUsesTheMeasuredQuaternionNormalization()
        {
            var o = new GameObject("rotation");
            try
            {
                var q = new Quaternion(.2488692105f,.1409349144f,-.9571540356f,.0453629345f);
                o.transform.localRotation = q;
                var actual = o.transform.localRotation;
                Assert.Equal(q.x,actual.x); Assert.Equal(q.y,actual.y);
                Assert.Equal(q.z,actual.z); Assert.Equal(q.w,actual.w);
            }
            finally { Object.DestroyImmediate(o); }
        }
        [Fact]
        public void QuarterTurnInverseRetainsTheMeasuredRotationBasis()
        {
            var o = new GameObject("inverse");
            try
            {
                o.transform.rotation = Quaternion.Euler(0f,0f,90f);
                o.transform.localScale = new Vector3(1f,.8f,1f);
                var inverse = o.transform.worldToLocalMatrix;
                Assert.Equal(-1.1920929e-7f,inverse.m00); Assert.Equal(1.00000012f,inverse.m01);
                Assert.Equal(-1.25000012f,inverse.m10); Assert.Equal(-1.49011612e-7f,inverse.m11);
            }
            finally { Object.DestroyImmediate(o); }
        }
        [Fact]
        public void NonuniformParentUsesTheMeasuredScaleReciprocal()
        {
            var parent = new GameObject("parent"); var child = new GameObject("child");
            try
            {
                parent.transform.localScale = new Vector3(1.3f,.7f,1.1f);
                child.transform.rotation = Quaternion.Euler(0f,0f,12f);
                child.transform.localScale = new Vector3(.5f,-.8f,1.3f);
                var worldRotation = child.transform.rotation;
                var worldScale = child.transform.lossyScale;
                child.transform.SetParent(parent.transform,true);
                var measured = new Vector3(.392445117f,-1.102024913f,1.181818128f);
                var actual = child.transform.localScale;
                if (Architecture == System.Runtime.InteropServices.Architecture.X64)
                {
                    Assert.True(Sse.IsSupported);
                    // Recompute the inherited scale diagonal in the child's original rotation frame,
                    // then apply the host CPU's 12-bit SSE rcpss estimate + 2x Newton-Raphson refinement
                    // (Intel and AMD rcpss lookup tables can differ by 1 ULP after refinement).
                    var rotationMatrix = Transform.MultiplyRotationScale(
                        parent.transform.localToWorldMatrix,
                        Matrix4x4.Rotate(child.transform.localRotation));
                    var inheritedScale = Transform.MultiplyRotationScale(
                        Matrix4x4.Rotate(Quaternion.Inverse(worldRotation)),
                        rotationMatrix);
                    var hostExpected = new Vector3(
                        worldScale.x * BitConverter.UInt32BitsToSingle(SseReciprocalBits(inheritedScale.m00)),
                        worldScale.y * BitConverter.UInt32BitsToSingle(SseReciprocalBits(inheritedScale.m11)),
                        worldScale.z * BitConverter.UInt32BitsToSingle(SseReciprocalBits(inheritedScale.m22)));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(hostExpected.x), BitConverter.SingleToUInt32Bits(actual.x));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(hostExpected.y), BitConverter.SingleToUInt32Bits(actual.y));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(hostExpected.z), BitConverter.SingleToUInt32Bits(actual.z));
                    Assert.True(UlpDistance(measured.x, actual.x) <= 1);
                    Assert.True(UlpDistance(measured.y, actual.y) <= 1);
                    Assert.Equal(BitConverter.SingleToUInt32Bits(measured.z), BitConverter.SingleToUInt32Bits(actual.z));

                    // Control: every valid 12-bit SSE rcpss estimate for 61f (within 1.5 * 2^-12 of 1/61)
                    // refines to 0x3c864b8b, whereas IEEE float division (1f / 61f) produces 0x3c864b8a,
                    // proving SetParent uses the SSE reciprocal path rather than naive division on both
                    // Intel and AMD CPUs.
                    var controlParent = new GameObject("controlParent");
                    var controlChild = new GameObject("controlChild");
                    try
                    {
                        controlParent.transform.localScale = new Vector3(61f, 61f, 61f);
                        controlChild.transform.SetParent(controlParent.transform, true);
                        uint actualControlBits = BitConverter.SingleToUInt32Bits(controlChild.transform.localScale.x);
                        uint sseControlBits = SseReciprocalBits(61f);
                        uint ieeeDivBits = BitConverter.SingleToUInt32Bits(1f / 61f);
                        Assert.Equal(0x3c864b8bu, sseControlBits);
                        Assert.Equal(0x3c864b8au, ieeeDivBits);
                        Assert.Equal(sseControlBits, actualControlBits);
                        Assert.NotEqual(ieeeDivBits, actualControlBits);
                    }
                    finally
                    {
                        Object.DestroyImmediate(controlChild);
                        Object.DestroyImmediate(controlParent);
                    }
                }
                else
                {
                    Assert.True((measured - actual).magnitude < 1e-6f);
                }
            }
            finally { Object.DestroyImmediate(child); Object.DestroyImmediate(parent); }
        }
        static long UlpDistance(float a, float b)
        {
            Assert.True(float.IsFinite(a) && float.IsFinite(b));
            static long Ordered(float v)
            {
                int bits = BitConverter.SingleToInt32Bits(v);
                return bits < 0 ? (long)int.MinValue - bits : bits;
            }
            return Math.Abs(Ordered(a) - Ordered(b));
        }
        [MethodImpl(MethodImplOptions.NoInlining)]
        static uint SseReciprocalBits(float scale)
        {
            float estimate = Sse.IsSupported
                ? Sse.ReciprocalScalar(Vector128.CreateScalarUnsafe(scale)).ToScalar()
                : float.ReciprocalEstimate(scale);
            float first = estimate * (2.0000005f - scale * estimate);
            float refined = first * (2f - scale * first);
            return BitConverter.SingleToUInt32Bits(refined);
        }

        // tests/projects/solverpairorder --transform-inputs circle-planar/10/initial: the Linux
        // x86-64 Editor's inverse scales; the reciprocal starts from the host CPU's 12-bit SSE
        // rcpss estimate on x86_64 (whose lookup table can differ by 1 ULP between AMD and Intel
        // microarchitectures after refinement), shifting the inverse scale and its scaled
        // translation together as a coherent pair. Use Sse.ReciprocalScalar rather than
        // float.ReciprocalEstimate (which .NET 10 lowers to 14-bit AVX-512 vrcp14ss on AVX-512F
        // CPUs, diverging by 1 ULP from SSE rcpss in native unbound-world).
        [Fact]
        public void TheInverseScaleFollowsTheCpusReciprocal()
        {
            var parent = new GameObject("parent"); var child = new GameObject("child");
            try
            {
                child.transform.position = new Vector3(.3f,-.2f,2f);
                child.transform.localScale = new Vector3(-.9f,1.7f,-1.1f);
                parent.transform.position = child.transform.position;
                child.transform.SetParent(parent.transform,true);
                var inverse = child.transform.worldToLocalMatrix;
                bool x64 = Architecture == System.Runtime.InteropServices.Architecture.X64;
                if (x64)
                {
                    Assert.True(Sse.IsSupported);

                    uint rxBits = SseReciprocalBits(-.9f);
                    Assert.Contains(rxBits, new[] { 0xbf8e38e3u, 0xbf8e38e4u });
                    bool xLow = rxBits == 0xbf8e38e3u;
                    Assert.Equal(xLow ? -1.11111104f : -1.11111116f, inverse.m00);
                    Assert.Equal(xLow ? .333333313f : .333333373f, inverse.m03);
                    Assert.Equal(rxBits, BitConverter.SingleToUInt32Bits(Transform.ReciprocalScale(-.9f)));

                    uint ryBits = SseReciprocalBits(1.7f);
                    Assert.Contains(ryBits, new[] { 0x3f169696u, 0x3f169697u });
                    bool yHigh = ryBits == 0x3f169697u;
                    Assert.Equal(yHigh ? .588235319f : .588235259f, inverse.m11);
                    Assert.Equal(yHigh ? .117647067f : .117647052f, inverse.m13);
                    Assert.Equal(ryBits, BitConverter.SingleToUInt32Bits(Transform.ReciprocalScale(1.7f)));

                    uint rzBits = SseReciprocalBits(-1.1f);
                    Assert.Contains(rzBits, new[] { 0xbf68ba2eu, 0xbf68ba2fu });
                    bool zAway = rzBits == 0xbf68ba2fu;
                    Assert.Equal(zAway ? -.909090936f : -.9090909f, inverse.m22);
                    Assert.Equal(zAway ? 1.81818187f : 1.81818175f, inverse.m23);
                    Assert.Equal(rzBits, BitConverter.SingleToUInt32Bits(Transform.ReciprocalScale(-1.1f)));

                    // Managed fallback InverseTRS must match native worldToLocalMatrix bit-for-bit on x64
                    // (including AVX-512F hosts where float.ReciprocalEstimate would emit vrcp14ss).
                    var managedInverse = Transform.MultiplyAffine(
                        Transform.InverseTRS(Vector3.zero, Quaternion.identity, new Vector3(-.9f, 1.7f, -1.1f), true),
                        Transform.InverseTRS(new Vector3(.3f, -.2f, 2f), Quaternion.identity, Vector3.one, true));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(managedInverse.m00), BitConverter.SingleToUInt32Bits(inverse.m00));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(managedInverse.m11), BitConverter.SingleToUInt32Bits(inverse.m11));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(managedInverse.m22), BitConverter.SingleToUInt32Bits(inverse.m22));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(managedInverse.m03), BitConverter.SingleToUInt32Bits(inverse.m03));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(managedInverse.m13), BitConverter.SingleToUInt32Bits(inverse.m13));
                    Assert.Equal(BitConverter.SingleToUInt32Bits(managedInverse.m23), BitConverter.SingleToUInt32Bits(inverse.m23));
                }
                else
                {
                    void Close(float expected, float actual) =>
                        Assert.Equal(expected, actual, 1e-6f * Math.Abs(expected));
                    Close(-1.11111116f, inverse.m00);
                    Close(.588235259f, inverse.m11);
                    Close(-.9090909f, inverse.m22);
                    Close(.333333373f, inverse.m03);
                    Close(.117647052f, inverse.m13);
                    Close(1.81818175f, inverse.m23);
                }
            }
            finally { Object.DestroyImmediate(child); Object.DestroyImmediate(parent); }
        }
        [Fact]
        public void NestedPositionRetainsTheMeasuredVectorArithmetic()
        {
            var parent = new GameObject("parent"); var child = new GameObject("child");
            try
            {
                parent.transform.position = new Vector3(2.3f,-1.7f,.9f);
                parent.transform.rotation = Quaternion.Euler(17f,-29f,13f);
                parent.transform.localScale = new Vector3(-.9f,1.7f,1.1f);
                child.transform.SetParent(parent.transform,false);
                child.transform.localPosition = new Vector3(.7f,-.4f,1.2f);
                Assert.Equal(new Vector3(1.398917437f,-2.855077744f,1.574941278f),child.transform.position);
            }
            finally { Object.DestroyImmediate(child); Object.DestroyImmediate(parent); }
        }
        [Fact]
        public void CollapsedTransformRetainsAnAffineInverse()
        {
            var o = new GameObject("collapsed");
            try
            {
                o.transform.localScale = Vector3.zero;
                var inverse = o.transform.worldToLocalMatrix;
                for (int i=0;i<16;i++) Assert.Equal(i==15 ? 1f : 0f,inverse[i]);
            }
            finally { Object.DestroyImmediate(o); }
        }
        [Theory]
        [InlineData(11f,23f,.5f,.4f,.5f,.4f)]
        [InlineData(0f,90f,1f,.8f,1f,.8000001f)]
        public void ReparentingMeasuresScaleInTheOriginalRotationFrame(float parentAngle, float childAngle,
            float sx, float sy, float expectedX, float expectedY)
        {
            var parent = new GameObject("parent"); var child = new GameObject("child");
            try
            {
                parent.transform.rotation = Quaternion.Euler(0f,0f,parentAngle);
                child.transform.rotation = Quaternion.Euler(0f,0f,childAngle);
                child.transform.localScale = new Vector3(sx,sy,1f);
                child.transform.SetParent(parent.transform,true);
                Assert.Equal(new Vector3(expectedX,expectedY,1f),child.transform.localScale);
            }
            finally { Object.DestroyImmediate(child); Object.DestroyImmediate(parent); }
        }
    }
}
