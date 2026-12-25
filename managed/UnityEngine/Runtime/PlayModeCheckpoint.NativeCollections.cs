using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;

namespace Unbound.Runtime
{
    internal static partial class PlayModeCheckpoint
    {
        const int MaxNativeBufferBytes = 4 * 1024 * 1024; // 4 MiB per NativeArray/NativeList

        const byte NativeStateNotCreated = 0;
        const byte NativeStateCreated = 1;

        static readonly Dictionary<Type, bool> s_NativeElementSafe = new Dictionary<Type, bool>();
        static readonly Dictionary<Type, INativeArrayCodec> s_NativeArrayCodecs = new Dictionary<Type, INativeArrayCodec>();
        static readonly Dictionary<Type, NativeListDescriptor> s_NativeListDescriptors = new Dictionary<Type, NativeListDescriptor>();

        internal static void ClearNativeCollectionCaches()
        {
            s_NativeElementSafe.Clear();
            s_NativeArrayCodecs.Clear();
            s_NativeListDescriptors.Clear();
        }

        internal static bool IsNativeArrayType(Type t) =>
            t != null && t.IsValueType && t.IsGenericType && t.GetGenericTypeDefinition() == typeof(NativeArray<>);

        internal static bool IsNativeListType(Type t)
        {
            if (t == null || !t.IsValueType || !t.IsGenericType) return false;
            if (!string.Equals(t.Name, "NativeList`1", StringComparison.Ordinal)) return false;
            string ns = t.Namespace;
            return string.Equals(ns, "Unity.Collections", StringComparison.Ordinal)
                || string.Equals(ns, "Unbound.Collections", StringComparison.Ordinal);
        }

        /// <summary>True when <paramref name="elemType"/> is an unmanaged value type with no raw
        /// pointers, IntPtr/UIntPtr fields, or AtomicSafetyHandle fields (so raw byte capture/restore
        /// never serializes raw memory addresses).</summary>
        internal static bool IsSafeNativeElementType(Type elemType)
        {
            if (elemType == null) return false;
            if (s_NativeElementSafe.TryGetValue(elemType, out bool cached)) return cached;
            bool ok = ComputeIsSafeNativeElementType(elemType, depth: 0);
            s_NativeElementSafe[elemType] = ok;
            return ok;
        }

        static bool ComputeIsSafeNativeElementType(Type t, int depth)
        {
            if (t == null || depth > 16) return false;
            if (!t.IsValueType || t.ContainsGenericParameters) return false;
            if (t.IsPointer || t == typeof(IntPtr) || t == typeof(UIntPtr) || t == typeof(AtomicSafetyHandle))
                return false;
            try
            {
                if (!UnsafeUtility.IsUnmanaged(t)) return false;
                if (UnsafeUtility.SizeOf(t) <= 0) return false;
            }
            catch (Exception)
            {
                return false;
            }
            if (t.IsPrimitive || t.IsEnum) return true;
            FieldInfo[] fields;
            try
            {
                fields = t.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
            }
            catch (Exception)
            {
                return false;
            }
            for (int i = 0; i < fields.Length; i++)
            {
                var ft = fields[i].FieldType;
                if (ft == t) continue; // primitive self-reference (e.g. Int32.m_value)
                if (!ComputeIsSafeNativeElementType(ft, depth + 1)) return false;
            }
            return true;
        }

        // ------------------------------------------------------------------ NativeArray<T> Bulk Codec

        interface INativeArrayCodec
        {
            int ElementSize { get; }
            bool TryWrite(CaptureContext ctx, object boxed, BinWriter w, string fieldPath, out string skipReason);
            object ReadAndRestore(RestoreContext ctx, ref BinReader r, object existingTarget, out bool wasSkipped);
            bool TryWriteFromNativeArray(object boxedArray, BinWriter w, out int length, out string skipReason);
            bool TryCopyBytesIntoNativeArray(object boxedArray, ref BinReader r, int expectedLength, int byteLen, out string skipReason);
        }

