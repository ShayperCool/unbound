using System;
using System.Buffers;
using System.Collections.Generic;
using System.Globalization;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;

namespace Unbound.Runtime
{
    internal enum YKind : byte
    {
        Null = 0,
        Scalar = 1,
        Seq = 2,
        Map = 3,
    }

    /// <summary>
    /// A node of Unity's YAML serialization, as the native side parsed it (and resolved prefabs in).
    /// Scalars are text; readers convert them by the type of the field they fill.
    /// Compact 40-byte representation (2 payload refs + Kind + flags) instead of 72 bytes.
    /// </summary>
    internal sealed class YNode
    {
        internal static readonly YNode Null = new YNode { Kind = YKind.Null };
        internal static readonly YNode EmptyScalar = new YNode { Kind = YKind.Scalar, m_Primary = "" };
        internal static readonly YNode ZeroGuidScalar = new YNode { Kind = YKind.Scalar, m_Primary = "00000000000000000000000000000000" };

        const byte FlagCoverageOn = 1;
        const byte FlagCoverageRead = 2;
        const byte FlagHasFloat = 4;
        const byte FlagHasInt32 = 8;

        static readonly YNode[] s_SmallIntNodes = BuildSmallIntNodes();
        internal static readonly YNode ScalarZero = s_SmallIntNodes[1];
        internal static readonly YNode ScalarOne = s_SmallIntNodes[2];

        static YNode[] BuildSmallIntNodes()
        {
            var nodes = new YNode[257]; // -1 ..= 255
            for (int i = 0; i < nodes.Length; i++)
            {
                int v = i - 1;
                nodes[i] = new YNode
                {
                    Kind = YKind.Scalar,
                    m_Flags = FlagHasInt32,
                    m_Num32 = v,
                    m_Primary = v.ToString(CultureInfo.InvariantCulture),
                };
            }
            return nodes;
        }

        static ConditionalWeakTable<YNode, StrongBox<ulong>> s_ReadKeys;

        internal YKind Kind;
        byte m_Flags;
        // Sits inside the existing 6-byte struct alignment padding before m_Primary (YNode stays 40 bytes).
        // When FlagHasInt32 is set: holds signed int32 scalar value.
        // When FlagHasFloat is set: holds BitConverter.SingleToInt32Bits(float) scalar value.
        int m_Num32;
        // Disjoint payload storage by Kind:
        // - Scalar: m_Primary = string (Scalar), m_Secondary = byte[] (RawBytes)
        // - Seq:    m_Primary = YNode[] (Items), m_Secondary = null
        // - Map:    m_Primary = string[] (Keys), m_Secondary = YNode[] (Values)
        object m_Primary;
        object m_Secondary;

        [MethodImpl(MethodImplOptions.NoInlining)]
        string MaterializeNumericScalar()
        {
            string s = (m_Flags & FlagHasInt32) != 0
                ? m_Num32.ToString(CultureInfo.InvariantCulture)
                : BitConverter.Int32BitsToSingle(m_Num32).ToString(CultureInfo.InvariantCulture);
            m_Primary = s;
            return s;
        }

        internal static YNode MakeInt64(long v)
        {
            if ((ulong)(v + 1L) <= 256UL)
                return s_SmallIntNodes[(int)v + 1];
            if (v >= int.MinValue && v <= int.MaxValue)
                return new YNode { Kind = YKind.Scalar, m_Flags = FlagHasInt32, m_Num32 = (int)v };
            return new YNode { Kind = YKind.Scalar, m_Primary = v.ToString(CultureInfo.InvariantCulture) };
        }

        internal static YNode MakeFloat(float v) =>
            new YNode { Kind = YKind.Scalar, m_Flags = FlagHasFloat, m_Num32 = BitConverter.SingleToInt32Bits(v) };

