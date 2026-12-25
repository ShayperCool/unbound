using System;
using System.Buffers;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Text;

namespace Unbound.Runtime
{
    /// <summary>
    /// Little-endian binary FFI codec for font open/metrics/kerning/OpenType feature queries
    /// (<c>font-*-bin</c> over <see cref="Native.TryCallBinaryRaw"/>), matching
    /// <c>crates/unbound-bundle/src/font_wire.rs</c> byte-for-byte with zero JSON serialization.
    /// </summary>
    internal static unsafe class FontBinaryFfi
    {
        internal const byte OpenKindGuid = 0;
        internal const byte OpenKindFile = 1;
        internal const byte OpenKindData = 2;
        internal const byte OpenKindBuiltin = 3;
        internal const byte OpenKindNames = 4;
        internal const byte OpenKindEditorResource = 5;

        internal const byte KerningFlagHasFirsts = 1 << 0;
        internal const byte KerningFlagHasSeconds = 1 << 1;

        internal const byte PairFlagHasGlyphs = 1 << 0;
        internal const byte PairFlagHasLookup = 1 << 1;
        internal const byte PairFlagHasSecond = 1 << 2;

        internal const byte LigatureFlagHasGlyphs = 1 << 0;
        internal const byte LigatureFlagHasLookup = 1 << 1;

        internal const byte MarkFlagHasGlyphs = 1 << 0;
        internal const byte MarkFlagHasLookup = 1 << 1;
        internal const byte MarkFlagMarkToMark = 1 << 2;
        internal const byte MarkFlagZeroTerminated = 1 << 3;
        internal const byte MarkFlagPreserveMissing = 1 << 4;

        internal static ReadOnlySpan<byte> MethodOpen => "font-open-bin"u8;
        internal static ReadOnlySpan<byte> MethodFace => "font-face-bin"u8;
        internal static ReadOnlySpan<byte> MethodStrike => "font-strike-bin"u8;
        internal static ReadOnlySpan<byte> MethodKerning => "font-kerning-bin"u8;
        internal static ReadOnlySpan<byte> MethodLegacyKerning => "font-legacy-kerning-bin"u8;
        internal static ReadOnlySpan<byte> MethodPairAdjustments => "font-pair-adjustments-bin"u8;
        internal static ReadOnlySpan<byte> MethodSingleAdjustments => "font-single-adjustments-bin"u8;
        internal static ReadOnlySpan<byte> MethodLigatures => "font-ligatures-bin"u8;
        internal static ReadOnlySpan<byte> MethodMarks => "font-marks-bin"u8;
        internal static ReadOnlySpan<byte> MethodOsFonts => "font-os-fonts-bin"u8;

        internal ref struct SpanReader
        {
            ReadOnlySpan<byte> m_Buf;
            int m_Pos;

            internal SpanReader(ReadOnlySpan<byte> buf)
            {
                m_Buf = buf;
                m_Pos = 0;
            }

            internal int Remaining => m_Buf.Length - m_Pos;

            internal ReadOnlySpan<byte> Slice(int len)
            {
                if (len < 0 || len > m_Buf.Length - m_Pos)
                    throw new InvalidOperationException($"truncated binary font reply (need {len} at {m_Pos}/{m_Buf.Length})");
                var slice = m_Buf.Slice(m_Pos, len);
                m_Pos += len;
                return slice;
            }

            internal byte ReadU8() => Slice(1)[0];
            internal ushort ReadU16() => BinaryPrimitives.ReadUInt16LittleEndian(Slice(2));
            internal short ReadI16() => BinaryPrimitives.ReadInt16LittleEndian(Slice(2));
            internal uint ReadU32() => BinaryPrimitives.ReadUInt32LittleEndian(Slice(4));
            internal int ReadI32() => BinaryPrimitives.ReadInt32LittleEndian(Slice(4));
            internal ulong ReadU64() => BinaryPrimitives.ReadUInt64LittleEndian(Slice(8));
            internal float ReadF32() => BinaryPrimitives.ReadSingleLittleEndian(Slice(4));

            internal string ReadString()
            {
                int len = checked((int)ReadU32());
                if (len == 0) return "";
                return Encoding.UTF8.GetString(Slice(len));
            }

            internal string[] ReadStringArray()
            {
                int count = checked((int)ReadU32());
                if (count == 0) return Array.Empty<string>();
                if (count > Remaining / 4)
                    throw new InvalidOperationException($"binary font string array count {count} exceeds remaining bytes");
                var arr = new string[count];
                for (int i = 0; i < count; i++) arr[i] = ReadString();
                return arr;
            }
        }