        static INativeArrayCodec GetNativeArrayCodec(Type elemType)
        {
            if (s_NativeArrayCodecs.TryGetValue(elemType, out var codec)) return codec;
            var codecType = typeof(NativeArrayCodec<>).MakeGenericType(elemType);
            codec = (INativeArrayCodec)Activator.CreateInstance(codecType);
            s_NativeArrayCodecs[elemType] = codec;
            return codec;
        }

        sealed unsafe class NativeArrayCodec<T> : INativeArrayCodec where T : struct
        {
            public int ElementSize => UnsafeUtility.SizeOf<T>();

            static bool IsSafetyValid(in AtomicSafetyHandle safety) =>
                AtomicSafetyHandle.IsDefaultValue(in safety) || AtomicSafetyHandle.IsHandleValid(in safety);

            static bool TryVerifyReadable(in AtomicSafetyHandle safety)
            {
                if (AtomicSafetyHandle.IsDefaultValue(in safety)) return true;
                if (!AtomicSafetyHandle.IsHandleValid(in safety)) return false;
                try
                {
                    AtomicSafetyHandle.CheckReadAndThrow(safety);
                    return true;
                }
                catch (Exception)
                {
                    return false;
                }
            }

            static bool TryVerifyWritable(in AtomicSafetyHandle safety)
            {
                if (AtomicSafetyHandle.IsDefaultValue(in safety)) return true;
                if (!AtomicSafetyHandle.IsHandleValid(in safety)) return false;
                try
                {
                    AtomicSafetyHandle.CheckWriteAndThrow(safety);
                    return true;
                }
                catch (Exception)
                {
                    return false;
                }
            }

            static bool IsOwnedDisposableAllocator(Allocator alloc) =>
                alloc == Allocator.Persistent || alloc == Allocator.TempJob;

            public bool TryWrite(CaptureContext ctx, object boxed, BinWriter w, string fieldPath, out string skipReason)
            {
                skipReason = null;
                var arr = (NativeArray<T>)boxed;
                if (!arr.IsCreated)
                {
                    w.WriteU8(ValNativeArray);
                    w.WriteVarU32(ctx.Tables.InternType(typeof(T)));
                    w.WriteU8(NativeStateNotCreated);
                    return true;
                }
                if (!IsSafetyValid(in arr.m_Safety) || arr.m_AllocatorLabel == Allocator.Invalid)
                {
                    skipReason = "native_container_disposed";
                    return false;
                }
                if (!TryVerifyReadable(in arr.m_Safety))
                {
                    skipReason = "native_container_in_use";
                    return false;
                }
                int len = arr.m_Length;
                int elemSize = UnsafeUtility.SizeOf<T>();
                long totalBytesLong = (long)len * elemSize;
                if (len < 0 || len > MaxCollectionElements || totalBytesLong < 0 || totalBytesLong > MaxNativeBufferBytes)
                {
                    skipReason = "native_container_too_large";
                    return false;
                }

                w.WriteU8(ValNativeArray);
                w.WriteVarU32(ctx.Tables.InternType(typeof(T)));
                w.WriteU8(NativeStateCreated);
                w.WriteU8((byte)arr.m_AllocatorLabel);
                w.WriteVarU32((uint)elemSize);
                w.WriteVarU32((uint)len);
                if (totalBytesLong > 0)
                    w.WriteNativeBytes(arr.m_Buffer, (int)totalBytesLong);
                return true;
            }

            public object ReadAndRestore(RestoreContext ctx, ref BinReader r, object existingTarget, out bool wasSkipped)
            {
                wasSkipped = false;
                byte state = r.ReadU8();
                bool hasLive = existingTarget is NativeArray<T> existingArr
                    && existingArr.IsCreated
                    && IsSafetyValid(in existingArr.m_Safety)
                    && existingArr.m_AllocatorLabel != Allocator.Invalid;
                NativeArray<T> live = hasLive ? (NativeArray<T>)existingTarget : default;

                if (state == NativeStateNotCreated)
                {
                    if (hasLive && IsOwnedDisposableAllocator(live.m_AllocatorLabel))
                    {
                        try { live.Dispose(); } catch (Exception) { }
                    }
                    return default(NativeArray<T>);
                }
                if (state != NativeStateCreated)
                    throw new InvalidDataException($"Unknown NativeArray state byte {state}.");

