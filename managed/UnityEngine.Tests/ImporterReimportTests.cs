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
    }
}
