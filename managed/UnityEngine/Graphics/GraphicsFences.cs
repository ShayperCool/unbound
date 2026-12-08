using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.Runtime
{
    /// <summary>
    /// Fences share completion state across struct copies and command-buffer replays.
    ///
    /// Executed fences emit <c>Command::SignalFence</c> into <see cref="GfxStream"/> in strict
    /// GPU command order and query completion lock-free via <see cref="Native.GraphicsFenceCompleted"/>
    /// (zero allocations on the hot path; falls back to the synchronous control-call poller when a
    /// non-Metal backend needs an explicit device poll). CPU visibility honours the release and
    /// device frame delay (<see cref="Compat.GraphicsFenceFrames"/>: 1 frame on macOS Metal,
    /// 2 frames on OpenGL Core in Unity 6000.0; 0 frames on unmeasured release families).
    ///
    /// Async queue waits track per-frame pending waits so waiting before creation in the same frame
    /// throws Unity's circular-dependency <see cref="InvalidOperationException"/> and waiting on a
    /// fence whose owner buffer never executes that frame logs Unity's hang diagnostic at end of
    /// frame (matching Unity 6000.0.71f1 Metal, <c>tests/projects/graphicsfences</c>).
    /// </summary>
    internal static class GraphicsFences
    {
        internal const string CircularDependencyMessage =
            "A circular GPUFence dependency was detected, this will cause a GPU deadlock. Check earlier fence creations / waits being performed on the graphics queue or on other async compute queues and remove this deadlock before proceeding.";

        internal sealed class State
        {
            internal int RanFrame = -1;
            internal ulong Sequence;
            internal string OwnerCommandBufferName;
            internal bool TrackedThisFrame;
            internal bool CreatedThisFrame;
            internal bool WaitedBeforeCreateThisFrame;
            internal bool PendingWaitAtEndOfFrame;
        }

        static ulong s_NextSequence;
        static ulong s_SubmittedSequence;
        static ulong s_CompletedSubmitSequence;
        static readonly List<State> s_FrameStates = new List<State>();
        static bool s_RendererPresent;
        [ThreadStatic]
        static bool s_DeadlockPending;

        internal static bool IsDeadlockException => s_DeadlockPending;

        /// <summary>Whether a renderer executes what is submitted (a headless run and a test
        /// have none): asked until one answers.</summary>
        internal static bool RendererPresent
        {
            get
            {
                if (s_RendererPresent) return true;
                try
                {
                    Native.Call("graphics-fence", "poll");
                    s_RendererPresent = true;
                }
                catch (Exception) { }
                return s_RendererPresent;
            }
        }

        internal static GraphicsFence Create(GraphicsFenceType type, string ownerCommandBufferName = null) =>
            new GraphicsFence
            {
                m_State = new State { OwnerCommandBufferName = ownerCommandBufferName },
                m_FenceType = type,
            };

        internal static void Ran(GraphicsFence fence)
        {
            var state = fence.m_State;
            if (state == null) return;

            if (Compat.RenderingMeasured && state.WaitedBeforeCreateThisFrame)
            {
                state.WaitedBeforeCreateThisFrame = false;
                state.PendingWaitAtEndOfFrame = false;
                s_DeadlockPending = true;
                try
                {
                    throw new InvalidOperationException(CircularDependencyMessage);
                }
                finally
                {
                    s_DeadlockPending = false;
                }
            }

            bool firstRun = state.RanFrame < 0;
            if (fence.m_FenceType != GraphicsFenceType.CPUSynchronisation && !state.CreatedThisFrame)
            {
                state.CreatedThisFrame = true;
                TrackForEndOfFrame(state);
            }
            state.PendingWaitAtEndOfFrame = false;

            // Re-executing a CommandBuffer whose CPU fence already ran resets its frame timestamp
            // and re-signals it on OpenGL Core, while Metal and Vulkan keep it passed (Unity
            // 6000.0.71f1, tests/projects/graphicsfences).
            bool reSignal = firstRun || (Compat.RenderingMeasured
                && fence.m_FenceType == GraphicsFenceType.CPUSynchronisation
                && GraphicsDeviceProfile.Current.FenceReexecResetsFrame);
            if (reSignal)
            {
                ulong sequence = ++s_NextSequence;
                state.Sequence = sequence;
                state.RanFrame = Time.frameCount;
                if (fence.m_FenceType == GraphicsFenceType.CPUSynchronisation)
                    GfxStream.SignalFence(sequence);
            }
        }

        internal static ulong CurrentSequence => s_NextSequence;

        /// <summary>Records that buffered GPU commands up to the latest fence sequence have been
        /// submitted to the GPU queue (<paramref name="synchronous"/> when a blocking readback
        /// also waited for their completion on the CPU).</summary>
        internal static void MarkSubmitted(bool synchronous)
        {
            ulong seq = s_NextSequence;
            if (seq > s_SubmittedSequence)
                s_SubmittedSequence = seq;
            if (synchronous && seq > s_CompletedSubmitSequence)
                s_CompletedSubmitSequence = seq;
        }

        /// <summary>Records that GPU work up to <paramref name="sequence"/> (captured when an
        /// asynchronous readback was enqueued) has completed on the CPU.</summary>
        internal static void MarkCompletedUpTo(ulong sequence)
        {
            if (sequence > s_SubmittedSequence)
                s_SubmittedSequence = sequence;
            if (sequence > s_CompletedSubmitSequence)
                s_CompletedSubmitSequence = sequence;
        }

        internal static void WaitExecuted(GraphicsFence fence)
        {
            if (!Compat.RenderingMeasured) return;
            var state = fence.m_State;
            if (state == null || state.RanFrame >= 0) return;
            if (!state.WaitedBeforeCreateThisFrame)
            {
                state.WaitedBeforeCreateThisFrame = true;
                state.PendingWaitAtEndOfFrame = true;
                TrackForEndOfFrame(state);
            }
        }

        static void TrackForEndOfFrame(State state)
        {
            if (state.TrackedThisFrame) return;
            state.TrackedThisFrame = true;
            s_FrameStates.Add(state);
        }

        internal static void EndFrame()
        {
            if (s_SubmittedSequence > s_CompletedSubmitSequence)
                s_CompletedSubmitSequence = s_SubmittedSequence;
            if (s_FrameStates.Count == 0) return;
            for (int i = 0; i < s_FrameStates.Count; i++)
            {
                var state = s_FrameStates[i];
                if (Compat.RenderingMeasured && state.PendingWaitAtEndOfFrame && state.RanFrame < 0)
                {
                    string owner = state.OwnerCommandBufferName ?? string.Empty;
                    Debug.LogError(
                        $"GPUFence: A WaitOnGPUFence command has been issued against a fence that has not completed and will not be created this frame, this will cause the GPU to hang. The fence should have been created by command buffer {owner}. Check that command buffer {owner} has been executed this frame \n");
                }
                state.TrackedThisFrame = false;
                state.CreatedThisFrame = false;
                state.WaitedBeforeCreateThisFrame = false;
                state.PendingWaitAtEndOfFrame = false;
            }
            s_FrameStates.Clear();
        }

        /// <summary>Whether the fence is still pending (false once it has been executed and its
        /// release/device completion criteria are satisfied).</summary>
        internal static bool IsPending(GraphicsFence fence)
        {
            var state = fence.m_State;
            if (state == null) return false;
            if (state.RanFrame < 0) return true;
            return !HasCompletedOnGpuAndFrameDelay(state, fence.m_FenceType);
        }

        internal static bool Passed(GraphicsFence fence)
        {
            var state = fence.m_State;
            if (state == null || state.RanFrame < 0) return false;
            return HasCompletedOnGpuAndFrameDelay(state, fence.m_FenceType);
        }

        static bool HasCompletedOnGpuAndFrameDelay(State state, GraphicsFenceType type)
        {
            if (Compat.RenderingMeasured && GraphicsDeviceProfile.Current.FencePollsGpuDirectly)
            {
                if (type != GraphicsFenceType.CPUSynchronisation || state.Sequence == 0)
                    return Time.frameCount > state.RanFrame;
                if (state.Sequence > s_CompletedSubmitSequence)
                    return false;
                if (Native.GraphicsFenceCompleted() >= state.Sequence)
                    return true;
                if (!Native.IsReady)
                    return true;
                try
                {
                    return ulong.Parse(Native.Call("graphics-fence", "poll"), System.Globalization.CultureInfo.InvariantCulture) >= state.Sequence;
                }
                catch (Exception)
                {
                    return true;
                }
            }
            int delay = Compat.GraphicsFenceFrames;
            if (Time.frameCount - state.RanFrame < delay)
                return false;
            if (type != GraphicsFenceType.CPUSynchronisation || state.Sequence == 0)
                return true;
            // Lock-free atomic check first (always advances asynchronously on Metal via
            // MTLCommandBuffer completion handlers and on EndFrame polls everywhere).
            if (Native.GraphicsFenceCompleted() >= state.Sequence)
                return true;
            // If running without a GPU renderer (headless/unit tests), there is no GPU queue to
            // wait on; otherwise flush any buffered stream commands (so Command::SignalFence
            // reaches the GPU worker even on same-frame polls for unmeasured release families)
            // and poll the device queue once.
            if (!Native.IsReady)
                return true;
            GfxStream.Flush();
            if (Native.GraphicsFenceCompleted() >= state.Sequence)
                return true;
            try
            {
                return ulong.Parse(Native.Call("graphics-fence", "poll"), System.Globalization.CultureInfo.InvariantCulture) >= state.Sequence;
            }
            catch (Exception)
            {
                return true;
            }
        }

        /// <summary>Validation for <c>CommandBuffer.WaitOnAsyncGraphicsFence</c>
        /// (measured: tests/projects/cmdbuffers fence.wait.default, fence.cpu.wait;
        /// tests/projects/graphicsfences).</summary>
        internal static void CheckCommandBufferWait(GraphicsFence fence)
        {
            if (fence.m_State != null && fence.m_FenceType != GraphicsFenceType.AsyncQueueSynchronisation)
                throw new ArgumentException("Attempting to call WaitOnAsyncGPUFence on a fence that is not of GraphicsFenceType.AsyncQueueSynchronization");
            fence.Validate();
        }

        /// <summary>Validation for <c>Graphics.WaitOnAsyncGraphicsFence</c>: matches Unity's
        /// distinct message on <see cref="Graphics"/> (measured: tests/projects/graphicsfences).</summary>
        internal static void CheckGraphicsWait(GraphicsFence fence)
        {
            if (fence.m_State != null && fence.m_FenceType != GraphicsFenceType.AsyncQueueSynchronisation)
                throw new ArgumentException("Graphics.WaitOnGraphicsFence can only be called with fences created with GraphicsFenceType.AsyncQueueSynchronization.");
            fence.Validate();
        }

        internal static void ResetForTests()
        {
            s_FrameStates.Clear();
            s_DeadlockPending = false;
            s_SubmittedSequence = 0;
            s_CompletedSubmitSequence = 0;
        }
    }
}

