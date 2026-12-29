using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Unity.Collections;

namespace Unbound.Runtime
{
    /// <summary>
    /// Unity's native allocators for <see cref="Unity.Collections.LowLevel.Unsafe.UnsafeUtility"/>:
    /// aligned native memory; Allocator.Temp memory belongs to the current temp scope (the frame on
    /// the main thread, the execution of a job) and is freed when it ends; tracked allocations are
    /// what leak detection reports.
    /// </summary>
    internal static unsafe class Allocation
    {
        internal static NativeLeakDetectionMode LeakDetectionMode = NativeLeakDetectionMode.Enabled;

        /// <summary>The scope each live temp allocation belongs to.</summary>
        static readonly ConcurrentDictionary<IntPtr, Safety.TempScope> s_TempOwners = new ConcurrentDictionary<IntPtr, Safety.TempScope>();

        static readonly object s_LeakLock = new object();
        static readonly Dictionary<IntPtr, (Allocator Allocator, StackTrace Stack)> s_Tracked = new Dictionary<IntPtr, (Allocator, StackTrace)>();

        internal static void* Malloc(long size, int alignment, Allocator allocator, bool tracked, int callstacksToSkip)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            if (size < 0) throw new ArgumentOutOfRangeException(nameof(size));
            nuint align = (nuint)Math.Max(alignment, 1);
            if ((align & (align - 1)) != 0) align = (nuint)System.Numerics.BitOperations.RoundUpToPowerOf2((uint)align);
            nuint bytes = (nuint)Math.Max(size, 1);
            align = Math.Max(align, (nuint)sizeof(void*));
            void* memory;
            if (allocator == Allocator.Temp)
            {
                // From the scope's stack block (freeing it early does nothing, see Free); what the
                // block cannot hold comes from the heap and is freed when the scope ends.
                var scope = Safety.CurrentScope;
                memory = scope.Stack(bytes, align);
                if (memory != null) return memory;
                memory = NativeMemory.AlignedAlloc(bytes, align);
                scope.AddAllocation((IntPtr)memory);
                s_TempOwners[(IntPtr)memory] = scope;
                return memory;
            }
            memory = NativeMemory.AlignedAlloc(bytes, align);
            if (tracked && LeakDetectionMode != NativeLeakDetectionMode.Disabled)
            {
                var stack = LeakDetectionMode == NativeLeakDetectionMode.EnabledWithStackTrace ? new StackTrace(callstacksToSkip + 2, true) : null;
                lock (s_LeakLock) s_Tracked[(IntPtr)memory] = (allocator, stack);
            }
            return memory;
        }

        internal static void Free(void* memory, Allocator allocator)
        {
            if (memory == null) return;
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            // Temp memory stays its scope's until the scope ends: freeing it early does nothing
            // (com.unity.collections Allocator overview: the main thread's Temp allocator is
            // deallocated in its entirety at the end of the frame, a job's at the end of the job;
            // "you don't need to manually deallocate Temp allocations, and doing so does
            // nothing"). A render graph reads a renderer list's Temp tag arrays after the
            // pipeline disposed them. Another thread's scope never ends: freed now.
            if (allocator == Allocator.Temp)
            {
                // Temp memory of a scope's stack block, or of an ended scope (gone already).
                if (s_TempOwners.IsEmpty || !s_TempOwners.TryGetValue((IntPtr)memory, out var scope) || scope.Ends) return;
                if (!s_TempOwners.TryRemove((IntPtr)memory, out _)) return;
                scope.RemoveAllocation((IntPtr)memory);
            }
            else
            {
                lock (s_LeakLock) s_Tracked.Remove((IntPtr)memory);
            }
            NativeMemory.AlignedFree(memory);
        }

        /// <summary>Frees the temp memory a scope still holds.</summary>
        internal static void FreeScope(List<IntPtr> allocations)
        {
            foreach (var memory in allocations)
            {
                if (s_TempOwners.TryRemove(memory, out _)) NativeMemory.AlignedFree((void*)memory);
            }
        }

        internal static int LeakRecord(IntPtr handle, LeakCategory category, int callstacksToSkip)
        {
            if (LeakDetectionMode == NativeLeakDetectionMode.Disabled) return 0;
            var stack = LeakDetectionMode == NativeLeakDetectionMode.EnabledWithStackTrace ? new StackTrace(callstacksToSkip + 1, true) : null;
            lock (s_LeakLock) s_Tracked[handle] = (Allocator.Persistent, stack);
            return 1;
        }

        internal static int LeakErase(IntPtr handle)
        {
            lock (s_LeakLock) return s_Tracked.Remove(handle) ? 1 : 0;
        }

        /// <summary>The tracked allocations not freed; <paramref name="forgive"/> stops tracking them.</summary>
        internal static int CheckForLeaks(bool forgive)
        {
            lock (s_LeakLock)
            {
                int count = s_Tracked.Count;
                if (forgive) s_Tracked.Clear();
                return count;
            }
        }
    }
}