        internal string Scalar
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => m_Primary as string ?? ((m_Flags & (FlagHasFloat | FlagHasInt32)) != 0 ? MaterializeNumericScalar() : null);
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                m_Primary = value;
                m_Secondary = null;
                m_Flags &= unchecked((byte)~(FlagHasFloat | FlagHasInt32));
            }
        }

        /// <summary>Returns the already-materialized string scalar without allocating a string for
        /// inline UYB3 numeric (<c>int32</c>/<c>float</c>) scalars.</summary>
        internal string RawScalarString
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => m_Primary as string;
        }

        internal bool HasInlineNumeric
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => (m_Flags & (FlagHasFloat | FlagHasInt32)) != 0;
        }

        /// <summary>Optional pre-decoded bytes for large hex-encoded scalar blobs (such as
        /// <c>_typelessdata</c> / <c>image data</c>), avoiding multi-megabyte UTF-16 LOH strings
        /// during binary document decoding. <see cref="AsString"/> reconstructs lowercase hex lazily
        /// if a generic caller ever asks for the string form.</summary>
        internal byte[] RawBytes
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => m_Secondary as byte[];
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => m_Secondary = value;
        }

        internal YNode[] Items
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => m_Primary as YNode[];
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => m_Primary = value;
        }

        internal string[] Keys
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => m_Primary as string[];
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => m_Primary = value;
        }

        internal YNode[] Values
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => m_Secondary as YNode[];
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => m_Secondary = value;
        }

        // Enabled only on the doctor's private trees. Loading uses the same getters with no
        // tracking allocations, and the legacy trace keeps its existing representation.
        internal bool CoverageOn
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => (m_Flags & FlagCoverageOn) != 0;
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (value) m_Flags |= FlagCoverageOn;
                else m_Flags &= unchecked((byte)~FlagCoverageOn);
            }
        }

        internal bool CoverageRead
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => (m_Flags & FlagCoverageRead) != 0;
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (value) m_Flags |= FlagCoverageRead;
                else m_Flags &= unchecked((byte)~FlagCoverageRead);
            }
        }

        internal bool IsNull => Kind == YKind.Null;

        internal YNode this[string key] => Get(key);

        /// <summary>With the <c>unread</c> trace: which of the first 64 keys a reader asked for.
        /// Stored out-of-line so normal loading pays zero per-node memory overhead.</summary>
        internal ulong ReadKeys
        {
            get
            {
                var table = s_ReadKeys;
                return table != null && table.TryGetValue(this, out var box) ? box.Value : 0UL;
            }
            set
            {
                var table = System.Threading.Volatile.Read(ref s_ReadKeys);
                if (table == null)
                {
                    if (value == 0) return;
                    var created = new ConditionalWeakTable<YNode, StrongBox<ulong>>();
                    table = System.Threading.Interlocked.CompareExchange(ref s_ReadKeys, created, null) ?? created;
                }
                if (table.TryGetValue(this, out var box)) box.Value = value;
                else if (value != 0) table.AddOrUpdate(this, new StrongBox<ulong>(value));
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal YNode Get(string key)
        {
            if (Kind != YKind.Map) return null;
            var keys = (string[])m_Primary;
            var values = (YNode[])m_Secondary;
            if ((m_Flags & FlagCoverageOn) == 0 && !Trace.UnreadOn)
            {
                int keyLen = key.Length;
                for (int i = 0; i < keys.Length; i++)
                {
                    var k = keys[i];
                    if (ReferenceEquals(k, key) || (k.Length == keyLen && string.Equals(k, key, StringComparison.Ordinal)))
                        return values[i];
                }
                return null;
            }
            return GetTracked(keys, values, key);
        }

        YNode GetTracked(string[] keys, YNode[] values, string key)
        {
            for (int i = 0; i < keys.Length; i++)
            {
                if (keys[i] == key)
                {
                    if ((m_Flags & FlagCoverageOn) != 0) values[i].CoverageRead = true;
                    if (Trace.UnreadOn && i < 64) ReadKeys |= 1UL << i;
                    return values[i];
                }
            }
            return null;
        }

        internal bool TryGet(string key, out YNode value)
        {
            value = Get(key);
            return value != null;
        }

        internal int Count => Kind == YKind.Seq ? ((YNode[])m_Primary).Length : Kind == YKind.Map ? ((string[])m_Primary).Length : 0;

        internal string AsString()
        {
            if ((m_Flags & FlagCoverageOn) != 0) m_Flags |= FlagCoverageRead;
            if (Kind != YKind.Scalar) return "";
            if (m_Primary is string s) return s;
            if ((m_Flags & (FlagHasFloat | FlagHasInt32)) != 0) return MaterializeNumericScalar();
            if (m_Secondary is byte[] raw)
            {
                var hex = Convert.ToHexString(raw).ToLowerInvariant();
                m_Primary = hex;
                return hex;
            }
            return "";
        }

        internal long AsLong(long fallback = 0)
        {
            if ((m_Flags & FlagCoverageOn) != 0) m_Flags |= FlagCoverageRead;
            if (Kind != YKind.Scalar) return fallback;
            if ((m_Flags & FlagHasInt32) != 0) return m_Num32;
            if ((m_Flags & FlagHasFloat) != 0) return (long)BitConverter.Int32BitsToSingle(m_Num32);
            var s = m_Primary as string;
            if (s != null && s.Length > 0)
            {
                int len = s.Length;
                if (len == 1)
                {
                    int digit = s[0] - '0';
                    if ((uint)digit <= 9u) return digit;
                }
                else if (len <= 18)
                {
                    int i = 0;
                    bool neg = s[0] == '-';
                    if (neg) i = 1;
                    long acc = 0;
                    bool ok = true;
                    for (; i < len; i++)
                    {
                        uint digitVal = (uint)(s[i] - '0');
                        if (digitVal > 9u) { ok = false; break; }
                        acc = acc * 10 + digitVal;
                    }
                    if (ok) return neg ? -acc : acc;
                }
            }
            return long.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var v) ? v :
                ulong.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out var u) ? unchecked((long)u) :
                double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out var d) ? (long)d : fallback;
        }

        internal int AsInt(int fallback = 0) => unchecked((int)AsLong(fallback));

        internal ulong AsULong()
        {
            if ((m_Flags & FlagCoverageOn) != 0) m_Flags |= FlagCoverageRead;
            if (Kind != YKind.Scalar) return 0UL;
            if ((m_Flags & FlagHasInt32) != 0) return unchecked((ulong)(long)m_Num32);
            if ((m_Flags & FlagHasFloat) != 0) return unchecked((ulong)(long)BitConverter.Int32BitsToSingle(m_Num32));
            return ulong.TryParse(m_Primary as string, NumberStyles.Integer, CultureInfo.InvariantCulture, out var v) ? v : unchecked((ulong)AsLong());
        }

        internal double AsDouble(double fallback = 0)
        {
            if ((m_Flags & FlagCoverageOn) != 0) m_Flags |= FlagCoverageRead;
            if (Kind != YKind.Scalar) return fallback;
            if ((m_Flags & FlagHasInt32) != 0) return m_Num32;
            var s = m_Primary as string ?? ((m_Flags & FlagHasFloat) != 0 ? MaterializeNumericScalar() : null);
            if (s != null && s.Length == 1)
            {
                int digit = s[0] - '0';
                if ((uint)digit <= 9u) return digit;
            }
            switch (s)
            {
                case "-1": return -1.0;
                case "0.0": return 0.0;
                case "1.0": return 1.0;
                case "-0": case "-0.0": return -0.0;
                case "0.5": return 0.5;
                case "-0.5": return -0.5;
                case "Infinity": case "inf": return double.PositiveInfinity;
                case "-Infinity": case "-inf": return double.NegativeInfinity;
                case "NaN": case "nan": return double.NaN;
            }
            return double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out var v) ? v : fallback;
        }

        internal float AsFloat(float fallback = 0f)
        {
            if ((m_Flags & FlagCoverageOn) != 0) m_Flags |= FlagCoverageRead;
            if (Kind != YKind.Scalar) return fallback;
            if ((m_Flags & FlagHasFloat) != 0) return BitConverter.Int32BitsToSingle(m_Num32);
            if ((m_Flags & FlagHasInt32) != 0) return m_Num32;
            var s = m_Primary as string;
            if (s != null)
            {
                if (s.Length == 1)
                {
                    int digit = s[0] - '0';
                    if ((uint)digit <= 9u) return digit;
                }
                switch (s)
                {
                    case "-1": return -1f;
                    case "0.0": return 0f;
                    case "1.0": return 1f;
                    case "-0": case "-0.0": return -0f;
                    case "0.5": return 0.5f;
                    case "-0.5": return -0.5f;
                    case "Infinity": case "inf": return float.PositiveInfinity;
                    case "-Infinity": case "-inf": return float.NegativeInfinity;
                    case "NaN": case "nan": return float.NaN;
                }
            }
            return float.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out var v) ? v : fallback;
        }

        internal bool AsBool(bool fallback = false)
        {
            if (Kind != YKind.Scalar) return fallback;
            if ((m_Flags & FlagHasInt32) != 0)
            {
                if ((m_Flags & FlagCoverageOn) != 0) m_Flags |= FlagCoverageRead;
                return m_Num32 != 0;
            }
            if ((m_Flags & FlagHasFloat) != 0)
            {
                if ((m_Flags & FlagCoverageOn) != 0) m_Flags |= FlagCoverageRead;
                return (long)BitConverter.Int32BitsToSingle(m_Num32) != 0;
            }
            switch (m_Primary as string)
            {
                case "0": case "false": case "False": return false;
                case "1": case "true": case "True": return true;
            }
            return AsLong(fallback ? 1 : 0) != 0;
        }

        /// <summary>A child scalar's value, or a default when missing.</summary>
        internal float Float(string key, float fallback = 0f) => Get(key)?.AsFloat(fallback) ?? fallback;
        internal int Int(string key, int fallback = 0) => Get(key)?.AsInt(fallback) ?? fallback;
        internal long Long(string key, long fallback = 0) => Get(key)?.AsLong(fallback) ?? fallback;
        internal bool Bool(string key, bool fallback = false) => Get(key)?.AsBool(fallback) ?? fallback;
        internal string Str(string key, string fallback = "") => Get(key) is YNode n && n.Kind == YKind.Scalar ? n.AsString() : fallback;

        /// <summary>Returns decoded bytes for a hex-encoded scalar child (or empty array when
        /// missing/empty). Uses <see cref="RawBytes"/> directly when <see cref="YBinary"/> decoded
        /// the UTF-8 hex bytes without allocating an intermediate UTF-16 string.</summary>
        internal byte[] HexBytes(string key)
        {
            var n = Get(key);
            if (n == null || n.Kind != YKind.Scalar) return Array.Empty<byte>();
            return n.AsHexBytes();
        }

        internal byte[] AsHexBytes()
        {
            if ((m_Flags & FlagCoverageOn) != 0) m_Flags |= FlagCoverageRead;
            if (Kind != YKind.Scalar) return Array.Empty<byte>();
            if (m_Secondary is byte[] raw) return raw;
            var s = Scalar;
            if (string.IsNullOrEmpty(s) || s.Length < 2) return Array.Empty<byte>();
            return Convert.FromHexString(s.Length % 2 == 0 ? s : s.Substring(0, s.Length - 1));
        }

        internal UnityEngine.Vector2 AsVector2() =>
            Kind == YKind.Map ? new UnityEngine.Vector2(Float("x"), Float("y")) : default;

        internal UnityEngine.Vector3 AsVector3(UnityEngine.Vector3 fallback = default) =>
            Kind == YKind.Map ? new UnityEngine.Vector3(Float("x"), Float("y"), Float("z")) : fallback;

        internal UnityEngine.Vector4 AsVector4() =>
            Kind == YKind.Map ? new UnityEngine.Vector4(Float("x"), Float("y"), Float("z"), Float("w")) : default;

        internal UnityEngine.Quaternion AsQuaternion() =>
            Kind == YKind.Map ? new UnityEngine.Quaternion(Float("x"), Float("y"), Float("z"), Float("w", 1f)) : UnityEngine.Quaternion.identity;

        internal UnityEngine.Color AsColor(UnityEngine.Color fallback, float defaultAlpha = 1f) =>
            Kind == YKind.Map ? new UnityEngine.Color(Float("r"), Float("g"), Float("b"), Float("a", defaultAlpha)) : fallback;

        internal UnityEngine.Vector2 Vector2(string key) =>
            Get(key) is YNode n ? n.AsVector2() : default;

        internal UnityEngine.Vector3 Vector3(string key, UnityEngine.Vector3 fallback = default) =>
            Get(key) is YNode n ? n.AsVector3(fallback) : fallback;

        internal UnityEngine.Vector4 Vector4(string key) =>
            Get(key) is YNode n ? n.AsVector4() : default;

        internal UnityEngine.Quaternion Quaternion(string key) =>
            Get(key) is YNode n ? n.AsQuaternion() : UnityEngine.Quaternion.identity;

        internal UnityEngine.Color Color(string key, UnityEngine.Color fallback) =>
            Get(key) is YNode n ? n.AsColor(fallback) : fallback;

        internal UnityEngine.Rect Rect(string key) =>
            Get(key) is YNode n ? new UnityEngine.Rect(n.Float("x"), n.Float("y"), n.Float("width"), n.Float("height")) : default;

        /// <summary>`{fileID, guid, type}`.</summary>
        internal ObjectRef Ref(string key) => Get(key) is YNode n ? n.AsRef() : default;

        internal ObjectRef AsRef() =>
            Kind == YKind.Map ? new ObjectRef(Long("fileID"), Str("guid"), Int("type")) : default;

        internal IEnumerable<YNode> Seq() => Kind == YKind.Seq ? (YNode[])m_Primary : Array.Empty<YNode>();

        public override string ToString()
        {
            var sb = new StringBuilder();
            Write(sb, 0);
            return sb.ToString();
        }

        void Write(StringBuilder sb, int depth)
        {
            switch (Kind)
            {
                case YKind.Null: sb.Append("~"); break;
                case YKind.Scalar: sb.Append(AsString()); break;
                case YKind.Seq:
                {
                    var items = (YNode[])m_Primary;
                    sb.Append('[');
                    for (int i = 0; i < items.Length; i++) { if (i > 0) sb.Append(", "); items[i].Write(sb, depth + 1); }
                    sb.Append(']');
                    break;
                }
                case YKind.Map:
                {
                    var keys = (string[])m_Primary;
                    var values = (YNode[])m_Secondary;
                    sb.Append('{');
                    for (int i = 0; i < keys.Length; i++) { if (i > 0) sb.Append(", "); sb.Append(keys[i]).Append(": "); values[i].Write(sb, depth + 1); }
                    sb.Append('}');
                    break;
                }
            }
        }

        // ------------------------------------------------------------------ construction

        internal static YNode MakeScalar(string s) => new YNode { Kind = YKind.Scalar, m_Primary = s };

        /// <summary>A JSON tree as the native side writes serialized objects (scalars as text,
        /// references as {fileID, guid}) as a node of the same shape.</summary>
        internal static YNode FromJson(System.Text.Json.JsonElement value, bool track = false)
        {
            switch (value.ValueKind)
            {
                case JsonValueKind.Object:
                {
                    List<string> keys = null;
                    List<YNode> values = null;
                    foreach (var p in value.EnumerateObject())
                    {
                        keys ??= new List<string>(4);
                        values ??= new List<YNode>(4);
                        keys.Add(p.Name);
                        values.Add(FromJson(p.Value, track));
                    }
                    return new YNode
                    {
                        Kind = YKind.Map,
                        m_Primary = keys != null ? keys.ToArray() : Array.Empty<string>(),
                        m_Secondary = values != null ? values.ToArray() : Array.Empty<YNode>(),
                        CoverageOn = track,
                    };
                }
                case JsonValueKind.Array:
                {
                    int length = value.GetArrayLength();
                    var items = length == 0 ? Array.Empty<YNode>() : new YNode[length];
                    int i = 0;
                    foreach (var item in value.EnumerateArray()) items[i++] = FromJson(item, track);
                    return new YNode { Kind = YKind.Seq, m_Primary = items, CoverageOn = track };
                }
                case JsonValueKind.Null:
                    return track ? new YNode { Kind = YKind.Null, CoverageOn = true } : Null;
                default:
                {
                    var s = value.ValueKind == JsonValueKind.String ? value.GetString() : value.ToString();
                    if (!track && s != null && s.Length == 0) return EmptyScalar;
                    return new YNode { Kind = YKind.Scalar, m_Primary = s, CoverageOn = track };
                }
            }
        }

        internal static YNode MakeMap(params (string, YNode)[] entries)
        {
            if (entries.Length == 0)
                return new YNode { Kind = YKind.Map, m_Primary = Array.Empty<string>(), m_Secondary = Array.Empty<YNode>() };
            var keys = new string[entries.Length];
            var vals = new YNode[entries.Length];
            for (int i = 0; i < entries.Length; i++)
            {
                keys[i] = entries[i].Item1;
                vals[i] = entries[i].Item2;
            }
            return new YNode { Kind = YKind.Map, m_Primary = keys, m_Secondary = vals };
        }
    }

    /// <summary>A reference as the serialized data writes it.</summary>
    internal readonly struct ObjectRef
    {
        internal readonly long FileId;
        internal readonly string Guid;
        internal readonly int Type;

        internal ObjectRef(long fileId, string guid, int type)
        {
            FileId = fileId;
            Guid = string.IsNullOrEmpty(guid) || guid == "00000000000000000000000000000000" ? null : guid;
            Type = type;
        }

        internal bool IsNull => FileId == 0;
        internal bool IsLocal => Guid == null;

        public override string ToString() => $"{{fileID: {FileId}, guid: {Guid}, type: {Type}}}";
    }

    /// <summary>One object document of a resolved file (prefab instances already expanded).</summary>
    internal sealed class YDocument
    {
        internal int ClassId;
        internal long FileId;
        internal bool Stripped;
        internal string TypeName;
        internal YNode Body;
    }

    /// <summary>Decodes the native side's binary encoding of parsed Unity YAML files.</summary>
    internal static unsafe class YBinary
    {
        struct InternSlot
        {
            internal uint Hash;
            internal byte[] Utf8;
            internal string Value;
            internal YNode ScalarNode;
            internal string[] SingleKey;
            internal bool IsHexBlob;
        }

        const int InternMask = 1023;
        const int MaxInternBytes = 40;
        static readonly InternSlot[] s_CommonStrings = BuildCommonStringTable();

        // Immutable shared key arrays for ultra-common Unity struct/reference maps (never mutated).
        static readonly string[] s_KeysFileId = { "fileID" };
        static readonly string[] s_KeysXY = { "x", "y" };
        static readonly string[] s_KeysXYZ = { "x", "y", "z" };
        static readonly string[] s_KeysXYZW = { "x", "y", "z", "w" };
        static readonly string[] s_KeysRGBA = { "r", "g", "b", "a" };
        static readonly string[] s_KeysRef = { "fileID", "guid", "type" };
        static readonly string[] s_KeysRect = { "x", "y", "width", "height" };

        static InternSlot[] BuildCommonStringTable()
        {
            string[] common =
            {
                "0", "1", "-1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "100", "255", "65535",
                "0.0", "1.0", "0.5", "-0.5", "false", "true", "False", "True", "Infinity", "-Infinity", "NaN",
                "fileID", "guid", "type", "rid", "references", "data", "first", "second",
                "x", "y", "z", "w", "r", "g", "b", "a", "rgba", "width", "height",
                "serializedVersion", "Untagged",
                "m_ObjectHideFlags", "m_CorrespondingSourceObject", "m_PrefabInstance", "m_PrefabAsset",
                "m_GameObject", "m_Name", "m_Enabled", "m_IsActive", "m_Layer", "m_TagString",
                "m_StaticEditorFlags", "m_NavMeshLayer", "m_Icon", "m_HideFlags", "m_Component", "component",
                "m_Father", "m_Children", "m_LocalPosition", "m_LocalRotation", "m_LocalScale",
                "m_ConstrainProportionsScale", "m_LocalEulerAnglesHint", "m_RootOrder",
                "m_AnchorMin", "m_AnchorMax", "m_AnchoredPosition", "m_SizeDelta", "m_Pivot",
                "m_Script", "m_EditorClassIdentifier", "m_EditorHideFlags",
                "m_Mesh", "m_Materials", "m_CastShadows", "m_ReceiveShadows", "m_DynamicOccludee",
                "m_StaticShadowCaster", "m_MotionVectors", "m_LightProbeUsage", "m_ReflectionProbeUsage",
                "m_RayTracingMode", "m_RayTraceProcedural", "m_RenderingLayerMask", "m_RendererPriority",
                "m_LightmapIndex", "m_LightmapIndexDynamic", "m_LightmapTilingOffset", "m_LightmapTilingOffsetDynamic",
                "m_ScaleInLightmap", "m_ReceiveGI", "m_PreserveUVs", "m_IgnoreNormalsForChartDetection",
                "m_ImportantGI", "m_StitchLightmapSeams", "m_SelectedEditorRenderState", "m_MinimumChartSize",
                "m_AutoUVMaxDistance", "m_AutoUVMaxAngle", "m_LightmapParameters",
                "m_SortingLayerID", "m_SortingLayer", "m_SortingOrder", "m_AdditionalVertexStreams",
                "m_ProbeAnchor", "m_LightProbeVolumeOverride",
                "m_Bones", "m_RootBone", "m_AABB", "m_Center", "m_Extent", "m_Quality",
                "m_UpdateWhenOffscreen", "m_SkinnedMotionVectors", "m_BlendShapeWeights",
                "m_Controller", "m_Avatar", "m_ApplyRootMotion", "m_LinearVelocityBlending",
                "m_AnimatePhysics", "m_UpdateMode", "m_CullingMode", "m_HasTransformHierarchy",
                "m_AllowConstantClipSamplingOptimization", "m_KeepAnimatorStateOnDisable",
                "m_Color", "m_Sprite", "m_Material", "m_RaycastTarget", "m_RaycastPadding", "m_Maskable",
                "m_OnCullStateChanged", "m_Type", "m_PreserveAspect", "m_FillCenter", "m_FillMethod",
                "m_FillAmount", "m_FillClockwise", "m_FillOrigin", "m_UseSpriteMesh", "m_PixelsPerUnitMultiplier",
                "m_Size", "m_IsTrigger", "m_ProvidesContacts", "m_IncludeLayers", "m_ExcludeLayers",
                "m_LayerOverridePriority", "m_Convex", "m_CookingOptions", "m_SkinWidth",
                "m_Mass", "m_Drag", "m_AngularDrag", "m_UseGravity", "m_IsKinematic", "m_Interpolate",
                "m_Constraints", "m_CollisionDetection", "m_Radius", "m_Height", "m_Direction",
                "GameObject", "Transform", "RectTransform", "MeshFilter", "MeshRenderer",
                "SkinnedMeshRenderer", "MonoBehaviour", "Material", "Mesh", "AnimationClip", "Animator",
                "BoxCollider", "SphereCollider", "CapsuleCollider", "MeshCollider", "Rigidbody",
                "ParticleSystem", "ParticleSystemRenderer", "CanvasRenderer", "Canvas", "Light", "Camera",
                "_typelessdata", "image data", "m_SourceTextureData", "m_IndexBuffer", "m_FontData",
                "inSlope", "outSlope", "tangentMode", "weightedMode", "inWeight", "outWeight", "time", "value",
                "m_Curve", "m_PreInfinity", "m_PostInfinity", "m_RotationOrder", "m_SerializedVersion",
            };
            var slots = new InternSlot[InternMask + 1];
            foreach (var s in common)
            {
                var bytes = Encoding.UTF8.GetBytes(s);
                if (bytes.Length == 0 || bytes.Length > MaxInternBytes) continue;
                uint h = HashBytes(bytes);
                int idx = (int)(h & InternMask);
                while (slots[idx].Value != null)
                {
                    if (slots[idx].Value == s) goto next;
                    idx = (idx + 1) & InternMask;
                }
                slots[idx] = new InternSlot
                {
                    Hash = h,
                    Utf8 = bytes,
                    Value = s,
                    ScalarNode = YNode.MakeScalar(s),
                    SingleKey = new[] { s },
                    IsHexBlob = Reader.IsHexBlobKey(s),
                };
            next:;
            }
            return slots;
        }

        static uint HashBytes(byte[] bytes)
        {
            uint h = 2166136261u;
            for (int i = 0; i < bytes.Length; i++)
                h = (h ^ bytes[i]) * 16777619u;
            return h;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static int TryInternSlotIndexUtf8(byte* src, int length)
        {
            if ((uint)(length - 1) >= MaxInternBytes) return -1;
            uint h = 2166136261u;
            for (int i = 0; i < length; i++)
                h = (h ^ src[i]) * 16777619u;
            var slots = s_CommonStrings;
            int idx = (int)(h & InternMask);
            while (true)
            {
                ref var slot = ref slots[idx];
                if (slot.Value == null) return -1;
                if (slot.Hash == h && slot.Utf8.Length == length
                    && new ReadOnlySpan<byte>(src, length).SequenceEqual(slot.Utf8))
                    return idx;
                idx = (idx + 1) & InternMask;
            }
        }

        static string TryInternUtf8(byte* src, int length)
        {
            int idx = TryInternSlotIndexUtf8(src, length);
            return idx >= 0 ? s_CommonStrings[idx].Value : null;
        }

        struct KeyCacheSlot
        {
            internal uint Hash;
            internal string[] Keys;
        }

        const int KeyCacheMask = 255;
        const int MaxUyb3Depth = 128;

        internal static List<YDocument> DecodeDocuments(byte* data, long length)
        {
            var reader = new Reader(data, length);
            uint magic = reader.ReadU32();
            if (magic == 0x33425955) // "UYB3"
                return DecodeUyb3Documents(ref reader, length);
            if (magic == 0x32425955) // "UYB2"
            {
                uint stringCount = reader.ReadU32();
                if (stringCount > (ulong)(length / 4))
                    throw new FormatException("bad string table size");
                int sc = (int)stringCount;
                string[] strings = null;
                YNode[] scalarNodes = null;
                string[][] singleKeyArrays = null;
                bool[] hexBlobKeys = null;
                KeyCacheSlot[] keyCache = null;
                try
                {
                    strings = sc == 0 ? Array.Empty<string>() : ArrayPool<string>.Shared.Rent(sc);
                    scalarNodes = sc == 0 ? Array.Empty<YNode>() : ArrayPool<YNode>.Shared.Rent(sc);
                    singleKeyArrays = sc == 0 ? Array.Empty<string[]>() : ArrayPool<string[]>.Shared.Rent(sc);
                    keyCache = ArrayPool<KeyCacheSlot>.Shared.Rent(KeyCacheMask + 1);
                    var internSlots = s_CommonStrings;
                    for (int i = 0; i < sc; i++)
                    {
                        var s = reader.ReadStringWithIntern(out int internIdx);
                        strings[i] = s;
                        if (internIdx >= 0)
                        {
                            ref var slot = ref internSlots[internIdx];
                            scalarNodes[i] = slot.ScalarNode;
                            singleKeyArrays[i] = slot.SingleKey;
                            if (slot.IsHexBlob)
                            {
                                if (hexBlobKeys == null)
                                {
                                    hexBlobKeys = ArrayPool<bool>.Shared.Rent(sc);
                                    Array.Clear(hexBlobKeys, 0, sc);
                                }
                                hexBlobKeys[i] = true;
                            }
                        }
                        else
                        {
                            scalarNodes[i] = s.Length == 0 ? YNode.EmptyScalar : null;
                            singleKeyArrays[i] = null;
                            if (s.Length > 0 && Reader.IsHexBlobKey(s))
                            {
                                if (hexBlobKeys == null)
                                {
                                    hexBlobKeys = ArrayPool<bool>.Shared.Rent(sc);
                                    Array.Clear(hexBlobKeys, 0, sc);
                                }
                                hexBlobKeys[i] = true;
                            }
                        }
                    }
                    uint count = reader.ReadU32();
                    var docs = new List<YDocument>((int)count);
                    for (uint i = 0; i < count; i++)
                    {
                        var doc = new YDocument
                        {
                            ClassId = reader.ReadI32(),
                            FileId = reader.ReadI64(),
                            Stripped = reader.ReadU8() != 0,
                            TypeName = reader.ReadTableString(strings, sc),
                        };
                        doc.Body = reader.ReadIndexedNode(strings, sc, scalarNodes, hexBlobKeys, singleKeyArrays, keyCache);
                        docs.Add(doc);
                    }
                    return docs;
                }
                finally
                {
                    // Clear only the exact prefix we populated so no references are retained in the pool
                    // without paying to zero oversized power-of-2 ArrayPool buckets twice.
                    if (keyCache != null)
                    {
                        Array.Clear(keyCache, 0, KeyCacheMask + 1);
                        ArrayPool<KeyCacheSlot>.Shared.Return(keyCache, clearArray: false);
                    }
                    if (hexBlobKeys != null) ArrayPool<bool>.Shared.Return(hexBlobKeys, clearArray: false);
                    if (sc > 0)
                    {
                        if (singleKeyArrays != null)
                        {
                            Array.Clear(singleKeyArrays, 0, sc);
                            ArrayPool<string[]>.Shared.Return(singleKeyArrays, clearArray: false);
                        }
                        if (scalarNodes != null)
                        {
                            Array.Clear(scalarNodes, 0, sc);
                            ArrayPool<YNode>.Shared.Return(scalarNodes, clearArray: false);
                        }
                        if (strings != null)
                        {
                            Array.Clear(strings, 0, sc);
                            ArrayPool<string>.Shared.Return(strings, clearArray: false);
                        }
                    }
                }
            }
            if (magic != 0x31425955) // "UYB1"
                throw new FormatException("not a Unbound YAML buffer");
            uint legacyCount = reader.ReadU32();
            var legacyDocs = new List<YDocument>((int)legacyCount);
            for (uint i = 0; i < legacyCount; i++)
            {
                var doc = new YDocument
                {
                    ClassId = reader.ReadI32(),
                    FileId = reader.ReadI64(),
                    Stripped = reader.ReadU8() != 0,
                    TypeName = reader.ReadString(),
                };
                doc.Body = reader.ReadNode();
                legacyDocs.Add(doc);
            }
            return legacyDocs;
        }

        static List<YDocument> DecodeUyb3Documents(ref Reader reader, long length)
        {
            uint stringCount = reader.ReadUVarintU32();
            if (stringCount > (ulong)length)
                throw new FormatException("bad UYB3 string table size");
            int sc = (int)stringCount;
            string[] strings = null;
            YNode[] scalarNodes = null;
            string[][] singleKeyArrays = null;
            bool[] hexBlobKeys = null;
            string[][] shapes = null;
            bool[][] shapeHexFlags = null;
            int shc = 0;
            try
            {
                strings = sc == 0 ? Array.Empty<string>() : ArrayPool<string>.Shared.Rent(sc);
                scalarNodes = sc == 0 ? Array.Empty<YNode>() : ArrayPool<YNode>.Shared.Rent(sc);
                singleKeyArrays = sc == 0 ? Array.Empty<string[]>() : ArrayPool<string[]>.Shared.Rent(sc);
                var internSlots = s_CommonStrings;
                for (int i = 0; i < sc; i++)
                {
                    var s = reader.ReadVarintStringWithIntern(out int internIdx);
                    strings[i] = s;
                    if (internIdx >= 0)
                    {
                        ref var slot = ref internSlots[internIdx];
                        scalarNodes[i] = slot.ScalarNode;
                        singleKeyArrays[i] = slot.SingleKey;
                        if (slot.IsHexBlob)
                        {
                            if (hexBlobKeys == null)
                            {
                                hexBlobKeys = ArrayPool<bool>.Shared.Rent(sc);
                                Array.Clear(hexBlobKeys, 0, sc);
                            }
                            hexBlobKeys[i] = true;
                        }
                    }
                    else
                    {
                        scalarNodes[i] = s.Length == 0 ? YNode.EmptyScalar : null;
                        singleKeyArrays[i] = null;
                        if (s.Length > 0 && Reader.IsHexBlobKey(s))
                        {
                            if (hexBlobKeys == null)
                            {
                                hexBlobKeys = ArrayPool<bool>.Shared.Rent(sc);
                                Array.Clear(hexBlobKeys, 0, sc);
                            }
                            hexBlobKeys[i] = true;
                        }
                    }
                }

                uint shapeCount = reader.ReadUVarintU32();
                if (shapeCount > (ulong)length)
                    throw new FormatException("bad UYB3 shape table size");
                shc = (int)shapeCount;
                shapes = shc == 0 ? Array.Empty<string[]>() : ArrayPool<string[]>.Shared.Rent(shc);
                for (int i = 0; i < shc; i++)
                {
                    uint keyCount = reader.ReadUVarintU32();
                    if (keyCount > (ulong)length)
                        throw new FormatException("bad UYB3 shape key count");
                    int kc = (int)keyCount;
                    if (kc == 0)
                    {
                        shapes[i] = Array.Empty<string>();
                        continue;
                    }
                    if (kc == 1)
                    {
                        uint k0 = reader.ReadUVarintU32();
                        if (k0 >= (uint)sc) throw new FormatException("bad UYB3 shape key index");
                        shapes[i] = singleKeyArrays[k0] ??= new[] { strings[k0] };
                        if (hexBlobKeys != null && hexBlobKeys[k0])
                        {
                            if (shapeHexFlags == null)
                            {
                                shapeHexFlags = ArrayPool<bool[]>.Shared.Rent(shc);
                                Array.Clear(shapeHexFlags, 0, shc);
                            }
                            shapeHexFlags[i] = new[] { true };
                        }
                        continue;
                    }
                    uint* smallKeys = stackalloc uint[4];
                    string[] keyArr = null;
                    bool anyHex = false;
                    bool[] hexRow = null;
                    if (kc <= 4)
                    {
                        for (int k = 0; k < kc; k++)
                        {
                            uint idx = reader.ReadUVarintU32();
                            if (idx >= (uint)sc) throw new FormatException("bad UYB3 shape key index");
                            smallKeys[k] = idx;
                            if (hexBlobKeys != null && hexBlobKeys[idx]) anyHex = true;
                        }
                        keyArr = Reader.TrySharedCommonKeyArray(strings, smallKeys, kc);
                        if (keyArr == null)
                        {
                            keyArr = new string[kc];
                            for (int k = 0; k < kc; k++) keyArr[k] = strings[smallKeys[k]];
                        }
                        if (anyHex)
                        {
                            hexRow = new bool[kc];
                            for (int k = 0; k < kc; k++) hexRow[k] = hexBlobKeys[smallKeys[k]];
                        }
                    }
                    else
                    {
                        keyArr = new string[kc];
                        for (int k = 0; k < kc; k++)
                        {
                            uint idx = reader.ReadUVarintU32();
                            if (idx >= (uint)sc) throw new FormatException("bad UYB3 shape key index");
                            keyArr[k] = strings[idx];
                            if (hexBlobKeys != null && hexBlobKeys[idx])
                            {
                                hexRow ??= new bool[kc];
                                hexRow[k] = true;
                            }
                        }
                    }
                    shapes[i] = keyArr;
                    if (hexRow != null)
                    {
                        if (shapeHexFlags == null)
                        {
                            shapeHexFlags = ArrayPool<bool[]>.Shared.Rent(shc);
                            Array.Clear(shapeHexFlags, 0, shc);
                        }
                        shapeHexFlags[i] = hexRow;
                    }
                }

                uint docCount = reader.ReadUVarintU32();
                if (docCount > (ulong)length)
                    throw new FormatException("bad UYB3 document count");
                var docs = new List<YDocument>((int)docCount);
                long prevFileId = 0;
                for (uint i = 0; i < docCount; i++)
                {
                    ulong header = reader.ReadUVarint();
                    bool stripped = (header & 1UL) != 0;
                    ulong rawClassId = header >> 1;
                    if (rawClassId > uint.MaxValue)
                        throw new FormatException("bad UYB3 class_id");
                    int classId = Reader.UnzigzagI32((uint)rawClassId);
                    long fileId = unchecked(prevFileId + reader.ReadSVarintI64());
                    prevFileId = fileId;
                    string typeName = reader.ReadVarintTableString(strings, sc);
                    var doc = new YDocument
                    {
                        ClassId = classId,
                        FileId = fileId,
                        Stripped = stripped,
                        TypeName = typeName,
                        Body = reader.ReadUyb3Node(
                            strings,
                            sc,
                            scalarNodes,
                            hexBlobKeys,
                            singleKeyArrays,
                            shapes,
                            shc,
                            shapeHexFlags,
                            preferHexBytes: false,
                            depth: 0),
                    };
                    docs.Add(doc);
                }
                return docs;
            }
            finally
            {
                if (shapeHexFlags != null)
                {
                    Array.Clear(shapeHexFlags, 0, shc);
                    ArrayPool<bool[]>.Shared.Return(shapeHexFlags, clearArray: false);
                }
                if (shc > 0 && shapes != null)
                {
                    Array.Clear(shapes, 0, shc);
                    ArrayPool<string[]>.Shared.Return(shapes, clearArray: false);
                }
                if (hexBlobKeys != null) ArrayPool<bool>.Shared.Return(hexBlobKeys, clearArray: false);
                if (sc > 0)
                {
                    if (singleKeyArrays != null)
                    {
                        Array.Clear(singleKeyArrays, 0, sc);
                        ArrayPool<string[]>.Shared.Return(singleKeyArrays, clearArray: false);
                    }
                    if (scalarNodes != null)
                    {
                        Array.Clear(scalarNodes, 0, sc);
                        ArrayPool<YNode>.Shared.Return(scalarNodes, clearArray: false);
                    }
                    if (strings != null)
                    {
                        Array.Clear(strings, 0, sc);
                        ArrayPool<string>.Shared.Return(strings, clearArray: false);
                    }
                }
            }
        }

        internal static YNode DecodeValue(byte* data, long length)
        {
            var reader = new Reader(data, length);
            return reader.ReadNode();
        }

        ref struct Reader
        {
            readonly byte* m_Data;
            readonly long m_Length;
            long m_Position;

            internal Reader(byte* data, long length)
            {
                m_Data = data;
                m_Length = length;
                m_Position = 0;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            void Need(long n)
            {
                if (m_Position + n > m_Length) throw new FormatException("truncated YAML buffer");
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal byte ReadU8()
            {
                Need(1);
                return m_Data[m_Position++];
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal uint ReadU32()
            {
                Need(4);
                uint v = *(uint*)(m_Data + m_Position);
                m_Position += 4;
                return v;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal int ReadI32() => unchecked((int)ReadU32());

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal long ReadI64()
            {
                Need(8);
                long v = *(long*)(m_Data + m_Position);
                m_Position += 8;
                return v;
            }

            internal string ReadString()
            {
                uint length = ReadU32();
                Need(length);
                if (length == 0) return "";
                byte* src = m_Data + m_Position;
                m_Position += length;
                return TryInternUtf8(src, (int)length) ?? Encoding.UTF8.GetString(src, (int)length);
            }

            internal string ReadStringWithIntern(out int internIdx)
            {
                uint length = ReadU32();
                Need(length);
                if (length == 0)
                {
                    internIdx = -1;
                    return "";
                }
                byte* src = m_Data + m_Position;
                m_Position += length;
                internIdx = TryInternSlotIndexUtf8(src, (int)length);
                return internIdx >= 0 ? s_CommonStrings[internIdx].Value : Encoding.UTF8.GetString(src, (int)length);
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal string ReadTableString(string[] table, int tableCount)
            {
                uint idx = ReadU32();
                if (idx >= (uint)tableCount) throw new FormatException("bad string table index");
                return table[idx];
            }

            /// <summary>Keys whose large inline hex-string values (e.g. TMP SDF font atlases,
            /// serialized textures, mesh buffers) are decoded straight from UTF-8 bytes into
            /// <see cref="YNode.RawBytes"/> instead of allocating a 4x-larger UTF-16 string on the LOH.</summary>
            internal static bool IsHexBlobKey(string key) =>
                key == "_typelessdata"
                || key == "image data"
                || key == "m_SourceTextureData"
                || key == "m_IndexBuffer"
                || key == "m_FontData"
                || key == "m_MeshData"
                || key == "m_BoneNameHashes"
                || key == "m_SelfAndInterCollisionIndices"
                || key == "m_VirtualParticleIndices";

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal static int UnzigzagI32(uint u) => unchecked((int)(u >> 1) ^ -(int)(u & 1u));

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal ulong ReadUVarint()
            {
                ulong result = 0;
                int shift = 0;
                for (int i = 0; i < 10; i++)
                {
                    byte b = ReadU8();
                    if (shift == 63 && b > 1) throw new FormatException("UYB3 varint overflow");
                    result |= (ulong)(b & 0x7Fu) << shift;
                    if ((b & 0x80u) == 0) return result;
                    shift += 7;
                }
                throw new FormatException("UYB3 varint exceeds 10 bytes");
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal uint ReadUVarintU32()
            {
                ulong v = ReadUVarint();
                if (v > uint.MaxValue) throw new FormatException("UYB3 u32 varint overflow");
                return (uint)v;
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal long ReadSVarintI64()
            {
                ulong u = ReadUVarint();
                return unchecked((long)(u >> 1) ^ -(long)(u & 1UL));
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal float ReadF32()
            {
                Need(4);
                float v = *(float*)(m_Data + m_Position);
                m_Position += 4;
                return v;
            }

            internal string ReadVarintStringWithIntern(out int internIdx)
            {
                uint length = ReadUVarintU32();
                Need(length);
                if (length == 0)
                {
                    internIdx = -1;
                    return "";
                }
                byte* src = m_Data + m_Position;
                m_Position += length;
                internIdx = TryInternSlotIndexUtf8(src, (int)length);
                return internIdx >= 0 ? s_CommonStrings[internIdx].Value : Encoding.UTF8.GetString(src, (int)length);
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal string ReadVarintTableString(string[] table, int tableCount)
            {
                uint idx = ReadUVarintU32();
                if (idx >= (uint)tableCount) throw new FormatException("bad UYB3 string table index");
                return table[idx];
            }

            YNode ReadGuid16Node()
            {
                Need(16);
                byte* src = m_Data + m_Position;
                m_Position += 16;
                if (*(ulong*)src == 0UL && *(ulong*)(src + 8) == 0UL)
                    return YNode.ZeroGuidScalar;
                char* chars = stackalloc char[32];
                const string Hex = "0123456789abcdef";
                for (int i = 0; i < 16; i++)
                {
                    byte b = src[i];
                    chars[i << 1] = Hex[b >> 4];
                    chars[(i << 1) + 1] = Hex[b & 0x0F];
                }
                return new YNode { Kind = YKind.Scalar, Scalar = new string(chars, 0, 32) };
            }

            YNode ReadInlineScalarBytes(uint length, bool preferHexBytes)
            {
                Need(length);
                byte* src = m_Data + m_Position;
                m_Position += length;
                if (length == 0)
                    return YNode.EmptyScalar;
                if (!preferHexBytes && length <= MaxInternBytes)
                {
                    int internIdx = TryInternSlotIndexUtf8(src, (int)length);
                    if (internIdx >= 0) return s_CommonStrings[internIdx].ScalarNode;
                }
                if (preferHexBytes && length >= 1024)
                {
                    int pairs = (int)(length >> 1);
                    var decoded = new byte[pairs];
                    bool allHex = true;
                    for (int i = 0; i < pairs; i++)
                    {
                        int hi = HexNibble(src[i << 1]);
                        int lo = HexNibble(src[(i << 1) + 1]);
                        if ((hi | lo) < 0)
                        {
                            allHex = false;
                            break;
                        }
                        decoded[i] = (byte)((hi << 4) | lo);
                    }
                    if (allHex && ((length & 1) == 0 || HexNibble(src[length - 1]) >= 0))
                        return new YNode { Kind = YKind.Scalar, RawBytes = decoded };
                }
                return new YNode { Kind = YKind.Scalar, Scalar = Encoding.UTF8.GetString(src, (int)length) };
            }

            internal YNode ReadUyb3Node(
                string[] table,
                int tableCount,
                YNode[] scalarNodes,
                bool[] hexBlobKeys,
                string[][] singleKeyArrays,
                string[][] shapes,
                int shapeCount,
                bool[][] shapeHexFlags,
                bool preferHexBytes,
                int depth)
            {
                if (depth > MaxUyb3Depth) throw new FormatException("UYB3 nesting depth exceeded");
                byte tag = ReadU8();
                if (tag >= 0x80)
                    return ReadUyb3ShapedMap((uint)(tag - 0x80), table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, shapes, shapeCount, shapeHexFlags, depth + 1);
                if (tag >= 0x40)
                {
                    uint idx = (uint)(tag - 0x40);
                    if (idx >= (uint)tableCount) throw new FormatException("bad UYB3 hot scalar index");
                    return scalarNodes[idx] ??= new YNode { Kind = YKind.Scalar, Scalar = table[idx] };
                }
                if (tag >= 0x20)
                    return ReadInlineScalarBytes((uint)(tag - 0x20), preferHexBytes: false);
                if (tag >= 0x10 && tag <= 0x17)
                {
                    int n = tag - 0x10;
                    if (n == 0) return new YNode { Kind = YKind.Seq, Items = Array.Empty<YNode>() };
                    var items = new YNode[n];
                    for (int i = 0; i < n; i++)
                        items[i] = ReadUyb3Node(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, shapes, shapeCount, shapeHexFlags, false, depth + 1);
                    return new YNode { Kind = YKind.Seq, Items = items };
                }
                switch (tag)
                {
                    case 0x00:
                        return YNode.Null;
                    case 0x01:
                    {
                        uint idx = ReadUVarintU32();
                        if (idx >= (uint)tableCount) throw new FormatException("bad UYB3 string table index");
                        return scalarNodes[idx] ??= new YNode { Kind = YKind.Scalar, Scalar = table[idx] };
                    }
                    case 0x02:
                    {
                        uint n = ReadUVarintU32();
                        if (n == 0) return new YNode { Kind = YKind.Seq, Items = Array.Empty<YNode>() };
                        if (n > (ulong)(m_Length - m_Position)) throw new FormatException("truncated UYB3 sequence");
                        var items = new YNode[n];
                        for (uint i = 0; i < n; i++)
                            items[i] = ReadUyb3Node(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, shapes, shapeCount, shapeHexFlags, false, depth + 1);
                        return new YNode { Kind = YKind.Seq, Items = items };
                    }
                    case 0x03:
                    {
                        uint n = ReadUVarintU32();
                        if (n == 0) return new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() };
                        if (n == 1)
                        {
                            uint k0 = ReadUVarintU32();
                            if (k0 >= (uint)tableCount) throw new FormatException("bad UYB3 string table index");
                            var keys1 = singleKeyArrays[k0] ??= new[] { table[k0] };
                            var val = ReadUyb3Node(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, shapes, shapeCount, shapeHexFlags, hexBlobKeys != null && hexBlobKeys[k0], depth + 1);
                            return new YNode { Kind = YKind.Map, Keys = keys1, Values = new[] { val } };
                        }
                        if (n > (ulong)(m_Length - m_Position)) throw new FormatException("truncated UYB3 map");
                        var keys = new string[n];
                        var vals = new YNode[n];
                        for (uint i = 0; i < n; i++)
                        {
                            uint keyIdx = ReadUVarintU32();
                            if (keyIdx >= (uint)tableCount) throw new FormatException("bad UYB3 string table index");
                            keys[i] = table[keyIdx];
                            vals[i] = ReadUyb3Node(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, shapes, shapeCount, shapeHexFlags, hexBlobKeys != null && hexBlobKeys[keyIdx], depth + 1);
                        }
                        return new YNode { Kind = YKind.Map, Keys = keys, Values = vals };
                    }
                    case 0x04:
                        return ReadInlineScalarBytes(ReadUVarintU32(), preferHexBytes);
                    case 0x05:
                    {
                        uint n = ReadUVarintU32();
                        Need(n);
                        var bytes = n == 0 ? Array.Empty<byte>() : new byte[n];
                        if (n > 0)
                            new ReadOnlySpan<byte>(m_Data + m_Position, (int)n).CopyTo(bytes);
                        m_Position += n;
                        return new YNode { Kind = YKind.Scalar, RawBytes = bytes };
                    }
                    case 0x06:
                        return ReadUyb3ShapedMap(ReadUVarintU32(), table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, shapes, shapeCount, shapeHexFlags, depth + 1);
                    case 0x07:
                        return YNode.MakeInt64(ReadSVarintI64());
                    case 0x08:
                        return YNode.MakeFloat(ReadF32());
                    case 0x09:
                        return ReadGuid16Node();
                    case 0x0A:
                        return new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() };
                    case 0x0B:
                        return new YNode { Kind = YKind.Map, Keys = s_KeysFileId, Values = new[] { YNode.ScalarZero } };
                    case 0x0C:
                        return new YNode { Kind = YKind.Map, Keys = s_KeysXYZ, Values = new[] { YNode.ScalarZero, YNode.ScalarZero, YNode.ScalarZero } };
                    case 0x0D:
                        return new YNode { Kind = YKind.Map, Keys = s_KeysXYZ, Values = new[] { YNode.ScalarOne, YNode.ScalarOne, YNode.ScalarOne } };
                    case 0x0E:
                        return new YNode { Kind = YKind.Map, Keys = s_KeysXYZW, Values = new[] { YNode.ScalarZero, YNode.ScalarZero, YNode.ScalarZero, YNode.ScalarOne } };
                    case 0x0F:
                        return new YNode { Kind = YKind.Map, Keys = s_KeysXY, Values = new[] { YNode.ScalarZero, YNode.ScalarZero } };
                    default:
                        throw new FormatException($"bad UYB3 node tag {tag}");
                }
            }

            YNode ReadUyb3ShapedMap(
                uint shapeId,
                string[] table,
                int tableCount,
                YNode[] scalarNodes,
                bool[] hexBlobKeys,
                string[][] singleKeyArrays,
                string[][] shapes,
                int shapeCount,
                bool[][] shapeHexFlags,
                int depth)
            {
                if (shapeId >= (uint)shapeCount) throw new FormatException("bad UYB3 shape id");
                var keys = shapes[shapeId];
                int n = keys.Length;
                if (n == 0)
                    return new YNode { Kind = YKind.Map, Keys = keys, Values = Array.Empty<YNode>() };
                var vals = new YNode[n];
                var hexRow = shapeHexFlags != null ? shapeHexFlags[shapeId] : null;
                if (hexRow == null)
                {
                    for (int i = 0; i < n; i++)
                        vals[i] = ReadUyb3Node(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, shapes, shapeCount, shapeHexFlags, false, depth);
                }
                else
                {
                    for (int i = 0; i < n; i++)
                        vals[i] = ReadUyb3Node(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, shapes, shapeCount, shapeHexFlags, hexRow[i], depth);
                }
                return new YNode { Kind = YKind.Map, Keys = keys, Values = vals };
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            static int HexNibble(byte b)
            {
                if ((uint)(b - '0') <= 9u) return b - '0';
                uint lower = (uint)(b | 0x20) - 'a';
                return lower <= 5u ? (int)lower + 10 : -1;
            }

            /// <summary>Attempts to decode an inline UTF-8 hex string directly into <c>byte[]</c>
            /// when it is large enough to matter (&gt;= 1024 hex chars) and contains pure hex digits.
            /// Falls back to a normal string (e.g., when <c>image data</c> is an integer length in
            /// YAML Texture2D rather than hex bytes).</summary>
            internal YNode ReadInlineScalar(bool preferHexBytes)
            {
                uint length = ReadU32();
                Need(length);
                byte* src = m_Data + m_Position;
                m_Position += length;
                if (length == 0)
                    return YNode.EmptyScalar;
                if (!preferHexBytes && length <= MaxInternBytes)
                {
                    int internIdx = TryInternSlotIndexUtf8(src, (int)length);
                    if (internIdx >= 0) return s_CommonStrings[internIdx].ScalarNode;
                }
                if (preferHexBytes && length >= 1024)
                {
                    int pairs = (int)(length >> 1);
                    // Validate all bytes are ASCII hex digits before committing to RawBytes
                    // (a trailing odd hex char is allowed and ignored by callers, matching
                    // Convert.FromHexString truncation behavior).
                    var decoded = new byte[pairs];
                    bool allHex = true;
                    for (int i = 0; i < pairs; i++)
                    {
                        int hi = HexNibble(src[i << 1]);
                        int lo = HexNibble(src[(i << 1) + 1]);
                        if ((hi | lo) < 0)
                        {
                            allHex = false;
                            break;
                        }
                        decoded[i] = (byte)((hi << 4) | lo);
                    }
                    if (allHex && ((length & 1) == 0 || HexNibble(src[length - 1]) >= 0))
                        return new YNode { Kind = YKind.Scalar, RawBytes = decoded };
                }
                return new YNode { Kind = YKind.Scalar, Scalar = Encoding.UTF8.GetString(src, (int)length) };
            }

            internal YNode ReadIndexedNode(string[] table, int tableCount, YNode[] scalarNodes, bool[] hexBlobKeys, string[][] singleKeyArrays, KeyCacheSlot[] keyCache, bool preferHexBytes = false)
            {
                var kind = ReadU8();
                switch (kind)
                {
                    case (byte)YKind.Null:
                        return YNode.Null;
                    case (byte)YKind.Scalar:
                    {
                        uint idx = ReadU32();
                        if (idx >= (uint)tableCount) throw new FormatException("bad string table index");
                        return scalarNodes[idx] ??= new YNode { Kind = YKind.Scalar, Scalar = table[idx] };
                    }
                    case 4:
                        return ReadInlineScalar(preferHexBytes);
                    case 5:
                    {
                        uint n = ReadU32();
                        Need(n);
                        var bytes = n == 0 ? Array.Empty<byte>() : new byte[n];
                        if (n > 0)
                            new ReadOnlySpan<byte>(m_Data + m_Position, (int)n).CopyTo(bytes);
                        m_Position += n;
                        return new YNode { Kind = YKind.Scalar, RawBytes = bytes };
                    }
                    case (byte)YKind.Seq:
                    {
                        uint n = ReadU32();
                        var items = n == 0 ? Array.Empty<YNode>() : new YNode[n];
                        for (uint i = 0; i < n; i++) items[i] = ReadIndexedNode(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, keyCache);
                        return new YNode { Kind = YKind.Seq, Items = items };
                    }
                    case (byte)YKind.Map:
                        return ReadIndexedMap(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, keyCache);
                    default:
                        throw new FormatException($"bad node tag {kind}");
                }
            }

            YNode ReadIndexedMap(string[] table, int tableCount, YNode[] scalarNodes, bool[] hexBlobKeys, string[][] singleKeyArrays, KeyCacheSlot[] keyCache)
            {
                uint n = ReadU32();
                if (n == 0)
                    return new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() };
                if (n == 1)
                {
                    uint keyIdx = ReadU32();
                    if (keyIdx >= (uint)tableCount) throw new FormatException("bad string table index");
                    var keys1 = singleKeyArrays[keyIdx] ??= new[] { table[keyIdx] };
                    var val = ReadIndexedNode(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, keyCache, hexBlobKeys != null && hexBlobKeys[keyIdx]);
                    return new YNode { Kind = YKind.Map, Keys = keys1, Values = new[] { val } };
                }
                if (n <= 32)
                {
                    uint* keyIndices = stackalloc uint[(int)n];
                    var values = new YNode[n];
                    uint hash = 2166136261u ^ n;
                    for (int i = 0; i < (int)n; i++)
                    {
                        uint keyIdx = ReadU32();
                        if (keyIdx >= (uint)tableCount) throw new FormatException("bad string table index");
                        keyIndices[i] = keyIdx;
                        hash = (hash ^ keyIdx) * 16777619u;
                        values[i] = ReadIndexedNode(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, keyCache, hexBlobKeys != null && hexBlobKeys[keyIdx]);
                    }
                    var cachedKeys = LookupOrInsertKeyArray(table, keyCache, hash, keyIndices, (int)n);
                    return new YNode { Kind = YKind.Map, Keys = cachedKeys, Values = values };
                }
                var keys = new string[n];
                var largeValues = new YNode[n];
                for (uint i = 0; i < n; i++)
                {
                    uint keyIdx = ReadU32();
                    if (keyIdx >= (uint)tableCount) throw new FormatException("bad string table index");
                    keys[i] = table[keyIdx];
                    largeValues[i] = ReadIndexedNode(table, tableCount, scalarNodes, hexBlobKeys, singleKeyArrays, keyCache, hexBlobKeys != null && hexBlobKeys[keyIdx]);
                }
                return new YNode { Kind = YKind.Map, Keys = keys, Values = largeValues };
            }

            internal static string[] TrySharedCommonKeyArray(string[] table, uint* keyIndices, int count)
            {
                switch (count)
                {
                    case 2:
                        if (ReferenceEquals(table[keyIndices[0]], "x") && ReferenceEquals(table[keyIndices[1]], "y"))
                            return s_KeysXY;
                        return null;
                    case 3:
                        if (ReferenceEquals(table[keyIndices[0]], "x") && ReferenceEquals(table[keyIndices[1]], "y") && ReferenceEquals(table[keyIndices[2]], "z"))
                            return s_KeysXYZ;
                        if (ReferenceEquals(table[keyIndices[0]], "fileID") && ReferenceEquals(table[keyIndices[1]], "guid") && ReferenceEquals(table[keyIndices[2]], "type"))
                            return s_KeysRef;
                        return null;
                    case 4:
                        if (ReferenceEquals(table[keyIndices[0]], "x") && ReferenceEquals(table[keyIndices[1]], "y") && ReferenceEquals(table[keyIndices[2]], "z") && ReferenceEquals(table[keyIndices[3]], "w"))
                            return s_KeysXYZW;
                        if (ReferenceEquals(table[keyIndices[0]], "r") && ReferenceEquals(table[keyIndices[1]], "g") && ReferenceEquals(table[keyIndices[2]], "b") && ReferenceEquals(table[keyIndices[3]], "a"))
                            return s_KeysRGBA;
                        if (ReferenceEquals(table[keyIndices[0]], "x") && ReferenceEquals(table[keyIndices[1]], "y") && ReferenceEquals(table[keyIndices[2]], "width") && ReferenceEquals(table[keyIndices[3]], "height"))
                            return s_KeysRect;
                        return null;
                    default:
                        return null;
                }
            }

            static string[] LookupOrInsertKeyArray(string[] table, KeyCacheSlot[] keyCache, uint hash, uint* keyIndices, int count)
            {
                int slotIdx = (int)(hash & KeyCacheMask);
                for (int probe = 0; probe < 4; probe++)
                {
                    ref var slot = ref keyCache[(slotIdx + probe) & KeyCacheMask];
                    var existing = slot.Keys;
                    if (existing == null)
                    {
                        var created = TrySharedCommonKeyArray(table, keyIndices, count);
                        if (created == null)
                        {
                            created = new string[count];
                            for (int i = 0; i < count; i++) created[i] = table[keyIndices[i]];
                        }
                        slot.Hash = hash;
                        slot.Keys = created;
                        return created;
                    }
                    if (slot.Hash == hash && existing.Length == count)
                    {
                        bool match = true;
                        for (int i = 0; i < count; i++)
                        {
                            if (!ReferenceEquals(existing[i], table[keyIndices[i]]))
                            {
                                match = false;
                                break;
                            }
                        }
                        if (match) return existing;
                    }
                }
                var fresh = TrySharedCommonKeyArray(table, keyIndices, count);
                if (fresh == null)
                {
                    fresh = new string[count];
                    for (int i = 0; i < count; i++) fresh[i] = table[keyIndices[i]];
                }
                ref var evict = ref keyCache[slotIdx];
                evict.Hash = hash;
                evict.Keys = fresh;
                return fresh;
            }

            internal YNode ReadNode(bool preferHexBytes = false)
            {
                var kind = (YKind)ReadU8();
                switch (kind)
                {
                    case YKind.Null:
                        return YNode.Null;
                    case YKind.Scalar:
                        return ReadInlineScalar(preferHexBytes);
                    case YKind.Seq:
                    {
                        uint n = ReadU32();
                        var items = n == 0 ? Array.Empty<YNode>() : new YNode[n];
                        for (uint i = 0; i < n; i++) items[i] = ReadNode();
                        return new YNode { Kind = YKind.Seq, Items = items };
                    }
                    case YKind.Map:
                    {
                        uint n = ReadU32();
                        if (n == 0)
                            return new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() };
                        var keys = new string[n];
                        var values = new YNode[n];
                        for (uint i = 0; i < n; i++)
                        {
                            string key = ReadString();
                            keys[i] = key;
                            values[i] = ReadNode(IsHexBlobKey(key));
                        }
                        return new YNode { Kind = YKind.Map, Keys = keys, Values = values };
                    }
                    default:
                        throw new FormatException($"bad node tag {(byte)kind}");
                }
            }
        }
    }
}