                var savedAlloc = (Allocator)r.ReadU8();
                uint savedElemSize = r.ReadVarU32();
                uint rawLen = r.ReadVarU32();
                int actualElemSize = UnsafeUtility.SizeOf<T>();
                if (rawLen > (uint)MaxCollectionElements)
                    throw new InvalidDataException($"Checkpoint NativeArray length {rawLen} exceeds limit {MaxCollectionElements}.");
                long byteLenLong = (long)rawLen * savedElemSize;
                if (byteLenLong < 0 || byteLenLong > MaxNativeBufferBytes || byteLenLong > r.Remaining)
                    throw new InvalidDataException($"Checkpoint NativeArray byte size {byteLenLong} out of bounds (remaining {r.Remaining}).");
                int len = (int)rawLen;
                int byteLen = (int)byteLenLong;

                if (savedElemSize != (uint)actualElemSize)
                {
                    r.ReadBytes(byteLen);
                    ctx.Report.RecordSkipped("native_container_elem_size_mismatch", SafeTypeName(typeof(NativeArray<T>)),
                        $"saved={savedElemSize}B, live={actualElemSize}B");
                    wasSkipped = true;
                    return null;
                }

                // Prefer IN-PLACE bulk copy when the live target already holds a created NativeArray<T>
                // of matching length: zero allocation, zero leak, preserves any alias views.
                if (hasLive && live.m_Length == len && TryVerifyWritable(in live.m_Safety))
                {
                    if (byteLen > 0)
                        r.CopyBytesToNative(live.m_Buffer, byteLen);
                    return existingTarget;
                }

                // Target is uncreated, disposed, or has a different length: allocate cleanly only for
                // owned heap allocators (never fabricate an Allocator.None view or frame-scoped Temp!).
                if (!IsOwnedDisposableAllocator(savedAlloc))
                {
                    r.ReadBytes(byteLen);
                    ctx.Report.RecordSkipped("native_container_not_recreatable", SafeTypeName(typeof(NativeArray<T>)),
                        $"allocator={savedAlloc}, len={len}");
                    wasSkipped = true;
                    return null;
                }

                if (hasLive && IsOwnedDisposableAllocator(live.m_AllocatorLabel))
                {
                    try { live.Dispose(); } catch (Exception) { }
                }

                var fresh = new NativeArray<T>(len, Allocator.Persistent, NativeArrayOptions.UninitializedMemory);
                if (byteLen > 0)
                    r.CopyBytesToNative(fresh.m_Buffer, byteLen);
                return fresh;
            }

            public bool TryWriteFromNativeArray(object boxedArray, BinWriter w, out int length, out string skipReason)
            {
                length = 0;
                skipReason = null;
                if (boxedArray is not NativeArray<T> arr)
                {
                    skipReason = "native_container_invalid_view";
                    return false;
                }
                if (arr.m_Length > 0 && !arr.IsCreated)
                {
                    skipReason = "native_container_disposed";
                    return false;
                }
                if (arr.IsCreated && !TryVerifyReadable(in arr.m_Safety))
                {
                    skipReason = "native_container_in_use";
                    return false;
                }
                length = arr.m_Length;
                int elemSize = UnsafeUtility.SizeOf<T>();
                long totalBytes = (long)length * elemSize;
                if (length < 0 || length > MaxCollectionElements || totalBytes < 0 || totalBytes > MaxNativeBufferBytes)
                {
                    skipReason = "native_container_too_large";
                    return false;
                }
                w.WriteVarU32((uint)elemSize);
                w.WriteVarU32((uint)length);
                if (totalBytes > 0)
                    w.WriteNativeBytes(arr.m_Buffer, (int)totalBytes);
                return true;
            }