namespace UnityEngine.Rendering
{
    public enum SynchronisationStage
    {
        VertexProcessing = 0,
        PixelProcessing = 1,
    }

    [Obsolete("GPUFence has been deprecated. Use GraphicsFence instead (UnityUpgradable) -> GraphicsFence", false)]
    [StructLayout(LayoutKind.Sequential, Size = 1)]
    public partial struct GPUFence
    {
        [Unbound.EditorFaithful("measured: tests/projects/graphicsfences (deprecated GPUFence.passed always returns true)")]
        public bool passed => true;
    }

    public partial struct GraphicsFence
    {
        internal GraphicsFences.State m_State;
        internal GraphicsFenceType m_FenceType;

        /// <summary>Whether the GPU has passed the fence: a CPU synchronisation fence from the
        /// release/device's frames after its command ran once the GPU queue has passed it (see
        /// <see cref="GraphicsFences"/>). Without async compute an async queue fence cannot answer
        /// (measured: fence.recorded, fence.frames); a default/uncreated fence throws
        /// (fence.default).</summary>
        public bool passed
        {
            get
            {
                Validate();
                if (!SystemInfo.supportsGraphicsFence)
                    throw new NotSupportedException("Cannot determine if this GraphicsFence has passed as this platform has not implemented GraphicsFences.");
                if (m_FenceType == GraphicsFenceType.AsyncQueueSynchronisation && !SystemInfo.supportsAsyncCompute)
                    throw new NotSupportedException("Cannot determine if this AsyncQueueSynchronisation GraphicsFence has passed as this platform does not support async compute.");
                return GraphicsFences.Passed(this);
            }
        }

