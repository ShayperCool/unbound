#define ENABLE_UNITY_COLLECTIONS_CHECKS
using System;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Xunit;

namespace UnityEngine.Tests
{
    public unsafe class NativeArrayTests
    {
        /// <summary>Temp memory is its scope's until the scope ends: disposing a Temp array does
        /// not free it (com.unity.collections Allocator overview), so what was written stays.</summary>
        [Fact]
        public void DisposingTempMemoryLeavesItToItsScope()
        {
            var array = new NativeArray<int>(4, Allocator.Temp);
            array[2] = 42;
            int* memory = (int*)NativeArrayUnsafeUtility.GetUnsafeBufferPointerWithoutChecks(array);
            array.Dispose();
            Assert.False(array.IsCreated);
            Assert.Equal(42, memory[2]);
            // Other allocators free at once (their pointers are not read again).
            var persistent = new NativeArray<int>(4, Allocator.Persistent);
            persistent.Dispose();
            Assert.False(persistent.IsCreated);
        }

        [Fact]
        public void ElementsLiveInNativeMemorySharedWithItsPointer()
        {
            var array = new NativeArray<int>(4, Allocator.Persistent);
            Assert.Equal(0, array[3]); // cleared
            array[1] = 7;
            var p = (int*)array.GetUnsafePtr();
            Assert.Equal(7, p[1]);
            p[2] = 9;
            Assert.Equal(9, array[2]);
            Assert.Equal(new[] { 0, 7, 9, 0 }, array.ToArray());
            Assert.Throws<IndexOutOfRangeException>(() => array[4]);
            array.Dispose();
            Assert.False(array.IsCreated);
        }

        [Fact]
        public void SubArraysReinterpretAndSlicesAliasTheSameMemory()
        {
            var array = new NativeArray<int>(new[] { 1, 2, 3, 4 }, Allocator.Temp);
            var sub = array.GetSubArray(1, 2);
            sub[0] = 20;
            Assert.Equal(20, array[1]);
            // Reinterpret<U>() needs equal sizes; with the source size given, the length scales.
            Assert.Throws<InvalidOperationException>(() => array.Reinterpret<byte>());
            Assert.Throws<InvalidOperationException>(() => array.Reinterpret<byte>(2));
            Assert.Equal(4, array.Reinterpret<float>(4).Length);
            var asBytes = array.Reinterpret<byte>(4);
            Assert.Equal(16, asBytes.Length);
            Assert.Equal(20, asBytes[4]);
            NativeSlice<int> slice = array;
            Assert.Equal(4, slice.Length);
            Assert.Equal(3, new NativeSlice<int>(array, 2)[0]);
            array.Dispose();
        }

        [Fact]
        public void ExistingMemoryAndTheUnsafeHelpers()
        {
            long* memory = stackalloc long[2];
            var view = NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<long>(memory, 2, Allocator.None);
            // Without a safety handle, access fails as in the Editor.
            Assert.Throws<NullReferenceException>(() => view[0]);
            var safety = AtomicSafetyHandle.Create();
            NativeArrayUnsafeUtility.SetAtomicSafetyHandle(ref view, safety);
            view[0] = 5;
            Assert.Equal(5, memory[0]);
            void* block = UnsafeUtility.Malloc(32, 16, Allocator.Persistent);
            UnsafeUtility.MemSet(block, 0xAB, 32);
            Assert.Equal(0xAB, ((byte*)block)[31]);
            UnsafeUtility.MemClear(block, 32);
            Assert.Equal(0, UnsafeUtility.MemCmp(block, (byte*)block + 16, 16));
            UnsafeUtility.Free(block, Allocator.Persistent);
            AtomicSafetyHandle.Release(safety);
            Assert.Throws<ObjectDisposedException>(() => view[0]);
            Assert.Throws<InvalidOperationException>(() => new NativeArray<Wrapper>(1, Allocator.Temp));
        }

        [Fact]
        public void DefaultSafetyHandleNativeChecksThrowObjectDisposedInsteadOfNullReference()
        {
            AtomicSafetyHandle def = default;
            var dealloc = Assert.Throws<ObjectDisposedException>(() => AtomicSafetyHandle.CheckDeallocateAndThrow(def));
            Assert.Contains("has been deallocated", dealloc.Message);
            var secondary = Assert.Throws<ObjectDisposedException>(() => AtomicSafetyHandle.CheckGetSecondaryDataPointerAndThrow(def));
            Assert.Contains("has been deallocated", secondary.Message);
            var bump = Assert.Throws<ObjectDisposedException>(() => AtomicSafetyHandle.CheckWriteAndBumpSecondaryVersion(def));
            Assert.Contains("has been deallocated", bump.Message);
            // Control: inline CheckReadAndThrow / CheckWriteAndThrow / CheckExistsAndThrow /
            // IsHandleValid still dereference versionNode directly.
            Assert.Throws<NullReferenceException>(() => AtomicSafetyHandle.CheckReadAndThrow(def));
            Assert.Throws<NullReferenceException>(() => AtomicSafetyHandle.CheckWriteAndThrow(def));
            Assert.Throws<NullReferenceException>(() => AtomicSafetyHandle.CheckExistsAndThrow(def));
            Assert.Throws<NullReferenceException>(() => AtomicSafetyHandle.IsHandleValid(def));
        }

        [Fact]
        public void ReadOnlySafetyHandleAndNonChecksConstructorsMatchUnity6000()
        {
            int* raw = stackalloc int[4];
            raw[0] = 10;
            raw[1] = 20;
            raw[2] = 30;
            raw[3] = 40;

            var safety = AtomicSafetyHandle.Create();
            bool released = false;
            try
            {
                var ro = new NativeArray<int>.ReadOnly(raw, 4, ref safety);
                Assert.True(ro.IsCreated);
                Assert.Equal(4, ro.Length);
                Assert.Equal(10, ro[0]);
                Assert.Equal(40, ro[3]);
                Assert.Equal(new[] { 10, 20, 30, 40 }, ro.ToArray());
                Assert.Equal(30, ro.AsReadOnlySpan()[2]);
                Assert.Equal(20u, ro.Reinterpret<uint>()[1]);
                Assert.Throws<IndexOutOfRangeException>(() => ro[4]);

                // Non-checks 2-arg constructor control for precompiled assemblies.
                var nonChecks = new NativeArray<int>.ReadOnly(raw, 4);
                Assert.Equal(4, nonChecks.Length);
                Assert.Equal(20, nonChecks[1]);

                AtomicSafetyHandle.Release(safety);
                released = true;

                // Control: releasing the AtomicSafetyHandle invalidates the 3-arg ReadOnly view.
                Assert.Throws<ObjectDisposedException>(() => ro[0]);
                Assert.Throws<ObjectDisposedException>(() => ro.AsReadOnlySpan());
            }
            finally
            {
                if (!released)
                    AtomicSafetyHandle.Release(safety);
            }
        }

        struct Wrapper { public string s; }
    }
}
