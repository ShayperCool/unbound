using System;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Tests;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Project release")]
    public class CommandBufferDevicesTests
    {
        /// <summary>A command buffer's mesh instances under an instance multiplier record each
        /// instance with the call's count, whatever the multiplier (the renderer adds the
        /// multiplied instances): nothing is refused.</summary>
        [Fact]
        public void MeshExpansionUnderInstanceMultipliersRecordsTheCallsCount()
        {
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/MultipliedInstances\" { SubShader { Pass {} } }");
            var material = new Material(shader) { enableInstancing = true };
            var mesh = new Mesh { vertices = new[] { Vector3.zero, Vector3.right, Vector3.up } };
            mesh.triangles = new[] { 0, 1, 2 };
            try
            {
                using var cmd = new CommandBuffer();
                cmd.SetInstanceMultiplier(3);
                cmd.DrawMeshInstanced(mesh, 0, material, 0, new[] { Matrix4x4.identity, Matrix4x4.identity }, 2);
                cmd.SetInstanceMultiplier(1);
                GfxStream.Flush();
                Graphics.ExecuteCommandBuffer(cmd);
                var bytes = GfxStream.Recorded.ToArray();
                GfxStream.Flush();
                for (uint index = 0; index < 2; index++)
                {
                    var instance = new byte[] { 30 }.Concat(BitConverter.GetBytes(index)).Concat(BitConverter.GetBytes(2u)).ToArray();
                    Assert.Equal(1, Occurrences(bytes, instance));
                }
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(mesh);
                UnityEngine.Object.DestroyImmediate(material);
                UnityEngine.Object.DestroyImmediate(shader);
            }
        }

        static int Occurrences(byte[] bytes, byte[] part)
        {
            int n = 0;
            for (int at = 0; at + part.Length <= bytes.Length; at++)
                if (bytes.AsSpan(at, part.Length).SequenceEqual(part)) n++;
            return n;
        }

        [Fact]
        public void MissingDeviceCapabilitiesStayConsistent()
        {
            Assert.False(SystemInfo.supportsRayTracing);
            Assert.False(SystemInfo.supportsRayTracingShaders);
            Assert.False(SystemInfo.supportsInlineRayTracing);
            Assert.Equal(FoveatedRenderingCaps.None, SystemInfo.foveatedRenderingCaps);
        }

        [Fact]
        public void LateLatchChecksTheProjectionArrayWithoutAnXrDevice()
        {
            using var commands = new CommandBuffer();
            Assert.Equal("projectionMat", Assert.Throws<ArgumentNullException>(() => commands.SetLateLatchProjectionMatrices(null)).ParamName);
            foreach (int count in new[] { 0, 1, 3, 4 })
                Assert.Equal("Stereo Projection Matrix must be of size 2.",
                    Assert.Throws<ArgumentException>(() => commands.SetLateLatchProjectionMatrices(new Matrix4x4[count])).Message);
            commands.SetLateLatchProjectionMatrices(new[] { Matrix4x4.identity, Matrix4x4.identity });
            commands.SetFoveatedRenderingMode(FoveatedRenderingMode.Disabled);
            commands.SetSinglePassStereo(SinglePassStereoMode.None);
            commands.MarkLateLatchMatrixShaderPropertyID(CameraLateLatchMatrixType.View, 0);
            commands.UnmarkLateLatchMatrix(CameraLateLatchMatrixType.View);
            commands.DrawOcclusionMesh(new RectInt(0, 0, 1, 1));
        }

        [Fact]
        public void RayTracingChecksRequiredObjectsBeforeIgnoringDeviceCommands()
        {
            using var commands = new CommandBuffer();
            var shader = RayTracingShader.Create("Tests/NoRayDevice");
            Assert.Equal("rayTracingShader", Assert.Throws<ArgumentNullException>(() => commands.SetRayTracingFloatParam(null, 0, 1)).ParamName);
            Assert.Equal("rayTracingShader", Assert.Throws<ArgumentNullException>(() => commands.DispatchRays(null, null, (GraphicsBuffer)null, 0)).ParamName);
            Assert.Equal("argsBuffer", Assert.Throws<ArgumentNullException>(() => commands.DispatchRays(shader, null, (GraphicsBuffer)null, 0)).ParamName);
            Assert.Equal("accelerationStructure", Assert.Throws<ArgumentNullException>(() => commands.BuildRayTracingAccelerationStructure(null)).ParamName);
            Assert.Equal("computeShader", Assert.Throws<ArgumentNullException>(() => commands.SetRayTracingAccelerationStructure((ComputeShader)null, 0, 0, null)).ParamName);
            Assert.Equal("accelerationStructure", Assert.Throws<ArgumentNullException>(() => commands.SetRayTracingAccelerationStructure(shader, 0, null)).ParamName);
            // Optional values are ignored on the device too, including arrays and buffers.
            commands.SetRayTracingFloatParams(shader, 0, null);
            commands.SetRayTracingBufferParam(shader, 0, (ComputeBuffer)null);
            commands.SetGlobalRayTracingAccelerationStructure(0, null);
            Assert.Equal("buffer", Assert.Throws<ArgumentNullException>(() =>
                commands.SetRayTracingConstantBufferParam(shader, 0, (ComputeBuffer)null, 0, 16)).ParamName);
            UnityEngine.Object.DestroyImmediate(shader);
        }

        [Fact]
        public void DrawMeshInstancedProceduralRejectsNonPositiveCountOnMeasuredReleaseOnly()
        {
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/InstancedProcCount\" { SubShader { Pass {} } }");
            var material = new Material(shader);
            var mesh = new Mesh { vertices = new[] { Vector3.zero, Vector3.right, Vector3.up } };
            mesh.triangles = new[] { 0, 1, 2 };
            var bounds = new Bounds(Vector3.zero, Vector3.one * 10f);
            try
            {
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    using var cmd = new CommandBuffer();
                    Assert.Equal("count", Assert.Throws<ArgumentOutOfRangeException>(() =>
                        cmd.DrawMeshInstancedProcedural(mesh, 0, material, 0, 0)).ParamName);
                    Assert.Equal("count", Assert.Throws<ArgumentOutOfRangeException>(() =>
                        cmd.DrawMeshInstancedProcedural(mesh, 0, material, 0, -1)).ParamName);
                    Assert.Equal("count", Assert.Throws<ArgumentOutOfRangeException>(() =>
                        Graphics.DrawMeshInstancedProcedural(mesh, 0, material, bounds, 0)).ParamName);
                    Assert.Equal("count", Assert.Throws<ArgumentOutOfRangeException>(() =>
                        Graphics.DrawMeshInstancedProcedural(mesh, 0, material, bounds, -1)).ParamName);
                }

                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    using var cmd = new CommandBuffer();
                    cmd.DrawMeshInstancedProcedural(mesh, 0, material, 0, 0);
                    cmd.DrawMeshInstancedProcedural(mesh, 0, material, 0, -1);
                    Graphics.DrawMeshInstancedProcedural(mesh, 0, material, bounds, 0);
                    Graphics.DrawMeshInstancedProcedural(mesh, 0, material, bounds, -1);
                }
            }
            finally
            {
                Immediate.Queued.Clear();
                UnityEngine.Object.DestroyImmediate(mesh);
                UnityEngine.Object.DestroyImmediate(material);
                UnityEngine.Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void ZeroInstanceCountProceduralDrawsOneBaseInstanceOnMeasuredReleaseOnly()
        {
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/ZeroProcInstances\" { SubShader { Pass {} } }");
            var material = new Material(shader);
            var idx = new GraphicsBuffer(GraphicsBuffer.Target.Index, 3, 2);
            idx.SetData(new ushort[] { 0, 1, 2 });
            var bounds = new Bounds(Vector3.zero, Vector3.one * 10f);
            try
            {
                using var empty = new CommandBuffer();

                using (TestRelease.Pin(TestRelease.Measured))
                {
                    Graphics.ExecuteCommandBuffer(empty);
                    GfxStream.Flush();
                    Graphics.ExecuteCommandBuffer(empty);
                    var emptyBytes = GfxStream.Recorded.ToArray();
                    GfxStream.Flush();

                    using var cmd = new CommandBuffer();
                    cmd.DrawProcedural(Matrix4x4.identity, material, 0, MeshTopology.Triangles, 3, 0);
                    cmd.DrawProcedural(idx, Matrix4x4.identity, material, 0, MeshTopology.Triangles, 3, 0);
                    GfxStream.Flush();
                    Graphics.ExecuteCommandBuffer(cmd);
                    var bytes = GfxStream.Recorded.ToArray();
                    Assert.True(bytes.Length > emptyBytes.Length);
                    GfxStream.Flush();

                    Immediate.Queued.Clear();
                    Graphics.DrawProcedural(material, bounds, MeshTopology.Triangles, 3, 0);
                    Graphics.DrawProcedural(material, bounds, MeshTopology.Triangles, idx, 3, 0);
                    Graphics.RenderPrimitives(new RenderParams(material) { worldBounds = bounds }, MeshTopology.Triangles, 3, 0);
                    Assert.Equal(3, Immediate.Queued.Count);
                    Immediate.Queued.Clear();
                }

                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Graphics.ExecuteCommandBuffer(empty);
                    GfxStream.Flush();
                    Graphics.ExecuteCommandBuffer(empty);
                    var emptyBytes = GfxStream.Recorded.ToArray();
                    GfxStream.Flush();

                    using var cmd = new CommandBuffer();
                    cmd.DrawProcedural(Matrix4x4.identity, material, 0, MeshTopology.Triangles, 3, 0);
                    cmd.DrawProcedural(idx, Matrix4x4.identity, material, 0, MeshTopology.Triangles, 3, 0);
                    GfxStream.Flush();
                    Graphics.ExecuteCommandBuffer(cmd);
                    Assert.Equal(emptyBytes, GfxStream.Recorded.ToArray());

                    Immediate.Queued.Clear();
                    Graphics.DrawProcedural(material, bounds, MeshTopology.Triangles, 3, 0);
                    Graphics.DrawProcedural(material, bounds, MeshTopology.Triangles, idx, 3, 0);
                    Graphics.RenderPrimitives(new RenderParams(material) { worldBounds = bounds }, MeshTopology.Triangles, 3, 0);
                    Assert.Empty(Immediate.Queued);
                }
            }
            finally
            {
                Immediate.Queued.Clear();
                GfxStream.Flush();
                idx.Dispose();
                UnityEngine.Object.DestroyImmediate(material);
                UnityEngine.Object.DestroyImmediate(shader);
            }
        }
    }
}