        internal static SynchronisationStageFlags TranslateSynchronizationStageToFlags(SynchronisationStage s) =>
            s == SynchronisationStage.VertexProcessing
                ? SynchronisationStageFlags.VertexProcessing
                : SynchronisationStageFlags.PixelProcessing;

        internal void InitPostAllocation() { }

        internal bool IsFencePending() => GraphicsFences.IsPending(this);

        internal void Validate()
        {
            if (m_State == null)
                throw new InvalidOperationException("This GraphicsFence object has not been correctly constructed see Graphics.CreateGraphicsFence() or CommandBuffer.CreateGraphicsFence()");
        }
    }

    public partial class CommandBuffer
    {
        /// <summary>Records a GPU graphics fence that signals once preceding commands in the
        /// stream finish (24 bytes, measured: runtimeapis size.fence, graphicsfences).</summary>
        public GraphicsFence CreateGraphicsFence(GraphicsFenceType fenceType, SynchronisationStageFlags stage)
        {
            EnsureNotDisposed();
            var fence = GraphicsFences.Create(fenceType, m_Name);
            AddCmd(new Cmd { Kind = CmdKind.CreateGraphicsFence, Int0 = AddFence(fence) }, 24);
            return fence;
        }

        public GraphicsFence CreateAsyncGraphicsFence() => CreateGraphicsFence(GraphicsFenceType.AsyncQueueSynchronisation, SynchronisationStageFlags.PixelProcessing);
        public GraphicsFence CreateAsyncGraphicsFence(SynchronisationStage stage) =>
            CreateGraphicsFence(GraphicsFenceType.AsyncQueueSynchronisation, GraphicsFence.TranslateSynchronizationStageToFlags(stage));

