using System;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Rendering;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    public class ImporterReimportTests
    {
        static Shader MakeTestShader(string name, string file = "Assets/Test.shader")
        {
            var s = ShaderUtil.CreateShaderAsset($"Shader \"{name}\" {{ SubShader {{ Pass {{ Color (1,1,1,1) }} }} }}");
            s.m_AssetFile = file;
            return s;
        }

        static ComputeShader MakeTestCompute(string name, string file = "Assets/Test.compute") =>
            ComputeShader.FromFile(file, name, "#pragma kernel CSMain\n[numthreads(1,1,1)] void CSMain() {}\n");

        [Fact]
        public void ShaderUtilMessageApisThrowOnNullAndDestroyedInMeasuredRelease()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");

            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetShaderMessageCount(null));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetShaderMessages(null));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetShaderMessages(null, ShaderCompilerPlatform.None));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.ClearShaderMessages(null));
#pragma warning disable 618
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.ClearShaderErrors(null));
#pragma warning restore 618
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.ShaderHasError(null));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.ShaderHasWarnings(null));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.FetchCachedMessages(null));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetComputeShaderMessageCount(null));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetComputeShaderMessages(null));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetRayTracingShaderMessageCount(null));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetRayTracingShaderMessages(null));

            var destroyedShader = MakeTestShader("Test/Destroyed");
            UnityEngine.Object.DestroyImmediate(destroyedShader);
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetShaderMessageCount(destroyedShader));
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.ShaderHasError(destroyedShader));

            var destroyedCompute = MakeTestCompute("DestroyedCompute");
            UnityEngine.Object.DestroyImmediate(destroyedCompute, true);
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetComputeShaderMessageCount(destroyedCompute));

            var destroyedRt = RayTracingShader.Create("DestroyedRT");
            UnityEngine.Object.DestroyImmediate(destroyedRt, true);
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetRayTracingShaderMessageCount(destroyedRt));
        }

        [Fact]
        public void ShaderUtilMessageApisKeepUnmeasuredBehaviorOnOtherReleaseFamilies()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);

            Assert.Equal(0, ShaderUtil.GetShaderMessageCount(null));
            Assert.Empty(ShaderUtil.GetShaderMessages(null));
            Assert.Empty(ShaderUtil.GetShaderMessages(null, ShaderCompilerPlatform.OpenGLCore));
            Assert.False(ShaderUtil.ShaderHasError(null));
            Assert.False(ShaderUtil.ShaderHasWarnings(null));
            ShaderUtil.ClearShaderMessages(null);
#pragma warning disable 618
            ShaderUtil.ClearShaderErrors(null);