            public bool TryCopyBytesIntoNativeArray(object boxedArray, ref BinReader r, int expectedLength, int byteLen, out string skipReason)
            {
                skipReason = null;
                if (boxedArray is not NativeArray<T> arr)
                {
                    skipReason = "native_container_invalid_view";
                    return false;
                }
                if (arr.m_Length != expectedLength)
                {
                    skipReason = "native_container_length_mismatch";
                    return false;
                }
                if (byteLen > 0)
                {
                    if (!arr.IsCreated || !TryVerifyWritable(in arr.m_Safety))
                    {
                        skipReason = "native_container_not_writable";
                        return false;
                    }
                    r.CopyBytesToNative(arr.m_Buffer, byteLen);
                }
                return true;
            }
        }

        // ------------------------------------------------------------------ NativeList<T> Reflection / Duck-Typed Codec

        sealed class NativeListDescriptor
        {
            internal readonly Type ListType;
            internal readonly Type ElemType;
            internal readonly int ElemSize;
            internal readonly INativeArrayCodec ArrayCodec;
            internal readonly FieldInfo SafetyField;
            internal readonly PropertyInfo IsCreatedProp;
            internal readonly PropertyInfo LengthProp;
            internal readonly MethodInfo AsArrayMethod;
            internal readonly MethodInfo ResizeUninitializedMethod;
            internal readonly MethodInfo ResizeMethod;
            internal readonly MethodInfo DisposeMethod;
            internal readonly ConstructorInfo CtorIntAllocator;
            internal readonly ConstructorInfo CtorIntAllocatorHandle;
            internal readonly object PersistentAllocatorHandle;
            internal readonly bool Supported;

            internal NativeListDescriptor(Type listType)
            {
                ListType = listType;
                ElemType = listType.GetGenericArguments()[0];
                if (!IsSafeNativeElementType(ElemType)) return;
                ElemSize = UnsafeUtility.SizeOf(ElemType);
                ArrayCodec = GetNativeArrayCodec(ElemType);

                var allInst = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
                SafetyField = listType.GetField("m_Safety", allInst);
                if (SafetyField != null && SafetyField.FieldType != typeof(AtomicSafetyHandle))
                    SafetyField = null;
                IsCreatedProp = listType.GetProperty("IsCreated", BindingFlags.Instance | BindingFlags.Public);
                LengthProp = listType.GetProperty("Length", BindingFlags.Instance | BindingFlags.Public);
                AsArrayMethod = listType.GetMethod("AsArray", BindingFlags.Instance | BindingFlags.Public, null, Type.EmptyTypes, null);
                ResizeUninitializedMethod = listType.GetMethod("ResizeUninitialized", BindingFlags.Instance | BindingFlags.Public, null, new[] { typeof(int) }, null);
                ResizeMethod = listType.GetMethod("Resize", BindingFlags.Instance | BindingFlags.Public, null, new[] { typeof(int), typeof(NativeArrayOptions) }, null);
                DisposeMethod = listType.GetMethod("Dispose", BindingFlags.Instance | BindingFlags.Public, null, Type.EmptyTypes, null);

                CtorIntAllocator = listType.GetConstructor(new[] { typeof(int), typeof(Allocator) });
                if (CtorIntAllocator == null)
                {
                    // Match Unity.Collections.NativeList<T>(int initialCapacity, AllocatorManager.AllocatorHandle allocator)
                    var ctors = listType.GetConstructors(BindingFlags.Instance | BindingFlags.Public);
                    for (int i = 0; i < ctors.Length; i++)
                    {
                        var ps = ctors[i].GetParameters();
                        if (ps.Length == 2 && ps[0].ParameterType == typeof(int) && ps[1].ParameterType.Name == "AllocatorHandle")
                        {
                            var allocMgrType = ps[1].ParameterType.DeclaringType;
                            var persistentField = allocMgrType?.GetField("Persistent", BindingFlags.Static | BindingFlags.Public);
                            if (persistentField != null)
                            {
                                CtorIntAllocatorHandle = ctors[i];
                                PersistentAllocatorHandle = persistentField.GetValue(null);
                                break;
                            }
                        }
                    }
                }

                Supported = IsCreatedProp != null
                    && IsCreatedProp.PropertyType == typeof(bool)
                    && LengthProp != null
                    && LengthProp.PropertyType == typeof(int)
                    && AsArrayMethod != null
                    && AsArrayMethod.ReturnType == typeof(NativeArray<>).MakeGenericType(ElemType);
            }

