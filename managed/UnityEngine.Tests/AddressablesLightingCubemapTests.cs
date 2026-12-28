using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Engine")]
    public class AddressablesLightingCubemapTests
    {
        static string ToHex(byte[] bytes)
        {
            var sb = new StringBuilder(bytes.Length * 2);
            foreach (byte b in bytes) sb.Append(b.ToString("x2", CultureInfo.InvariantCulture));
            return sb.ToString();
        }

        static YNode Seq(params YNode[] items) => new YNode { Kind = YKind.Seq, Items = items };

        static YNode MakeCubemapBody(string name, int width, TextureFormat format, int mipCount, bool readable,
            int lightmapFormat, int colorSpace, byte[] data)
        {
            return YNode.MakeMap(
                ("m_Name", YNode.MakeScalar(name)),
                ("m_Width", YNode.MakeScalar(width.ToString(CultureInfo.InvariantCulture))),
                ("m_Height", YNode.MakeScalar(width.ToString(CultureInfo.InvariantCulture))),
                ("m_TextureFormat", YNode.MakeScalar(((int)format).ToString(CultureInfo.InvariantCulture))),
                ("m_MipCount", YNode.MakeScalar(mipCount.ToString(CultureInfo.InvariantCulture))),
                ("m_IsReadable", YNode.MakeScalar(readable ? "1" : "0")),
                ("m_LightmapFormat", YNode.MakeScalar(lightmapFormat.ToString(CultureInfo.InvariantCulture))),
                ("m_ColorSpace", YNode.MakeScalar(colorSpace.ToString(CultureInfo.InvariantCulture))),
                ("image data", YNode.MakeScalar(ToHex(data)))
            );
        }

        static T CreateBlank<T>() where T : class
        {
            var ctor = typeof(T).GetConstructor(
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Public,
                null, Type.EmptyTypes, null);
            return (T)ctor!.Invoke(null);
        }

        sealed class WarningCapture : ILogHandler
        {
            readonly ILogHandler m_Inner;
            internal readonly List<string> Warnings = new List<string>();

            internal WarningCapture(ILogHandler inner) => m_Inner = inner;

            public void LogFormat(LogType type, Object context, string format, params object[] args)
            {
                if (type == LogType.Warning || type == LogType.Error)
                {
                    Warnings.Add(args == null || args.Length == 0
                        ? format
                        : string.Format(CultureInfo.InvariantCulture, format, args));
                }
                m_Inner?.LogFormat(type, context, format, args);
            }

            public void LogException(Exception exception, Object context) => m_Inner?.LogException(exception, context);
        }

        static List<string> CaptureWarnings(Action action)
        {
            var prev = Debug.unityLogger.logHandler;
            var capture = new WarningCapture(prev);
            Debug.unityLogger.logHandler = capture;
            try
            {
                action();
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
            }
            return capture.Warnings;
        }

        [Fact]
        public void CubemapReadSerialized_AndroidDoubleLdrAndRgbmPreserveUsageModeAndHdrDecode()
        {
            var prevColorSpace = QualitySettings.activeColorSpace;
            try
            {
                QualitySettings.s_ColorSpace = ColorSpace.Linear;

                // 6 faces * 1x1 * 4 bytes (RGBA32)
                var rgba = new byte[6 * 4];
                for (int f = 0; f < 6; f++)
                {
                    rgba[f * 4 + 0] = 204;
                    rgba[f * 4 + 1] = 102;
                    rgba[f * 4 + 2] = 51;
                    rgba[f * 4 + 3] = 255;
                }

                // Android DoubleLDR HDR cubemap: format=RGBA32 (4), m_LightmapFormat=7, m_ColorSpace=1 (sRGB)
                var dldr = CreateBlank<Cubemap>();
                var dldrWarnings = CaptureWarnings(() =>
                    dldr.ReadSerialized(MakeCubemapBody("Probe_Android", 1, TextureFormat.RGBA32, 1, true, HdrDecode.DoubleLdr, 1, rgba), null));
                Assert.Empty(dldrWarnings);
                Assert.Equal(HdrDecode.DoubleLdr, dldr.m_UsageMode);
                Assert.True(dldr.m_UsageSrgb);
                Assert.False(dldr.m_Linear);
                var dldrHdr = (Vector4)HdrDecode.Of(dldr);
                Assert.Equal(Mathf.Pow(2f, 2.2f), dldrHdr.x, 4);
                Assert.Equal(1f, dldrHdr.y, 4);
                var px = dldr.GetPixel(CubemapFace.PositiveX, 0, 0);
                Assert.Equal(204f / 255f, px.r, 3);
                Assert.Equal(102f / 255f, px.g, 3);
                Assert.Equal(51f / 255f, px.b, 3);

                // RGBM cubemap: format=RGBA32 (4), m_LightmapFormat=5, m_ColorSpace=1 (sRGB)
                var rgbm = CreateBlank<Cubemap>();
                var rgbmWarnings = CaptureWarnings(() =>
                    rgbm.ReadSerialized(MakeCubemapBody("Probe_RGBM", 1, TextureFormat.RGBA32, 1, true, HdrDecode.Rgbm, 1, rgba), null));
                Assert.Empty(rgbmWarnings);
                Assert.Equal(HdrDecode.Rgbm, rgbm.m_UsageMode);
                Assert.True(rgbm.m_UsageSrgb);
                Assert.False(rgbm.m_Linear);
                var rgbmHdr = (Vector4)HdrDecode.Of(rgbm);
                Assert.Equal(Mathf.Pow(5f, 2.2f), rgbmHdr.x, 4);
                Assert.Equal(2.2f, rgbmHdr.y, 4);

                Object.DestroyImmediate(dldr);
                Object.DestroyImmediate(rgbm);
            }
            finally
            {
                QualitySettings.s_ColorSpace = prevColorSpace;
            }
        }

        [Fact]
        public void CubemapReadSerialized_HdrFloatFormatsDecodeWithoutWarning()
        {
            // 1. RGBAFloat (format 20): 6 faces * 1x1 * 16 bytes
            var f32 = new byte[6 * 16];
            for (int f = 0; f < 6; f++)
            {
                BitConverter.TryWriteBytes(f32.AsSpan(f * 16 + 0, 4), 2.5f + f);
                BitConverter.TryWriteBytes(f32.AsSpan(f * 16 + 4, 4), 1.25f);
                BitConverter.TryWriteBytes(f32.AsSpan(f * 16 + 8, 4), 0.5f);
                BitConverter.TryWriteBytes(f32.AsSpan(f * 16 + 12, 4), 1f);
            }
            var cubeF32 = CreateBlank<Cubemap>();
            var w32 = CaptureWarnings(() =>
                cubeF32.ReadSerialized(MakeCubemapBody("Probe_F32", 1, TextureFormat.RGBAFloat, 1, true, 0, 0, f32), null));
            Assert.Empty(w32);
            Assert.True(cubeF32.m_Linear);
            Assert.False(cubeF32.m_UsageSrgb);
            Assert.Equal(new Vector4(1f, 1f, 0f, 0f), (Vector4)HdrDecode.Of(cubeF32));
            var p32 = cubeF32.GetPixel(CubemapFace.NegativeY, 0, 0); // face 3
            Assert.Equal(5.5f, p32.r, 4);
            Assert.Equal(1.25f, p32.g, 4);
            Assert.Equal(0.5f, p32.b, 4);
            Assert.Equal(1f, p32.a, 4);

            // 2. RGBAHalf (format 17): 6 faces * 1x1 * 8 bytes
            var f16 = new byte[6 * 8];
            for (int f = 0; f < 6; f++)
            {
                BitConverter.TryWriteBytes(f16.AsSpan(f * 8 + 0, 2), (Half)3.0f);
                BitConverter.TryWriteBytes(f16.AsSpan(f * 8 + 2, 2), (Half)0.75f);
                BitConverter.TryWriteBytes(f16.AsSpan(f * 8 + 4, 2), (Half)0.25f);
                BitConverter.TryWriteBytes(f16.AsSpan(f * 8 + 6, 2), (Half)1.0f);
            }
            var cubeF16 = CreateBlank<Cubemap>();
            var w16 = CaptureWarnings(() =>
                cubeF16.ReadSerialized(MakeCubemapBody("Probe_F16", 1, TextureFormat.RGBAHalf, 1, true, 0, 0, f16), null));
            Assert.Empty(w16);
            Assert.True(cubeF16.m_Linear);
            var p16 = cubeF16.GetPixel(CubemapFace.PositiveZ, 0, 0);
            Assert.Equal(3.0f, p16.r, 3);
            Assert.Equal(0.75f, p16.g, 3);
            Assert.Equal(0.25f, p16.b, 3);
            Assert.Equal(1.0f, p16.a, 3);

            // 3. RGB9e5Float (format 22): 6 faces * 1x1 * 4 bytes.
            // Exponent 16 -> scale 2^(16-24) = 2^-8; mantissas (256, 128, 64) -> (1.0, 0.5, 0.25).
            uint packed = (16u << 27) | 256u | (128u << 9) | (64u << 18);
            var e5 = new byte[6 * 4];
            for (int f = 0; f < 6; f++)
                BitConverter.TryWriteBytes(e5.AsSpan(f * 4, 4), packed);
            var cubeE5 = CreateBlank<Cubemap>();
            var wE5 = CaptureWarnings(() =>
                cubeE5.ReadSerialized(MakeCubemapBody("Probe_RGB9e5", 1, TextureFormat.RGB9e5Float, 1, true, 0, 0, e5), null));
            Assert.Empty(wE5);
            Assert.True(cubeE5.m_Linear);
            var pE5 = cubeE5.GetPixel(CubemapFace.PositiveX, 0, 0);
            Assert.Equal(1.0f, pE5.r, 4);
            Assert.Equal(0.5f, pE5.g, 4);
            Assert.Equal(0.25f, pE5.b, 4);
            Assert.Equal(1.0f, pE5.a, 4);

            // 4. Non-RGBA32 8-bit formats (RGB24, ARGB32, BGRA32) decode cleanly.
            var rgb24 = new byte[6 * 3];
            var argb32 = new byte[6 * 4];
            var bgra32 = new byte[6 * 4];
            for (int f = 0; f < 6; f++)
            {
                rgb24[f * 3 + 0] = 255; rgb24[f * 3 + 1] = 128; rgb24[f * 3 + 2] = 64;
                argb32[f * 4 + 0] = 200; argb32[f * 4 + 1] = 255; argb32[f * 4 + 2] = 128; argb32[f * 4 + 3] = 64;
                bgra32[f * 4 + 0] = 64; bgra32[f * 4 + 1] = 128; bgra32[f * 4 + 2] = 255; bgra32[f * 4 + 3] = 200;
            }
            var cubeRgb24 = CreateBlank<Cubemap>();
            var cubeArgb32 = CreateBlank<Cubemap>();
            var cubeBgra32 = CreateBlank<Cubemap>();
            Assert.Empty(CaptureWarnings(() =>
                cubeRgb24.ReadSerialized(MakeCubemapBody("Probe_RGB24", 1, TextureFormat.RGB24, 1, true, 0, 1, rgb24), null)));
            Assert.Empty(CaptureWarnings(() =>
                cubeArgb32.ReadSerialized(MakeCubemapBody("Probe_ARGB32", 1, TextureFormat.ARGB32, 1, true, 0, 1, argb32), null)));
            Assert.Empty(CaptureWarnings(() =>
                cubeBgra32.ReadSerialized(MakeCubemapBody("Probe_BGRA32", 1, TextureFormat.BGRA32, 1, true, 0, 1, bgra32), null)));
            Assert.Equal(255f / 255f, cubeRgb24.GetPixel(CubemapFace.PositiveX, 0, 0).r, 3);
            Assert.Equal(128f / 255f, cubeRgb24.GetPixel(CubemapFace.PositiveX, 0, 0).g, 3);
            Assert.Equal(64f / 255f, cubeRgb24.GetPixel(CubemapFace.PositiveX, 0, 0).b, 3);
            Assert.Equal(1f, cubeRgb24.GetPixel(CubemapFace.PositiveX, 0, 0).a, 3);
            Assert.Equal(200f / 255f, cubeArgb32.GetPixel(CubemapFace.PositiveX, 0, 0).a, 3);
            Assert.Equal(255f / 255f, cubeArgb32.GetPixel(CubemapFace.PositiveX, 0, 0).r, 3);
            Assert.Equal(64f / 255f, cubeBgra32.GetPixel(CubemapFace.PositiveX, 0, 0).b, 3);
            Assert.Equal(255f / 255f, cubeBgra32.GetPixel(CubemapFace.PositiveX, 0, 0).r, 3);
            Assert.Equal(200f / 255f, cubeBgra32.GetPixel(CubemapFace.PositiveX, 0, 0).a, 3);

            // 5. Truncated HDR, negative width, and >=32 mip count log warnings without throwing.
            var truncated = CreateBlank<Cubemap>();
            var wTrunc = CaptureWarnings(() =>
                truncated.ReadSerialized(MakeCubemapBody("Probe_Trunc", 2, TextureFormat.RGBAFloat, 1, true, 0, 0, new byte[16]), null));
            Assert.NotEmpty(wTrunc);

            var negWidth = CreateBlank<Cubemap>();
            var wNeg = CaptureWarnings(() =>
                negWidth.ReadSerialized(MakeCubemapBody("Probe_Neg", -4, TextureFormat.RGBA32, 1, true, 0, 1, new byte[24]), null));
            Assert.NotEmpty(wNeg);

            // Control: m_MipCount = 34 must not shift-wrap (32 -> 0) and must validate exact mip pixel count.
            // Width 2, 34 mips => 2x2 (4) + 33 * 1x1 (33) = 37 pixels/face * 6 = 222 pixels * 4 = 888 bytes.
            var hiMip = CreateBlank<Cubemap>();
            var wHiMipTrunc = CaptureWarnings(() =>
                hiMip.ReadSerialized(MakeCubemapBody("Probe_HiMipTrunc", 2, TextureFormat.RGBA32, 34, true, 0, 1, new byte[100]), null));
            Assert.NotEmpty(wHiMipTrunc);
            var wHiMipOk = CaptureWarnings(() =>
                hiMip.ReadSerialized(MakeCubemapBody("Probe_HiMipOk", 2, TextureFormat.RGBA32, 34, true, 0, 1, new byte[888]), null));
            Assert.Empty(wHiMipOk);

            Object.DestroyImmediate(cubeF32);
            Object.DestroyImmediate(cubeF16);
            Object.DestroyImmediate(cubeE5);
            Object.DestroyImmediate(cubeRgb24);
            Object.DestroyImmediate(cubeArgb32);
            Object.DestroyImmediate(cubeBgra32);
            Object.DestroyImmediate(truncated);
            Object.DestroyImmediate(negWidth);
            Object.DestroyImmediate(hiMip);
        }

        [Fact]
        public void BuiltSceneLightingData_RestoresAmbientProbeLightProbesReflectionAndLightOutput()
        {
            var prevColorSpace = QualitySettings.activeColorSpace;
            var prevActive = SceneRegistry.Active;
            SceneData scene = null;
            Cubemap skyCube = null;
            Cubemap probeCube = null;
            Texture2D lmTex = null;
            LightProbes probes = null;
            GameObject rpGo = null;
            GameObject lightGo = null;
            try
            {
                QualitySettings.s_ColorSpace = ColorSpace.Linear;

                skyCube = new Cubemap(2, TextureFormat.RGBAFloat, false) { name = "BuiltSkyCube" };
                probeCube = new Cubemap(2, TextureFormat.RGBAFloat, false) { name = "BuiltProbeCube" };
                lmTex = new Texture2D(2, 2, TextureFormat.RGBA32, false) { name = "BuiltLightmap" };
                probes = CreateBlank<LightProbes>();
                probes.ReadSerialized(YNode.MakeMap(
                    ("m_Name", YNode.MakeScalar("BuiltProbes")),
                    ("m_Data", YNode.MakeMap(
                        ("m_Positions", Seq(
                            YNode.MakeMap(("x", YNode.MakeScalar("0")), ("y", YNode.MakeScalar("0")), ("z", YNode.MakeScalar("0")))
                        )),
                        ("m_Tetrahedralization", YNode.MakeMap(
                            ("m_Tetrahedra", Seq()),
                            ("m_HullRays", Seq())
                        ))
                    )),
                    ("m_BakedCoefficients", Seq(
                        BuildShNode(0.45f, 0.35f, 0.25f)
                    )),
                    ("m_BakedLightOcclusion", Seq())
                ), null);

                var file = new LoadedFile();
                file.Objects[10] = skyCube;
                file.Objects[11] = probeCube;
                file.Objects[12] = lmTex;
                file.Objects[258000000] = probes;

                var rsBody = YNode.MakeMap(
                    ("m_AmbientMode", YNode.MakeScalar(((int)AmbientMode.Skybox).ToString(CultureInfo.InvariantCulture))),
                    ("m_AmbientIntensity", YNode.MakeScalar("0.5")),
                    ("m_DefaultReflectionMode", YNode.MakeScalar("0")),
                    ("m_AmbientProbe", BuildShNode(0.6f, 0.4f, 0.2f)),
                    ("m_GeneratedSkyboxReflection", YNode.MakeMap(("fileID", YNode.MakeScalar("10"))))
                );
                var lmBody = YNode.MakeMap(
                    ("m_LightingDataAsset", YNode.MakeMap(("fileID", YNode.MakeScalar("0")))),
                    ("m_LightmapsMode", YNode.MakeScalar("1")),
                    ("m_Lightmaps", Seq(
                        YNode.MakeMap(
                            ("m_Lightmap", YNode.MakeMap(("fileID", YNode.MakeScalar("12")))),
                            ("m_DirLightmap", YNode.MakeMap(("fileID", YNode.MakeScalar("0")))),
                            ("m_ShadowMask", YNode.MakeMap(("fileID", YNode.MakeScalar("0"))))
                        )
                    )),
                    ("m_LightProbes", YNode.MakeMap(("fileID", YNode.MakeScalar("258000000"))))
                );

                scene = SceneRegistry.Create("BuiltLightingTest", "Assets/BuiltLightingTest.unity", -1);
                scene.File = file;
                scene.IsLoaded = true;
                SceneRegistry.Active = scene;
                SceneSettings.Apply(new YDocument { ClassId = 104, FileId = 2, TypeName = "RenderSettings", Body = rsBody }, file, scene, firstOverride: true);
                SceneSettings.Apply(new YDocument { ClassId = 157, FileId = 3, TypeName = "LightmapSettings", Body = lmBody }, file, scene, firstOverride: true);

                // RenderSettings.ambientProbe must preserve baked SH AND scale by GammaToLinearSpace(ambientIntensity) in Skybox mode.
                float expectedScale = Mathf.GammaToLinearSpace(0.5f);
                var amb = RenderSettings.ambientProbe;
                Assert.Equal(0.6f * expectedScale, amb[0, 0], 4);
                Assert.Equal(0.4f * expectedScale, amb[1, 0], 4);
                Assert.Equal(0.2f * expectedScale, amb[2, 0], 4);

                // Control: in AmbientMode.Custom, ambientProbe returns the unscaled serialized probe.
                RenderSettings.ambientMode = AmbientMode.Custom;
                var ambCustom = RenderSettings.ambientProbe;
                Assert.Equal(0.6f, ambCustom[0, 0], 4);
                Assert.Equal(0.4f, ambCustom[1, 0], 4);
                Assert.Equal(0.2f, ambCustom[2, 0], 4);
                RenderSettings.ambientMode = AmbientMode.Skybox;

                // Default reflection resolves to built scene's m_GeneratedSkyboxReflection.
                Assert.Same(skyCube, RenderSettings.DefaultReflectionTexture);
                Assert.Same(skyCube, RenderSettings.defaultReflection);

                // LightmapSettings.lightProbes & lightmaps restored.
                Assert.NotNull(LightmapSettings.lightProbes);
                Assert.Equal(1, LightmapSettings.lightProbes.count);
                Assert.Equal(0.45f, LightmapSettings.lightProbes.bakedProbes[0][0, 0], 4);
                Assert.Equal(LightmapsMode.CombinedDirectional, LightmapSettings.lightmapsMode);
                Assert.Single(LightmapSettings.lightmaps);
                Assert.Same(lmTex, LightmapSettings.lightmaps[0].lightmapColor);

                // ReflectionProbe.ReadSerialized restores m_BakedTexture.
                rpGo = new GameObject("BuiltRP");
                var rp = rpGo.AddComponent<ReflectionProbe>();
                rp.ReadSerialized(YNode.MakeMap(
                    ("m_Mode", YNode.MakeScalar("0")),
                    ("m_BakedTexture", YNode.MakeMap(("fileID", YNode.MakeScalar("11"))))
                ), file);
                Assert.Same(probeCube, rp.bakedTexture);

                // Light.ReadSerialized restores m_BakingOutput.
                lightGo = new GameObject("BuiltLight");
                var light = lightGo.AddComponent<Light>();
                light.ReadSerialized(YNode.MakeMap(
                    ("m_Type", YNode.MakeScalar("1")),
                    ("m_BakingOutput", YNode.MakeMap(
                        ("probeOcclusionLightIndex", YNode.MakeScalar("2")),
                        ("occlusionMaskChannel", YNode.MakeScalar("1")),
                        ("lightmapBakeMode", YNode.MakeMap(
                            ("lightmapBakeType", YNode.MakeScalar(((int)LightmapBakeType.Mixed).ToString(CultureInfo.InvariantCulture))),
                            ("mixedLightingMode", YNode.MakeScalar(((int)MixedLightingMode.Shadowmask).ToString(CultureInfo.InvariantCulture)))
                        )),
                        ("isBaked", YNode.MakeScalar("1"))
                    ))
                ), file);
                Assert.Equal(2, light.bakingOutput.probeOcclusionLightIndex);
                Assert.Equal(1, light.bakingOutput.occlusionMaskChannel);
                Assert.Equal(LightmapBakeType.Mixed, light.bakingOutput.lightmapBakeType);
                Assert.Equal(MixedLightingMode.Shadowmask, light.bakingOutput.mixedLightingMode);
                Assert.True(light.bakingOutput.isBaked);
            }
            finally
            {
                if (rpGo != null) Object.DestroyImmediate(rpGo);
                if (lightGo != null) Object.DestroyImmediate(lightGo);
                if (skyCube != null) Object.DestroyImmediate(skyCube);
                if (probeCube != null) Object.DestroyImmediate(probeCube);
                if (lmTex != null) Object.DestroyImmediate(lmTex);
                if (probes != null) Object.DestroyImmediate(probes);
                LightmapSettings.Reset();
                SceneRegistry.Active = prevActive;
                if (scene != null && SceneRegistry.Get(scene.Handle) != null)
                    SceneRegistry.Forget(scene);
                QualitySettings.s_ColorSpace = prevColorSpace;
            }
        }

        static int StubHits(string member)
        {
            foreach (var hit in Stubs.HitReport())
                if (hit.Key == member) return hit.Value;
            return 0;
        }

        [Fact]
        public void ReadLightingData_UnmeasuredReleaseSuppressesMissingWarningOnlyWithBuiltEnvironment()
        {
            const string MissingLightingMember = "A scene without lighting data";
            var prevActive = SceneRegistry.Active;
            SceneData builtScene = null;
            SceneData emptyScene = null;
            try
            {
                using var _ = TestRelease.Pin(TestRelease.Unmeasured);

                // Built scene with inline m_AmbientProbe and m_LightingDataAsset = {fileID: 0}:
                // must NOT trigger "A scene without lighting data".
                var builtFile = new LoadedFile();
                builtScene = SceneRegistry.Create("BuiltEnvUnmeasured", "Assets/BuiltEnvUnmeasured.unity", -1);
                builtScene.File = builtFile;
                builtScene.IsLoaded = true;
                SceneRegistry.Active = builtScene;
                SceneSettings.Apply(new YDocument
                {
                    ClassId = 104,
                    FileId = 2,
                    TypeName = "RenderSettings",
                    Body = YNode.MakeMap(
                        ("m_AmbientMode", YNode.MakeScalar(((int)AmbientMode.Skybox).ToString(CultureInfo.InvariantCulture))),
                        ("m_AmbientIntensity", YNode.MakeScalar("1")),
                        ("m_AmbientProbe", BuildShNode(0.3f, 0.2f, 0.1f))
                    ),
                }, builtFile, builtScene, firstOverride: true);
                int beforeBuilt = StubHits(MissingLightingMember);
                var builtWarnings = CaptureWarnings(() =>
                    SceneSettings.Apply(new YDocument
                    {
                        ClassId = 157,
                        FileId = 3,
                        TypeName = "LightmapSettings",
                        Body = YNode.MakeMap(("m_LightingDataAsset", YNode.MakeMap(("fileID", YNode.MakeScalar("0"))))),
                    }, builtFile, builtScene, firstOverride: true));
                Assert.Equal(beforeBuilt, StubHits(MissingLightingMember));
                Assert.DoesNotContain(builtWarnings, w => w.Contains("without lighting data", StringComparison.OrdinalIgnoreCase));

                // Control: empty scene with NO inline m_AmbientProbe / m_GeneratedSkyboxReflection
                // and m_LightingDataAsset = {fileID: 0} still hits the unmeasured-release fallback
                // stub (Stubs.Ignored logs once per process, so track hit count across test order).
                var emptyFile = new LoadedFile();
                emptyScene = SceneRegistry.Create("EmptyEnvUnmeasured", "Assets/EmptyEnvUnmeasured.unity", -1);
                emptyScene.File = emptyFile;
                emptyScene.IsLoaded = true;
                SceneRegistry.Active = emptyScene;
                SceneSettings.Apply(new YDocument
                {
                    ClassId = 104,
                    FileId = 2,
                    TypeName = "RenderSettings",
                    Body = YNode.MakeMap(
                        ("m_AmbientMode", YNode.MakeScalar(((int)AmbientMode.Skybox).ToString(CultureInfo.InvariantCulture))),
                        ("m_AmbientIntensity", YNode.MakeScalar("1"))
                    ),
                }, emptyFile, emptyScene, firstOverride: true);
                int beforeEmpty = StubHits(MissingLightingMember);
                var emptyWarnings = CaptureWarnings(() =>
                    SceneSettings.Apply(new YDocument
                    {
                        ClassId = 157,
                        FileId = 3,
                        TypeName = "LightmapSettings",
                        Body = YNode.MakeMap(("m_LightingDataAsset", YNode.MakeMap(("fileID", YNode.MakeScalar("0"))))),
                    }, emptyFile, emptyScene, firstOverride: true));
                Assert.Equal(beforeEmpty + 1, StubHits(MissingLightingMember));
                if (beforeEmpty == 0)
                    Assert.Contains(emptyWarnings, w => w.Contains("without lighting data", StringComparison.OrdinalIgnoreCase));
            }
            finally
            {
                LightmapSettings.Reset();
                SceneRegistry.Active = prevActive;
                if (builtScene != null && SceneRegistry.Get(builtScene.Handle) != null)
                    SceneRegistry.Forget(builtScene);
                if (emptyScene != null && SceneRegistry.Get(emptyScene.Handle) != null)
                    SceneRegistry.Forget(emptyScene);
            }
        }

        [Fact]
        public void CustomReflectionProbe_DeserializesAndBindsCustomBakedTextureAndHdrDecode()
        {
            var prevColorSpace = QualitySettings.s_ColorSpace;
            Cubemap customCube = null;
            GameObject rpGo = null;
            GameObject emptyRpGo = null;
            try
            {
                customCube = CreateBlank<Cubemap>();
                byte[] faceBytes = new byte[6 * 4];
                for (int i = 0; i < 6; i++)
                {
                    faceBytes[i * 4 + 0] = 200;
                    faceBytes[i * 4 + 1] = 150;
                    faceBytes[i * 4 + 2] = 100;
                    faceBytes[i * 4 + 3] = 255;
                }
                customCube.ReadSerialized(YNode.MakeMap(
                    ("m_Name", YNode.MakeScalar("CustomProbeCube")),
                    ("m_Width", YNode.MakeScalar("1")),
                    ("m_Height", YNode.MakeScalar("1")),
                    ("m_TextureFormat", YNode.MakeScalar("4")),
                    ("m_MipCount", YNode.MakeScalar("1")),
                    ("m_ImageCount", YNode.MakeScalar("6")),
                    ("m_LightmapFormat", YNode.MakeScalar("7")),
                    ("m_ColorSpace", YNode.MakeScalar("1")),
                    ("image data", YNode.MakeScalar(Convert.ToHexString(faceBytes)))
                ), null);

                var file = new LoadedFile();
                file.Objects[2004] = customCube;

                rpGo = new GameObject("CustomRP");
                rpGo.transform.position = Vector3.zero;
                var rp = rpGo.AddComponent<ReflectionProbe>();
                rp.ReadSerialized(YNode.MakeMap(
                    ("m_Mode", YNode.MakeScalar(((int)ReflectionProbeMode.Custom).ToString(CultureInfo.InvariantCulture))),
                    ("m_BoxSize", YNode.MakeMap(("x", YNode.MakeScalar("10")), ("y", YNode.MakeScalar("10")), ("z", YNode.MakeScalar("10")))),
                    ("m_IntensityMultiplier", YNode.MakeScalar("1.5")),
                    ("m_CustomBakedTexture", YNode.MakeMap(("fileID", YNode.MakeScalar("2004")))),
                    ("m_BakedTexture", YNode.MakeMap(("fileID", YNode.MakeScalar("0"))))
                ), file);
                rp.OnEngineEnable();

                Assert.Equal(ReflectionProbeMode.Custom, rp.mode);
                Assert.Same(customCube, rp.customBakedTexture);
                Assert.Same(customCube, rp.texture);
                Assert.Equal(1.5f, rp.intensity, 4);

                int specCube0 = Shader.PropertyToID("unity_SpecCube0");
                int specHdr0 = Shader.PropertyToID("unity_SpecCube0_HDR");
                var rendererBounds = new Bounds(Vector3.zero, Vector3.one);

                // Gamma color space: DoubleLDR cubemap HDR decode x = 2 * intensity (no gamma-to-linear curve on intensity).
                QualitySettings.s_ColorSpace = ColorSpace.Gamma;
                var propsGamma = ReflectionProbe.Apply(rendererBounds, ReflectionProbeUsage.BlendProbes, null);
                Assert.NotNull(propsGamma);
                Assert.Same(customCube, propsGamma[specCube0]);
                var hdrGamma = (Vector4)propsGamma[specHdr0];
                Assert.Equal(rp.textureHDRDecodeValues, hdrGamma);
                Assert.Equal(2.0f * 1.5f, hdrGamma.x, 4);

                // Linear color space: intensity passes through GammaToLinearSpace.
                QualitySettings.s_ColorSpace = ColorSpace.Linear;
                var propsLinear = ReflectionProbe.Apply(rendererBounds, ReflectionProbeUsage.BlendProbes, null);
                Assert.NotNull(propsLinear);
                Assert.Same(customCube, propsLinear[specCube0]);
                var hdrLinear = (Vector4)propsLinear[specHdr0];
                Assert.Equal(rp.textureHDRDecodeValues, hdrLinear);
                Assert.Equal(4.5947938f * Mathf.GammaToLinearSpace(1.5f), hdrLinear.x, 3);

                // Control: Custom probe with null m_CustomBakedTexture does not claim specular slots.
                rp.OnEngineDisable();
                emptyRpGo = new GameObject("EmptyCustomRP");
                emptyRpGo.transform.position = Vector3.zero;
                var emptyRp = emptyRpGo.AddComponent<ReflectionProbe>();
                emptyRp.ReadSerialized(YNode.MakeMap(
                    ("m_Mode", YNode.MakeScalar(((int)ReflectionProbeMode.Custom).ToString(CultureInfo.InvariantCulture))),
                    ("m_BoxSize", YNode.MakeMap(("x", YNode.MakeScalar("10")), ("y", YNode.MakeScalar("10")), ("z", YNode.MakeScalar("10")))),
                    ("m_CustomBakedTexture", YNode.MakeMap(("fileID", YNode.MakeScalar("0"))))
                ), file);
                emptyRp.OnEngineEnable();
                Assert.Null(emptyRp.texture);
                var propsEmpty = ReflectionProbe.Apply(rendererBounds, ReflectionProbeUsage.BlendProbes, null);
                Assert.Null(propsEmpty);
            }
            finally
            {
                if (rpGo != null) Object.DestroyImmediate(rpGo);
                if (emptyRpGo != null) Object.DestroyImmediate(emptyRpGo);
                if (customCube != null) Object.DestroyImmediate(customCube);
                QualitySettings.s_ColorSpace = prevColorSpace;
            }
        }

        static YNode BuildShNode(float r0, float g0, float b0)
        {
            var pairs = new (string, YNode)[27];
            for (int k = 0; k < 27; k++)
            {
                float v = k switch { 0 => r0, 9 => g0, 18 => b0, _ => 0f };
                pairs[k] = ($"sh[{k,2}]", YNode.MakeScalar(v.ToString("R", CultureInfo.InvariantCulture)));
            }
            return YNode.MakeMap(pairs);
        }
    }
}
