using System;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Built-in forward spherical harmonic lights (<see cref="ForwardLights.WithSphericalLights"/>)
    /// always accumulate linear irradiance into <see cref="SphericalHarmonicsL2"/> because Built-in
    /// shaders (<c>ShadeSH9</c> / <c>ShadeSHPerPixel</c>) apply <c>LinearToGammaSpace</c> under
    /// <c>UNITY_COLORSPACE_GAMMA</c>.
    /// </summary>
    public sealed class ForwardLightsSphericalShTests
    {
        static Color EvaluateShadeSH9(in SphericalHarmonicsL2 sh, Vector3 normal, bool gammaSpace)
        {
            sh.ShaderConstants(out var ar, out var ag, out var ab, out var br, out var bg, out var bb, out var c);
            var n4 = new Vector4(normal.x, normal.y, normal.z, 1f);
            var vB = new Vector4(normal.x * normal.y, normal.y * normal.z, normal.z * normal.z, normal.x * normal.z);
            float vC = normal.x * normal.x - normal.y * normal.y;
            float r = Vector4.Dot(ar, n4) + Vector4.Dot(br, vB) + c.x * vC;
            float g = Vector4.Dot(ag, n4) + Vector4.Dot(bg, vB) + c.y * vC;
            float b = Vector4.Dot(ab, n4) + Vector4.Dot(bb, vB) + c.z * vC;
            if (gammaSpace)
            {
                r = Mathf.LinearToGammaSpace(r);
                g = Mathf.LinearToGammaSpace(g);
                b = Mathf.LinearToGammaSpace(b);
            }
            return new Color(r, g, b, 1f);
        }

        [Fact]
        public void GammaSpaceSphericalLightsAccumulateLinearIrradianceAndAvoidDoubleGamma()
        {
            var prevColorSpace = QualitySettings.activeColorSpace;
            bool prevLinearIntensity = GraphicsSettings.lightsUseLinearIntensity;
            var dirGo = new GameObject("sh-dir-gamma");
            var pointGo = new GameObject("sh-point-gamma");
            try
            {
                QualitySettings.s_ColorSpace = ColorSpace.Gamma;
                GraphicsSettings.lightsUseLinearIntensity = false;

                var dir = dirGo.AddComponent<Light>();
                dir.type = LightType.Directional;
                // forward = (0, 0, -1) => direction to light = (0, 0, +1).
                dir.transform.forward = new Vector3(0f, 0f, -1f);
                // Covers above sRGB knee (0.5), below sRGB knee (0.02), and HDR after intensity=2 (1.5).
                dir.color = new Color(0.5f, 0.02f, 0.75f, 1f);
                dir.intensity = 1f;

                var lights = new ForwardLights.ObjectLights();
                lights.AddSpherical(dir, 1f);

                var sh = ForwardLights.WithSphericalLights(default, lights, Vector3.zero);
                var expectedLin = dir.FinalColor(linear: true);
                var expectedSh = default(SphericalHarmonicsL2);
                expectedSh.AddDirectionalLight(Vector3.forward, expectedLin, 0.5f);

                for (int ch = 0; ch < 3; ch++)
                    for (int k = 0; k < 9; k++)
                        Assert.Equal(expectedSh[ch, k], sh[ch, k], 5);

                // Evaluating ShadeSH9 in Gamma space applies LinearToGammaSpace once and must match
                // the pixel-light gamma FinalColor(false) — never double-gamma brightened (~0.735).
                var pixelGamma = dir.FinalColor(linear: false);
                var shadedGamma = EvaluateShadeSH9(in sh, Vector3.forward, gammaSpace: true);
                Assert.Equal(pixelGamma.r, shadedGamma.r, 4);
                Assert.Equal(pixelGamma.g, shadedGamma.g, 4);
                Assert.Equal(pixelGamma.b, shadedGamma.b, 4);

                // Intensity != 1 with lightsUseLinearIntensity = false: (color * intensity).linear
                // matches pixel light color * intensity after ShadeSH9's LinearToGammaSpace.
                dir.intensity = 2f;
                var shHdr = ForwardLights.WithSphericalLights(default, lights, Vector3.zero);
                var shadedHdr = EvaluateShadeSH9(in shHdr, Vector3.forward, gammaSpace: true);
                var pixelHdr = dir.FinalColor(linear: false);
                Assert.Equal(pixelHdr.r, shadedHdr.r, 4);
                Assert.Equal(pixelHdr.g, shadedHdr.g, 4);
                Assert.Equal(pixelHdr.b, shadedHdr.b, 4);

                // lightsUseLinearIntensity = true in Gamma space: uses color.linear * tint * intensity.
                GraphicsSettings.lightsUseLinearIntensity = true;
                dir.useColorTemperature = true;
                dir.colorTemperature = 3000f;
                var shLinInt = ForwardLights.WithSphericalLights(default, lights, Vector3.zero);
                var expectedLinInt = dir.FinalColor(linear: true);
                var evalLinInt = EvaluateShadeSH9(in shLinInt, Vector3.forward, gammaSpace: false);
                Assert.Equal(expectedLinInt.r, evalLinInt.r, 4);
                Assert.Equal(expectedLinInt.g, evalLinInt.g, 4);
                Assert.Equal(expectedLinInt.b, evalLinInt.b, 4);

                // Point light in Gamma space: distance attenuation and share scale the linear color.
                GraphicsSettings.lightsUseLinearIntensity = false;
                var point = pointGo.AddComponent<Light>();
                point.type = LightType.Point;
                point.transform.position = new Vector3(0f, 0f, 2f);
                point.range = 10f;
                point.color = new Color(0.5f, 0.5f, 0.5f, 1f);
                point.intensity = 1f;

                lights.Clear();
                lights.AddSpherical(point, 0.6f);
                var shPoint = ForwardLights.WithSphericalLights(default, lights, Vector3.zero);
                // d = 2 / 10 = 0.2 => atten = 1 / (1 + 25 * 0.04) = 0.5; scale = 0.6 * 0.5 = 0.3.
                float expectedPointLin = Mathf.GammaToLinearSpace(0.5f) * 0.3f;
                var evalPoint = EvaluateShadeSH9(in shPoint, Vector3.forward, gammaSpace: false);
                Assert.Equal(expectedPointLin, evalPoint.r, 5);
                Assert.Equal(expectedPointLin, evalPoint.g, 5);
                Assert.Equal(expectedPointLin, evalPoint.b, 5);
            }
            finally
            {
                QualitySettings.s_ColorSpace = prevColorSpace;
                GraphicsSettings.lightsUseLinearIntensity = prevLinearIntensity;
                Object.DestroyImmediate(dirGo);
                Object.DestroyImmediate(pointGo);
            }
        }

        [Fact]
        public void LinearSpaceSphericalLightsControlMatchesLinearFinalColor()
        {
            var prevColorSpace = QualitySettings.activeColorSpace;
            bool prevLinearIntensity = GraphicsSettings.lightsUseLinearIntensity;
            var dirGo = new GameObject("sh-dir-linear");
            try
            {
                GraphicsSettings.lightsUseLinearIntensity = false;
                var dir = dirGo.AddComponent<Light>();
                dir.type = LightType.Directional;
                dir.transform.forward = new Vector3(0f, 0f, -1f);
                dir.color = new Color(0.5f, 0.25f, 0.1f, 1f);
                dir.intensity = 1.5f;

                var lights = new ForwardLights.ObjectLights();
                lights.AddSpherical(dir, 0.8f);

                QualitySettings.s_ColorSpace = ColorSpace.Linear;
                var shLinear = ForwardLights.WithSphericalLights(default, lights, Vector3.zero);

                QualitySettings.s_ColorSpace = ColorSpace.Gamma;
                var shGamma = ForwardLights.WithSphericalLights(default, lights, Vector3.zero);

                // Linear SH coefficients produced for the same light must be identical in Gamma and Linear projects.
                for (int ch = 0; ch < 3; ch++)
                    for (int k = 0; k < 9; k++)
                        Assert.Equal(shLinear[ch, k], shGamma[ch, k], 6);

                var expectedLin = dir.FinalColor(linear: true) * 0.8f;
                var evalLin = EvaluateShadeSH9(in shLinear, Vector3.forward, gammaSpace: false);
                Assert.Equal(expectedLin.r, evalLin.r, 5);
                Assert.Equal(expectedLin.g, evalLin.g, 5);
                Assert.Equal(expectedLin.b, evalLin.b, 5);
            }
            finally
            {
                QualitySettings.s_ColorSpace = prevColorSpace;
                GraphicsSettings.lightsUseLinearIntensity = prevLinearIntensity;
                Object.DestroyImmediate(dirGo);
            }
        }
    }
}