        /// <summary>Checked when recorded; skips encoding when the fence is no longer pending
        /// (matching Unity 6000.0.71f1 sizeInBytes == 0 on completed fences).</summary>
        public void WaitOnAsyncGraphicsFence(GraphicsFence fence) => WaitOnFence(fence, SynchronisationStageFlags.VertexProcessing);
        public void WaitOnAsyncGraphicsFence(GraphicsFence fence, SynchronisationStage stage) =>
            WaitOnFence(fence, GraphicsFence.TranslateSynchronizationStageToFlags(stage));
        public void WaitOnAsyncGraphicsFence(GraphicsFence fence, SynchronisationStageFlags stage) => WaitOnFence(fence, stage);

        /// <summary>The wait is a command of its own (24 bytes, measured: tests/projects/runtimeapis
        /// size.wait_fence) recorded only while the fence is still pending.</summary>
        void WaitOnFence(GraphicsFence fence, SynchronisationStageFlags stage)
        {
            GraphicsFences.CheckCommandBufferWait(fence);
            EnsureNotDisposed();
            if (!Compat.RenderingMeasured || fence.IsFencePending())
                AddCmd(new Cmd { Kind = CmdKind.WaitOnAsyncGraphicsFence, Int0 = AddFence(fence) }, 24);
        }

