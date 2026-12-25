using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>
    /// Unified, zero-overhead-when-idle Semantic PlayMode Checkpoint runtime.
    ///
    /// Captures and restores live PlayMode state transparently on any unmodified Unity project
    /// and UPM package without per-frame tracking hooks:
    ///   - Tier 1: Loaded scenes (active, additive, DontDestroyOnLoad), complete GameObject
    ///     hierarchies (spawn/destroy diffing, in-place reuse when alive, recreation when destroyed),
    ///     core engine components (Transform/RectTransform, Camera, Light, MeshFilter, Renderers,
    ///     Canvas/CanvasGroup, Rigidbody/Rigidbody2D, Colliders, Animator, NavMeshAgent, AudioSource,
    ///     ParticleSystem, Terrain), and global runtime state (Time, Random, Physics, Physics2D,
    ///     RenderSettings). Asset references are interned as compact {guid, fileID} tuples.
    ///   - Tier 2: Schema-tolerant managed C# script state (public + private fields of MonoBehaviours,
    ///     runtime &amp; game-assembly ScriptableObjects, and game/package assembly static fields) with
    ///     full object-graph identity (shared &amp; cyclic references), non-default bitset elision,
    ///     and exact RestoreFidelityReport diagnostics for non-serializable runtime handles.
    /// </summary>
    internal static partial class PlayModeCheckpoint
    {
        internal const uint SnapshotMagic = 0x4B434255; // "UBCK"
        internal const ushort SnapshotVersion = 2;
        internal const uint ReportMagic = 0x52434255; // "UBCR"
        internal const ushort ReportVersion = 1;

        internal const uint FlagIncludeStatics = 1u << 0;
        internal const uint FlagIncludeScriptableObjects = 1u << 1;
        internal const uint DefaultFlags = FlagIncludeStatics | FlagIncludeScriptableObjects;

        internal struct CaptureMetrics
        {
            public uint RawBytes;
            public uint TablesBytes;
            public uint GlobalsBytes;
            public uint Tier1Bytes;
            public uint Tier2Bytes;
            public int FrameCount;
            public double SimTime;
            public uint SceneCount;
            public uint GameObjectCount;
            public uint ComponentCount;
            public uint Tier2BehaviourCount;
            public uint Tier2FieldCount;
            public uint Tier2StaticFieldCount;
            public uint Tier2ScriptableObjectCount;
            public uint SkippedFieldCount;
            public uint WarningCount;
            public double CaptureMs;
            public double Tier1CaptureMs;
            public double Tier2CaptureMs;
        }

        internal sealed class SkippedFieldGroup
        {
            public string Reason = "";
            public string TypeName = "";
            public string SampleField = "";
            public uint Count;
        }

        internal sealed class RestoreReport
        {
            public uint RestoredObjects;
            public uint RecreatedObjects;
            public uint DestroyedObjects;
            public uint Tier1ComponentsRestored;
            public uint Tier2BehavioursRestored;
            public uint Tier2FieldsRestored;
            public uint Tier2StaticFieldsRestored;
            public uint Tier2ScriptableObjectsRestored;
            public uint SkippedFieldsTotal;
            public int RestoredFrameCount;
            public double RestoredSimTime;
            public double DeserializeMs;
            public double Tier1RestoreMs;
            public double Tier2RestoreMs;
            public double TotalManagedRestoreMs;
            public readonly List<SkippedFieldGroup> SkippedGroups = new List<SkippedFieldGroup>();
            public readonly List<string> Warnings = new List<string>();

            readonly Dictionary<(string Reason, string TypeName), SkippedFieldGroup> m_GroupIndex =
                new Dictionary<(string, string), SkippedFieldGroup>();

            internal void RecordSkipped(string reason, string typeName, string sampleField, uint count = 1)
            {
                if (count == 0) return;
                reason ??= "unsupported";
                typeName ??= "";
                sampleField ??= "";
                SkippedFieldsTotal += count;
                var key = (reason, typeName);
                if (m_GroupIndex.TryGetValue(key, out var group))
                {
                    group.Count += count;
                    return;
                }
                group = new SkippedFieldGroup
                {
                    Reason = reason,
                    TypeName = typeName,
                    SampleField = sampleField,
                    Count = count,
                };
                m_GroupIndex[key] = group;
                SkippedGroups.Add(group);
            }

            internal void AddWarning(string message)
            {
                if (string.IsNullOrEmpty(message)) return;
                if (Warnings.Count < 256) Warnings.Add(message);
            }

            internal byte[] SerializeBinary()
            {
                var w = new BinWriter(1024);
                w.WriteU32(ReportMagic);
                w.WriteU16(ReportVersion);
                ushort groupCount = (ushort)Math.Min(SkippedGroups.Count, ushort.MaxValue);
                w.WriteU16(groupCount);
                for (int i = 0; i < groupCount; i++)
                {
                    var g = SkippedGroups[i];
                    w.WriteU32(g.Count);
                    w.WriteRawString(g.Reason);
                    w.WriteRawString(g.TypeName);
                    w.WriteRawString(g.SampleField);
                }
                ushort warnCount = (ushort)Math.Min(Warnings.Count, ushort.MaxValue);
                w.WriteU16(warnCount);
                for (int i = 0; i < warnCount; i++)
                    w.WriteRawString(Warnings[i]);
                return w.ToArray();
            }
        }

        // ------------------------------------------------------------------ Binary primitives

        internal sealed class BinWriter
        {
            byte[] m_Buf;
            int m_Pos;

            internal BinWriter(int initialCapacity = 4096)
            {
                m_Buf = new byte[Math.Max(64, initialCapacity)];
            }

            internal int Position => m_Pos;
            internal byte[] Buffer => m_Buf;

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            void Ensure(int extra)
            {
                int needed = m_Pos + extra;
                if (needed <= m_Buf.Length) return;
                int next = m_Buf.Length;
                while (next < needed) next = next < (1 << 28) ? next * 2 : needed;
                Array.Resize(ref m_Buf, next);
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteU8(byte v) { Ensure(1); m_Buf[m_Pos++] = v; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteBool(bool v) => WriteU8(v ? (byte)1 : (byte)0);

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteU16(ushort v) { Ensure(2); BinaryPrimitives.WriteUInt16LittleEndian(m_Buf.AsSpan(m_Pos, 2), v); m_Pos += 2; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteI16(short v) { Ensure(2); BinaryPrimitives.WriteInt16LittleEndian(m_Buf.AsSpan(m_Pos, 2), v); m_Pos += 2; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteU32(uint v) { Ensure(4); BinaryPrimitives.WriteUInt32LittleEndian(m_Buf.AsSpan(m_Pos, 4), v); m_Pos += 4; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteI32(int v) { Ensure(4); BinaryPrimitives.WriteInt32LittleEndian(m_Buf.AsSpan(m_Pos, 4), v); m_Pos += 4; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteU64(ulong v) { Ensure(8); BinaryPrimitives.WriteUInt64LittleEndian(m_Buf.AsSpan(m_Pos, 8), v); m_Pos += 8; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteI64(long v) { Ensure(8); BinaryPrimitives.WriteInt64LittleEndian(m_Buf.AsSpan(m_Pos, 8), v); m_Pos += 8; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteF32(float v) => WriteI32(BitConverter.SingleToInt32Bits(v));

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteF64(double v) => WriteI64(BitConverter.DoubleToInt64Bits(v));

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteVarU32(uint v)
            {
                Ensure(5);
                while (v >= 0x80u)
                {
                    m_Buf[m_Pos++] = (byte)((v & 0x7Fu) | 0x80u);
                    v >>= 7;
                }
                m_Buf[m_Pos++] = (byte)v;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteVarU64(ulong v)
            {
                Ensure(10);
                while (v >= 0x80UL)
                {
                    m_Buf[m_Pos++] = (byte)((v & 0x7FUL) | 0x80UL);
                    v >>= 7;
                }
                m_Buf[m_Pos++] = (byte)v;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteZigZag32(int v) => WriteVarU32(unchecked((uint)((v << 1) ^ (v >> 31))));

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void WriteZigZag64(long v) => WriteVarU64(unchecked((ulong)((v << 1) ^ (v >> 63))));

            internal void WriteBytes(ReadOnlySpan<byte> bytes)
            {
                if (bytes.Length == 0) return;
                Ensure(bytes.Length);
                bytes.CopyTo(m_Buf.AsSpan(m_Pos, bytes.Length));
                m_Pos += bytes.Length;
            }

            internal void WriteArrayBytes(Array src, int byteCount)
            {
                if (byteCount <= 0) return;
                Ensure(byteCount);
                System.Buffer.BlockCopy(src, 0, m_Buf, m_Pos, byteCount);
                m_Pos += byteCount;
            }

            internal unsafe void WriteNativeBytes(void* src, int byteCount)
            {
                if (byteCount <= 0) return;
                if (src == null) throw new ArgumentNullException(nameof(src));
                Ensure(byteCount);
                new ReadOnlySpan<byte>(src, byteCount).CopyTo(m_Buf.AsSpan(m_Pos, byteCount));
                m_Pos += byteCount;
            }

            internal void WriteRawString(string s)
            {
                if (string.IsNullOrEmpty(s)) { WriteVarU32(0); return; }
                int maxLen = Encoding.UTF8.GetByteCount(s);
                WriteVarU32((uint)maxLen);
                Ensure(maxLen);
                int written = Encoding.UTF8.GetBytes(s.AsSpan(), m_Buf.AsSpan(m_Pos, maxLen));
                m_Pos += written;
            }

            internal void WriteVector2(Vector2 v) { WriteF32(v.x); WriteF32(v.y); }
            internal void WriteVector3(Vector3 v) { WriteF32(v.x); WriteF32(v.y); WriteF32(v.z); }
            internal void WriteVector4(Vector4 v) { WriteF32(v.x); WriteF32(v.y); WriteF32(v.z); WriteF32(v.w); }
            internal void WriteQuaternion(Quaternion q) { WriteF32(q.x); WriteF32(q.y); WriteF32(q.z); WriteF32(q.w); }
            internal void WriteColor(Color c) { WriteF32(c.r); WriteF32(c.g); WriteF32(c.b); WriteF32(c.a); }
            internal void WriteRect(Rect r) { WriteF32(r.x); WriteF32(r.y); WriteF32(r.width); WriteF32(r.height); }
            internal void WriteBounds(Bounds b) { WriteVector3(b.center); WriteVector3(b.size); }

            internal void WriteMatrix4x4(Matrix4x4 m)
            {
                WriteF32(m.m00); WriteF32(m.m10); WriteF32(m.m20); WriteF32(m.m30);
                WriteF32(m.m01); WriteF32(m.m11); WriteF32(m.m21); WriteF32(m.m31);
                WriteF32(m.m02); WriteF32(m.m12); WriteF32(m.m22); WriteF32(m.m32);
                WriteF32(m.m03); WriteF32(m.m13); WriteF32(m.m23); WriteF32(m.m33);
            }

            internal void PatchU32(int offset, uint v) =>
                BinaryPrimitives.WriteUInt32LittleEndian(m_Buf.AsSpan(offset, 4), v);

            internal void WriteLengthPrefixed(BinWriter sub)
            {
                WriteVarU32((uint)sub.m_Pos);
                WriteBytes(sub.m_Buf.AsSpan(0, sub.m_Pos));
            }

            internal void Reset() => m_Pos = 0;

            internal void Truncate(int position)
            {
                if (position >= 0 && position <= m_Pos) m_Pos = position;
            }

            internal byte[] ToArray()
            {
                var result = new byte[m_Pos];
                System.Buffer.BlockCopy(m_Buf, 0, result, 0, m_Pos);
                return result;
            }
        }

        internal struct BinReader
        {
            readonly byte[] m_Buf;
            int m_Pos;
            readonly int m_End;

            internal BinReader(byte[] buf, int offset, int count)
            {
                m_Buf = buf;
                m_Pos = offset;
                m_End = offset + count;
            }

            internal int Position { get => m_Pos; set => m_Pos = value; }
            internal int Remaining => m_End - m_Pos;
            internal bool AtEnd => m_Pos >= m_End;

            void Require(int count)
            {
                if (count < 0 || count > m_End - m_Pos)
                    throw new InvalidDataException($"Unexpected end of checkpoint stream (need {count}, remaining {m_End - m_Pos}).");
            }

            internal void CopyBytesToArray(Array dst, int byteCount)
            {
                if (byteCount <= 0) return;
                Require(byteCount);
                System.Buffer.BlockCopy(m_Buf, m_Pos, dst, 0, byteCount);
                m_Pos += byteCount;
            }

            internal unsafe void CopyBytesToNative(void* dst, int byteCount)
            {
                if (byteCount <= 0) return;
                if (dst == null) throw new ArgumentNullException(nameof(dst));
                Require(byteCount);
                m_Buf.AsSpan(m_Pos, byteCount).CopyTo(new Span<byte>(dst, byteCount));
                m_Pos += byteCount;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal byte ReadU8() { Require(1); return m_Buf[m_Pos++]; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal bool ReadBool() => ReadU8() != 0;

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal ushort ReadU16() { Require(2); ushort v = BinaryPrimitives.ReadUInt16LittleEndian(m_Buf.AsSpan(m_Pos, 2)); m_Pos += 2; return v; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal short ReadI16() { Require(2); short v = BinaryPrimitives.ReadInt16LittleEndian(m_Buf.AsSpan(m_Pos, 2)); m_Pos += 2; return v; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal uint ReadU32() { Require(4); uint v = BinaryPrimitives.ReadUInt32LittleEndian(m_Buf.AsSpan(m_Pos, 4)); m_Pos += 4; return v; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal int ReadI32() { Require(4); int v = BinaryPrimitives.ReadInt32LittleEndian(m_Buf.AsSpan(m_Pos, 4)); m_Pos += 4; return v; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal ulong ReadU64() { Require(8); ulong v = BinaryPrimitives.ReadUInt64LittleEndian(m_Buf.AsSpan(m_Pos, 8)); m_Pos += 8; return v; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal long ReadI64() { Require(8); long v = BinaryPrimitives.ReadInt64LittleEndian(m_Buf.AsSpan(m_Pos, 8)); m_Pos += 8; return v; }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal float ReadF32() => BitConverter.Int32BitsToSingle(ReadI32());

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal double ReadF64() => BitConverter.Int64BitsToDouble(ReadI64());

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal uint ReadVarU32()
            {
                uint result = 0;
                int shift = 0;
                while (true)
                {
                    byte b = ReadU8();
                    result |= (uint)(b & 0x7Fu) << shift;
                    if ((b & 0x80u) == 0) return result;
                    shift += 7;
                    if (shift >= 35) throw new InvalidDataException("Malformed varint u32 in checkpoint.");
                }
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal ulong ReadVarU64()
            {
                ulong result = 0;
                int shift = 0;
                while (true)
                {
                    byte b = ReadU8();
                    result |= (ulong)(b & 0x7Fu) << shift;
                    if ((b & 0x80u) == 0) return result;
                    shift += 7;
                    if (shift >= 70) throw new InvalidDataException("Malformed varint u64 in checkpoint.");
                }
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal int ReadZigZag32()
            {
                uint n = ReadVarU32();
                return (int)((n >> 1) ^ (uint)-(int)(n & 1u));
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal long ReadZigZag64()
            {
                ulong n = ReadVarU64();
                return (long)((n >> 1) ^ (ulong)-(long)(n & 1UL));
            }

            internal ReadOnlySpan<byte> ReadBytes(int len)
            {
                Require(len);
                var span = m_Buf.AsSpan(m_Pos, len);
                m_Pos += len;
                return span;
            }

            internal BinReader ReadSubSlice()
            {
                int len = (int)ReadVarU32();
                Require(len);
                var sub = new BinReader(m_Buf, m_Pos, len);
                m_Pos += len;
                return sub;
            }

            internal string ReadRawString()
            {
                int len = (int)ReadVarU32();
                if (len == 0) return "";
                Require(len);
                string s = Encoding.UTF8.GetString(m_Buf, m_Pos, len);
                m_Pos += len;
                return s;
            }

            internal Vector2 ReadVector2() => new Vector2(ReadF32(), ReadF32());
            internal Vector3 ReadVector3() => new Vector3(ReadF32(), ReadF32(), ReadF32());
            internal Vector4 ReadVector4() => new Vector4(ReadF32(), ReadF32(), ReadF32(), ReadF32());
            internal Quaternion ReadQuaternion() => new Quaternion(ReadF32(), ReadF32(), ReadF32(), ReadF32());
            internal Color ReadColor() => new Color(ReadF32(), ReadF32(), ReadF32(), ReadF32());
            internal Rect ReadRect() => new Rect(ReadF32(), ReadF32(), ReadF32(), ReadF32());
            internal Bounds ReadBounds() => new Bounds(ReadVector3(), ReadVector3());

            internal Matrix4x4 ReadMatrix4x4()
            {
                var m = new Matrix4x4();
                m.m00 = ReadF32(); m.m10 = ReadF32(); m.m20 = ReadF32(); m.m30 = ReadF32();
                m.m01 = ReadF32(); m.m11 = ReadF32(); m.m21 = ReadF32(); m.m31 = ReadF32();
                m.m02 = ReadF32(); m.m12 = ReadF32(); m.m22 = ReadF32(); m.m32 = ReadF32();
                m.m03 = ReadF32(); m.m13 = ReadF32(); m.m23 = ReadF32(); m.m33 = ReadF32();
                return m;
            }
        }

        // ------------------------------------------------------------------ Interning Tables

        internal sealed class CaptureTables
        {
            readonly List<string> m_Strings = new List<string> { "" };
            readonly Dictionary<string, uint> m_StringMap = new Dictionary<string, uint>(StringComparer.Ordinal) { [""] = 0 };

            readonly List<(uint AsmIdx, uint FullNameIdx)> m_Types = new List<(uint, uint)> { (0, 0) };
            readonly Dictionary<Type, uint> m_TypeMap = new Dictionary<Type, uint>();

            readonly List<(uint GuidIdx, long FileId, byte RefType, uint ExpectedTypeIdx)> m_Assets =
                new List<(uint, long, byte, uint)> { (0, 0, 0, 0) };
            readonly Dictionary<(string Guid, long FileId), uint> m_AssetMap =
                new Dictionary<(string, long), uint>();

            readonly List<(uint TypeIdx, uint[] FieldNameIndices, byte[] FieldKinds)> m_Schemas =
                new List<(uint, uint[], byte[])> { (0, Array.Empty<uint>(), Array.Empty<byte>()) };
            readonly Dictionary<(Type Type, bool Static), uint> m_SchemaMap =
                new Dictionary<(Type, bool), uint>();

            internal readonly AssetDatabaseRuntime.Locations AssetLocations = new AssetDatabaseRuntime.Locations();

            internal uint InternString(string s)
            {
                if (string.IsNullOrEmpty(s)) return 0;
                if (m_StringMap.TryGetValue(s, out uint idx)) return idx;
                idx = (uint)m_Strings.Count;
                m_Strings.Add(s);
                m_StringMap[s] = idx;
                return idx;
            }

            internal uint InternType(Type t)
            {
                if (t == null) return 0;
                if (m_TypeMap.TryGetValue(t, out uint idx)) return idx;
                string asmName = t.Assembly.GetName().Name ?? "";
                string fullName = t.FullName ?? t.Name;
                uint asmIdx = InternString(asmName);
                uint nameIdx = InternString(fullName);
                idx = (uint)m_Types.Count;
                m_Types.Add((asmIdx, nameIdx));
                m_TypeMap[t] = idx;
                return idx;
            }

            internal uint InternAsset(string guid, long fileId, int refType, Type expectedType)
            {
                if (string.IsNullOrEmpty(guid)) return 0;
                var key = (guid, fileId);
                if (m_AssetMap.TryGetValue(key, out uint idx)) return idx;
                uint guidIdx = InternString(guid);
                uint typeIdx = InternType(expectedType);
                idx = (uint)m_Assets.Count;
                m_Assets.Add((guidIdx, fileId, (byte)refType, typeIdx));
                m_AssetMap[key] = idx;
                return idx;
            }

            internal uint InternSchema(Type type, bool isStatic, FieldInfo[] fields)
            {
                var key = (type, isStatic);
                if (m_SchemaMap.TryGetValue(key, out uint idx)) return idx;
                uint typeIdx = InternType(type);
                var names = new uint[fields.Length];
                var kinds = new byte[fields.Length];
                for (int i = 0; i < fields.Length; i++)
                {
                    names[i] = InternString(fields[i].Name);
                    kinds[i] = ClassifyFieldKind(fields[i].FieldType);
                }
                idx = (uint)m_Schemas.Count;
                m_Schemas.Add((typeIdx, names, kinds));
                m_SchemaMap[key] = idx;
                return idx;
            }

            internal void WriteTo(BinWriter w)
            {
                // Strings (skip index 0 = "")
                w.WriteVarU32((uint)(m_Strings.Count - 1));
                for (int i = 1; i < m_Strings.Count; i++)
                    w.WriteRawString(m_Strings[i]);

                // Types (skip index 0 = null)
                w.WriteVarU32((uint)(m_Types.Count - 1));
                for (int i = 1; i < m_Types.Count; i++)
                {
                    w.WriteVarU32(m_Types[i].AsmIdx);
                    w.WriteVarU32(m_Types[i].FullNameIdx);
                }

                // Assets (skip index 0 = null)
                w.WriteVarU32((uint)(m_Assets.Count - 1));
                for (int i = 1; i < m_Assets.Count; i++)
                {
                    var a = m_Assets[i];
                    w.WriteVarU32(a.GuidIdx);
                    w.WriteZigZag64(a.FileId);
                    w.WriteU8(a.RefType);
                    w.WriteVarU32(a.ExpectedTypeIdx);
                }

                // Schemas (skip index 0 = empty)
                w.WriteVarU32((uint)(m_Schemas.Count - 1));
                for (int i = 1; i < m_Schemas.Count; i++)
                {
                    var s = m_Schemas[i];
                    w.WriteVarU32(s.TypeIdx);
                    w.WriteVarU32((uint)s.FieldNameIndices.Length);
                    for (int f = 0; f < s.FieldNameIndices.Length; f++)
                    {
                        w.WriteVarU32(s.FieldNameIndices[f]);
                        w.WriteU8(s.FieldKinds[f]);
                    }
                }
            }
        }

        internal sealed class RestoreTables
        {
            internal string[] Strings;
            internal Type[] Types;
            internal string[] TypeNames;
            internal (string Guid, long FileId, byte RefType, Type ExpectedType)[] Assets;
            internal Object[] ResolvedAssets;
            internal bool[] ResolvedAssetDone;
            internal (uint TypeIdx, string[] FieldNames, byte[] FieldKinds)[] Schemas;

            static Dictionary<string, Assembly> BuildAssemblyLookup()
            {
                var map = new Dictionary<string, Assembly>(StringComparer.OrdinalIgnoreCase);
                foreach (var asm in GameDomain.Assemblies())
                {
                    var name = asm?.GetName().Name;
                    if (!string.IsNullOrEmpty(name)) map[name] = asm;
                }
                foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
                {
                    var name = asm?.GetName().Name;
                    if (!string.IsNullOrEmpty(name) && !map.ContainsKey(name)) map[name] = asm;
                }
                return map;
            }

            internal static RestoreTables ReadFrom(ref BinReader r)
            {
                var t = new RestoreTables();
                int strCount = checked((int)r.ReadVarU32());
                if (strCount < 0 || strCount > r.Remaining)
                    throw new InvalidDataException($"Invalid checkpoint string table count {strCount} (remaining {r.Remaining}).");
                t.Strings = new string[strCount + 1];
                t.Strings[0] = "";
                for (int i = 1; i <= strCount; i++)
                    t.Strings[i] = r.ReadRawString();

                var asmMap = BuildAssemblyLookup();
                int typeCount = checked((int)r.ReadVarU32());
                if (typeCount < 0 || typeCount > r.Remaining)
                    throw new InvalidDataException($"Invalid checkpoint type table count {typeCount} (remaining {r.Remaining}).");
                t.Types = new Type[typeCount + 1];
                t.TypeNames = new string[typeCount + 1];
                t.TypeNames[0] = "";
                for (int i = 1; i <= typeCount; i++)
                {
                    string asmName = t.GetString(r.ReadVarU32());
                    string fullName = t.GetString(r.ReadVarU32());
                    t.TypeNames[i] = fullName;
                    t.Types[i] = ResolveTypeFast(asmName, fullName, asmMap);
                }

                int assetCount = checked((int)r.ReadVarU32());
                if (assetCount < 0 || assetCount > r.Remaining)
                    throw new InvalidDataException($"Invalid checkpoint asset table count {assetCount} (remaining {r.Remaining}).");
                t.Assets = new (string, long, byte, Type)[assetCount + 1];
                t.ResolvedAssets = new Object[assetCount + 1];
                t.ResolvedAssetDone = new bool[assetCount + 1];
                for (int i = 1; i <= assetCount; i++)
                {
                    string guid = t.GetString(r.ReadVarU32());
                    long fileId = r.ReadZigZag64();
                    byte refType = r.ReadU8();
                    Type expected = t.GetTypeByIndex(r.ReadVarU32());
                    t.Assets[i] = (guid, fileId, refType, expected);
                }

                int schemaCount = checked((int)r.ReadVarU32());
                if (schemaCount < 0 || schemaCount > r.Remaining)
                    throw new InvalidDataException($"Invalid checkpoint schema table count {schemaCount} (remaining {r.Remaining}).");
                t.Schemas = new (uint, string[], byte[])[schemaCount + 1];
                t.Schemas[0] = (0, Array.Empty<string>(), Array.Empty<byte>());
                for (int i = 1; i <= schemaCount; i++)
                {
                    uint typeIdx = r.ReadVarU32();
                    int fieldCount = checked((int)r.ReadVarU32());
                    if (fieldCount < 0 || fieldCount > r.Remaining)
                        throw new InvalidDataException($"Invalid checkpoint schema field count {fieldCount} (remaining {r.Remaining}).");
                    var names = new string[fieldCount];
                    var kinds = new byte[fieldCount];
                    for (int f = 0; f < fieldCount; f++)
                    {
                        names[f] = t.GetString(r.ReadVarU32());
                        kinds[f] = r.ReadU8();
                    }
                    t.Schemas[i] = (typeIdx, names, kinds);
                }
                return t;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal string GetString(uint idx) => idx < (uint)Strings.Length ? Strings[idx] : "";

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal Type GetTypeByIndex(uint idx) => idx < (uint)Types.Length ? Types[idx] : null;

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal string GetTypeName(uint idx) => idx < (uint)TypeNames.Length ? TypeNames[idx] : "";

            internal Object ResolveAsset(uint idx)
            {
                if (idx == 0 || idx >= (uint)Assets.Length) return null;
                if (ResolvedAssetDone[idx]) return ResolvedAssets[idx];
                ResolvedAssetDone[idx] = true;
                var a = Assets[idx];
                Object loaded = null;
                try
                {
                    loaded = AssetDatabaseRuntime.Load(a.Guid, a.FileId, a.ExpectedType ?? typeof(Object));
                }
                catch (Exception) { }
                ResolvedAssets[idx] = loaded;
                return loaded;
            }

            internal static Type ResolveTypeFast(string asmName, string fullName, Dictionary<string, Assembly> asmMap)
            {
                if (string.IsNullOrEmpty(fullName)) return null;

                // Fast path for non-generic types: direct O(1) lookup in target assembly.
                if (fullName.IndexOf("[[", StringComparison.Ordinal) < 0)
                {
                    if (!string.IsNullOrEmpty(asmName) && asmMap.TryGetValue(asmName, out var asm))
                    {
                        var found = asm.GetType(fullName, throwOnError: false);
                        if (found != null) return found;
                    }
                }

                // Closed generic types (e.g. LinkedList<GameType>, Dictionary<int, List<GameType>>,
                // Outer<GameType>+Nested) often live in a default-ALC BCL assembly while referencing
                // type arguments loaded in GameDomain's custom AssemblyLoadContext. Supplying an
                // explicit assemblyResolver resolves every nested generic argument from asmMap!
                string qualified = !string.IsNullOrEmpty(asmName) ? $"{fullName}, {asmName}" : fullName;
                try
                {
                    var resolved = Type.GetType(
                        qualified,
                        assemblyResolver: an =>
                        {
                            if (an?.Name != null && asmMap.TryGetValue(an.Name, out var a)) return a;
                            try { return Assembly.Load(an); }
                            catch (Exception) { return null; }
                        },
                        typeResolver: (a, name, ignoreCase) =>
                        {
                            if (a != null)
                            {
                                var t = a.GetType(name, throwOnError: false, ignoreCase: ignoreCase);
                                if (t != null) return t;
                            }
                            if (!string.IsNullOrEmpty(asmName) && asmMap.TryGetValue(asmName, out var mainAsm))
                            {
                                var t = mainAsm.GetType(name, throwOnError: false, ignoreCase: ignoreCase);
                                if (t != null) return t;
                            }
                            foreach (var kv in asmMap)
                            {
                                var t = kv.Value.GetType(name, throwOnError: false, ignoreCase: ignoreCase);
                                if (t != null) return t;
                            }
                            return null;
                        },
                        throwOnError: false);
                    if (resolved != null) return resolved;
                }
                catch (Exception) { }

                var direct = Type.GetType(fullName, throwOnError: false);
                if (direct != null) return direct;
                foreach (var kv in asmMap)
                {
                    var found = kv.Value.GetType(fullName, throwOnError: false);
                    if (found != null) return found;
                }
                return null;
            }
        }

        // ------------------------------------------------------------------ Public Entry Points

        internal static byte[] Capture(uint flags, out CaptureMetrics metrics)
        {
            long totalStart = Stopwatch.GetTimestamp();
            metrics = default;
            var tables = new CaptureTables();
            var ctx = new CaptureContext(tables, flags);

            // 1. Collect all scenes + GameObjects + Components and assign compact CheckpointObjectIds.
            long tier1Start = Stopwatch.GetTimestamp();
            ctx.IndexLiveHierarchy();

            // 2. Serialize Globals (Time, Random, Physics, Physics2D, RenderSettings).
            var globalsWriter = new BinWriter(512);
            CaptureGlobals(ctx, globalsWriter);

            // 3. Serialize Tier 1 (Scenes, GameObjects, Transform/RectTransform, Engine Components).
            var tier1Writer = new BinWriter(Math.Max(4096, ctx.GameObjects.Count * 96));
            CaptureTier1(ctx, tier1Writer);
            double tier1Ms = ElapsedMs(tier1Start);

            // 4. Serialize Tier 2 (MonoBehaviours, Runtime/Game ScriptableObjects, Game/Package Statics).
            long tier2Start = Stopwatch.GetTimestamp();
            var tier2Writer = new BinWriter(Math.Max(4096, ctx.MonoBehaviours.Count * 64));
            CaptureTier2(ctx, tier2Writer);
            double tier2Ms = ElapsedMs(tier2Start);

            // 5. Serialize Interning Tables (populated during steps 2-4).
            var tablesWriter = new BinWriter(4096);
            tables.WriteTo(tablesWriter);

            // 6. Assemble single contiguous UBCK v2 buffer.
            const int HeaderSize = 64;
            uint tablesOffset = HeaderSize;
            uint tablesBytes = (uint)tablesWriter.Position;
            uint globalsOffset = tablesOffset + tablesBytes;
            uint globalsBytes = (uint)globalsWriter.Position;
            uint tier1Offset = globalsOffset + globalsBytes;
            uint tier1Bytes = (uint)tier1Writer.Position;
            uint tier2Offset = tier1Offset + tier1Bytes;
            uint tier2Bytes = (uint)tier2Writer.Position;
            uint totalBytes = tier2Offset + tier2Bytes;

            var finalWriter = new BinWriter((int)totalBytes);
            finalWriter.WriteU32(SnapshotMagic);
            finalWriter.WriteU16(SnapshotVersion);
            finalWriter.WriteU16((ushort)(flags & 0xFFFFu));
            finalWriter.WriteI32(Time.s_FrameCount);
            finalWriter.WriteF64(Time.s_Time);
            finalWriter.WriteU32((uint)ctx.Scenes.Count);
            finalWriter.WriteU32((uint)ctx.GameObjects.Count);
            finalWriter.WriteU32(ctx.TotalComponentCount);
            finalWriter.WriteU32(tablesOffset);
            finalWriter.WriteU32(tablesBytes);
            finalWriter.WriteU32(globalsOffset);
            finalWriter.WriteU32(globalsBytes);
            finalWriter.WriteU32(tier1Offset);
            finalWriter.WriteU32(tier1Bytes);
            finalWriter.WriteU32(tier2Offset);
            finalWriter.WriteU32(tier2Bytes);

            finalWriter.WriteBytes(tablesWriter.Buffer.AsSpan(0, tablesWriter.Position));
            finalWriter.WriteBytes(globalsWriter.Buffer.AsSpan(0, globalsWriter.Position));
            finalWriter.WriteBytes(tier1Writer.Buffer.AsSpan(0, tier1Writer.Position));
            finalWriter.WriteBytes(tier2Writer.Buffer.AsSpan(0, tier2Writer.Position));

            double totalMs = ElapsedMs(totalStart);
            metrics = new CaptureMetrics
            {
                RawBytes = totalBytes,
                TablesBytes = tablesBytes,
                GlobalsBytes = globalsBytes,
                Tier1Bytes = tier1Bytes,
                Tier2Bytes = tier2Bytes,
                FrameCount = Time.s_FrameCount,
                SimTime = Time.s_Time,
                SceneCount = (uint)ctx.Scenes.Count,
                GameObjectCount = (uint)ctx.GameObjects.Count,
                ComponentCount = ctx.TotalComponentCount,
                Tier2BehaviourCount = ctx.Tier2BehaviourCount,
                Tier2FieldCount = ctx.Tier2FieldCount,
                Tier2StaticFieldCount = ctx.Tier2StaticFieldCount,
                Tier2ScriptableObjectCount = ctx.Tier2ScriptableObjectCount,
                SkippedFieldCount = ctx.SkippedTotal,
                WarningCount = (uint)ctx.Warnings.Count,
                CaptureMs = totalMs,
                Tier1CaptureMs = tier1Ms,
                Tier2CaptureMs = tier2Ms,
            };
            return finalWriter.ToArray();
        }

        internal static RestoreReport Restore(byte[] data, uint flags = DefaultFlags)
        {
            long totalStart = Stopwatch.GetTimestamp();
            var report = new RestoreReport();
            if (data == null || data.Length < 64)
                throw new InvalidDataException("Checkpoint buffer is null or shorter than the 64-byte UBCK header.");

            long deserStart = Stopwatch.GetTimestamp();
            var hdr = new BinReader(data, 0, 64);
            uint magic = hdr.ReadU32();
            if (magic != SnapshotMagic)
                throw new InvalidDataException($"Invalid checkpoint magic 0x{magic:X8}; expected UBCK.");
            ushort version = hdr.ReadU16();
            if (version != SnapshotVersion)
                throw new InvalidDataException($"Unsupported checkpoint version {version}; expected {SnapshotVersion}.");
            ushort snapFlags = hdr.ReadU16();
            int frameCount = hdr.ReadI32();
            double simTime = hdr.ReadF64();
            uint sceneCount = hdr.ReadU32();
            uint goCount = hdr.ReadU32();
            uint compCount = hdr.ReadU32();
            uint tablesOffset = hdr.ReadU32();
            uint tablesBytes = hdr.ReadU32();
            uint globalsOffset = hdr.ReadU32();
            uint globalsBytes = hdr.ReadU32();
            uint tier1Offset = hdr.ReadU32();
            uint tier1Bytes = hdr.ReadU32();
            uint tier2Offset = hdr.ReadU32();
            uint tier2Bytes = hdr.ReadU32();

            ValidateSection(data.Length, tablesOffset, tablesBytes, "tables");
            ValidateSection(data.Length, globalsOffset, globalsBytes, "globals");
            ValidateSection(data.Length, tier1Offset, tier1Bytes, "tier1");
            ValidateSection(data.Length, tier2Offset, tier2Bytes, "tier2");

            var tablesReader = new BinReader(data, (int)tablesOffset, (int)tablesBytes);
            var tables = RestoreTables.ReadFrom(ref tablesReader);
            report.DeserializeMs = ElapsedMs(deserStart);

            var ctx = new RestoreContext(tables, report, flags & snapFlags);

            // 1. Restore Tier 1 (scene reconciliation, destroy post-T0 spawns, reuse/recreate T0 objects,
            //    hierarchy, Transform/RectTransform, built-in components, physics sync).
            long tier1Start = Stopwatch.GetTimestamp();
            var tier1Reader = new BinReader(data, (int)tier1Offset, (int)tier1Bytes);
            RestoreTier1(ctx, ref tier1Reader);

            // 2. Restore Globals (Time, Random, Physics, Physics2D, RenderSettings — needs sun Light resolved from Tier 1).
            var globalsReader = new BinReader(data, (int)globalsOffset, (int)globalsBytes);
            RestoreGlobals(ctx, ref globalsReader);
            report.Tier1RestoreMs = ElapsedMs(tier1Start);

            // 3. Restore Tier 2 (MonoBehaviour fields, ScriptableObjects, Static fields, UI dirty marks).
            long tier2Start = Stopwatch.GetTimestamp();
            var tier2Reader = new BinReader(data, (int)tier2Offset, (int)tier2Bytes);
            RestoreTier2(ctx, ref tier2Reader);
            report.Tier2RestoreMs = ElapsedMs(tier2Start);

            // 4. Rebuild Lifecycle update registrations & bump hierarchy revision without re-running Awake/Start.
            Lifecycle.RefreshRegistrations();
            SceneRegistry.BumpHierarchyRevision();

            report.RestoredFrameCount = frameCount;
            report.RestoredSimTime = simTime;
            report.TotalManagedRestoreMs = ElapsedMs(totalStart);
            return report;
        }

        static void ValidateSection(int totalLen, uint offset, uint len, string name)
        {
            if ((long)offset + len > totalLen)
                throw new InvalidDataException($"Checkpoint section '{name}' ({offset}..+{len}) exceeds buffer length {totalLen}.");
        }

        internal static void ClearDomainCaches()
        {
            ClearTier2Caches();
        }

        static double ElapsedMs(long startTicks) =>
            (Stopwatch.GetTimestamp() - startTicks) * (1000.0 / Stopwatch.Frequency);

        // ------------------------------------------------------------------ Globals Capture / Restore

        static void CaptureGlobals(CaptureContext ctx, BinWriter w)
        {
            // Time state
            w.WriteF64(Time.s_Time);
            w.WriteF64(Time.s_UnscaledTime);
            w.WriteF64(Time.s_FixedTime);
            w.WriteF64(Time.s_FixedUnscaledTime);
            w.WriteF32(Time.s_DeltaTime);
            w.WriteF64(Time.s_FrameDeltaTime);
            w.WriteF32(Time.s_UnscaledDeltaTime);
            w.WriteF32(Time.s_SmoothDeltaTime);
            w.WriteF32(Time.s_FixedDeltaTime);
            w.WriteF32(Time.s_MaximumDeltaTime);
            w.WriteF32(Time.s_MaximumParticleDeltaTime);
            w.WriteF32(Time.s_TimeScale);
            w.WriteI32(Time.s_FrameCount);
            w.WriteI32(Time.s_RenderedFrameCount);
            w.WriteF64(Time.s_TimeSinceLevelLoadStart);
            w.WriteI32(Time.s_CaptureFramerate);
            w.WriteF32(Time.s_CaptureDeltaTime);

            // Random state
            var rng = UnityEngine.Random.state;
            w.WriteU32(rng.S0);
            w.WriteU32(rng.S1);
            w.WriteU32(rng.S2);
            w.WriteU32(rng.S3);

            // Physics 3D settings
            w.WriteVector3(Physics.s_Gravity);
            w.WriteF32(Physics.s_BounceThreshold);
            w.WriteF32(Physics.s_SleepThreshold);
            w.WriteF32(Physics.s_DefaultContactOffset);
            w.WriteI32(Physics.s_DefaultSolverIterations);
            w.WriteI32(Physics.s_DefaultSolverVelocityIterations);
            byte p3Flags = 0;
            if (Physics.s_QueriesHitTriggers) p3Flags |= 1 << 0;
            if (Physics.s_QueriesHitBackfaces) p3Flags |= 1 << 1;
            if (Physics.s_AutoSyncTransforms) p3Flags |= 1 << 2;
            w.WriteU8(p3Flags);
            w.WriteI32((int)Physics.s_SimulationMode);

            // Physics 2D settings
            w.WriteVector2(Physics2D.s_Gravity);
            byte p2Flags = 0;
            if (Physics2D.s_AutoSyncTransforms) p2Flags |= 1 << 0;
            if (Physics2D.queriesHitTriggers) p2Flags |= 1 << 1;
            if (Physics2D.queriesStartInColliders) p2Flags |= 1 << 2;
            w.WriteU8(p2Flags);

            // RenderSettings
            w.WriteBool(RenderSettings.fog);
            w.WriteI32((int)RenderSettings.fogMode);
            w.WriteColor(RenderSettings.fogColor);
            w.WriteF32(RenderSettings.fogDensity);
            w.WriteF32(RenderSettings.fogStartDistance);
            w.WriteF32(RenderSettings.fogEndDistance);
            w.WriteI32((int)RenderSettings.ambientMode);
            w.WriteColor(RenderSettings.ambientSkyColor);
            w.WriteColor(RenderSettings.ambientEquatorColor);
            w.WriteColor(RenderSettings.ambientGroundColor);
            w.WriteF32(RenderSettings.ambientIntensity);
            w.WriteF32(RenderSettings.reflectionIntensity);
            ctx.WriteObjectRef(w, RenderSettings.skybox);
            ctx.WriteObjectRef(w, RenderSettings.sun);
        }

        static void RestoreGlobals(RestoreContext ctx, ref BinReader r)
        {
            // Time state
            Time.s_Time = r.ReadF64();
            Time.s_UnscaledTime = r.ReadF64();
            Time.s_FixedTime = r.ReadF64();
            Time.s_FixedUnscaledTime = r.ReadF64();
            Time.s_DeltaTime = r.ReadF32();
            Time.s_FrameDeltaTime = r.ReadF64();
            Time.s_UnscaledDeltaTime = r.ReadF32();
            Time.s_SmoothDeltaTime = r.ReadF32();
            float fixedDt = r.ReadF32();
            if (fixedDt != Time.s_FixedDeltaTime) Time.SetFixedDeltaTime(fixedDt);
            Time.s_MaximumDeltaTime = r.ReadF32();
            Time.s_MaximumParticleDeltaTime = r.ReadF32();
            Time.s_TimeScale = r.ReadF32();
            Time.s_FrameCount = r.ReadI32();
            Time.s_RenderedFrameCount = r.ReadI32();
            Time.s_TimeSinceLevelLoadStart = r.ReadF64();
            Time.s_CaptureFramerate = r.ReadI32();
            Time.s_CaptureDeltaTime = r.ReadF32();

            // Random state
            uint s0 = r.ReadU32();
            uint s1 = r.ReadU32();
            uint s2 = r.ReadU32();
            uint s3 = r.ReadU32();
            UnityEngine.Random.state = new UnityEngine.Random.State(s0, s1, s2, s3);

            // Physics 3D settings
            Vector3 g3 = r.ReadVector3();
            if (Physics.s_Gravity != g3) Physics.gravity = g3;
            Physics.s_BounceThreshold = r.ReadF32();
            Physics.s_SleepThreshold = r.ReadF32();
            Physics.s_DefaultContactOffset = r.ReadF32();
            Physics.s_DefaultSolverIterations = r.ReadI32();
            Physics.s_DefaultSolverVelocityIterations = r.ReadI32();
            byte p3Flags = r.ReadU8();
            Physics.s_QueriesHitTriggers = (p3Flags & (1 << 0)) != 0;
            Physics.s_QueriesHitBackfaces = (p3Flags & (1 << 1)) != 0;
            Physics.s_AutoSyncTransforms = (p3Flags & (1 << 2)) != 0;
            Physics.s_SimulationMode = (SimulationMode)r.ReadI32();

            // Physics 2D settings
            Vector2 g2 = r.ReadVector2();
            if (Physics2D.s_Gravity != g2) Physics2D.gravity = g2;
            byte p2Flags = r.ReadU8();
            Physics2D.s_AutoSyncTransforms = (p2Flags & (1 << 0)) != 0;
            Physics2D.queriesHitTriggers = (p2Flags & (1 << 1)) != 0;
            Physics2D.queriesStartInColliders = (p2Flags & (1 << 2)) != 0;

            // RenderSettings
            RenderSettings.fog = r.ReadBool();
            RenderSettings.fogMode = (FogMode)r.ReadI32();
            RenderSettings.fogColor = r.ReadColor();
            RenderSettings.fogDensity = r.ReadF32();
            RenderSettings.fogStartDistance = r.ReadF32();
            RenderSettings.fogEndDistance = r.ReadF32();
            RenderSettings.ambientMode = (AmbientMode)r.ReadI32();
            RenderSettings.ambientSkyColor = r.ReadColor();
            RenderSettings.ambientEquatorColor = r.ReadColor();
            RenderSettings.ambientGroundColor = r.ReadColor();
            RenderSettings.ambientIntensity = r.ReadF32();
            RenderSettings.reflectionIntensity = r.ReadF32();
            RenderSettings.skybox = ctx.ReadObjectRef(ref r) as Material;
            RenderSettings.sun = ctx.ReadObjectRef(ref r) as Light;

            // Stop all post-T0 active coroutines cleanly before Tier 2 restores T0's active coroutines.
            Coroutines.StopAllActive();
        }
    }
}