            internal bool IsSafetyValid(object boxedList)
            {
                if (SafetyField == null) return true;
                var safety = (AtomicSafetyHandle)SafetyField.GetValue(boxedList);
                return AtomicSafetyHandle.IsDefaultValue(in safety) || AtomicSafetyHandle.IsHandleValid(in safety);
            }

            internal bool TryResizeInPlace(object boxedList, int newLength)
            {
                try
                {
                    if (ResizeUninitializedMethod != null)
                    {
                        ResizeUninitializedMethod.Invoke(boxedList, new object[] { newLength });
                        return true;
                    }
                    if (ResizeMethod != null)
                    {
                        ResizeMethod.Invoke(boxedList, new object[] { newLength, NativeArrayOptions.UninitializedMemory });
                        return true;
                    }
                    if (LengthProp.CanWrite)
                    {
                        LengthProp.SetValue(boxedList, newLength);
                        return true;
                    }
                }
                catch (Exception) { }
                return false;
            }

            internal object TryConstructPersistent(int initialCapacity)
            {
                int cap = Math.Max(1, initialCapacity);
                try
                {
                    if (CtorIntAllocator != null)
                        return CtorIntAllocator.Invoke(new object[] { cap, Allocator.Persistent });
                    if (CtorIntAllocatorHandle != null && PersistentAllocatorHandle != null)
                        return CtorIntAllocatorHandle.Invoke(new object[] { cap, PersistentAllocatorHandle });
                }
                catch (Exception) { }
                return null;
            }
        }

        static NativeListDescriptor GetNativeListDescriptor(Type listType)
        {
            if (s_NativeListDescriptors.TryGetValue(listType, out var desc)) return desc;
            desc = new NativeListDescriptor(listType);
            s_NativeListDescriptors[listType] = desc;
            return desc;
        }

        // ------------------------------------------------------------------ Tier 2 Integration Points

        static bool TryWriteNativeContainer(CaptureContext ctx, object val, Type rt, BinWriter w, string fieldPath)
        {
            if (IsNativeArrayType(rt))
            {
                var elemType = rt.GetGenericArguments()[0];
                if (!IsSafeNativeElementType(elemType))
                {
                    RecordNativeSkip(ctx, "native_container_unsupported_element", rt, fieldPath);
                    w.WriteU8(ValSkipped);
                    return true;
                }
                var codec = GetNativeArrayCodec(elemType);
                int startPos = w.Position;
                if (!codec.TryWrite(ctx, val, w, fieldPath, out string skipReason))
                {
                    w.Truncate(startPos);
                    RecordNativeSkip(ctx, skipReason ?? "native_container_skipped", rt, fieldPath);
                    w.WriteU8(ValSkipped);
                }
                return true;
            }

            if (IsNativeListType(rt))
            {
                var desc = GetNativeListDescriptor(rt);
                if (!desc.Supported)
                {
                    RecordNativeSkip(ctx, "native_container_unsupported", rt, fieldPath);
                    w.WriteU8(ValSkipped);
                    return true;
                }
                if (!desc.IsSafetyValid(val))
                {
                    RecordNativeSkip(ctx, "native_container_disposed", rt, fieldPath);
                    w.WriteU8(ValSkipped);
                    return true;
                }
                bool isCreated;
                try { isCreated = (bool)desc.IsCreatedProp.GetValue(val); }
                catch (Exception)
                {
                    RecordNativeSkip(ctx, "native_container_disposed", rt, fieldPath);
                    w.WriteU8(ValSkipped);
                    return true;
                }
                if (!isCreated)
                {
                    w.WriteU8(ValNativeList);
                    w.WriteVarU32(ctx.Tables.InternType(rt));
                    w.WriteU8(NativeStateNotCreated);
                    return true;
                }

                int startPos = w.Position;
                try
                {
                    object asArray = desc.AsArrayMethod.Invoke(val, null);
                    w.WriteU8(ValNativeList);
                    w.WriteVarU32(ctx.Tables.InternType(rt));
                    w.WriteU8(NativeStateCreated);
                    if (!desc.ArrayCodec.TryWriteFromNativeArray(asArray, w, out _, out string skipReason))
                    {
                        w.Truncate(startPos);
                        RecordNativeSkip(ctx, skipReason ?? "native_container_skipped", rt, fieldPath);
                        w.WriteU8(ValSkipped);
                    }
                }
                catch (Exception)
                {
                    w.Truncate(startPos);
                    RecordNativeSkip(ctx, "native_container_in_use", rt, fieldPath);
                    w.WriteU8(ValSkipped);
                }
                return true;
            }

            return false;
        }