        internal static ReadOnlySpan<byte> AsSpan(in NativeBuffer buf) =>
            buf.Data != null && buf.Length > 0
                ? new ReadOnlySpan<byte>(buf.Data, checked((int)buf.Length))
                : ReadOnlySpan<byte>.Empty;

        internal static int MeasureStringBytes(string s) =>
            4 + (string.IsNullOrEmpty(s) ? 0 : Encoding.UTF8.GetByteCount(s));

        internal static void WriteString(Span<byte> dst, ref int pos, string s)
        {
            if (string.IsNullOrEmpty(s))
            {
                BinaryPrimitives.WriteUInt32LittleEndian(dst.Slice(pos, 4), 0u);
                pos += 4;
                return;
            }
            int len = Encoding.UTF8.GetBytes(s, dst.Slice(pos + 4));
            BinaryPrimitives.WriteUInt32LittleEndian(dst.Slice(pos, 4), (uint)len);
            pos += 4 + len;
        }

        internal static int CountItems(IEnumerable<uint> items)
        {
            if (items == null) return 0;
            if (items is ICollection<uint> col) return col.Count;
            if (items is IReadOnlyCollection<uint> rcol) return rcol.Count;
            int n = 0;
            foreach (var _ in items) n++;
            return n;
        }

        internal static int CountU16Items(IEnumerable<uint> items)
        {
            if (items == null) return 0;
            int n = 0;
            foreach (uint v in items)
                if (v <= ushort.MaxValue) n++;
            return n;
        }

        internal static void WriteU32List(Span<byte> dst, ref int pos, IEnumerable<uint> items)
        {
            if (items == null) return;
            if (items is uint[] arr)
            {
                for (int i = 0; i < arr.Length; i++)
                {
                    BinaryPrimitives.WriteUInt32LittleEndian(dst.Slice(pos, 4), arr[i]);
                    pos += 4;
                }
                return;
            }
            if (items is List<uint> list)
            {
                for (int i = 0; i < list.Count; i++)
                {
                    BinaryPrimitives.WriteUInt32LittleEndian(dst.Slice(pos, 4), list[i]);
                    pos += 4;
                }
                return;
            }
            foreach (uint v in items)
            {
                BinaryPrimitives.WriteUInt32LittleEndian(dst.Slice(pos, 4), v);
                pos += 4;
            }
        }

        internal static void WriteU16List(Span<byte> dst, ref int pos, IEnumerable<uint> items)
        {
            if (items == null) return;
            foreach (uint v in items)
            {
                if (v > ushort.MaxValue) continue;
                BinaryPrimitives.WriteUInt16LittleEndian(dst.Slice(pos, 2), (ushort)v);
                pos += 2;
            }
        }

        internal static byte[] RentIfNeeded(int required, Span<byte> stackBuf, out Span<byte> target)
        {
            if (required <= stackBuf.Length)
            {
                target = stackBuf.Slice(0, required);
                return null;
            }
            byte[] rented = ArrayPool<byte>.Shared.Rent(required);
            target = rented.AsSpan(0, required);
            return rented;
        }

        internal static void ReturnIfRented(byte[] rented)
        {
            if (rented != null) ArrayPool<byte>.Shared.Return(rented);
        }
    }
}