        [Unbound.EditorFaithful("measured: tests/projects/graphicsfences (deprecated no-op returning default GPUFence)")]
        [Obsolete("CommandBuffer.CreateGPUFence has been deprecated. Use CreateGraphicsFence instead (UnityUpgradable) -> CreateAsyncGraphicsFence(*)", false)]
        public GPUFence CreateGPUFence(SynchronisationStage stage) => default;

        [Unbound.EditorFaithful("measured: tests/projects/graphicsfences (deprecated no-op returning default GPUFence)")]
        [Obsolete("CommandBuffer.CreateGPUFence has been deprecated. Use CreateGraphicsFence instead (UnityUpgradable) -> CreateAsyncGraphicsFence()", false)]
        public GPUFence CreateGPUFence() => default;

        [Unbound.EditorFaithful("measured: tests/projects/graphicsfences (deprecated no-op, 0 bytes recorded)")]
        [Obsolete("CommandBuffer.WaitOnGPUFence has been deprecated. Use WaitOnGraphicsFence instead (UnityUpgradable) -> WaitOnAsyncGraphicsFence(*)", false)]
        public void WaitOnGPUFence(GPUFence fence, SynchronisationStage stage) { }

        [Unbound.EditorFaithful("measured: tests/projects/graphicsfences (deprecated no-op, 0 bytes recorded)")]
        [Obsolete("CommandBuffer.WaitOnGPUFence has been deprecated. Use WaitOnGraphicsFence instead (UnityUpgradable) -> WaitOnAsyncGraphicsFence(*)", false)]
        public void WaitOnGPUFence(GPUFence fence) { }
    }
}

namespace UnityEngine
{
    public partial class Graphics
    {
        /// <summary>Creates a fence after the GPU work issued so far: signals immediately on the
        /// command stream.</summary>
        public static GraphicsFence CreateGraphicsFence(GraphicsFenceType fenceType, [Internal.DefaultValue("SynchronisationStage.PixelProcessing")] SynchronisationStageFlags stage)
        {
            var fence = GraphicsFences.Create(fenceType);
            GraphicsFences.Ran(fence);
            return fence;
        }

        public static GraphicsFence CreateAsyncGraphicsFence([Internal.DefaultValue("SynchronisationStage.PixelProcessing")] SynchronisationStage stage) =>
            CreateGraphicsFence(GraphicsFenceType.AsyncQueueSynchronisation, GraphicsFence.TranslateSynchronizationStageToFlags(stage));
        public static GraphicsFence CreateAsyncGraphicsFence() => CreateGraphicsFence(GraphicsFenceType.AsyncQueueSynchronisation, SynchronisationStageFlags.PixelProcessing);

        public static void WaitOnAsyncGraphicsFence(GraphicsFence fence) => WaitOnAsyncGraphicsFence(fence, SynchronisationStage.PixelProcessing);

        public static void WaitOnAsyncGraphicsFence(GraphicsFence fence, [Internal.DefaultValue("SynchronisationStage.PixelProcessing")] SynchronisationStage stage)
        {
            GraphicsFences.CheckGraphicsWait(fence);
            if (fence.IsFencePending())
                GraphicsFences.WaitExecuted(fence);
        }

