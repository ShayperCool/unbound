using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Rendering;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using UnityEngine.Tests;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>Graphics members pipelines, packages and editor tools reach at run time, as the
    /// Unity 6000.0.71f1 Editor answers them (tests/projects/graphicsgaps).</summary>
    public class GraphicsGapsTests
    {
        /// <summary>A SubShader's RenderPipeline tag lists pipeline names: no tag or no name runs
        /// everywhere; a name must equal one of the pipeline tag's comma-separated names as
        /// written, the pipelines' own tags in any case reading as their spelling (select.*).</summary>
        [Theory]
        [InlineData(null, "", true)]
        [InlineData(null, "UniversalPipeline", true)]
        [InlineData("", "", true)]
        [InlineData("", "Foo", true)]
        [InlineData("UniversalPipeline", "", false)]
        [InlineData("UniversalPipeline", "UniversalPipeline", true)]
        [InlineData("UniversalPipeline", "UniversalPipeline,Foo", true)]
        [InlineData("UniversalPipeline", "Foo, UniversalPipeline", false)]
        [InlineData(" UniversalPipeline", "Foo, UniversalPipeline", true)]
        [InlineData("UniversalPipeline", "universalpipeline", false)]
        [InlineData("universalpipeline", "UniversalPipeline", true)]
        [InlineData("universalpipeline", "universalpipeline", false)]
        [InlineData("UniversalPipeline,HDRenderPipeline", "HDRenderPipeline", true)]
        [InlineData("HDRenderPipeline", "HDRenderPipeline,UniversalPipeline", true)]
        [InlineData("Foo", "Foo", true)]
        [InlineData("foo", "Foo", false)]
        [InlineData(" ", "", false)]
        public void PipelineTagsMatchByName(string tag, string pipeline, bool runs) =>
            Assert.Equal(runs, ShaderDeclarations.RunsUnder(tag, pipeline));

        /// <summary>A tile covers 64 KiB in the standard sparse block shape; an unloaded tile reads
        /// zero, a loaded one its pixels, UnloadTile zeroes it again (sparse.*).</summary>
        [Fact]
        public void SparseTextureTilesAreLoadedAndUnloaded()
        {
            Assert.True(SystemInfo.supportsSparseTextures);
            var texture = new SparseTexture(256, 256, TextureFormat.RGBA32, 1);
            Assert.True(texture.isCreated);
            Assert.Equal((128, 128), (texture.tileWidth, texture.tileHeight));
            Assert.Equal(GraphicsFormat.R8G8B8A8_UNorm, texture.graphicsFormat);
            Assert.Equal(256, texture.width);
            texture.UpdateTile(1, 0, 0, Enumerable.Repeat(new Color32(255, 0, 0, 255), 128 * 128).ToArray());
            Assert.Equal(new Color32(255, 0, 0, 255), (Color32)texture.Tiles.GetPixel(200, 10));
            Assert.Equal(new Color32(0, 0, 0, 0), (Color32)texture.Tiles.GetPixel(10, 10));
            texture.UnloadTile(1, 0, 0);
            Assert.Equal(new Color32(0, 0, 0, 0), (Color32)texture.Tiles.GetPixel(200, 10));
            // A material given the texture once keeps its handle: a tile changed afterwards is
            // sent at once, under that handle.
            var material = new Material(Shader.Find("Unlit/Texture") ?? ShaderUtil.CreateShaderAsset("Shader \"Tests/SparseUser\" { SubShader { Pass { } } }"));
            material.mainTexture = texture;
            material.Sync();
            var tiles = texture.Tiles;
            ulong handle = TextureHandles.Of(texture);
            uint sent = tiles.updateCount;
            texture.UpdateTile(0, 1, 0, Enumerable.Repeat(new Color32(0, 255, 0, 255), 128 * 128).ToArray());
            Assert.True(tiles.updateCount > sent);
            Assert.Equal(handle, TextureHandles.Of(texture));
            var blue = new byte[128 * 128 * 4];
            for (int i = 0; i < blue.Length; i += 4) { blue[i + 2] = 255; blue[i + 3] = 255; }
            texture.UpdateTileRaw(1, 1, 0, blue);
            Assert.Equal(new Color32(0, 0, 255, 255), (Color32)texture.Tiles.GetPixel(200, 200));
            texture.UnloadTile(1, 1, 0);
            Assert.Equal(new Color32(0, 0, 0, 0), (Color32)texture.Tiles.GetPixel(200, 200));
            // A tile past the texture is no tile: nothing changes.
            texture.UpdateTile(5, 5, 0, new Color32[128 * 128]);
            Assert.Throws<ArgumentException>(() => texture.UpdateTile(0, 0, 0, new Color32[3]));
            UnityEngine.Object.DestroyImmediate(texture);

            var r8 = new SparseTexture(512, 512, GraphicsFormat.R8_UNorm, 1);
            Assert.Equal((256, 256), (r8.tileWidth, r8.tileHeight));
            UnityEngine.Object.DestroyImmediate(r8);
            Assert.Throws<ArgumentException>(() => new SparseTexture(256, 256, TextureFormat.DXT1Crunched, 1));
        }

        /// <summary>A texture under 64 KiB is refused with the Editor's error, and is no texture.</summary>
        [Fact]
        public void ASmallSparseTextureIsRefused()
        {
            var logged = new List<string>();
            Application.LogCallback listen = (message, _, type) => { if (type == LogType.Error) logged.Add(message); };
            Application.logMessageReceived += listen;
            try
            {
                var texture = new SparseTexture(64, 64, TextureFormat.RGBA32, 1);
                Assert.False(texture.isCreated);
            }
            finally { Application.logMessageReceived -= listen; }
            Assert.Equal(new[] { "SparseTexture creation failed. The minimum size in bytes of a SparseTexture is 64KB." }, logged);
        }

        sealed class ErrorCaptureHandler : ILogHandler
        {
            readonly List<string> m_Errors;
            internal ErrorCaptureHandler(List<string> errors) => m_Errors = errors;
            public void LogException(Exception exception, UnityEngine.Object context) { }
            public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args)
            {
                if (logType == LogType.Error)
                    m_Errors.Add(args == null || args.Length == 0 ? format : string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args));
            }
        }

        [Fact]
        public void MetalSparseTextureUses16KiBTilesAndChecks64KiBMinimum()
        {
            var previous = GraphicsDeviceProfile.Current;
            try
            {
                GraphicsDeviceProfile.Select("Metal");
                using var measured = TestRelease.Pin(TestRelease.Measured);
                foreach (var (format, expectedW, expectedH) in new[]
                {
                    (GraphicsFormat.R8_UNorm, 128, 128),
                    (GraphicsFormat.R8_SNorm, 128, 128),
                    (GraphicsFormat.R8G8_UNorm, 128, 64),
                    (GraphicsFormat.R16_UNorm, 128, 64),
                    (GraphicsFormat.R8G8B8A8_UNorm, 64, 64),
                    (GraphicsFormat.B8G8R8A8_UNorm, 64, 64),
                    (GraphicsFormat.R16G16B16A16_SFloat, 64, 32),
                    (GraphicsFormat.R32G32B32A32_SFloat, 32, 32),
                })
                {
                    var tex = new SparseTexture(512, 512, format, 1);
                    Assert.True(tex.isCreated);
                    Assert.Equal((expectedW, expectedH), (tex.tileWidth, tex.tileHeight));
                    UnityEngine.Object.DestroyImmediate(tex);
                }

                // Minimum size remains 64 KiB on Metal even with 16 KiB tiles.
                var logged = new List<string>();
                Application.LogCallback listen = (message, _, type) => { if (type == LogType.Error) logged.Add(message); };
                Application.logMessageReceived += listen;
                try
                {
                    var tooSmall = new SparseTexture(64, 64, GraphicsFormat.R8G8B8A8_UNorm, 1);
                    Assert.True(tooSmall == null);
                    Assert.False(tooSmall.isCreated);

                    var unsupported = new SparseTexture(512, 512, GraphicsFormat.R8_UInt, 1);
                    Assert.True(unsupported == null);
                    Assert.False(unsupported.isCreated);
                }
                finally { Application.logMessageReceived -= listen; }
                Assert.Equal(new[]
                {
                    "SparseTexture creation failed. The minimum size in bytes of a SparseTexture is 64KB.",
                    "Texture creation failed. 'R8_UInt' is not supported for Sparse usage on this platform. Use 'SystemInfo.IsFormatSupported' C# API to check format support.",
                }, logged);

                // 128x128 RGBA32 (64 KiB) succeeds with 64x64 tiles and loads/unloads cleanly.
                var rgba = new SparseTexture(128, 128, GraphicsFormat.R8G8B8A8_UNorm, 1);
                Assert.True(rgba.isCreated);
                Assert.Equal((64, 64), (rgba.tileWidth, rgba.tileHeight));
                rgba.UpdateTile(1, 0, 0, Enumerable.Repeat(new Color32(255, 0, 0, 255), 64 * 64).ToArray());
                Assert.Equal(new Color32(255, 0, 0, 255), (Color32)rgba.Tiles.GetPixel(96, 32));
                Assert.Equal(new Color32(0, 0, 0, 0), (Color32)rgba.Tiles.GetPixel(32, 32));
                rgba.UnloadTile(1, 0, 0);
                Assert.Equal(new Color32(0, 0, 0, 0), (Color32)rgba.Tiles.GetPixel(96, 32));
                UnityEngine.Object.DestroyImmediate(rgba);

                // BGRA32 UpdateTileRaw preserves raw byte layout without swapping channels.
                var bgra = new SparseTexture(128, 128, GraphicsFormat.B8G8R8A8_UNorm, 1);
                var raw = new byte[64 * 64 * 4];
                for (int i = 0; i < raw.Length; i += 4) { raw[i] = 10; raw[i + 1] = 20; raw[i + 2] = 30; raw[i + 3] = 255; }
                bgra.UpdateTileRaw(0, 0, 0, raw);
                var stored = bgra.Tiles.GetPixelData<byte>(0);
                Assert.Equal(new byte[] { 10, 20, 30, 255 }, new[] { stored[0], stored[1], stored[2], stored[3] });
                UnityEngine.Object.DestroyImmediate(bgra);

                // Coded signed sparse format (R8_SNorm) supports UpdateTileRaw directly and reads
                // missing channels as 1 (matching Texture2D R8_SIGNED); uncoded sparse formats
                // (e.g. E5B9G9R9_UFloatPack32) initialize missing alpha to opaque black and fail
                // loudly on UpdateTileRaw instead of mangling texels.
                var uncodedErrors = new List<string>();
                var previousLogHandler = Debug.unityLogger.logHandler;
                Debug.unityLogger.logHandler = new ErrorCaptureHandler(uncodedErrors);
                try
                {
                    var r8Snorm = new SparseTexture(256, 256, GraphicsFormat.R8_SNorm, 1);
                    Assert.True(r8Snorm.isCreated);
                    Assert.Equal((128, 128), (r8Snorm.tileWidth, r8Snorm.tileHeight));
                    Assert.Equal(new Color(0f, 1f, 1f, 1f), r8Snorm.Tiles.GetPixel(10, 10));
                    uint beforeUpdate = r8Snorm.updateCount;
                    var signedTile = new byte[128 * 128];
                    Array.Fill(signedTile, (byte)32);
                    r8Snorm.UpdateTileRaw(0, 0, 0, signedTile);
                    Assert.Equal(beforeUpdate + 1, r8Snorm.updateCount);
                    Assert.Equal(new Color(32f / 127f, 1f, 1f, 1f), r8Snorm.Tiles.GetPixel(10, 10));
                    r8Snorm.UnloadTile(0, 0, 0);
                    Assert.Equal(new Color(0f, 1f, 1f, 1f), r8Snorm.Tiles.GetPixel(10, 10));
                    UnityEngine.Object.DestroyImmediate(r8Snorm);

                    GraphicsDeviceProfile.Select("OpenGLCore");
                    var rgb9e5 = new SparseTexture(256, 256, GraphicsFormat.E5B9G9R9_UFloatPack32, 1);
                    Assert.True(rgb9e5.isCreated);
                    Assert.Equal(new Color32(0, 0, 0, 255), (Color32)rgb9e5.Tiles.GetPixel(10, 10));
                    uint beforeRgb9e5 = rgb9e5.updateCount;
                    rgb9e5.UpdateTileRaw(0, 0, 0, new byte[128 * 128 * 4]);
                    Assert.Equal(beforeRgb9e5, rgb9e5.updateCount);
                    UnityEngine.Object.DestroyImmediate(rgb9e5);
                    GraphicsDeviceProfile.Select("Metal");
                }
                finally { Debug.unityLogger.logHandler = previousLogHandler; }
                Assert.Equal(new[]
                {
                    "Unbound: SparseTexture.UpdateTileRaw for format E5B9G9R9_UFloatPack32 is not supported (unmeasured).",
                }, uncodedErrors);

                // Unmeasured release families retain the 64 KiB fallback tile shapes on Metal.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var fallback = new SparseTexture(256, 256, GraphicsFormat.R8G8B8A8_UNorm, 1);
                    Assert.Equal((128, 128), (fallback.tileWidth, fallback.tileHeight));
                    UnityEngine.Object.DestroyImmediate(fallback);
                }
            }
            finally
            {
                GraphicsDeviceProfile.Select(previous.Type.ToString());
            }
        }

        /// <summary>Anamorphism is kept between -1 and 1 (NaN stays) and copied (anamorphism.*).</summary>
        [Fact]
        public void AnamorphismIsClampedAndCopied()
        {
            var go = new GameObject("anamorphic");
            var camera = go.AddComponent<Camera>();
            Assert.Equal(0f, camera.anamorphism);
            camera.anamorphism = 2f;
            Assert.Equal(1f, camera.anamorphism);
            camera.anamorphism = -2f;
            Assert.Equal(-1f, camera.anamorphism);
            camera.anamorphism = float.NaN;
            Assert.True(float.IsNaN(camera.anamorphism));
            camera.anamorphism = 0.5f;
            var other = new GameObject("copy").AddComponent<Camera>();
            other.CopyFrom(camera);
            Assert.Equal(0.5f, other.anamorphism);
            UnityEngine.Object.DestroyImmediate(other.gameObject);
            UnityEngine.Object.DestroyImmediate(go);
        }

        [Fact]
        public void GiWorkflowModeIsOnDemand()
        {
#pragma warning disable 618
            Assert.Equal(Lightmapping.GIWorkflowMode.OnDemand, Lightmapping.giWorkflowMode);
            Lightmapping.giWorkflowMode = Lightmapping.GIWorkflowMode.Iterative;
            Assert.Equal(Lightmapping.GIWorkflowMode.OnDemand, Lightmapping.giWorkflowMode);
#pragma warning restore 618
        }

        /// <summary>Rendering layer names: any name is added up to 32, Default is neither renamed
        /// nor removed, an index out of range is refused, each with the Editor's error (layers.*).</summary>
        [Fact]
        public void RenderingLayerNamesAreEditedAsInTheEditor()
        {
            var saved = RenderingLayerMask.s_Names;
            var logged = new List<string>();
            Application.LogCallback listen = (message, _, type) => { if (type == LogType.Error) logged.Add(message); };
            Application.logMessageReceived += listen;
            try
            {
                RenderingLayerMask.s_Names = new[] { "Default", "Layer 1" };
                Assert.True(RenderPipelineEditorUtility.TryAddRenderingLayerName("Layer 1"));
                Assert.True(RenderPipelineEditorUtility.TryAddRenderingLayerName(""));
                Assert.Equal(new[] { "Default", "Layer 1", "Layer 1", "" }, RenderingLayerMask.s_Names);
                Assert.False(RenderPipelineEditorUtility.TrySetRenderingLayerName(0, "X"));
                Assert.True(RenderPipelineEditorUtility.TrySetRenderingLayerName(3, null));
                Assert.Equal("", RenderingLayerMask.RenderingLayerToName(3));
                Assert.False(RenderPipelineEditorUtility.TrySetRenderingLayerName(4, "Past"));
                Assert.False(RenderPipelineEditorUtility.TrySetRenderingLayerName(-1, "Negative"));
                while (RenderingLayerMask.GetRenderingLayerCount() < 32) RenderPipelineEditorUtility.TryAddRenderingLayerName("Fill");
                Assert.False(RenderPipelineEditorUtility.TryAddRenderingLayerName("Past"));
                while (RenderPipelineEditorUtility.TryRemoveLastRenderingLayerName()) { }
                Assert.Equal(new[] { "Default" }, RenderingLayerMask.s_Names);
            }
            finally
            {
                Application.logMessageReceived -= listen;
                RenderingLayerMask.s_Names = saved;
            }
            Assert.Equal(new[]
            {
                "Index 0 is reserved for Default Layer and it can't be edited.",
                "Out of range index for Rendering Layers: 4. Use index between 0 and 4",
                "Out of range index for Rendering Layers: -1. Use index between 0 and 4",
                "TryAddRenderingLayerName can't add more Rendering Layers because the maximum amount of supported Rendering Layers is 32.",
                "Rendering layers always need at least one default layer. It's not possible to remove the default layer.",
            }, logged);
        }

        sealed class LimitedLayers : RenderingLayersLimitSettings
        {
            internal int Max;
            protected override int maxRenderingLayersForPipeline => Max;
        }

        [Theory]
        [InlineData(16, 16)]
        [InlineData(32, 32)]
        [InlineData(2, 2)]
        [InlineData(1, 32)]
        [InlineData(33, 32)]
        [InlineData(-4, 32)]
        public void ALayerLimitOutsideTwoToThirtyTwoIsThirtyTwo(int limit, int supported) =>
            Assert.Equal(supported, new LimitedLayers { Max = limit }.maxSupportedRenderingLayers);

        /// <summary>A pipeline asset type's pipeline type: its generic argument; a type that is no
        /// pipeline asset has none.</summary>
        [Fact]
        public void PipelineTypesComeFromTheAssetType()
        {
            Assert.Null(RenderPipelineEditorUtility.GetPipelineTypeFromPipelineAssetType(typeof(Material)));
            Assert.Equal(typeof(ProbePipeline), RenderPipelineEditorUtility.GetPipelineTypeFromPipelineAssetType(typeof(ProbePipelineAsset)));
        }

        sealed class ProbePipeline : RenderPipeline
        {
            protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
        }

        sealed class ProbePipelineAsset : RenderPipelineAsset<ProbePipeline>
        {
            protected override RenderPipeline CreatePipeline() => new ProbePipeline();
        }

        /// <summary>The filters answer true for renderers; a hidden renderer's bit is set, and the
        /// span lengths are checked as Unity's C# checks them (cameraUtils.*).</summary>
        [Fact]
        public void SceneViewFiltersFollowHiddenObjects()
        {
            var a = new GameObject("a").AddComponent<MeshRenderer>();
            var b = new GameObject("b").AddComponent<MeshRenderer>();
            var ids = new[] { a.GetInstanceID(), b.GetInstanceID() };
            var results = new bool[2];
            EditorCameraUtils.GetRenderersFilteringResults(ids, results);
            Assert.Equal(new[] { true, true }, results);
            var bits = new ulong[1];
            EditorCameraUtils.GetRenderersHiddenResultBits(ids, bits);
            Assert.Equal(0ul, bits[0]);
            SceneVisibilityManager.instance.Hide(b.gameObject, false);
            try
            {
                EditorCameraUtils.GetRenderersHiddenResultBits(ids, bits);
                Assert.Equal(2ul, bits[0]);
                EditorCameraUtils.GetRenderersFilteringResults(ids, results);
                Assert.Equal(new[] { true, true }, results);
            }
            finally { SceneVisibilityManager.instance.Show(b.gameObject, false); }
            EditorCameraUtils.GetRenderersHiddenResultBits(ids, bits);
            Assert.Equal(0ul, bits[0]);
            Assert.Throws<ArgumentException>(() => EditorCameraUtils.GetRenderersFilteringResults(ids, new bool[1]));
            Assert.Throws<ArgumentException>(() => EditorCameraUtils.GetRenderersHiddenResultBits(ids, new ulong[2]));
            UnityEngine.Object.DestroyImmediate(a.gameObject);
            UnityEngine.Object.DestroyImmediate(b.gameObject);
        }

        /// <summary>Color ids pack the channels' bytes, red lowest (Unity's C#).</summary>
        [Fact]
        public void ObjectIdsDecodeFromColours()
        {
            Assert.Equal(0, ObjectIdResult.DecodeIdFromColor(new Color(0, 0, 0, 0)));
            Assert.Equal(1 + (2 << 8) + (3 << 16), ObjectIdResult.DecodeIdFromColor(new Color32(1, 2, 3, 0)));
            var request = new ObjectIdRequest(null);
            Assert.Equal((0, CubemapFace.Unknown, 0), (request.mipLevel, request.face, request.slice));
            Assert.Null(request.result);
            var camera = new GameObject("camera").AddComponent<Camera>();
            Assert.Throws<ArgumentException>(() => camera.SubmitRenderRequest<ObjectIdRequest>(null));
            Assert.True(RenderPipeline.SupportsRenderRequest(camera, request));
            // A pipeline asset set, its pipeline not made yet (nothing rendered): the pipeline is
            // made, takes no ObjectIdRequest, and the Editor's own pass answers.
            var previous = GraphicsSettings.defaultRenderPipeline;
            var previousTag = Shader.globalRenderPipeline;
            GraphicsSettings.defaultRenderPipeline = ScriptableObject.CreateInstance<ProbePipelineAsset>();
            try
            {
                var target = new RenderTexture(8, 8, 24);
                var ids = new ObjectIdRequest(target);
                camera.SubmitRenderRequest(ids);
                Assert.NotNull(ids.result);
                Assert.Null(ids.result.idToObjectMapping[0]);
            }
            finally
            {
                var asset = GraphicsSettings.defaultRenderPipeline;
                GraphicsSettings.defaultRenderPipeline = previous;
                RenderPipelineManager.CleanupRenderPipeline();
                Shader.globalRenderPipeline = previousTag;
                UnityEngine.Object.DestroyImmediate(asset);
            }
            UnityEngine.Object.DestroyImmediate(camera.gameObject);
        }

        sealed class IdLog : ILogHandler
        {
            internal readonly List<string> Lines = new List<string>();
            public void LogException(Exception exception, UnityEngine.Object context) => Lines.Add(exception.Message);
            public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args) => Lines.Add(string.Format(format, args));
        }

        /// <summary>The id pass draws mesh renderers with the picking shader; a renderer that builds
        /// its geometry for a camera (a sprite) keeps its id but is reported drawn without one, and
        /// an id material destroyed between requests is made again.</summary>
        [Fact]
        public void TheObjectIdPassDrawsMeshesAndReportsOtherRenderers()
        {
            var camera = new GameObject("idCamera").AddComponent<Camera>();
            camera.targetTexture = new RenderTexture(8, 8, 24);
            var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
            cube.transform.position = new Vector3(0, 0, 5);
            var sprite = new GameObject("idSprite").AddComponent<SpriteRenderer>();
            sprite.sprite = Sprite.Create(new Texture2D(4, 4), new Rect(0, 0, 4, 4), Vector2.zero);
            sprite.transform.position = new Vector3(0, 0, 3);
            var log = new IdLog();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = log;
            try
            {
                // Hidden/OpaqueSelection is an Editor-only shader: ObjectIdRequest loads it
                // internally while Shader.Find returns null (tests/projects/shaderfind).
                Assert.Null(Shader.Find("Hidden/OpaqueSelection"));
                var first = new ObjectIdRequest(new RenderTexture(8, 8, 24));
                camera.SubmitRenderRequest(first);
                Assert.Contains(cube.GetComponent<MeshRenderer>(), first.result.idToObjectMapping);
                Assert.Contains(sprite, first.result.idToObjectMapping);
                Assert.Contains(log.Lines, line => line.Contains("Camera.SubmitRenderRequest.SpriteRenderer") && line.Contains("draws no object id for a SpriteRenderer"));
                foreach (var material in Resources.FindObjectsOfTypeAll<Material>().Where(m => m.shader != null && m.shader.name == "Hidden/OpaqueSelection").ToArray())
                    UnityEngine.Object.DestroyImmediate(material);
                var second = new ObjectIdRequest(new RenderTexture(8, 8, 24));
                camera.SubmitRenderRequest(second);
                Assert.Equal(first.result.idToObjectMapping, second.result.idToObjectMapping);
            }
            finally
            {
                Debug.unityLogger.logHandler = previous;
                UnityEngine.Object.DestroyImmediate(sprite.gameObject);
                UnityEngine.Object.DestroyImmediate(cube);
                UnityEngine.Object.DestroyImmediate(camera.gameObject);
            }
        }

        const string PropsSource = @"Shader ""Tests/GapsProps"" { Properties {
            _Color (""Color"", Color) = (1, 0.5, 0.25, 1)
            [HDR] _Emis (""Emission"", Color) = (0, 0, 0, 0)
            _Vec (""Vector"", Vector) = (1, 2, 3, 4)
            _Rng (""Range"", Range(0, 2)) = 1
            _Integer (""Integer"", Integer) = 7
            [NoScaleOffset] _Tex (""Tex"", 2D) = ""white"" {}
        } SubShader { Pass { } } }";

        /// <summary>A property's value is the first material's, mixed where another differs; the
        /// range limits are a Range's, else the default vector's y and z; writing sets every
        /// material (materialProperty.*).</summary>
        [Fact]
        public void MaterialPropertiesReadAndWriteTheirMaterials()
        {
            var shader = ShaderUtil.CreateShaderAsset(PropsSource);
            var a = new Material(shader) { name = "a" };
            var b = new Material(shader) { name = "b" };
            b.SetColor("_Color", Color.green);
            var props = MaterialEditor.GetMaterialProperties(new UnityEngine.Object[] { a });
            Assert.Equal(new[] { "_Color", "_Emis", "_Vec", "_Rng", "_Integer", "_Tex" }, props.Select(p => p.name));
            var color = props[0];
            Assert.Equal(MaterialProperty.PropType.Color, color.type);
            Assert.Equal(new Color(1, 0.5f, 0.25f, 1), color.colorValue);
            Assert.Equal(Vector4.zero, color.vectorValue);
            Assert.Equal(new Vector2(0.5f, 0.25f), color.rangeLimits);
            Assert.Equal(TextureDimension.Any, color.textureDimension);
            Assert.Equal(MaterialProperty.PropFlags.HDR, props[1].flags);
            Assert.Equal(new Vector2(2, 3), props[2].rangeLimits);
            Assert.Equal(new Vector2(0, 2), props[3].rangeLimits);
            Assert.Equal(7, props[4].intValue);
            Assert.Equal(0f, props[4].floatValue);
            Assert.Equal(TextureDimension.Tex2D, props[5].textureDimension);
            Assert.Equal(new Vector4(1, 1, 0, 0), props[5].textureScaleAndOffset);
            Assert.Equal(Color.black, props[3].colorValue);

            var both = MaterialEditor.GetMaterialProperty(new UnityEngine.Object[] { a, b }, "_Color");
            Assert.True(both.hasMixedValue);
            Assert.False(MaterialEditor.GetMaterialProperty(new UnityEngine.Object[] { a, b }, "_Rng").hasMixedValue);
            both.colorValue = Color.blue;
            Assert.Equal(Color.blue, a.GetColor("_Color"));
            Assert.Equal(Color.blue, b.GetColor("_Color"));
            Assert.False(both.hasMixedValue);
            var range = MaterialEditor.GetMaterialProperty(new UnityEngine.Object[] { a }, "_Rng");
            range.floatValue = 1.5f;
            Assert.Equal(1.5f, a.GetFloat("_Rng"));
            Assert.Null(MaterialEditor.GetMaterialProperty(new UnityEngine.Object[] { a }, "_None").name);
            Assert.Empty(MaterialEditor.GetMaterialProperties(Array.Empty<UnityEngine.Object>()));
        }

        /// <summary>A new pipeline tag selects again and reports a selected undefined Queue value
        /// once more, naming no shader (queue.errors.unknown); a shader never asked for is not
        /// reported.</summary>
        [Fact]
        public void APipelineChangeReportsUndefinedQueuesAgain()
        {
            var shader = ShaderUtil.CreateShaderAsset("Shader \"Tests/GapsQueue\" { SubShader { Pass { } } }");
            var logged = new List<string>();
            Application.LogCallback listen = (message, _, type) => { if (type == LogType.Error) logged.Add(message); };
            ShaderDeclarations.s_CallForTests = (method, request) => request.Contains("Tests/GapsQueue")
                ? "{\"found\":true,\"builtin\":false,\"transient\":false,\"reason\":\"\",\"subshaders_known\":true,\"keywords_known\":true,\"keywords\":[],"
                  + "\"subshaders\":[{\"tags\":[[\"QUEUE\",\"2450\"]],\"passes\":[{\"name\":\"P\",\"tags\":[]}],\"lod\":0,\"runs\":true}]}"
                : "{\"found\":false}";
            ShaderDeclarations.ResetForTests();
            var previous = Shader.globalRenderPipeline;
            Application.logMessageReceived += listen;
            try
            {
                Assert.Equal(2000, shader.renderQueue);
                Shader.globalRenderPipeline = previous + "Other";
            }
            finally
            {
                Application.logMessageReceived -= listen;
                Shader.globalRenderPipeline = previous;
                ShaderDeclarations.s_CallForTests = null;
                ShaderDeclarations.ResetForTests();
                UnityEngine.Object.DestroyImmediate(shader);
            }
            Assert.Equal(new[] { "Shader Tests/GapsQueue uses undefined Queue: '2450'", "Shader Unknown uses undefined Queue: '2450'" }, logged);
        }

        /// <summary>A SubShader without passes is selected like any other (the renderer's choice
        /// too): its pass count is 0.</summary>
        [Fact]
        public void APasslessSubShaderIsSelected()
        {
            var shader = ShaderUtil.CreateShaderAsset("Shader \"Tests/GapsPassless\" { SubShader { Pass { } } }");
            ShaderDeclarations.s_CallForTests = (method, request) => request.Contains("Tests/GapsPassless")
                ? "{\"found\":true,\"builtin\":false,\"transient\":false,\"reason\":\"\",\"subshaders_known\":true,\"keywords_known\":true,\"keywords\":[],"
                  + "\"subshaders\":[{\"tags\":[[\"QUEUE\",\"Transparent\"]],\"passes\":[],\"lod\":0,\"runs\":true},"
                  + "{\"tags\":[],\"passes\":[{\"name\":\"P\",\"tags\":[]}],\"lod\":0,\"runs\":true}]}"
                : "{\"found\":false}";
            ShaderDeclarations.ResetForTests();
            try
            {
                Assert.Equal(0, shader.passCount);
                Assert.Equal(3000, shader.renderQueue);
            }
            finally
            {
                ShaderDeclarations.s_CallForTests = null;
                ShaderDeclarations.ResetForTests();
                UnityEngine.Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void MeshCompressionIsKeptWithTheMesh()
        {
            var mesh = new Mesh();
            Assert.Equal(ModelImporterMeshCompression.Off, MeshUtility.GetMeshCompression(mesh));
            MeshUtility.SetMeshCompression(mesh, ModelImporterMeshCompression.High);
            Assert.Equal(ModelImporterMeshCompression.High, MeshUtility.GetMeshCompression(mesh));
            Assert.Throws<ArgumentNullException>(() => MeshUtility.GetMeshCompression(null));
        }
    }
}
