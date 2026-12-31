using System;
using System.Collections.Generic;
using System.Text;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>Regression tests for Unity 6000.0 inline <c>[Serializable]</c> depth-limit
    /// enforcement (10 levels), direct self-reference truncation, cyclic collection handling,
    /// and <c>[SerializeReference]</c> cycle preservation in <see cref="UnityYamlWriter"/>.</summary>
    public sealed class UnityYamlWriterDepthAndCycleTests : IDisposable
    {
        readonly List<Object> m_Owned = new();

        T Own<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i] != null && !m_Owned[i].m_Destroyed)
                    Object.DestroyImmediate(m_Owned[i]);
        }

        static YText WriteAndParseBody(Object obj)
        {
            var sb = new StringBuilder();
            sb.Append("MonoBehaviour:\n");
            var ids = new Dictionary<Object, long>(ReferenceEqualityComparer.Instance) { [obj] = 1 };
            var writer = new UnityYamlWriter.Writer(sb, ids);
            writer.ScriptBody(obj);
            var parsed = UnityYamlText.ParseTopLevel(sb.ToString());
            Assert.NotNull(parsed);
            Assert.Equal(YKind.Map, parsed.Kind);
            Assert.Single(parsed.Values);
            return parsed.Values[0];
        }

        [Serializable]
        sealed class DirectSelfNode
        {
            public int id;
            public DirectSelfNode next;
        }

        [Serializable]
        sealed class OnlySelfNode
        {
            public OnlySelfNode self;
        }

        sealed class DirectSelfHolder : ScriptableObject
        {
            public DirectSelfNode nullField;
            public DirectSelfNode cyclicField;
            public OnlySelfNode onlySelf;
            public int trailingSentinel;
        }

        [Fact]
        public void DirectSelfReferentialSerializableClass_TruncatesWithoutStackOverflow()
        {
            var holder = Own(ScriptableObject.CreateInstance<DirectSelfHolder>());
            holder.nullField = null;
            var cyclic = new DirectSelfNode { id = 42 };
            cyclic.next = cyclic;
            holder.cyclicField = cyclic;
            holder.onlySelf = new OnlySelfNode();
            holder.onlySelf.self = holder.onlySelf;
            holder.trailingSentinel = 99;

            var body = WriteAndParseBody(holder);

            var nullMap = body.Get("nullField");
            Assert.NotNull(nullMap);
            Assert.Equal(YKind.Map, nullMap.Kind);
            Assert.Equal("0", nullMap.Get("id")?.Raw);
            Assert.Null(nullMap.Get("next"));

            var cyclicMap = body.Get("cyclicField");
            Assert.NotNull(cyclicMap);
            Assert.Equal("42", cyclicMap.Get("id")?.Raw);
            Assert.Null(cyclicMap.Get("next"));

            // Composite whose only serialized member is a direct self-reference emits valid empty map `{}`.
            var onlySelfMap = body.Get("onlySelf");
            Assert.NotNull(onlySelfMap);
            Assert.Equal(YKind.Map, onlySelfMap.Kind);
            Assert.Empty(onlySelfMap.Keys);

            Assert.Equal("99", body.Get("trailingSentinel")?.Raw);
        }

        [Serializable]
        sealed class MutualA
        {
            public int tagA;
            public MutualB b;
        }

        [Serializable]
        sealed class MutualB
        {
            public int tagB;
            public MutualA a;
        }

        sealed class MutualCycleHolder : ScriptableObject
        {
            public MutualA rootNull;
            public MutualA rootCyclic;
            public int after;
        }

        [Fact]
        public void MutuallyRecursiveSerializableClasses_StopAtDepthLimit10()
        {
            var holder = Own(ScriptableObject.CreateInstance<MutualCycleHolder>());
            holder.rootNull = null;
            var a = new MutualA { tagA = 7 };
            var b = new MutualB { tagB = 13, a = a };
            a.b = b;
            holder.rootCyclic = a;
            holder.after = 123;

            var body = WriteAndParseBody(holder);
            Assert.Equal("123", body.Get("after")?.Raw);

            // Walk down rootCyclic and verify exact depth = MaxSerializationDepth (10 composite levels).
            int depth = 0;
            var cur = body.Get("rootCyclic");
            while (cur != null)
            {
                depth++;
                if (depth % 2 == 1)
                {
                    Assert.Equal("7", cur.Get("tagA")?.Raw);
                    cur = cur.Get("b");
                }
                else
                {
                    Assert.Equal("13", cur.Get("tagB")?.Raw);
                    cur = cur.Get("a");
                }
            }
            Assert.Equal(UnityYamlWriter.Writer.MaxSerializationDepth, depth);
        }

        [Serializable]
        sealed class TreeNode
        {
            public int id;
            public List<TreeNode> children = new();
        }

        sealed class TreeHolder : ScriptableObject
        {
            public TreeNode finiteRoot;
            public TreeNode cyclicRoot;
        }

        [Fact]
        public void SelfReferentialCompositeList_PreservesFiniteTreeAndCapsCyclicList()
        {
            var holder = Own(ScriptableObject.CreateInstance<TreeHolder>());
            holder.finiteRoot = new TreeNode
            {
                id = 1,
                children = new List<TreeNode>
                {
                    new TreeNode
                    {
                        id = 2,
                        children = new List<TreeNode> { new TreeNode { id = 3 } },
                    },
                },
            };
            var cyclic = new TreeNode { id = 10 };
            cyclic.children.Add(cyclic);
            holder.cyclicRoot = cyclic;

            var body = WriteAndParseBody(holder);

            // Positive control: finite 3-level tree is preserved completely.
            var n1 = body.Get("finiteRoot");
            Assert.Equal("1", n1?.Get("id")?.Raw);
            var n2 = n1?.Get("children")?.Items[0];
            Assert.Equal("2", n2?.Get("id")?.Raw);
            var n3 = n2?.Get("children")?.Items[0];
            Assert.Equal("3", n3?.Get("id")?.Raw);
            Assert.Empty(n3?.Get("children")?.Items ?? new List<YText>());

            // Cyclic list terminates cleanly at MaxSerializationDepth (10).
            int depth = 0;
            var cur = body.Get("cyclicRoot");
            while (cur != null)
            {
                depth++;
                Assert.Equal("10", cur.Get("id")?.Raw);
                var kids = cur.Get("children");
                cur = kids != null && kids.Items.Count > 0 ? kids.Items[0] : null;
            }
            Assert.Equal(UnityYamlWriter.Writer.MaxSerializationDepth, depth);
        }

        [Serializable] sealed class Depth12 { public int v = 12; }
        [Serializable] sealed class Depth11 { public int v = 11; public Depth12 next = new(); }
        [Serializable] sealed class Depth10 { public int v = 10; public Depth11 next = new(); }
        [Serializable] sealed class Depth09 { public int v = 9; public Depth10 next = new(); }
        [Serializable] sealed class Depth08 { public int v = 8; public Depth09 next = new(); }
        [Serializable] sealed class Depth07 { public int v = 7; public Depth08 next = new(); }
        [Serializable] sealed class Depth06 { public int v = 6; public Depth07 next = new(); }
        [Serializable] sealed class Depth05 { public int v = 5; public Depth06 next = new(); }
        [Serializable] sealed class Depth04 { public int v = 4; public Depth05 next = new(); }
        [Serializable] sealed class Depth03 { public int v = 3; public Depth04 next = new(); }
        [Serializable] sealed class Depth02 { public int v = 2; public Depth03 next = new(); }
        [Serializable] sealed class Depth01 { public int v = 1; public Depth02 next = new(); }

        sealed class DepthBoundaryHolder : ScriptableObject
        {
            public Depth01 root = new();
        }

        [Fact]
        public void DistinctNestedChain_SerializesThroughDepth10AndTruncatesDepth11()
        {
            var holder = Own(ScriptableObject.CreateInstance<DepthBoundaryHolder>());
            var body = WriteAndParseBody(holder);

            var cur = body.Get("root");
            for (int level = 1; level <= 10; level++)
            {
                Assert.NotNull(cur);
                Assert.Equal(level.ToString(), cur.Get("v")?.Raw);
                if (level < 10)
                    cur = cur.Get("next");
                else
                    Assert.Null(cur.Get("next"));
            }
        }

        [Serializable]
        sealed class ManagedRefNode
        {
            public string label;
            [SerializeReference] public ManagedRefNode next;
            [SerializeReference] public List<ManagedRefNode> links = new();
            public DirectSelfNode inlineSelf;
        }

        sealed class ManagedRefCycleHolder : ScriptableObject
        {
            [SerializeReference] public ManagedRefNode head;
        }

        [Fact]
        public void SerializeReferenceCycle_PreservesSharedRidsAndInlineDepthReset()
        {
            var holder = Own(ScriptableObject.CreateInstance<ManagedRefCycleHolder>());
            var first = new ManagedRefNode { label = "A", inlineSelf = new DirectSelfNode { id = 1 } };
            var second = new ManagedRefNode { label = "B", inlineSelf = new DirectSelfNode { id = 2 } };
            first.next = second;
            second.next = first;
            first.links.Add(first);
            first.links.Add(second);
            holder.head = first;

            var body = WriteAndParseBody(holder);

            var headRid = body.Get("head")?.Get("rid")?.Raw;
            Assert.False(string.IsNullOrEmpty(headRid));

            var refIds = body.Get("references")?.Get("RefIds");
            Assert.NotNull(refIds);
            Assert.Equal(2, refIds.Items.Count);

            var byRid = new Dictionary<string, YText>(StringComparer.Ordinal);
            foreach (var item in refIds.Items)
                byRid[item.Get("rid").Raw] = item.Get("data");

            var dataA = byRid[headRid];
            Assert.Equal("A", dataA.Get("label")?.Raw);
            var ridB = dataA.Get("next")?.Get("rid")?.Raw;
            Assert.NotEqual(headRid, ridB);
            Assert.True(byRid.ContainsKey(ridB));

            var dataB = byRid[ridB];
            Assert.Equal("B", dataB.Get("label")?.Raw);
            Assert.Equal(headRid, dataB.Get("next")?.Get("rid")?.Raw);

            // Inline self-ref inside a [SerializeReference] object is truncated safely while preserving scalar id.
            Assert.Equal("1", dataA.Get("inlineSelf")?.Get("id")?.Raw);
            Assert.Null(dataA.Get("inlineSelf")?.Get("next"));
            Assert.Equal("2", dataB.Get("inlineSelf")?.Get("id")?.Raw);
            Assert.Null(dataB.Get("inlineSelf")?.Get("next"));
        }
    }
}