        /// <summary>Executes <paramref name="buffer"/> on an async compute queue (or falls back to
        /// the graphics queue when <see cref="SystemInfo.supportsAsyncCompute"/> is false, logging
        /// Unity's error when the buffer lacks <see cref="CommandBufferExecutionFlags.AsyncCompute"/>).</summary>
        public static void ExecuteCommandBufferAsync(CommandBuffer buffer, ComputeQueueType queueType)
        {
            if (buffer == null) throw new ArgumentNullException(nameof(buffer));
            if (buffer.IsDisposed) throw new ArgumentNullException(nameof(buffer));
            if ((buffer.ExecutionFlags & CommandBufferExecutionFlags.AsyncCompute) == 0)
            {
                Debug.LogError(
                    $"CommandBuffer '{buffer.name}' is being executed on an async compute queue but does not have the CommandBufferExecutionFlag AsyncCompute. Use CommandBuffer.SetExecutionFlags() to fix this.");
                return;
            }
            ExecuteCommandBuffer(buffer);
        }

        [Unbound.EditorFaithful("Unity 6000.0.71f1 obsolete stub returning default GPUFence")]
        [EditorBrowsable(EditorBrowsableState.Never)]
        [Obsolete("CreateGPUFence has been deprecated. Use CreateGraphicsFence instead (UnityUpgradable) -> CreateAsyncGraphicsFence(*)", true)]
        public static GPUFence CreateGPUFence([Internal.DefaultValue("UnityEngine.Rendering.SynchronisationStage.PixelProcessing")] SynchronisationStage stage) => default;

        [Unbound.EditorFaithful("Unity 6000.0.71f1 obsolete no-op")]
        [Obsolete("WaitOnGPUFence has been deprecated. Use WaitOnAsyncGraphicsFence instead (UnityUpgradable) -> WaitOnAsyncGraphicsFence(*)", true)]
        [EditorBrowsable(EditorBrowsableState.Never)]
        public static void WaitOnGPUFence(GPUFence fence, [Internal.DefaultValue("UnityEngine.Rendering.SynchronisationStage.PixelProcessing")] SynchronisationStage stage) { }

        [Unbound.EditorFaithful("Unity 6000.0.71f1 obsolete stub returning default GPUFence")]
        [Obsolete("CreateGPUFence has been deprecated. Use CreateGraphicsFence instead (UnityUpgradable) -> CreateAsyncGraphicsFence(*)", true)]
        [EditorBrowsable(EditorBrowsableState.Never)]
        [Internal.ExcludeFromDocs]
        public static GPUFence CreateGPUFence() => default;

        [Unbound.EditorFaithful("Unity 6000.0.71f1 obsolete no-op")]
        [Obsolete("WaitOnGPUFence has been deprecated. Use WaitOnAsyncGraphicsFence instead (UnityUpgradable) -> WaitOnAsyncGraphicsFence(*)", true)]
        [Internal.ExcludeFromDocs]
        [EditorBrowsable(EditorBrowsableState.Never)]
        public static void WaitOnGPUFence(GPUFence fence) { }
    }

    /// <summary>A GraphicsBuffer's identity on the GPU (<see cref="GraphicsBuffer.bufferHandle"/>):
    /// its render handle.</summary>
    public readonly partial struct GraphicsBufferHandle : IEquatable<GraphicsBufferHandle>
    {
        public readonly uint value;

        internal GraphicsBufferHandle(uint value) { this.value = value; }

        public override int GetHashCode() => value.GetHashCode();
        public override bool Equals(object obj) => obj is GraphicsBufferHandle other && other.value == value;
        public bool Equals(GraphicsBufferHandle other) => other.value == value;
        public int CompareTo(GraphicsBufferHandle other) => value.CompareTo(other.value);
        public static bool operator ==(GraphicsBufferHandle a, GraphicsBufferHandle b) => a.value == b.value;
        public static bool operator !=(GraphicsBufferHandle a, GraphicsBufferHandle b) => a.value != b.value;
    }

    public sealed partial class GraphicsBuffer
    {
        public GraphicsBufferHandle bufferHandle => new GraphicsBufferHandle((uint)Handle);
    }
}