        static void RecordNativeSkip(CaptureContext ctx, string reason, Type rt, string fieldPath)
        {
            if (ctx.InCoroutineCapture)
                ctx.FailCoroutineCapture(reason, SafeTypeName(rt), fieldPath);
            else
                ctx.RecordSkipped(reason, SafeTypeName(rt), fieldPath);
        }

        static object ReadNativeArrayValue(RestoreContext ctx, ref BinReader r, object existingTarget, out bool wasSkipped)
        {
            uint elemTypeIdx = r.ReadVarU32();
            var elemType = ctx.Tables.GetTypeByIndex(elemTypeIdx);
            if (elemType == null || !IsSafeNativeElementType(elemType))
            {
                // Drain payload safely so stream stays aligned!
                byte state = r.ReadU8();
                if (state == NativeStateCreated)
                {
                    _ = r.ReadU8();
                    uint elemSize = r.ReadVarU32();
                    uint len = r.ReadVarU32();
                    long byteLen = (long)len * elemSize;
                    if (len > (uint)MaxCollectionElements || byteLen < 0 || byteLen > MaxNativeBufferBytes || byteLen > r.Remaining)
                        throw new InvalidDataException($"Corrupted NativeArray payload (len={len}, elemSize={elemSize}).");
                    r.ReadBytes((int)byteLen);
                }
                else if (state != NativeStateNotCreated)
                {
                    throw new InvalidDataException($"Unknown NativeArray state byte {state}.");
                }
                ctx.Report.RecordSkipped(
                    elemType == null ? "native_element_type_missing" : "native_element_unsafe",
                    elemType != null ? SafeTypeName(elemType) : ctx.Tables.GetTypeName(elemTypeIdx),
                    "NativeArray<T>");
                wasSkipped = true;
                return null;
            }
            var codec = GetNativeArrayCodec(elemType);
            return codec.ReadAndRestore(ctx, ref r, existingTarget, out wasSkipped);
        }

        static object ReadNativeListValue(RestoreContext ctx, ref BinReader r, object existingTarget, out bool wasSkipped)
        {
            wasSkipped = false;
            uint listTypeIdx = r.ReadVarU32();
            var listType = ctx.Tables.GetTypeByIndex(listTypeIdx);
            byte state = r.ReadU8();

            if (listType == null || !IsNativeListType(listType))
            {
                DrainNativeListPayload(ref r, state);
                ctx.Report.RecordSkipped(
                    listType == null ? "native_list_type_missing" : "native_list_unsupported",
                    listType != null ? SafeTypeName(listType) : ctx.Tables.GetTypeName(listTypeIdx),
                    "NativeList<T>");
                wasSkipped = true;
                return null;
            }
            var desc = GetNativeListDescriptor(listType);
            if (!desc.Supported)
            {
                DrainNativeListPayload(ref r, state);
                ctx.Report.RecordSkipped("native_list_unsupported", SafeTypeName(listType), "NativeList<T>");
                wasSkipped = true;
                return null;
            }

            bool hasLive = false;
            if (existingTarget != null && existingTarget.GetType() == listType && desc.IsSafetyValid(existingTarget))
            {
                try { hasLive = (bool)desc.IsCreatedProp.GetValue(existingTarget); }
                catch (Exception) { hasLive = false; }
            }

