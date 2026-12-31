using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Unbound.Runtime
{
    /// <summary>
    /// Replays `PrefabInstance` modifications layer-by-layer over an in-memory `YNode` snapshot
    /// produced after C# field initialization and <see cref="ISerializationCallbackReceiver.OnBeforeSerialize"/>.
    ///
    /// Matches Unity 6000.0.71f1 prefab merging when a source prefab omits or migrates serialized
    /// fields populated by `OnBeforeSerialize()` or C# constructor initializers and a `PrefabInstance`
    /// applies partial sub-field or `Array.size` overrides on top.
    /// </summary>
    internal static class PrefabModificationReplay
    {
        const string ReplayRefGuid = "__unbound_replay__";

        internal static bool NeedsReplay(Type targetType, YNode modLayersNode, YNode replayLayers)
        {
            if (replayLayers == null || replayLayers.Kind != YKind.Seq || replayLayers.Items.Length == 0)
                return false;
            if (SerializationRules.HasSerializationCallback(targetType))
                return true;
            return HasAbsentNestedOrArrayModification(modLayersNode, replayLayers);
        }

        /// <summary>True when a modification targets a nested sub-field or `Array.size` whose
        /// parent container is absent from the source prefab YAML (so C# field/constructor defaults
        /// must be materialized before applying the override).</summary>
        static bool HasAbsentNestedOrArrayModification(YNode modLayersNode, YNode replayLayers)
        {
            var baseMap = modLayersNode.Get("base");
            var layers = replayLayers.Items;
            for (int l = 0; l < layers.Length; l++)
            {
                if (layers[l]?.Kind != YKind.Seq) continue;
                var ops = layers[l].Items;
                for (int i = 0; i < ops.Length; i++)
                {
                    if (ops[i]?.Kind != YKind.Seq || ops[i].Items.Length < 2) continue;
                    string path = ops[i].Items[0].AsString();
                    if (path.IndexOf('.') <= 0) continue;
                    if (IsPathParentAbsent(baseMap, path))
                        return true;
                }
            }
            return false;
        }

        static bool IsPathParentAbsent(YNode baseMap, string path)
        {
            if (baseMap == null || baseMap.Kind != YKind.Map) return true;
            if (path.StartsWith("managedReferences[", StringComparison.Ordinal))
                return baseMap.Get("references") == null;

            var parts = path.Split('.');
            if (parts.Length < 2) return false;
            YNode cur = baseMap;
            int i = 0;
            while (i < parts.Length)
            {
                string part = parts[i];
                if (part == "Array")
                {
                    if (i + 1 >= parts.Length) return false;
                    string next = parts[i + 1];
                    if (next == "size")
                    {
                        // Parent container (cur) must exist in baseMap.
                        return cur == null || cur.Kind == YKind.Null;
                    }
                    if (next.StartsWith("data[", StringComparison.Ordinal) && next.EndsWith(']')
                        && int.TryParse(next.AsSpan(5, next.Length - 6), NumberStyles.Integer, CultureInfo.InvariantCulture, out int idx))
                    {
                        if (cur == null || cur.Kind == YKind.Null) return true;
                        bool isLast = i + 2 >= parts.Length;
                        if (isLast) return false;
                        if (cur.Kind == YKind.Seq)
                        {
                            if (idx < 0 || idx >= cur.Items.Length) return true;
                            cur = cur.Items[idx];
                            i += 2;
                            continue;
                        }
                        // Hex-encoded primitive array or scalar: parent container exists.
                        return false;
                    }
                    return false;
                }
                bool isLeaf = i + 1 >= parts.Length;
                if (isLeaf) return cur == null || cur.Kind != YKind.Map;
                if (cur == null || cur.Kind != YKind.Map) return true;
                cur = cur.Get(part);
                if (cur == null || cur.Kind == YKind.Null) return true;
                i++;
            }
            return false;
        }

        internal static HashSet<string> CollectTouchedRootKeys(YNode replayLayers, Type targetType = null)
        {
            var keys = new HashSet<string>(StringComparer.Ordinal);
            if (replayLayers == null || replayLayers.Kind != YKind.Seq) return keys;
            var layers = replayLayers.Items;
            for (int l = 0; l < layers.Length; l++)
            {
                if (layers[l]?.Kind != YKind.Seq) continue;
                var ops = layers[l].Items;
                for (int i = 0; i < ops.Length; i++)
                {
                    if (ops[i]?.Kind != YKind.Seq || ops[i].Items.Length < 2) continue;
                    keys.Add(RootKeyOf(ops[i].Items[0].AsString()));
                }
            }
            if (targetType != null && keys.Count > 0)
            {
                var members = SerializationRules.Members(targetType);
                var currentNames = new HashSet<string>(members.Length, StringComparer.Ordinal);
                for (int i = 0; i < members.Length; i++) currentNames.Add(members[i].Name);
                for (int i = 0; i < members.Length; i++)
                {
                    var m = members[i];
                    if (m.FormerNames.Length == 0) continue;
                    for (int f = 0; f < m.FormerNames.Length; f++)
                    {
                        string fn = m.FormerNames[f];
                        if (!currentNames.Contains(fn) && keys.Contains(fn))
                        {
                            keys.Add(m.Name);
                            break;
                        }
                    }
                }
            }
            return keys;
        }

        static string RootKeyOf(string propertyPath)
        {
            if (propertyPath.StartsWith("managedReferences[", StringComparison.Ordinal))
                return "references";
            int dot = propertyPath.IndexOf('.');
            return dot > 0 ? propertyPath.Substring(0, dot) : propertyPath;
        }

        internal static YNode Replay(
            object target,
            YNode body,
            YNode modLayersNode,
            YNode replayLayers,
            IReferenceResolver baseResolver,
            out IReferenceResolver replayResolver)
        {
            var resolver = new ReplayReferenceResolver(baseResolver, target as Object);
            replayResolver = resolver;

            var allTouched = CollectTouchedRootKeys(replayLayers);
            var working = BuildInitialBaseBody(body, modLayersNode.Get("base"), allTouched);
            var targetType = target.GetType();
            var layers = replayLayers.Items;
            var scratchReader = new YamlReader(resolver);
            var layerTouched = new HashSet<string>(StringComparer.Ordinal);
            var stampMap = new MutableMap();
            ulong layerNumber = 0;

            for (int l = 0; l < layers.Length; l++)
            {
                var layerNode = layers[l];
                if (layerNode == null || layerNode.Kind != YKind.Seq || layerNode.Items.Length == 0)
                    continue;

                var ops = layerNode.Items;
                layerTouched.Clear();
                for (int i = 0; i < ops.Length; i++)
                {
                    if (ops[i]?.Kind == YKind.Seq && ops[i].Items.Length >= 2)
                        layerTouched.Add(RootKeyOf(ops[i].Items[0].AsString()));
                }
                if (layerTouched.Count == 0) continue;

                // 1. Deserialize current state onto an untracked scratch instance so C# field
                //    initializers and OnAfterDeserialize() populate its live state, then invoke
                //    OnBeforeSerialize() (and serialize touched root fields back into `working`).
                //    Run with Application.isPlaying == false because Unity merges PrefabInstance
                //    overrides at edit/import time before entering Play mode.
                var prevForceEditMode = Application.s_ForceEditModeForPrefabMerge;
                Application.s_ForceEditModeForPrefabMerge = true;
                try
                {
                    var scratch = ComponentFactory.CreateScratchForReplay(targetType, target);
                    resolver.CurrentScratch = scratch as Object;
                    var currentBody = working.ToYNode(stampMap.Count > 0 ? stampMap : null);
                    scratchReader.ReadScriptObject(scratch, currentBody);

                    var serializer = new YNodeSerializer(resolver);
                    serializer.SerializeTouchedRootFields(scratch, targetType, layerTouched, working);
                }
                finally
                {
                    resolver.CurrentScratch = null;
                    Application.s_ForceEditModeForPrefabMerge = prevForceEditMode;
                }

                // 2. Apply this PrefabInstance layer's deduplicated modifications in exact
                //    flatten order (managed-ref declarations, outermost-first Array.size, others).
                layerNumber++;
                for (int i = 0; i < ops.Length; i++)
                {
                    if (ops[i]?.Kind != YKind.Seq || ops[i].Items.Length < 2) continue;
                    string property = ops[i].Items[0].AsString();
                    var opVal = ops[i].Items[1];
                    bool isSize = IsArraySize(property);
                    bool applied = MutablePath.Set(working, property, opVal);
                    if (isSize)
                    {
                        ResizeStampMap(stampMap, property, opVal);
                    }
                    else if (applied && !IsManagedReferenceDecl(property))
                    {
                        ulong stamp = (layerNumber << 32) | (uint)i;
                        MutablePath.SetCreatingSeqs(stampMap, property, YNode.MakeInt64(unchecked((long)stamp)));
                    }
                }
            }

            return working.ToYNode(stampMap.Count > 0 ? stampMap : null);
        }

        static MutableMap BuildInitialBaseBody(YNode body, YNode baseMap, HashSet<string> allTouched)
        {
            var result = new MutableMap();
            if (body != null && body.Kind == YKind.Map)
            {
                for (int i = 0; i < body.Keys.Length; i++)
                {
                    string key = body.Keys[i];
                    if (key == PrefabLinks.ModificationLayers || allTouched.Contains(key))
                        continue;
                    result.Set(key, MutableNode.FromYNode(body.Values[i]));
                }
            }
            if (baseMap != null && baseMap.Kind == YKind.Map)
            {
                for (int i = 0; i < baseMap.Keys.Length; i++)
                    result.Set(baseMap.Keys[i], MutableNode.FromYNode(baseMap.Values[i]));
            }
            return result;
        }

        static bool IsArraySize(string path) =>
            path == "Array.size" || path.EndsWith(".Array.size", StringComparison.Ordinal);

        static bool IsManagedReferenceDecl(string path)
        {
            if (!path.StartsWith("managedReferences[", StringComparison.Ordinal) || !path.EndsWith(']'))
                return false;
            return long.TryParse(path.AsSpan(18, path.Length - 19), NumberStyles.Integer, CultureInfo.InvariantCulture, out _);
        }

        static void ResizeStampMap(MutableMap stampMap, string property, YNode sizeVal)
        {
            const string suffix = ".Array.size";
            if (!property.EndsWith(suffix, StringComparison.Ordinal)) return;
            string arrayPath = property.Substring(0, property.Length - suffix.Length);
            if (MutablePath.Get(stampMap, arrayPath) is MutableSeq)
                MutablePath.Set(stampMap, property, sizeVal);
        }

        // ------------------------------------------------------------------ reference resolver

        sealed class ReplayReferenceResolver : IReferenceResolver
        {
            readonly IReferenceResolver m_Base;
            readonly Object m_Target;
            readonly List<Object> m_Live = new List<Object>();
            readonly Dictionary<Object, int> m_Index = new Dictionary<Object, int>(ReferenceEqualityComparer.Instance);

            internal Object CurrentScratch;

            internal ReplayReferenceResolver(IReferenceResolver baseResolver, Object target)
            {
                m_Base = baseResolver;
                m_Target = target;
            }

            internal MutableNode Intern(Object obj)
            {
                if (ReferenceEquals(obj, null))
                    return MutableNode.NullRef();
                if (CurrentScratch != null && ReferenceEquals(obj, CurrentScratch))
                    obj = m_Target;
                if (ReferenceEquals(obj, null) || obj.m_Destroyed)
                    return MutableNode.NullRef();
                if (!m_Index.TryGetValue(obj, out int idx))
                {
                    idx = m_Live.Count + 1;
                    m_Live.Add(obj);
                    m_Index[obj] = idx;
                }
                var map = new MutableMap();
                map.Set("fileID", MutableNode.Scalar(YNode.MakeInt64(idx)));
                map.Set("guid", MutableNode.Scalar(ReplayRefGuid));
                map.Set("type", MutableNode.Scalar(YNode.ScalarZero));
                return map;
            }

            public Object Resolve(ObjectRef reference, Type expected)
            {
                if (reference.Guid == ReplayRefGuid)
                {
                    int idx = (int)reference.FileId - 1;
                    if ((uint)idx < (uint)m_Live.Count)
                        return m_Live[idx];
                    return null;
                }
                return m_Base.Resolve(reference, expected);
            }
        }

        // ------------------------------------------------------------------ mutable YNode tree

        abstract class MutableNode
        {
            internal abstract YNode ToYNode();

            internal static MutableNode Null() => MutableNull.Instance;

            internal static MutableNode Scalar(YNode node) => new MutableScalar(node);

            internal static MutableNode Scalar(string text) =>
                new MutableScalar(string.IsNullOrEmpty(text) ? YNode.EmptyScalar : new YNode { Kind = YKind.Scalar, Scalar = text });

            internal static MutableNode NullRef()
            {
                var m = new MutableMap();
                m.Set("fileID", new MutableScalar(YNode.ScalarZero));
                return m;
            }

            internal static MutableNode FromYNode(YNode node)
            {
                if (node == null || node.Kind == YKind.Null) return MutableNull.Instance;
                switch (node.Kind)
                {
                    case YKind.Scalar:
                        return new MutableScalar(node);
                    case YKind.Seq:
                    {
                        var seq = new MutableSeq(node.Items.Length);
                        for (int i = 0; i < node.Items.Length; i++)
                            seq.Items.Add(FromYNode(node.Items[i]));
                        return seq;
                    }
                    case YKind.Map:
                    {
                        var map = new MutableMap(node.Keys.Length);
                        for (int i = 0; i < node.Keys.Length; i++)
                            map.Set(node.Keys[i], FromYNode(node.Values[i]));
                        return map;
                    }
                    default:
                        return MutableNull.Instance;
                }
            }
        }

        sealed class MutableNull : MutableNode
        {
            internal static readonly MutableNull Instance = new MutableNull();
            internal override YNode ToYNode() => YNode.Null;
        }

        sealed class MutableScalar : MutableNode
        {
            internal YNode Node;
            internal MutableScalar(YNode node) => Node = node;
            internal override YNode ToYNode() => Node;
        }

        sealed class MutableSeq : MutableNode
        {
            internal readonly List<MutableNode> Items;
            internal MutableSeq(int capacity = 0) => Items = new List<MutableNode>(capacity);
            internal override YNode ToYNode()
            {
                if (Items.Count == 0) return new YNode { Kind = YKind.Seq, Items = Array.Empty<YNode>() };
                var arr = new YNode[Items.Count];
                for (int i = 0; i < arr.Length; i++) arr[i] = Items[i].ToYNode();
                return new YNode { Kind = YKind.Seq, Items = arr };
            }
        }

        sealed class MutableMap : MutableNode
        {
            internal readonly List<string> Keys;
            internal readonly List<MutableNode> Values;

            internal MutableMap(int capacity = 0)
            {
                Keys = new List<string>(capacity);
                Values = new List<MutableNode>(capacity);
            }

            internal int Count => Keys.Count;

            internal int IndexOf(string key)
            {
                for (int i = 0; i < Keys.Count; i++)
                    if (string.Equals(Keys[i], key, StringComparison.Ordinal)) return i;
                return -1;
            }

            internal MutableNode Get(string key)
            {
                int idx = IndexOf(key);
                return idx >= 0 ? Values[idx] : null;
            }

            internal void Set(string key, MutableNode value)
            {
                int idx = IndexOf(key);
                if (idx >= 0) Values[idx] = value;
                else { Keys.Add(key); Values.Add(value); }
            }

            internal bool Remove(string key)
            {
                int idx = IndexOf(key);
                if (idx < 0) return false;
                Keys.RemoveAt(idx);
                Values.RemoveAt(idx);
                return true;
            }

            internal bool IsObjectRefMap() =>
                Keys.Count >= 1 && Keys.Count <= 3 && IndexOf("fileID") >= 0;

            internal override YNode ToYNode() => ToYNode(null);

            internal YNode ToYNode(MutableMap stampFields)
            {
                bool addStamps = stampFields != null && stampFields.Count > 0;
                int extra = addStamps ? 1 : 0;
                var ks = new string[Keys.Count + extra];
                var vs = new YNode[Values.Count + extra];
                for (int i = 0; i < Keys.Count; i++)
                {
                    ks[i] = Keys[i];
                    vs[i] = Values[i].ToYNode();
                }
                if (addStamps)
                {
                    ks[Keys.Count] = PrefabLinks.ModificationLayers;
                    vs[Values.Count] = new YNode
                    {
                        Kind = YKind.Map,
                        Keys = new[] { "fields" },
                        Values = new[] { stampFields.ToYNode() },
                    };
                }
                return new YNode { Kind = YKind.Map, Keys = ks, Values = vs };
            }
        }

        // ------------------------------------------------------------------ in-memory YNode serializer

        sealed class YNodeSerializer
        {
            const int MaxDepth = 10;
            readonly ReplayReferenceResolver m_Resolver;
            readonly Dictionary<object, long> m_Rids = new Dictionary<object, long>(ReferenceEqualityComparer.Instance);
            readonly List<object> m_Referenced = new List<object>();
            bool m_HasManagedReferences;
            bool m_NullReference;

            internal YNodeSerializer(ReplayReferenceResolver resolver) => m_Resolver = resolver;

            internal void SerializeTouchedRootFields(object target, Type targetType, HashSet<string> touchedRoots, MutableMap working)
            {
                if (target is ISerializationCallbackReceiver receiver)
                {
                    try { receiver.OnBeforeSerialize(); }
                    catch (Exception e) { Debug.LogException(e); }
                }

                bool serializeReferences = touchedRoots.Contains("references");
                var members = SerializationRules.Members(targetType);
                var currentNames = new HashSet<string>(members.Length, StringComparer.Ordinal);
                for (int i = 0; i < members.Length; i++) currentNames.Add(members[i].Name);

                var touchedFlags = new bool[members.Length];
                for (int i = 0; i < members.Length; i++)
                {
                    var m = members[i];
                    bool touched = touchedRoots.Contains(m.Name);
                    if (!touched && m.FormerNames.Length > 0)
                    {
                        for (int f = 0; f < m.FormerNames.Length; f++)
                        {
                            string fn = m.FormerNames[f];
                            if (!currentNames.Contains(fn) && touchedRoots.Contains(fn))
                            {
                                touched = true;
                                break;
                            }
                        }
                    }
                    touchedFlags[i] = touched;
                    if (touched && MayContainManagedReference(m))
                        serializeReferences = true;
                }

                // Visit untouched managed-reference-capable members first when rebuilding the
                // `references` table so their existing rids stay reserved and are never wiped out.
                if (serializeReferences)
                {
                    for (int i = 0; i < members.Length; i++)
                    {
                        if (touchedFlags[i] || !MayContainManagedReference(members[i])) continue;
                        var m = members[i];
                        object val;
                        try { val = m.Field.GetValue(target); }
                        catch { continue; }
                        WriteValue(val, m.Field.FieldType, m.Shape, m.ElementType, m.ElementShape, 0);
                    }
                }

                for (int i = 0; i < members.Length; i++)
                {
                    if (!touchedFlags[i]) continue;
                    var m = members[i];
                    object val;
                    try { val = m.Field.GetValue(target); }
                    catch { continue; }
                    var serialized = WriteValue(val, m.Field.FieldType, m.Shape, m.ElementType, m.ElementShape, 0);
                    working.Set(m.Name, serialized);
                }

                if (serializeReferences || m_HasManagedReferences)
                {
                    if (m_HasManagedReferences)
                        working.Set("references", BuildReferencesNode());
                    else if (working.Get("references") == null && serializeReferences)
                        working.Set("references", BuildEmptyReferencesNode());
                }
            }

            static bool MayContainManagedReference(SerializedMember m) =>
                m.Shape == Shape.ManagedReference
                || SerializationRules.IsComposite(m.Shape)
                || ((m.Shape == Shape.Array || m.Shape == Shape.List)
                    && (m.ElementShape == Shape.ManagedReference || SerializationRules.IsComposite(m.ElementShape)));

            static MutableMap BuildEmptyReferencesNode()
            {
                var refs = new MutableMap(2);
                refs.Set("version", MutableNode.Scalar(YNode.MakeInt64(2)));
                refs.Set("RefIds", new MutableSeq());
                return refs;
            }

            MutableMap BuildReferencesNode()
            {
                var entries = new MutableSeq(m_Referenced.Count + (m_NullReference ? 1 : 0));
                if (m_NullReference)
                {
                    var nullEntry = new MutableMap(2);
                    nullEntry.Set("rid", MutableNode.Scalar(YNode.MakeInt64(ManagedReferenceIds.Null)));
                    var nullType = new MutableMap(3);
                    nullType.Set("class", MutableNode.Scalar(""));
                    nullType.Set("ns", MutableNode.Scalar(""));
                    nullType.Set("asm", MutableNode.Scalar(""));
                    nullEntry.Set("type", nullType);
                    entries.Items.Add(nullEntry);
                }
                for (int i = 0; i < m_Referenced.Count; i++)
                {
                    var obj = m_Referenced[i];
                    long rid = m_Rids[obj];
                    if (obj is ISerializationCallbackReceiver rec)
                    {
                        try { rec.OnBeforeSerialize(); }
                        catch (Exception e) { Debug.LogException(e); }
                    }
                    var t = obj.GetType();
                    var entry = new MutableMap(3);
                    entry.Set("rid", MutableNode.Scalar(YNode.MakeInt64(rid)));
                    entry.Set("type", ManagedTypeMap(t));
                    entry.Set("data", WriteCompositeFields(obj, t, 0, guiState: false));
                    entries.Items.Add(entry);
                }
                var refs = new MutableMap(2);
                refs.Set("version", MutableNode.Scalar(YNode.MakeInt64(2)));
                refs.Set("RefIds", entries);
                return refs;
            }

            static MutableMap ManagedTypeMap(Type t)
            {
                var m = new MutableMap(3);
                if (ManagedReferenceIds.TryTypeParts(t, out var cls, out var ns, out var asm))
                {
                    m.Set("class", MutableNode.Scalar(cls));
                    m.Set("ns", MutableNode.Scalar(ns));
                    m.Set("asm", MutableNode.Scalar(asm));
                    return m;
                }
                string fallbackCls = t.Name;
                for (var decl = t.DeclaringType; decl != null; decl = decl.DeclaringType)
                    fallbackCls = decl.Name + "/" + fallbackCls;
                m.Set("class", MutableNode.Scalar(fallbackCls));
                m.Set("ns", MutableNode.Scalar(t.Namespace ?? ""));
                m.Set("asm", MutableNode.Scalar(t.Assembly.GetName().Name ?? ""));
                return m;
            }

            MutableNode WriteManagedReference(object value)
            {
                m_HasManagedReferences = true;
                long rid;
                if (value == null)
                {
                    m_NullReference = true;
                    rid = ManagedReferenceIds.Null;
                }
                else if (!m_Rids.TryGetValue(value, out rid))
                {
                    rid = ManagedReferenceIds.For(value, m_Rids.Values);
                    m_Rids[value] = rid;
                    m_Referenced.Add(value);
                }
                var m = new MutableMap(1);
                m.Set("rid", MutableNode.Scalar(YNode.MakeInt64(rid)));
                return m;
            }

            MutableMap WriteCompositeFields(object value, Type type, int depth, bool guiState)
            {
                var map = new MutableMap();
                if (value == null || depth >= MaxDepth) return map;
                var members = SerializationRules.Members(type, guiState);
                for (int i = 0; i < members.Length; i++)
                {
                    var m = members[i];
                    object fv;
                    try { fv = m.Field.GetValue(value); }
                    catch { continue; }
                    map.Set(m.Name, WriteValue(fv, m.Field.FieldType, m.Shape, m.ElementType, m.ElementShape, depth + 1));
                }
                return map;
            }

            MutableNode WriteValue(object value, Type type, Shape shape, Type elementType, Shape elementShape, int depth)
            {
                switch (shape)
                {
                    case Shape.Bool:
                        return MutableNode.Scalar((value is bool b && b) ? YNode.ScalarOne : YNode.ScalarZero);
                    case Shape.SByte:
                        return MutableNode.Scalar(YNode.MakeInt64(value is sbyte sb ? sb : 0));
                    case Shape.Byte:
                        return MutableNode.Scalar(YNode.MakeInt64(value is byte by ? by : 0));
                    case Shape.Short:
                        return MutableNode.Scalar(YNode.MakeInt64(value is short sh ? sh : 0));
                    case Shape.UShort:
                        return MutableNode.Scalar(YNode.MakeInt64(value is ushort us ? us : 0));
                    case Shape.Int:
                        return MutableNode.Scalar(YNode.MakeInt64(value is int iv ? iv : 0));
                    case Shape.UInt:
                        return MutableNode.Scalar(YNode.MakeInt64(value is uint uv ? uv : 0));
                    case Shape.Long:
                        return MutableNode.Scalar(YNode.MakeInt64(value is long lv ? lv : 0));
                    case Shape.ULong:
                        return MutableNode.Scalar(value is ulong ul ? ul.ToString(CultureInfo.InvariantCulture) : "0");
                    case Shape.Float:
                        return MutableNode.Scalar(YNode.MakeFloat(value is float fv ? fv : 0f));
                    case Shape.Double:
                        return MutableNode.Scalar(value is double dv ? dv.ToString("R", CultureInfo.InvariantCulture) : "0");
                    case Shape.Char:
                        return MutableNode.Scalar(YNode.MakeInt64(value is char cv ? cv : 0));
                    case Shape.String:
                        return MutableNode.Scalar(value as string ?? "");
                    case Shape.Enum:
                    {
                        if (value == null) return MutableNode.Scalar(YNode.ScalarZero);
                        var code = Type.GetTypeCode(Enum.GetUnderlyingType(type));
                        if (code == TypeCode.UInt64)
                            return MutableNode.Scalar(Convert.ToUInt64(value, CultureInfo.InvariantCulture).ToString(CultureInfo.InvariantCulture));
                        return MutableNode.Scalar(YNode.MakeInt64(Convert.ToInt64(value, CultureInfo.InvariantCulture)));
                    }
                    case Shape.UnityObject:
                        return m_Resolver.Intern(value as Object);
                    case Shape.LazyReference:
                    {
                        int id = LazyReferences.Id(value);
                        if (id == 0) return MutableNode.NullRef();
                        var resolved = ObjectRegistry.FindById(id);
                        if (resolved != null) return m_Resolver.Intern(resolved);
                        if (AssetDatabaseRuntime.TryGetPersistentLocation(id, out var guid, out var fileId))
                        {
                            int kind = guid.StartsWith("0000000000000000", StringComparison.Ordinal) && !EditorHooks.Current.AssetDatabaseLists(guid)
                                ? 0
                                : AssetDatabaseRuntime.TryInfo(guid, out var info)
                                    ? (info?.Kind == "yaml" ? 2 : 3)
                                    : 2;
                            var map = new MutableMap(3);
                            map.Set("fileID", MutableNode.Scalar(YNode.MakeInt64(fileId)));
                            map.Set("guid", MutableNode.Scalar(guid));
                            map.Set("type", MutableNode.Scalar(YNode.MakeInt64(kind)));
                            return map;
                        }
                        if (ObjectRegistry.TryGetMissingReference(id, out var missing)
                            && !string.IsNullOrEmpty(missing.Guid)
                            && !missing.Guid.StartsWith("bundle:", StringComparison.Ordinal))
                        {
                            var map = new MutableMap(3);
                            map.Set("fileID", MutableNode.Scalar(YNode.MakeInt64(missing.FileId)));
                            map.Set("guid", MutableNode.Scalar(missing.Guid));
                            map.Set("type", MutableNode.Scalar(YNode.MakeInt64(missing.Type)));
                            return map;
                        }
                        return MutableNode.NullRef();
                    }
                    case Shape.Vector2:
                    {
                        var v = value is Vector2 v2 ? v2 : default;
                        var m = new MutableMap(2);
                        m.Set("x", MutableNode.Scalar(YNode.MakeFloat(v.x)));
                        m.Set("y", MutableNode.Scalar(YNode.MakeFloat(v.y)));
                        return m;
                    }
                    case Shape.Vector3:
                    {
                        var v = value is Vector3 v3 ? v3 : default;
                        var m = new MutableMap(3);
                        m.Set("x", MutableNode.Scalar(YNode.MakeFloat(v.x)));
                        m.Set("y", MutableNode.Scalar(YNode.MakeFloat(v.y)));
                        m.Set("z", MutableNode.Scalar(YNode.MakeFloat(v.z)));
                        return m;
                    }
                    case Shape.Vector4:
                    {
                        var v = value is Vector4 v4 ? v4 : default;
                        var m = new MutableMap(4);
                        m.Set("x", MutableNode.Scalar(YNode.MakeFloat(v.x)));
                        m.Set("y", MutableNode.Scalar(YNode.MakeFloat(v.y)));
                        m.Set("z", MutableNode.Scalar(YNode.MakeFloat(v.z)));
                        m.Set("w", MutableNode.Scalar(YNode.MakeFloat(v.w)));
                        return m;
                    }
                    case Shape.Vector2Int:
                    {
                        var v = value is Vector2Int v2 ? v2 : default;
                        var m = new MutableMap(2);
                        m.Set("x", MutableNode.Scalar(YNode.MakeInt64(v.x)));
                        m.Set("y", MutableNode.Scalar(YNode.MakeInt64(v.y)));
                        return m;
                    }
                    case Shape.Vector3Int:
                    {
                        var v = value is Vector3Int v3 ? v3 : default;
                        var m = new MutableMap(3);
                        m.Set("x", MutableNode.Scalar(YNode.MakeInt64(v.x)));
                        m.Set("y", MutableNode.Scalar(YNode.MakeInt64(v.y)));
                        m.Set("z", MutableNode.Scalar(YNode.MakeInt64(v.z)));
                        return m;
                    }
                    case Shape.Quaternion:
                    {
                        var q = value is Quaternion qv ? qv : Quaternion.identity;
                        var m = new MutableMap(4);
                        m.Set("x", MutableNode.Scalar(YNode.MakeFloat(q.x)));
                        m.Set("y", MutableNode.Scalar(YNode.MakeFloat(q.y)));
                        m.Set("z", MutableNode.Scalar(YNode.MakeFloat(q.z)));
                        m.Set("w", MutableNode.Scalar(YNode.MakeFloat(q.w)));
                        return m;
                    }
                    case Shape.Color:
                    {
                        var c = value is Color col ? col : default;
                        var m = new MutableMap(4);
                        m.Set("r", MutableNode.Scalar(YNode.MakeFloat(c.r)));
                        m.Set("g", MutableNode.Scalar(YNode.MakeFloat(c.g)));
                        m.Set("b", MutableNode.Scalar(YNode.MakeFloat(c.b)));
                        m.Set("a", MutableNode.Scalar(YNode.MakeFloat(c.a)));
                        return m;
                    }
                    case Shape.Color32:
                    {
                        var c = value is Color32 c32 ? c32 : default;
                        uint rgba = (uint)c.r | ((uint)c.g << 8) | ((uint)c.b << 16) | ((uint)c.a << 24);
                        var m = new MutableMap(1);
                        m.Set("rgba", MutableNode.Scalar(YNode.MakeInt64(rgba)));
                        return m;
                    }
                    case Shape.Rect:
                    {
                        var r = value is Rect rv ? rv : default;
                        var m = new MutableMap(4);
                        m.Set("x", MutableNode.Scalar(YNode.MakeFloat(r.x)));
                        m.Set("y", MutableNode.Scalar(YNode.MakeFloat(r.y)));
                        m.Set("width", MutableNode.Scalar(YNode.MakeFloat(r.width)));
                        m.Set("height", MutableNode.Scalar(YNode.MakeFloat(r.height)));
                        return m;
                    }
                    case Shape.RectInt:
                    {
                        var r = value is RectInt rv ? rv : default;
                        var m = new MutableMap(4);
                        m.Set("x", MutableNode.Scalar(YNode.MakeInt64(r.x)));
                        m.Set("y", MutableNode.Scalar(YNode.MakeInt64(r.y)));
                        m.Set("width", MutableNode.Scalar(YNode.MakeInt64(r.width)));
                        m.Set("height", MutableNode.Scalar(YNode.MakeInt64(r.height)));
                        return m;
                    }
                    case Shape.Bounds:
                    {
                        var bnd = value is Bounds bv ? bv : default;
                        var m = new MutableMap(2);
                        m.Set("m_Center", WriteValue(bnd.center, typeof(Vector3), Shape.Vector3, null, Shape.Unsupported, depth + 1));
                        m.Set("m_Extent", WriteValue(bnd.extents, typeof(Vector3), Shape.Vector3, null, Shape.Unsupported, depth + 1));
                        return m;
                    }
                    case Shape.BoundsInt:
                    {
                        var bnd = value is BoundsInt bv ? bv : default;
                        var m = new MutableMap(2);
                        m.Set("m_Position", WriteValue(bnd.position, typeof(Vector3Int), Shape.Vector3Int, null, Shape.Unsupported, depth + 1));
                        m.Set("m_Size", WriteValue(bnd.size, typeof(Vector3Int), Shape.Vector3Int, null, Shape.Unsupported, depth + 1));
                        return m;
                    }
                    case Shape.Matrix4x4:
                    {
                        var mx = value is Matrix4x4 mv ? mv : default;
                        var m = new MutableMap(16);
                        m.Set("e00", MutableNode.Scalar(YNode.MakeFloat(mx.m00)));
                        m.Set("e01", MutableNode.Scalar(YNode.MakeFloat(mx.m01)));
                        m.Set("e02", MutableNode.Scalar(YNode.MakeFloat(mx.m02)));
                        m.Set("e03", MutableNode.Scalar(YNode.MakeFloat(mx.m03)));
                        m.Set("e10", MutableNode.Scalar(YNode.MakeFloat(mx.m10)));
                        m.Set("e11", MutableNode.Scalar(YNode.MakeFloat(mx.m11)));
                        m.Set("e12", MutableNode.Scalar(YNode.MakeFloat(mx.m12)));
                        m.Set("e13", MutableNode.Scalar(YNode.MakeFloat(mx.m13)));
                        m.Set("e20", MutableNode.Scalar(YNode.MakeFloat(mx.m20)));
                        m.Set("e21", MutableNode.Scalar(YNode.MakeFloat(mx.m21)));
                        m.Set("e22", MutableNode.Scalar(YNode.MakeFloat(mx.m22)));
                        m.Set("e23", MutableNode.Scalar(YNode.MakeFloat(mx.m23)));
                        m.Set("e30", MutableNode.Scalar(YNode.MakeFloat(mx.m30)));
                        m.Set("e31", MutableNode.Scalar(YNode.MakeFloat(mx.m31)));
                        m.Set("e32", MutableNode.Scalar(YNode.MakeFloat(mx.m32)));
                        m.Set("e33", MutableNode.Scalar(YNode.MakeFloat(mx.m33)));
                        return m;
                    }
                    case Shape.LayerMask:
                    {
                        var lm = value is LayerMask lmv ? lmv : default;
                        var m = new MutableMap(1);
                        m.Set("m_Bits", MutableNode.Scalar(YNode.MakeInt64((uint)lm.value)));
                        return m;
                    }
                    case Shape.RenderingLayerMask:
                    {
                        var lm = value is RenderingLayerMask lmv ? lmv : default;
                        var m = new MutableMap(1);
                        m.Set("m_Bits", MutableNode.Scalar(YNode.MakeInt64(lm.value)));
                        return m;
                    }
                    case Shape.Hash128:
                    {
                        var h = value is Hash128 hv ? hv : default;
                        var m = new MutableMap(1);
                        m.Set("Hash", MutableNode.Scalar(h.ToString()));
                        return m;
                    }
                    case Shape.PropertyName:
                        return MutableNode.Scalar(value is PropertyName pn ? pn.ToString() : "");
                    case Shape.RectOffset:
                    {
                        var ro = value as RectOffset ?? new RectOffset();
                        var m = new MutableMap(4);
                        m.Set("m_Left", MutableNode.Scalar(YNode.MakeInt64(ro.left)));
                        m.Set("m_Right", MutableNode.Scalar(YNode.MakeInt64(ro.right)));
                        m.Set("m_Top", MutableNode.Scalar(YNode.MakeInt64(ro.top)));
                        m.Set("m_Bottom", MutableNode.Scalar(YNode.MakeInt64(ro.bottom)));
                        return m;
                    }
                    case Shape.AnimationCurve:
                        return WriteAnimationCurve(value as AnimationCurve);
                    case Shape.Gradient:
                        return WriteGradient(value as Gradient);
                    case Shape.SphericalHarmonicsL2:
                    {
                        var shVal = value is UnityEngine.Rendering.SphericalHarmonicsL2 shv ? shv : default;
                        var names = UnityEngine.Rendering.SphericalHarmonicsL2.SerializedNames;
                        var m = new MutableMap(names.Length);
                        for (int i = 0; i < names.Length; i++)
                            m.Set(names[i], MutableNode.Scalar(YNode.MakeFloat(shVal.Coefficient(i))));
                        return m;
                    }
                    case Shape.ManagedReference:
                        return WriteManagedReference(value);
                    case Shape.GuiStyleState:
                    case Shape.Composite:
                    {
                        if (depth >= MaxDepth) return new MutableMap();
                        if (value == null) value = SerializationRules.Create(type);
                        if (value is ISerializationCallbackReceiver rec)
                        {
                            try { rec.OnBeforeSerialize(); }
                            catch (Exception e) { Debug.LogException(e); }
                        }
                        return WriteCompositeFields(value, type, depth, shape == Shape.GuiStyleState);
                    }
                    case Shape.Array:
                    case Shape.List:
                    {
                        if (value is byte[] bytes)
                        {
                            var rawNode = new YNode { Kind = YKind.Scalar, RawBytes = bytes };
                            return MutableNode.Scalar(rawNode);
                        }
                        if (value is not IList list || list.Count == 0)
                            return new MutableSeq();
                        var seq = new MutableSeq(list.Count);
                        for (int i = 0; i < list.Count; i++)
                        {
                            var elem = list[i];
                            seq.Items.Add(elementShape == Shape.ManagedReference
                                ? WriteManagedReference(elem)
                                : WriteValue(elem, elementType, elementShape, null, Shape.Unsupported, depth + 1));
                        }
                        return seq;
                    }
                    default:
                        return MutableNode.Null();
                }
            }

            MutableMap WriteAnimationCurve(AnimationCurve curve)
            {
                var m = new MutableMap(4);
                var keys = new MutableSeq(curve?.length ?? 0);
                if (curve != null)
                {
                    var kfs = curve.keys;
                    for (int i = 0; i < kfs.Length; i++)
                    {
                        var k = kfs[i];
                        var km = new MutableMap(8);
                        km.Set("time", MutableNode.Scalar(YNode.MakeFloat(k.time)));
                        km.Set("value", MutableNode.Scalar(YNode.MakeFloat(k.value)));
                        km.Set("inSlope", MutableNode.Scalar(YNode.MakeFloat(k.inTangent)));
                        km.Set("outSlope", MutableNode.Scalar(YNode.MakeFloat(k.outTangent)));
                        km.Set("tangentMode", MutableNode.Scalar(YNode.MakeInt64(k.tangentModeInternal)));
                        km.Set("weightedMode", MutableNode.Scalar(YNode.MakeInt64((int)k.weightedMode)));
                        km.Set("inWeight", MutableNode.Scalar(YNode.MakeFloat(k.inWeight)));
                        km.Set("outWeight", MutableNode.Scalar(YNode.MakeFloat(k.outWeight)));
                        keys.Items.Add(km);
                    }
                }
                m.Set("m_Curve", keys);
                m.Set("m_PreInfinity", MutableNode.Scalar(YNode.MakeInt64(BuiltinLayout.Infinity(curve?.preWrapMode ?? WrapMode.ClampForever))));
                m.Set("m_PostInfinity", MutableNode.Scalar(YNode.MakeInt64(BuiltinLayout.Infinity(curve?.postWrapMode ?? WrapMode.ClampForever))));
                m.Set("m_RotationOrder", MutableNode.Scalar(YNode.MakeInt64(curve?.m_RotationOrder ?? 4)));
                return m;
            }

            MutableMap WriteGradient(Gradient gradient)
            {
                var g = gradient ?? new Gradient();
                var m = new MutableMap(BuiltinLayout.GradientSlots * 3 + 5);
                m.Set("serializedVersion", MutableNode.Scalar(YNode.MakeInt64(2)));
                for (int i = 0; i < BuiltinLayout.GradientSlots; i++)
                    m.Set(BuiltinLayout.GradientKeyNames[i], WriteValue(g.RawKeyAt(i), typeof(Color), Shape.Color, null, Shape.Unsupported, 1));
                for (int i = 0; i < BuiltinLayout.GradientSlots; i++)
                    m.Set(BuiltinLayout.GradientCTimeNames[i], MutableNode.Scalar(YNode.MakeInt64(g.RawColorTimeAt(i))));
                for (int i = 0; i < BuiltinLayout.GradientSlots; i++)
                    m.Set(BuiltinLayout.GradientATimeNames[i], MutableNode.Scalar(YNode.MakeInt64(g.RawAlphaTimeAt(i))));
                m.Set("m_Mode", MutableNode.Scalar(YNode.MakeInt64((int)g.mode)));
                m.Set("m_ColorSpace", MutableNode.Scalar(YNode.MakeInt64((int)g.colorSpace)));
                m.Set("m_NumColorKeys", MutableNode.Scalar(YNode.MakeInt64(g.ColorKeyCount)));
                m.Set("m_NumAlphaKeys", MutableNode.Scalar(YNode.MakeInt64(g.AlphaKeyCount)));
                return m;
            }
        }

        // ------------------------------------------------------------------ path applier (mirrors crates/unbound-scene/src/path.rs)

        static class MutablePath
        {
            enum StepKind { Key, Index, Size, ManagedReference }

            readonly struct Step
            {
                internal readonly StepKind Kind;
                internal readonly string Key;
                internal readonly int Index;
                internal readonly long Rid;
                internal Step(string key) { Kind = StepKind.Key; Key = key; Index = 0; Rid = 0; }
                internal Step(int index) { Kind = StepKind.Index; Key = null; Index = index; Rid = 0; }
                internal Step(StepKind kind, long rid) { Kind = kind; Key = null; Index = 0; Rid = rid; }
            }

            static List<Step> Parse(string path)
            {
                var steps = new List<Step>(4);
                var parts = path.Split('.');
                for (int i = 0; i < parts.Length; i++)
                {
                    string part = parts[i];
                    if (part == "Array")
                    {
                        if (++i >= parts.Length) return null;
                        string next = parts[i];
                        if (next == "size")
                        {
                            if (i + 1 < parts.Length) return null;
                            steps.Add(new Step(StepKind.Size, 0));
                        }
                        else if (next.StartsWith("data[", StringComparison.Ordinal) && next.EndsWith(']')
                            && int.TryParse(next.AsSpan(5, next.Length - 6), NumberStyles.Integer, CultureInfo.InvariantCulture, out int idx)
                            && idx >= 0)
                        {
                            steps.Add(new Step(idx));
                        }
                        else return null;
                    }
                    else if (part.StartsWith("managedReferences[", StringComparison.Ordinal) && part.EndsWith(']')
                        && long.TryParse(part.AsSpan(18, part.Length - 19), NumberStyles.Integer, CultureInfo.InvariantCulture, out long rid))
                    {
                        steps.Add(new Step(StepKind.ManagedReference, rid));
                    }
                    else
                    {
                        steps.Add(new Step(part));
                    }
                }
                return steps;
            }

            internal static MutableNode Get(MutableNode root, string path)
            {
                var steps = Parse(path);
                if (steps == null) return null;
                MutableNode cur = root;
                for (int i = 0; i < steps.Count; i++)
                {
                    var s = steps[i];
                    switch (s.Kind)
                    {
                        case StepKind.Size:
                            return null;
                        case StepKind.Key:
                            cur = cur is MutableMap map ? map.Get(s.Key) : null;
                            break;
                        case StepKind.Index:
                            cur = cur is MutableSeq seq && (uint)s.Index < (uint)seq.Items.Count ? seq.Items[s.Index] : null;
                            break;
                        case StepKind.ManagedReference:
                            cur = FindManagedData(cur as MutableMap, s.Rid);
                            break;
                    }
                    if (cur == null) return null;
                }
                return cur;
            }

            internal static bool Set(MutableMap root, string path, YNode opVal) =>
                SetInner(root, path, opVal, createSeqs: false);

            internal static bool SetCreatingSeqs(MutableMap root, string path, YNode opVal) =>
                SetInner(root, path, opVal, createSeqs: true);

            static bool SetInner(MutableMap root, string path, YNode opVal, bool createSeqs)
            {
                if (!path.Contains('.') && path != "Array" && !path.StartsWith("managedReferences[", StringComparison.Ordinal))
                {
                    var existing = root.Get(path);
                    root.Set(path, CoerceOpValue(existing, opVal));
                    return true;
                }
                var steps = Parse(path);
                if (steps == null || steps.Count == 0) return false;

                int sizeValue = -1;
                if (steps[steps.Count - 1].Kind == StepKind.Size)
                {
                    long parsed = opVal.AsLong(-1);
                    if (parsed < 0 || parsed > int.MaxValue) return false;
                    sizeValue = (int)parsed;
                }

                MutableNode cur = root;
                MutableMap parentMap = null;
                string parentKey = null;
                MutableSeq parentSeq = null;
                int parentIndex = -1;

                void ReplaceCurrent(MutableNode replacement)
                {
                    if (parentMap != null) parentMap.Set(parentKey, replacement);
                    else if (parentSeq != null) parentSeq.Items[parentIndex] = replacement;
                    cur = replacement;
                }

                for (int i = 0; i < steps.Count; i++)
                {
                    bool last = i + 1 == steps.Count;
                    var step = steps[i];
                    switch (step.Kind)
                    {
                        case StepKind.Size:
                        {
                            if (!createSeqs && TryEnsureHexByteSeq(ref cur, ReplaceCurrent))
                            {
                                ResizeSeq((MutableSeq)cur, sizeValue);
                                return true;
                            }
                            if (!createSeqs && TryGetHexOps(ref cur, ReplaceCurrent, out var hexOps))
                            {
                                var op = new MutableMap(1);
                                op.Set("size", MutableNode.Scalar(YNode.MakeInt64(sizeValue)));
                                hexOps.Items.Add(op);
                                return true;
                            }
                            if (cur is not MutableSeq seq)
                            {
                                seq = new MutableSeq(sizeValue);
                                ReplaceCurrent(seq);
                            }
                            ResizeSeq(seq, sizeValue);
                            return true;
                        }
                        case StepKind.Key:
                        {
                            if (cur is not MutableMap map)
                            {
                                map = new MutableMap();
                                ReplaceCurrent(map);
                            }
                            var next = map.Get(step.Key);
                            if (next == null)
                            {
                                if (i + 1 < steps.Count && steps[i + 1].Kind == StepKind.Index)
                                {
                                    if (!createSeqs) return false;
                                    next = new MutableSeq();
                                    map.Set(step.Key, next);
                                }
                                else
                                {
                                    next = MutableNode.Null();
                                    map.Set(step.Key, next);
                                }
                            }
                            parentMap = map;
                            parentKey = step.Key;
                            parentSeq = null;
                            parentIndex = -1;
                            cur = next;
                            break;
                        }
                        case StepKind.Index:
                        {
                            if (!createSeqs && last && TryEnsureHexByteSeq(ref cur, ReplaceCurrent))
                            {
                                var byteSeq = (MutableSeq)cur;
                                if (step.Index >= byteSeq.Items.Count) return false;
                                byteSeq.Items[step.Index] = MutableNode.FromYNode(opVal);
                                return true;
                            }
                            if (!createSeqs && last && TryGetHexOps(ref cur, ReplaceCurrent, out var hexOps))
                            {
                                var op = new MutableMap(2);
                                op.Set("index", MutableNode.Scalar(YNode.MakeInt64(step.Index)));
                                op.Set("value", MutableNode.FromYNode(opVal));
                                hexOps.Items.Add(op);
                                return true;
                            }
                            if (createSeqs)
                            {
                                if (cur is not MutableSeq seq)
                                {
                                    seq = new MutableSeq(step.Index + 1);
                                    ReplaceCurrent(seq);
                                }
                                if (step.Index >= seq.Items.Count)
                                    ResizeSeq(seq, step.Index + 1);
                                parentMap = null;
                                parentKey = null;
                                parentSeq = seq;
                                parentIndex = step.Index;
                                cur = seq.Items[step.Index];
                            }
                            else
                            {
                                if (cur is not MutableSeq seq || step.Index >= seq.Items.Count)
                                    return false;
                                parentMap = null;
                                parentKey = null;
                                parentSeq = seq;
                                parentIndex = step.Index;
                                cur = seq.Items[step.Index];
                            }
                            break;
                        }
                        case StepKind.ManagedReference:
                        {
                            if (cur is not MutableMap refOwner) return false;
                            if (last) return SetManagedReference(refOwner, step.Rid, opVal);
                            var data = FindManagedData(refOwner, step.Rid);
                            if (data == null) return false;
                            parentMap = null;
                            parentKey = null;
                            parentSeq = null;
                            parentIndex = -1;
                            cur = data;
                            break;
                        }
                    }
                    if (last)
                    {
                        ReplaceCurrent(CoerceOpValue(cur, opVal));
                        return true;
                    }
                }
                return false;
            }

            static MutableNode CoerceOpValue(MutableNode existing, YNode opVal)
            {
                if (opVal.Kind == YKind.Map)
                    return MutableNode.FromYNode(opVal);
                if (existing is MutableMap existingMap && existingMap.IsObjectRefMap())
                    return MutableNode.NullRef();
                return MutableNode.FromYNode(opVal);
            }

            static void ResizeSeq(MutableSeq seq, int size)
            {
                if (size < seq.Items.Count)
                    seq.Items.RemoveRange(size, seq.Items.Count - size);
                else
                    while (seq.Items.Count < size) seq.Items.Add(MutableNode.Null());
            }

            /// <summary>Converts a `RawBytes` `byte[]` scalar produced by `YNodeSerializer` into a
            /// `MutableSeq` of byte scalars so `Array.size` and `Array.data[i]` work directly.</summary>
            static bool TryEnsureHexByteSeq(ref MutableNode cur, Action<MutableNode> replace)
            {
                if (cur is MutableScalar scalar && scalar.Node.RawBytes != null)
                {
                    var bytes = scalar.Node.RawBytes;
                    var seq = new MutableSeq(bytes.Length);
                    for (int i = 0; i < bytes.Length; i++)
                        seq.Items.Add(MutableNode.Scalar(YNode.MakeInt64(bytes[i])));
                    replace(seq);
                    return true;
                }
                return false;
            }

            static bool TryGetHexOps(ref MutableNode cur, Action<MutableNode> replace, out MutableSeq ops)
            {
                ops = null;
                if (cur is MutableMap existingMap && existingMap.Get("__unbound_hex") != null)
                {
                    ops = existingMap.Get("ops") as MutableSeq;
                    return ops != null;
                }
                if (cur is MutableScalar scalar && scalar.Node.Kind == YKind.Scalar && scalar.Node.RawBytes == null)
                {
                    string s = scalar.Node.AsString();
                    if (s.Length > 0 && (s.Length & 1) == 0 && IsHex(s))
                    {
                        var map = new MutableMap(2);
                        map.Set("__unbound_hex", MutableNode.Scalar(s));
                        ops = new MutableSeq();
                        map.Set("ops", ops);
                        replace(map);
                        return true;
                    }
                }
                return false;
            }

            static bool IsHex(string s)
            {
                for (int i = 0; i < s.Length; i++)
                {
                    char c = s[i];
                    if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F')))
                        return false;
                }
                return true;
            }

            static MutableMap FindManagedData(MutableMap owner, long rid)
            {
                if (owner?.Get("references") is not MutableMap refs) return null;
                if (refs.Get("RefIds") is MutableSeq entries)
                {
                    for (int i = 0; i < entries.Items.Count; i++)
                    {
                        if (entries.Items[i] is MutableMap entry
                            && entry.Get("rid") is MutableScalar rs && rs.Node.AsLong(long.MinValue) == rid)
                            return entry.Get("data") as MutableMap;
                    }
                    return null;
                }
                if (rid >= 0)
                {
                    string hexKey = rid.ToString("X8", CultureInfo.InvariantCulture);
                    if (refs.Get(hexKey) is MutableMap v1)
                        return v1.Get("data") as MutableMap;
                }
                return null;
            }

            static bool SetManagedReference(MutableMap owner, long rid, YNode value)
            {
                string spec = (value?.AsString() ?? "").Trim();
                if (spec.Length == 0)
                {
                    if (owner.Get("references") is not MutableMap refs) return false;
                    if (refs.Get("RefIds") is MutableSeq entries)
                    {
                        int before = entries.Items.Count;
                        entries.Items.RemoveAll(e => e is MutableMap m && m.Get("rid") is MutableScalar rs && rs.Node.AsLong(long.MinValue) == rid);
                        return entries.Items.Count != before;
                    }
                    return rid >= 0 && refs.Remove(rid.ToString("X8", CultureInfo.InvariantCulture));
                }
                int space = spec.IndexOf(' ');
                if (space <= 0) return false;
                string asm = spec.Substring(0, space);
                string fullType = spec.Substring(space + 1).TrimStart();
                if (asm.Length == 0 || fullType.Length == 0) return false;
                int prefixEnd = fullType.IndexOfAny(new[] { '/', '`', '[' });
                if (prefixEnd < 0) prefixEnd = fullType.Length;
                int lastDot = fullType.LastIndexOf('.', prefixEnd - 1);
                string ns = lastDot >= 0 ? fullType.Substring(0, lastDot) : "";
                string cls = lastDot >= 0 ? fullType.Substring(lastDot + 1) : fullType;

                if (owner.Get("references") is not MutableMap refsMap)
                {
                    refsMap = new MutableMap(2);
                    owner.Set("references", refsMap);
                }
                if (refsMap.Get("RefIds") is not MutableSeq list)
                {
                    list = new MutableSeq();
                    var v1Keys = new List<string>();
                    for (int i = 0; i < refsMap.Keys.Count; i++)
                    {
                        string k = refsMap.Keys[i];
                        if (k.Length == 8 && IsHex(k)
                            && long.TryParse(k, NumberStyles.HexNumber, CultureInfo.InvariantCulture, out long parsedRid)
                            && refsMap.Values[i] is MutableMap v1Entry
                            && v1Entry.Get("type") != null)
                        {
                            v1Entry.Set("rid", MutableNode.Scalar(YNode.MakeInt64(parsedRid)));
                            list.Items.Add(v1Entry);
                            v1Keys.Add(k);
                        }
                    }
                    for (int i = 0; i < v1Keys.Count; i++) refsMap.Remove(v1Keys[i]);
                    refsMap.Set("version", MutableNode.Scalar(YNode.MakeInt64(2)));
                    refsMap.Set("RefIds", list);
                }
                if (refsMap.Get("version") == null)
                    refsMap.Set("version", MutableNode.Scalar(YNode.MakeInt64(2)));
                var newType = new MutableMap(3);
                newType.Set("class", MutableNode.Scalar(cls));
                newType.Set("ns", MutableNode.Scalar(ns));
                newType.Set("asm", MutableNode.Scalar(asm));

                for (int i = 0; i < list.Items.Count; i++)
                {
                    if (list.Items[i] is MutableMap entry
                        && entry.Get("rid") is MutableScalar rs && rs.Node.AsLong(long.MinValue) == rid)
                    {
                        bool sameType = entry.Get("type") is MutableMap et
                            && (et.Get("class") as MutableScalar)?.Node.AsString() == cls
                            && (et.Get("ns") as MutableScalar)?.Node.AsString() == ns
                            && (et.Get("asm") as MutableScalar)?.Node.AsString() == asm;
                        entry.Set("type", newType);
                        if (!sameType || entry.Get("data") == null)
                            entry.Set("data", new MutableMap());
                        return true;
                    }
                }
                var added = new MutableMap(3);
                added.Set("rid", MutableNode.Scalar(YNode.MakeInt64(rid)));
                added.Set("type", newType);
                added.Set("data", new MutableMap());
                list.Items.Add(added);
                return true;
            }
        }
    }
}
