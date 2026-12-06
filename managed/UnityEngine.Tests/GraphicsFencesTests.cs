using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Project release")]
    public class GraphicsFencesTests : IDisposable
    {
        readonly GraphicsDeviceProfile m_PrevDevice = GraphicsDeviceProfile.Current;
        readonly string m_PrevThreading = GraphicsDeviceProfile.CurrentThreadingMode.ToString();
        readonly string m_PrevVersion = ProjectInfo.UnityVersion;

        public GraphicsFencesTests()
        {
            GraphicsFences.ResetForTests();
        }

        public void Dispose()
        {
            GraphicsFences.ResetForTests();
            ProjectInfo.UnityVersion = m_PrevVersion;
            GraphicsDeviceProfile.Select(m_PrevDevice.Type.ToString(), m_PrevThreading);
        }

        [Fact]
        public void DefaultFenceThrowsOnPassedAndWait()
        {
            var def = default(GraphicsFence);
            var passedEx = Assert.Throws<InvalidOperationException>(() => _ = def.passed);
            Assert.Equal(
                "This GraphicsFence object has not been correctly constructed see Graphics.CreateGraphicsFence() or CommandBuffer.CreateGraphicsFence()",
                passedEx.Message);

            var gfxEx = Assert.Throws<InvalidOperationException>(() => Graphics.WaitOnAsyncGraphicsFence(def));
            Assert.Equal(passedEx.Message, gfxEx.Message);

            using var cmd = new CommandBuffer();
            var cmdEx = Assert.Throws<InvalidOperationException>(() => cmd.WaitOnAsyncGraphicsFence(def));
            Assert.Equal(passedEx.Message, cmdEx.Message);
        }

        [Fact]
        public void WaitingOnCpuFenceThrowsDistinctMessagesOnGraphicsVsCommandBuffer()
        {
            var cpu = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.AllGPUOperations);

            var gfxEx = Assert.Throws<ArgumentException>(() => Graphics.WaitOnAsyncGraphicsFence(cpu));
            Assert.Equal(
                "Graphics.WaitOnGraphicsFence can only be called with fences created with GraphicsFenceType.AsyncQueueSynchronization.",
                gfxEx.Message);

            using var cmd = new CommandBuffer();
            var cmdEx = Assert.Throws<ArgumentException>(() => cmd.WaitOnAsyncGraphicsFence(cpu));
            Assert.Equal(
                "Attempting to call WaitOnAsyncGPUFence on a fence that is not of GraphicsFenceType.AsyncQueueSynchronization",
                cmdEx.Message);
        }

        [Fact]
        public void AsyncFencePassedThrowsWithoutAsyncCompute()
        {
            var f = Graphics.CreateAsyncGraphicsFence();
            var ex = Assert.Throws<NotSupportedException>(() => _ = f.passed);
            Assert.Equal(
                "Cannot determine if this AsyncQueueSynchronisation GraphicsFence has passed as this platform does not support async compute.",
                ex.Message);
        }

        [Fact]
        public void CpuFenceFrameDelayFollowsDeviceAndReleaseFamily()
        {
            ProjectInfo.UnityVersion = "6000.0.71f1";
            GraphicsDeviceProfile.Select("Metal");
            Assert.Equal(1, Compat.GraphicsFenceFrames);

            var fMetal = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
            var fMetalCopy = fMetal;
            Assert.False(fMetal.passed);
            Assert.False(fMetalCopy.passed);

            int savedFrame = Time.frameCount;
            try
            {
                Time.s_FrameCount = savedFrame + 1;
                Assert.True(fMetal.passed);
                Assert.True(fMetalCopy.passed);

                GraphicsDeviceProfile.Select("OpenGLCore");
                Assert.Equal(2, Compat.GraphicsFenceFrames);
                var fGl = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
                Assert.False(fGl.passed);
                Time.s_FrameCount = savedFrame + 2;
                Assert.False(fGl.passed);
                Time.s_FrameCount = savedFrame + 3;
                Assert.True(fGl.passed);

                ProjectInfo.UnityVersion = "6000.3.0f1";
                Assert.Equal(0, Compat.GraphicsFenceFrames);
                var fUnmeasured = Graphics.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
                Assert.True(fUnmeasured.passed);
            }
            finally
            {
                Time.s_FrameCount = savedFrame;
            }
        }

        [Fact]
        public void CommandBufferSizeSkipsCompletedAsyncFenceAndThrowsWhenDisposed()
        {
            ProjectInfo.UnityVersion = "6000.0.71f1";
            GraphicsDeviceProfile.Select("Metal");

            var fAsync = Graphics.CreateAsyncGraphicsFence();
            using (var cmd = new CommandBuffer())
            {
                Assert.Equal(0, cmd.sizeInBytes);
                var fCpu = cmd.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing);
                Assert.Equal(24, cmd.sizeInBytes);
                Assert.False(fCpu.passed);
                cmd.WaitOnAsyncGraphicsFence(fAsync);
                Assert.Equal(48, cmd.sizeInBytes);
            }

            int savedFrame = Time.frameCount;
            try
            {
                Time.s_FrameCount = savedFrame + 1;
                using var cmdAfter = new CommandBuffer();
                cmdAfter.WaitOnAsyncGraphicsFence(fAsync);
                Assert.Equal(0, cmdAfter.sizeInBytes);
            }
            finally
            {
                Time.s_FrameCount = savedFrame;
            }

            var disposed = new CommandBuffer();
            disposed.Release();
            Assert.Throws<NullReferenceException>(() =>
                disposed.CreateGraphicsFence(GraphicsFenceType.CPUSynchronisation, SynchronisationStageFlags.PixelProcessing));
            Assert.Throws<NullReferenceException>(() => disposed.WaitOnAsyncGraphicsFence(fAsync));
        }

        [Fact]
        public void CircularDependencyThrowsAndUnexecutedWaitLogsAtEndFrame()
        {
            ProjectInfo.UnityVersion = "6000.0.71f1";
            GraphicsDeviceProfile.Select("Metal");

            using (var later = new CommandBuffer { name = "LaterExec" })
            using (var earlier = new CommandBuffer { name = "EarlierWait" })
            {
                var f = later.CreateAsyncGraphicsFence();
                earlier.WaitOnAsyncGraphicsFence(f);
                Graphics.ExecuteCommandBuffer(earlier);
                var ex = Assert.Throws<InvalidOperationException>(() => Graphics.ExecuteCommandBuffer(later));
                Assert.Equal(GraphicsFences.CircularDependencyMessage, ex.Message);
            }
            GraphicsFences.EndFrame();

            var errors = new List<string>();
            Application.LogCallback capture = (cond, _, type) =>
            {
                if (type == LogType.Error) errors.Add(cond);
            };
            Application.logMessageReceived += capture;
            try
            {
                using (var neverRun = new CommandBuffer { name = "NeverRanOwner" })
                using (var waiter = new CommandBuffer { name = "Waiter" })
                {
                    var f = neverRun.CreateAsyncGraphicsFence();
                    waiter.WaitOnAsyncGraphicsFence(f);
                    Graphics.ExecuteCommandBuffer(waiter);
                }
                Assert.Empty(errors);
                GraphicsFences.EndFrame();
                Assert.Single(errors);
                Assert.Contains("NeverRanOwner", errors[0]);
            }
            finally
            {
                Application.logMessageReceived -= capture;
            }
        }

        [Fact]
        public void ExecuteCommandBufferAsyncValidatesNullAndFlag()
        {
            Assert.Throws<ArgumentNullException>(() => Graphics.ExecuteCommandBufferAsync(null, ComputeQueueType.Default));

            var errors = new List<string>();
            Application.LogCallback capture = (cond, _, type) =>
            {
                if (type == LogType.Error) errors.Add(cond);
            };
            Application.logMessageReceived += capture;
            try
            {
                using (var noFlag = new CommandBuffer { name = "NoFlagBuf" })
                {
                    Graphics.ExecuteCommandBufferAsync(noFlag, ComputeQueueType.Default);
                }
                Assert.Single(errors);
                Assert.Contains("NoFlagBuf", errors[0]);
                Assert.Contains("AsyncCompute", errors[0]);

                errors.Clear();
                using (var withFlag = new CommandBuffer { name = "FlaggedBuf" })
                {
                    withFlag.SetExecutionFlags(CommandBufferExecutionFlags.AsyncCompute);
                    Graphics.ExecuteCommandBufferAsync(withFlag, ComputeQueueType.Default);
                }
                Assert.Empty(errors);
            }
            finally
            {
                Application.logMessageReceived -= capture;
            }
        }

        [Fact]
        public void DeprecatedGpuFenceBehavesAsNoOp()
        {
#pragma warning disable CS0618
            Assert.True(default(GPUFence).passed);
            var supportsGpuFenceProp = typeof(SystemInfo).GetProperty("supportsGPUFence");
            Assert.NotNull(supportsGpuFenceProp);
            Assert.False((bool)supportsGpuFenceProp.GetValue(null));
            using var cmd = new CommandBuffer();
            var gf = cmd.CreateGPUFence();
            Assert.True(gf.passed);
            cmd.WaitOnGPUFence(gf);
            Assert.Equal(0, cmd.sizeInBytes);
#pragma warning restore CS0618
        }
    }
}