            if (state == NativeStateNotCreated)
            {
                if (hasLive && desc.DisposeMethod != null)
                {
                    try { desc.DisposeMethod.Invoke(existingTarget, null); } catch (Exception) { }
                }
                return Activator.CreateInstance(listType);
            }
            if (state != NativeStateCreated)
                throw new InvalidDataException($"Unknown NativeList state byte {state}.");

            uint savedElemSize = r.ReadVarU32();
            uint rawLen = r.ReadVarU32();
            if (rawLen > (uint)MaxCollectionElements)
                throw new InvalidDataException($"Checkpoint NativeList length {rawLen} exceeds limit {MaxCollectionElements}.");
            long byteLenLong = (long)rawLen * savedElemSize;
            if (byteLenLong < 0 || byteLenLong > MaxNativeBufferBytes || byteLenLong > r.Remaining)
                throw new InvalidDataException($"Checkpoint NativeList byte size {byteLenLong} out of bounds (remaining {r.Remaining}).");
            int len = (int)rawLen;
            int byteLen = (int)byteLenLong;

            if (savedElemSize != (uint)desc.ElemSize)
            {
                r.ReadBytes(byteLen);
                ctx.Report.RecordSkipped("native_container_elem_size_mismatch", SafeTypeName(listType),
                    $"saved={savedElemSize}B, live={desc.ElemSize}B");
                wasSkipped = true;
                return null;
            }

            // Prefer IN-PLACE resize & copy when target holds a created NativeList<T>!
            object target = hasLive ? existingTarget : desc.TryConstructPersistent(len);
            if (target == null)
            {
                r.ReadBytes(byteLen);
                ctx.Report.RecordSkipped("native_container_not_recreatable", SafeTypeName(listType), $"len={len}");
                wasSkipped = true;
                return null;
            }

            try
            {
                int curLen = (int)desc.LengthProp.GetValue(target);
                if (curLen != len && !desc.TryResizeInPlace(target, len))
                {
                    r.ReadBytes(byteLen);
                    if (!hasLive && desc.DisposeMethod != null)
                        try { desc.DisposeMethod.Invoke(target, null); } catch (Exception) { }
                    ctx.Report.RecordSkipped("native_container_resize_failed", SafeTypeName(listType), $"len={len}");
                    wasSkipped = true;
                    return null;
                }
                object asArray = desc.AsArrayMethod.Invoke(target, null);
                if (!desc.ArrayCodec.TryCopyBytesIntoNativeArray(asArray, ref r, len, byteLen, out string skipReason))
                {
                    r.ReadBytes(byteLen);
                    if (!hasLive && desc.DisposeMethod != null)
                        try { desc.DisposeMethod.Invoke(target, null); } catch (Exception) { }
                    ctx.Report.RecordSkipped(skipReason ?? "native_container_copy_failed", SafeTypeName(listType), $"len={len}");
                    wasSkipped = true;
                    return null;
                }
                return target;
            }
            catch (Exception)
            {
                if (byteLen <= r.Remaining) r.ReadBytes(byteLen);
                if (!hasLive && desc.DisposeMethod != null)
                    try { desc.DisposeMethod.Invoke(target, null); } catch (Exception) { }
                ctx.Report.RecordSkipped("native_container_restore_failed", SafeTypeName(listType), $"len={len}");
                wasSkipped = true;
                return null;
            }
        }

        static void DrainNativeListPayload(ref BinReader r, byte state)
        {
            if (state == NativeStateNotCreated) return;
            if (state != NativeStateCreated)
                throw new InvalidDataException($"Unknown NativeList state byte {state}.");
            uint elemSize = r.ReadVarU32();
            uint len = r.ReadVarU32();
            long byteLen = (long)len * elemSize;
            if (len > (uint)MaxCollectionElements || byteLen < 0 || byteLen > MaxNativeBufferBytes || byteLen > r.Remaining)
                throw new InvalidDataException($"Corrupted NativeList payload (len={len}, elemSize={elemSize}).");
            r.ReadBytes((int)byteLen);
        }
    }
}