#pragma warning restore 618
            Assert.Equal(0, ShaderUtil.GetComputeShaderMessageCount(null));
            Assert.Empty(ShaderUtil.GetComputeShaderMessages(null));
            Assert.Equal(0, ShaderUtil.GetRayTracingShaderMessageCount(null));
            Assert.Empty(ShaderUtil.GetRayTracingShaderMessages(null));
        }

        [Fact]
        public void ShaderUtilCachesFiltersClearsAndResetsMessagesOnReimport()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            int fetchCount = 0;
            var prev = ShaderUtil.s_FetchShaderMessagesForTests;
            ShaderUtil.s_FetchShaderMessagesForTests = file =>
            {
                fetchCount++;
                return new[]
                {
                    new ShaderMessage("undeclared identifier", "details", "Err.shader", 12, ShaderCompilerPlatform.OpenGLCore, ShaderCompilerMessageSeverity.Error),
                    new ShaderMessage("unknown pragma", "", "Err.shader", 4, ShaderCompilerPlatform.Vulkan, ShaderCompilerMessageSeverity.Warning),
                };
            };
            var shader = MakeTestShader("Test/Err", "Assets/Err.shader");
            try
            {
                Assert.True(ShaderUtil.ShaderHasError(shader));
                Assert.True(ShaderUtil.ShaderHasWarnings(shader));
                Assert.Equal(2, ShaderUtil.GetShaderMessageCount(shader));
                Assert.Equal(1, fetchCount);

                var all = ShaderUtil.GetShaderMessages(shader);
                Assert.Equal(2, all.Length);
                Assert.Equal(2, ShaderUtil.GetShaderMessages(shader, ShaderCompilerPlatform.None).Length);
                var gl = ShaderUtil.GetShaderMessages(shader, ShaderCompilerPlatform.OpenGLCore);
                Assert.Single(gl);
                Assert.Equal(12, gl[0].line);
                Assert.Equal(ShaderCompilerMessageSeverity.Error, gl[0].severity);
                var vk = ShaderUtil.GetShaderMessages(shader, ShaderCompilerPlatform.Vulkan);
                Assert.Single(vk);
                Assert.Equal(ShaderCompilerMessageSeverity.Warning, vk[0].severity);
                Assert.Empty(ShaderUtil.GetShaderMessages(shader, ShaderCompilerPlatform.PS5));

                // Mutating returned array does not corrupt cached messages.
                all[0] = default;
                Assert.Equal("undeclared identifier", ShaderUtil.GetShaderMessages(shader)[0].message);

                // ClearShaderMessages clears cache and prevents re-fetching until reimport.
                ShaderUtil.ClearShaderMessages(shader);
                Assert.Equal(0, ShaderUtil.GetShaderMessageCount(shader));
                Assert.Empty(ShaderUtil.GetShaderMessages(shader));
                Assert.False(ShaderUtil.ShaderHasError(shader));
                Assert.False(ShaderUtil.ShaderHasWarnings(shader));
                Assert.Equal(1, fetchCount);

                // In-place reimport resets cached messages while preserving object identity.
                int idBefore = shader.GetInstanceID();
                var fresh = MakeTestShader("Test/Err", "Assets/Err.shader");
                try
                {
                    shader.TakeImport(fresh);
                }
                finally
                {
                    UnityEngine.Object.DestroyImmediate(fresh);
                }
                Assert.Equal(idBefore, shader.GetInstanceID());
                Assert.Equal(2, ShaderUtil.GetShaderMessageCount(shader));
                Assert.True(ShaderUtil.ShaderHasError(shader));
                Assert.Equal(2, fetchCount);
                AssetDatabase.ApplyRefresh("""{"assets":[],"shadersChanged":true}""");
                Assert.Equal(2, ShaderUtil.GetShaderMessageCount(shader));
                Assert.Equal(3, fetchCount);
            }
            finally
            {
                ShaderUtil.s_FetchShaderMessagesForTests = prev;
                UnityEngine.Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void ComputeAndRayTracingShaderMessagesWorkInMeasuredRelease()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            int fetchCount = 0;
            var prev = ShaderUtil.s_FetchComputeMessagesForTests;
            ShaderUtil.s_FetchComputeMessagesForTests = file =>
            {
                fetchCount++;
                return new[]
                {
                    new ShaderMessage("missing include", "", "Err.compute", 2, ShaderCompilerPlatform.OpenGLCore, ShaderCompilerMessageSeverity.Error),
                };
            };
            var compute = MakeTestCompute("ErrCompute", "Assets/Err.compute");
            var rt = RayTracingShader.Create("TestRT");
            try
            {
                Assert.Equal(1, ShaderUtil.GetComputeShaderMessageCount(compute));
                var msgs = ShaderUtil.GetComputeShaderMessages(compute);
                Assert.Single(msgs);
                Assert.Equal(2, msgs[0].line);
                Assert.Equal(ShaderCompilerMessageSeverity.Error, msgs[0].severity);
                Assert.Equal(1, fetchCount);

                // In-place TakeImport resets cached compute messages.
                var fresh = MakeTestCompute("ErrCompute", "Assets/Err.compute");
                try { compute.TakeImport(fresh); }
                finally { UnityEngine.Object.DestroyImmediate(fresh, true); }
                Assert.Equal(1, ShaderUtil.GetComputeShaderMessageCount(compute));
                Assert.Equal(2, fetchCount);

                AssetDatabase.ApplyRefresh("""{"assets":[],"shadersChanged":true}""");
                Assert.Equal(1, ShaderUtil.GetComputeShaderMessageCount(compute));
                Assert.Equal(3, fetchCount);

                Assert.Equal(0, ShaderUtil.GetRayTracingShaderMessageCount(rt));
                Assert.Empty(ShaderUtil.GetRayTracingShaderMessages(rt));
            }
            finally
            {
                ShaderUtil.s_FetchComputeMessagesForTests = prev;
                UnityEngine.Object.DestroyImmediate(compute, true);
                UnityEngine.Object.DestroyImmediate(rt, true);
            }
        }

        [Fact]
        public void ShaderTakeImportUpdatesRegistryClearsPassInfoAndPreservesProfilerLayout()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            const string oldName = "Tests/ImporterReimportOldName";
            const string newName = "Tests/ImporterReimportNewName";
            const string oldSourceKey = "Tests/ImporterReimportOldKey";
            const string newSourceKey = "Tests/ImporterReimportNewKey";
            var prevPassCall = ShaderPassInfo.s_CallForTests;
            ShaderPassInfo.ResetForTests();
            ShaderPassInfo.s_CallForTests = drawnName => drawnName switch
            {
                oldSourceKey => "{\"shader\":\"" + drawnName + "\",\"found\":true,\"tags\":{},\"passes\":[{\"name\":\"PassOld\",\"tags\":{}}]}",
                newSourceKey => "{\"shader\":\"" + drawnName + "\",\"found\":true,\"tags\":{},\"passes\":[{\"name\":\"PassNew\",\"tags\":{}}]}",
                _ => "{\"shader\":\"" + drawnName + "\",\"found\":true,\"tags\":{},\"passes\":[{\"name\":\"PassRenamed\",\"tags\":{}}]}",
            };
            var shader = MakeTestShader(oldName, "Assets/RenameTest.shader");
            shader.m_SourceKey = oldSourceKey;
            shader.PropertiesChanged(layoutKnown: true);
            Shader.Register(shader);
            var sameNameFresh = MakeTestShader(oldName, "Assets/RenameTest.shader");
            sameNameFresh.m_SourceKey = newSourceKey;
            sameNameFresh.PropertiesChanged(layoutKnown: true);
            var renamedFresh = MakeTestShader(newName, "Assets/RenameTest.shader");
            renamedFresh.PropertiesChanged(layoutKnown: true);
            Shader.Register(renamedFresh);
            try
            {
                // Populate m_PassInfo before reimport under the same shader name, then update m_SourceKey.
                var infoBefore = shader.PassInfo;
                Assert.NotNull(infoBefore);
                Assert.Single(infoBefore.Passes);
                Assert.Equal("PassOld", infoBefore.Passes[0].Name);

                shader.TakeImport(sameNameFresh);
                UnityEngine.Object.DestroyImmediate(sameNameFresh);
                sameNameFresh = null;

                var infoAfterSameName = shader.PassInfo;
                Assert.NotNull(infoAfterSameName);
                Assert.Single(infoAfterSameName.Passes);
                Assert.Equal("PassNew", infoAfterSameName.Passes[0].Name);

                var expectedLayout = renamedFresh.ProfilerPropertyLayout;
                Assert.NotNull(expectedLayout);

                shader.TakeImport(renamedFresh);
                UnityEngine.Object.DestroyImmediate(renamedFresh);
                renamedFresh = null;

                Assert.Equal(newName, shader.name);
                Assert.Same(shader, Shader.Find(newName));
                Assert.Null(Shader.Find(oldName));
                Assert.Equal(expectedLayout, shader.ProfilerPropertyLayout);
                var infoAfterRename = shader.PassInfo;
                Assert.NotNull(infoAfterRename);
                Assert.Single(infoAfterRename.Passes);
                Assert.Equal("PassRenamed", infoAfterRename.Passes[0].Name);
            }
            finally
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = prevPassCall;
                Shader.Unregister(shader);
                if (sameNameFresh != null) UnityEngine.Object.DestroyImmediate(sameNameFresh);
                if (renamedFresh != null)
                {
                    Shader.Unregister(renamedFresh);
                    UnityEngine.Object.DestroyImmediate(renamedFresh);
                }
                UnityEngine.Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void MaterialRevertWithoutDestroyKeepsFreshAliveForPrefabSyncRemapping()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            var shader = MakeTestShader("Tests/ModelMatSync", "Assets/ModelMatSync.shader");
            var oldRoot = new GameObject("Model");
            var oldRenderer = oldRoot.AddComponent<MeshRenderer>();
            var oldMat = new Material(shader) { name = "EmbeddedMat", color = Color.red };
            oldRenderer.sharedMaterial = oldMat;

            var freshRoot = new GameObject("Model");
            var freshRenderer = freshRoot.AddComponent<MeshRenderer>();
            var freshMat = new Material(shader) { name = "EmbeddedMat", color = Color.green };
            freshRenderer.sharedMaterial = freshMat;

            try
            {
                int oldMatId = oldMat.GetInstanceID();
                oldMat.RevertTo(freshMat, destroySaved: false);
                Assert.False(freshMat.m_Destroyed);
                Assert.True(freshMat != null);

                var map = new System.Collections.Generic.Dictionary<UnityEngine.Object, UnityEngine.Object>(System.Collections.Generic.ReferenceEqualityComparer.Instance)
                {
                    [freshRoot] = oldRoot,
                    [freshRoot.transform] = oldRoot.transform,
                    [freshRenderer] = oldRenderer,
                    [freshMat] = oldMat,
                };
                var refs = new ValueReferences();
                PrefabContents.Sync(freshRoot, oldRoot, map, refs);

                Assert.False(oldMat.m_Destroyed);
                Assert.Equal(oldMatId, oldMat.GetInstanceID());
                Assert.Same(oldMat, oldRenderer.sharedMaterial);
                Assert.Equal(Color.green, oldMat.color);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(freshRoot);
                UnityEngine.Object.DestroyImmediate(freshMat);
                UnityEngine.Object.DestroyImmediate(oldRoot);
                UnityEngine.Object.DestroyImmediate(oldMat);
                UnityEngine.Object.DestroyImmediate(shader);
            }
        }

        sealed class LogCapture : ILogHandler
        {
            internal readonly System.Collections.Generic.List<string> Lines = new System.Collections.Generic.List<string>();
            public void LogException(Exception exception, UnityEngine.Object context) => Lines.Add("Exception: " + exception.Message);
            public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args) =>
                Lines.Add(logType + ": " + string.Format(format, args));
        }

        static YNode MakeTextureSettings(int? textureShape = null) =>
            textureShape.HasValue
                ? new YNode
                {
                    Kind = YKind.Map,
                    Keys = new[] { "textureShape" },
                    Values = new[] { new YNode { Kind = YKind.Scalar, Scalar = textureShape.Value.ToString() } },
                }
                : new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() };

        static TextureImporter MakeTestTextureImporter(string path, string guid, YNode settings) =>
            (TextureImporter)AssetImporter.FromMeta(path, guid, "TextureImporter", settings);

        static void RegisterLoadedAsset(string guid, string path, long fileId, UnityEngine.Object asset)
        {
            var file = new LoadedFile { Guid = guid, Path = path, MainObject = asset };
            file.Objects[fileId] = asset;
            AssetDatabaseRuntime.AddLoaded(file);
        }

        [Fact]
        public void TextureImporterReimportInvalidatesLoadedNon2DTexturesWithoutRefusalWarning()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            const string cubeGuid = "c0de00000000000000000000000000e1";
            const string cubeDefaultShapeGuid = "c0de00000000000000000000000000e2";
            const string arrayGuid = "c0de00000000000000000000000000e3";
            const string volumeGuid = "c0de00000000000000000000000000e4";
            AssetDatabase.List(
                "[{\"guid\":\"" + cubeGuid + "\",\"path\":\"Assets/Env/Probe.exr\",\"kind\":\"texture\"},"
                + "{\"guid\":\"" + cubeDefaultShapeGuid + "\",\"path\":\"Assets/Guid/TexSaved.png\",\"kind\":\"texture\"},"
                + "{\"guid\":\"" + arrayGuid + "\",\"path\":\"Assets/Tex/Arr.png\",\"kind\":\"texture\"},"
                + "{\"guid\":\"" + volumeGuid + "\",\"path\":\"Assets/Tex/Vol.png\",\"kind\":\"texture\"}]");

            var cube = new Cubemap(4, TextureFormat.RGBA32, false) { IsPersistentAsset = true };
            var cubeDefault = new Cubemap(4, TextureFormat.RGBA32, false) { IsPersistentAsset = true };
            var array = new Texture2DArray(4, 4, 2, TextureFormat.RGBA32, false) { IsPersistentAsset = true };
            var volume = new Texture3D(4, 4, 4, TextureFormat.RGBA32, false) { IsPersistentAsset = true };

            var cubeImporter = MakeTestTextureImporter("Assets/Env/Probe.exr", cubeGuid, MakeTextureSettings((int)TextureImporterShape.TextureCube));
            var cubeDefaultImporter = MakeTestTextureImporter("Assets/Guid/TexSaved.png", cubeDefaultShapeGuid, MakeTextureSettings());
            var arrayImporter = MakeTestTextureImporter("Assets/Tex/Arr.png", arrayGuid, MakeTextureSettings((int)TextureImporterShape.Texture2DArray));
            var volumeImporter = MakeTestTextureImporter("Assets/Tex/Vol.png", volumeGuid, MakeTextureSettings((int)TextureImporterShape.Texture3D));

            RegisterLoadedAsset(cubeGuid, "Assets/Env/Probe.exr", AssetImporters.CubemapFileId, cube);
            RegisterLoadedAsset(cubeDefaultShapeGuid, "Assets/Guid/TexSaved.png", AssetImporters.CubemapFileId, cubeDefault);
            RegisterLoadedAsset(arrayGuid, "Assets/Tex/Arr.png", AssetImporters.Texture2DArrayFileId, array);
            RegisterLoadedAsset(volumeGuid, "Assets/Tex/Vol.png", AssetImporters.Texture3DFileId, volume);

            var logs = new LogCapture();
            var previousLogger = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;
            try
            {
                ImporterMeta.Reimport(cubeImporter);
                ImporterMeta.Reimport(cubeDefaultImporter);
                ImporterMeta.Reimport(arrayImporter);
                ImporterMeta.Reimport(volumeImporter);

                Assert.False(AssetDatabaseRuntime.IsLoaded(cubeGuid));
                Assert.False(AssetDatabaseRuntime.IsLoaded(cubeDefaultShapeGuid));
                Assert.False(AssetDatabaseRuntime.IsLoaded(arrayGuid));
                Assert.False(AssetDatabaseRuntime.IsLoaded(volumeGuid));
                Assert.DoesNotContain(logs.Lines, l => l.Contains("was imported again"));
            }
            finally
            {
                Debug.unityLogger.logHandler = previousLogger;
                AssetDatabaseRuntime.Invalidate(cubeGuid);
                AssetDatabaseRuntime.Invalidate(cubeDefaultShapeGuid);
                AssetDatabaseRuntime.Invalidate(arrayGuid);
                AssetDatabaseRuntime.Invalidate(volumeGuid);
                AssetDatabase.Invalidate();
                foreach (var o in new UnityEngine.Object[] { cubeImporter, cubeDefaultImporter, arrayImporter, volumeImporter, cube, cubeDefault, array, volume })
                    UnityEngine.Object.DestroyImmediate(o, true);
            }
        }

        [Fact]
        public void TextureImporterReimportInvalidatesOnShapeChangeOrInPlaceRefusal()
        {
            using var _ = TestRelease.Pin("6000.0.71f1");
            const string shapeGuid = "c0de00000000000000000000000000e5";
            const string refuseGuid = "c0de00000000000000000000000000e6";
            AssetDatabase.List(
                "[{\"guid\":\"" + shapeGuid + "\",\"path\":\"Assets/Tex/ShapeChange.png\",\"kind\":\"texture\"},"
                + "{\"guid\":\"" + refuseGuid + "\",\"path\":\"Assets/Tex/Refuse2D.png\",\"kind\":\"texture\"}]");

            var info = new ImportedTextureInfo { Width = 4, Height = 4, MipCount = 1, Dimension = 2, Readable = 1, Srgb = 1, FilterMode = 1 };
            var texShape = Texture2D.FromImport(9201, shapeGuid, "ShapeChange", info);
            var texRefuse = Texture2D.FromImport(9202, refuseGuid, "Refuse2D", info);
            var shapeImporter = MakeTestTextureImporter("Assets/Tex/ShapeChange.png", shapeGuid, MakeTextureSettings((int)TextureImporterShape.TextureCube));
            var refuseImporter = MakeTestTextureImporter("Assets/Tex/Refuse2D.png", refuseGuid, MakeTextureSettings((int)TextureImporterShape.Texture2D));

            RegisterLoadedAsset(shapeGuid, "Assets/Tex/ShapeChange.png", AssetImporters.Texture2DFileId, texShape);
            RegisterLoadedAsset(refuseGuid, "Assets/Tex/Refuse2D.png", AssetImporters.Texture2DFileId, texRefuse);

            var logs = new LogCapture();
            var previousLogger = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;
            try
            {
                // Shape changed from Texture2D to TextureCube: skips ReimportInPlace and invalidates cleanly.
                Assert.Null(AssetDatabaseRuntime.LoadedRefusal(shapeGuid));
                ImporterMeta.Reimport(shapeImporter);
                Assert.False(AssetDatabaseRuntime.IsLoaded(shapeGuid));
                Assert.DoesNotContain(logs.Lines, l => l.Contains("was imported again"));

                // Texture2D staying Texture2D where ReimportInPlace cannot reload (no native side here):
                // falls back to invalidation instead of keeping a stale loaded entry.
                Assert.Null(AssetDatabaseRuntime.LoadedRefusal(refuseGuid));
                ImporterMeta.Reimport(refuseImporter);
                Assert.False(AssetDatabaseRuntime.IsLoaded(refuseGuid));
            }
            finally
            {
                Debug.unityLogger.logHandler = previousLogger;
                AssetDatabaseRuntime.Invalidate(shapeGuid);
                AssetDatabaseRuntime.Invalidate(refuseGuid);
                AssetDatabase.Invalidate();
                foreach (var o in new UnityEngine.Object[] { shapeImporter, refuseImporter, texShape, texRefuse })
                    UnityEngine.Object.DestroyImmediate(o, true);
            }
        }

        [Fact]
        public void TextureImporterReimportInvalidatesInUnmeasuredRelease()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            const string guid = "c0de00000000000000000000000000e7";
            AssetDatabase.List("[{\"guid\":\"" + guid + "\",\"path\":\"Assets/Tex/Unmeasured.png\",\"kind\":\"texture\"}]");
            var cube = new Cubemap(4, TextureFormat.RGBA32, false) { IsPersistentAsset = true };
            var importer = MakeTestTextureImporter("Assets/Tex/Unmeasured.png", guid, MakeTextureSettings((int)TextureImporterShape.TextureCube));
            RegisterLoadedAsset(guid, "Assets/Tex/Unmeasured.png", AssetImporters.CubemapFileId, cube);
            var logs = new LogCapture();
            var previousLogger = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;
            try
            {
                ImporterMeta.Reimport(importer);
                Assert.False(AssetDatabaseRuntime.IsLoaded(guid));
                Assert.DoesNotContain(logs.Lines, l => l.Contains("was imported again"));
            }
            finally
            {
                Debug.unityLogger.logHandler = previousLogger;
                AssetDatabaseRuntime.Invalidate(guid);
                AssetDatabase.Invalidate();
                UnityEngine.Object.DestroyImmediate(importer, true);
                UnityEngine.Object.DestroyImmediate(cube, true);
            }
        }
    }
}
