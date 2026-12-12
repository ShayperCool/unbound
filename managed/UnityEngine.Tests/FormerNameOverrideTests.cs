using System;
using Unbound.Runtime;
using UnityEngine.Serialization;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// A field renamed with [FormerlySerializedAs] reads its old name's value when its own name is
    /// missing, and an old name beside the current one lies over it: a prefab variant's override
    /// written before the rename (propertyPath under the old name) reaches the renamed field over
    /// the base prefab's value, as in the Unity Editor, where such overrides apply.
    /// </summary>
    public class FormerNameOverrideTests
    {
        [Serializable] public class Pair { public int a; public int b; }

        public class Asset : ScriptableObject
        {
            [FormerlySerializedAs("oldNumber")] public int number;
            [FormerlySerializedAs("oldPair")] public Pair pair;
            [FormerlySerializedAs("oldTarget")] public Asset target;
            [FormerlySerializedAs("oldList")] public int[] list;
        }

        /// <summary>A type that gives a renamed field's old name to a new field, as UGUI's
        /// ColorBlock (m_SelectedColor was m_HighlightedColor) and SpriteState do.</summary>
        public class Reused : ScriptableObject
        {
            public int m_Highlighted;
            [FormerlySerializedAs("m_Highlighted")] public int m_Selected;
            [FormerlySerializedAs("m_OldRef")] public Asset m_Ref;
        }

        static Asset Read(string yaml, IReferenceResolver resolver = null)
        {
            var asset = ScriptableObject.CreateInstance<Asset>();
            new YamlReader(resolver).ReadScriptObject(asset, TestYaml.DocumentBody(yaml));
            return asset;
        }

        [Fact]
        public void TheCurrentNameAloneIsRead()
        {
            Assert.Equal(1, Read("MonoBehaviour:\n  number: 1\n").number);
        }

        [Fact]
        public void TheOldNameAloneIsRead()
        {
            Assert.Equal(3, Read("MonoBehaviour:\n  oldNumber: 3\n").number);
        }

        [Fact]
        public void AnOldNameBesideTheCurrentOneLiesOverIt()
        {
            var asset = Read("MonoBehaviour:\n  number: 1\n  oldNumber: 2\n  pair:\n    a: 1\n    b: 2\n  oldPair:\n    b: 5\n");
            Assert.Equal(2, asset.number);
            // A composite takes the old name's members over the current name's, member by member.
            Assert.Equal(1, asset.pair.a);
            Assert.Equal(5, asset.pair.b);
        }

        /// <summary>An override of one element of a renamed array (the flattened old name holds
        /// empty elements before it) keeps the base's other elements.</summary>
        [Fact]
        public void AnOldNameElementOverrideKeepsTheOtherElements()
        {
            var body = TestYaml.DocumentBody("MonoBehaviour:\n  list:\n  - 1\n  - 2\n  - 3\n  oldList:\n  - 0\n  - 9\n");
            body.Get("oldList").Items[0] = YNode.Null;
            var asset = ScriptableObject.CreateInstance<Asset>();
            new YamlReader(null).ReadScriptObject(asset, body);
            Assert.Equal(new[] { 1, 9, 3 }, asset.list);
        }

        [Fact]
        public void AnOldNameReferenceBesideANullCurrentOneSetsTheField()
        {
            var other = ScriptableObject.CreateInstance<Asset>();
            var asset = Read("MonoBehaviour:\n  target: {fileID: 0}\n  oldTarget: {fileID: 7}\n", new OneObject { Id = 7, Object = other });
            Assert.Same(other, asset.target);
        }

        [Fact]
        public void AnOldNameThatIsAnotherFieldsNameIsNoOverride()
        {
            var reused = ScriptableObject.CreateInstance<Reused>();
            new YamlReader(null).ReadScriptObject(reused, TestYaml.DocumentBody("MonoBehaviour:\n  m_Highlighted: 1\n  m_Selected: 2\n"));
            Assert.Equal(1, reused.m_Highlighted);
            Assert.Equal(2, reused.m_Selected);
            // Without its own name the field still reads the old one (a file saved before the rename).
            new YamlReader(null).ReadScriptObject(reused, TestYaml.DocumentBody("MonoBehaviour:\n  m_Highlighted: 3\n"));
            Assert.Equal(3, reused.m_Selected);
        }

        /// <summary>A local reference override over a base reference into another asset replaces
        /// it whole (no guid of the base's left on the override's file id).</summary>
        [Fact]
        public void AReferenceOverrideReplacesTheWholeReference()
        {
            var local = ScriptableObject.CreateInstance<Asset>();
            var foreign = ScriptableObject.CreateInstance<Asset>();
            var reused = ScriptableObject.CreateInstance<Reused>();
            new YamlReader(new Refs { Local = local, Foreign = foreign }).ReadScriptObject(reused,
                TestYaml.DocumentBody("MonoBehaviour:\n  m_Ref: {fileID: 11400000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 2}\n  m_OldRef: {fileID: 7}\n"));
            Assert.Same(local, reused.m_Ref);
        }

        public class MultiFormer : ScriptableObject
        {
            [FormerlySerializedAs("oldFirst")]
            [FormerlySerializedAs("oldSecond")]
            public Asset target;
        }

        public class OtherAsset : ScriptableObject { }

        /// <summary>Within the same PrefabInstance layer, a current-name override takes
        /// precedence over stale [FormerlySerializedAs] overrides (even if the former-name
        /// entries appear later in m_Modifications or reference an incompatible type),
        /// matching Unity 6000.0.71f1.</summary>
        [Fact]
        public void SameLayerCurrentNameOverrideBeatsFormerNameOverrides()
        {
            var valid = ScriptableObject.CreateInstance<Asset>();
            var incompatible = ScriptableObject.CreateInstance<OtherAsset>();
            var host = ScriptableObject.CreateInstance<MultiFormer>();
            ulong layer1Pos0 = (1UL << 32) | 0UL;
            ulong layer1Pos1 = (1UL << 32) | 1UL;
            ulong layer1Pos2 = (1UL << 32) | 2UL;
            var body = TestYaml.DocumentBody(
                $"MonoBehaviour:\n"
                + $"  target: {{fileID: 10}}\n"
                + $"  oldFirst: {{fileID: 20}}\n"
                + $"  oldSecond: {{fileID: 20}}\n"
                + $"  {PrefabLinks.ModificationLayers}:\n"
                + $"    layer: 1\n"
                + $"    fields:\n"
                + $"      target: {layer1Pos0}\n"
                + $"      oldFirst: {layer1Pos1}\n"
                + $"      oldSecond: {layer1Pos2}\n");
            new YamlReader(new MapResolver((10, valid), (20, incompatible))).ReadScriptObject(host, body);
            Assert.Same(valid, host.target);
        }

        /// <summary>Control: when only the former name was overridden in a PrefabInstance layer
        /// over a base prefab's current-name field (layer 0), the former-name override still wins;
        /// between two former names in the same layer, the later modification wins.</summary>
        [Fact]
        public void NewerLayerFormerNameOverrideStillBeatsBaseAndEarlierLayer()
        {
            var baseVal = ScriptableObject.CreateInstance<Asset>();
            var firstFormer = ScriptableObject.CreateInstance<Asset>();
            var secondFormer = ScriptableObject.CreateInstance<Asset>();
            var host = ScriptableObject.CreateInstance<MultiFormer>();
            ulong layer1Pos0 = (1UL << 32) | 0UL;
            ulong layer1Pos1 = (1UL << 32) | 1UL;
            var body = TestYaml.DocumentBody(
                $"MonoBehaviour:\n"
                + $"  target: {{fileID: 1}}\n"
                + $"  oldFirst: {{fileID: 2}}\n"
                + $"  oldSecond: {{fileID: 3}}\n"
                + $"  {PrefabLinks.ModificationLayers}:\n"
                + $"    layer: 1\n"
                + $"    fields:\n"
                + $"      oldFirst: {layer1Pos0}\n"
                + $"      oldSecond: {layer1Pos1}\n");
            new YamlReader(new MapResolver((1, baseVal), (2, firstFormer), (3, secondFormer))).ReadScriptObject(host, body);
            Assert.Same(secondFormer, host.target);

            // Outer layer (2) current-name override beats inner layer (1) former-name override.
            var outerCurrent = ScriptableObject.CreateInstance<Asset>();
            ulong layer2Pos0 = (2UL << 32) | 0UL;
            var nestedBody = TestYaml.DocumentBody(
                $"MonoBehaviour:\n"
                + $"  target: {{fileID: 4}}\n"
                + $"  oldFirst: {{fileID: 2}}\n"
                + $"  {PrefabLinks.ModificationLayers}:\n"
                + $"    layer: 2\n"
                + $"    fields:\n"
                + $"      target: {layer2Pos0}\n"
                + $"      oldFirst: {layer1Pos0}\n");
            var host2 = ScriptableObject.CreateInstance<MultiFormer>();
            new YamlReader(new MapResolver((2, firstFormer), (4, outerCurrent))).ReadScriptObject(host2, nestedBody);
            Assert.Same(outerCurrent, host2.target);

            // Outer layer (2) former-name override beats inner layer (1) current-name override.
            var outerFormer = ScriptableObject.CreateInstance<Asset>();
            var nestedReverse = TestYaml.DocumentBody(
                $"MonoBehaviour:\n"
                + $"  target: {{fileID: 4}}\n"
                + $"  oldFirst: {{fileID: 5}}\n"
                + $"  {PrefabLinks.ModificationLayers}:\n"
                + $"    layer: 2\n"
                + $"    fields:\n"
                + $"      target: {layer1Pos0}\n"
                + $"      oldFirst: {layer2Pos0}\n");
            var host3 = ScriptableObject.CreateInstance<MultiFormer>();
            new YamlReader(new MapResolver((4, outerCurrent), (5, outerFormer))).ReadScriptObject(host3, nestedReverse);
            Assert.Same(outerFormer, host3.target);
        }

        /// <summary>Composite partial overrides resolve member by member against layer stamps.</summary>
        [Fact]
        public void CompositeOverridesResolvePerSubfieldLayer()
        {
            ulong layer1Pos0 = (1UL << 32) | 0UL;
            ulong layer1Pos1 = (1UL << 32) | 1UL;
            ulong layer1Pos2 = (1UL << 32) | 2UL;
            var asset = Read(
                $"MonoBehaviour:\n"
                + $"  pair:\n    a: 10\n    b: 2\n"
                + $"  oldPair:\n    a: 99\n    b: 5\n"
                + $"  {PrefabLinks.ModificationLayers}:\n"
                + $"    layer: 1\n"
                + $"    fields:\n"
                + $"      pair:\n        a: {layer1Pos0}\n"
                + $"      oldPair:\n        a: {layer1Pos1}\n        b: {layer1Pos2}\n");
            // pair.a overridden at layer 1 beats oldPair.a at layer 1; oldPair.b at layer 1 beats base pair.b (layer 0).
            Assert.Equal(10, asset.pair.a);
            Assert.Equal(5, asset.pair.b);
        }

        [Serializable]
        public class Entry
        {
            [FormerlySerializedAs("oldTarget")] public Asset target;
        }

        public class CompositeArrayHost : ScriptableObject
        {
            public Entry[] entries;
        }

        /// <summary>Renamed array element overrides with modification layer stamps keep untouched
        /// base elements and apply the newer-layer former-name element override.</summary>
        [Fact]
        public void StampedRenamedArrayElementOverrideAppliesOverBase()
        {
            ulong layer1Pos0 = (1UL << 32) | 0UL;
            var body = TestYaml.DocumentBody(
                $"MonoBehaviour:\n"
                + $"  list:\n  - 1\n  - 2\n  - 3\n"
                + $"  oldList:\n  - 0\n  - 9\n"
                + $"  {PrefabLinks.ModificationLayers}:\n"
                + $"    layer: 1\n"
                + $"    fields:\n"
                + $"      oldList:\n      - 0\n      - {layer1Pos0}\n");
            body.Get("oldList").Items[0] = YNode.Null;
            body.Get(PrefabLinks.ModificationLayers).Get("fields").Get("oldList").Items[0] = YNode.Null;
            var asset = ScriptableObject.CreateInstance<Asset>();
            new YamlReader(null).ReadScriptObject(asset, body);
            Assert.Equal(new[] { 1, 9, 3 }, asset.list);
        }

        /// <summary>Same-layer current-name precedence and newer-layer former-name overrides work
        /// element by element inside arrays of composites.</summary>
        [Fact]
        public void CompositeArrayElementsResolveFormerNamePrecedencePerLayer()
        {
            var baseA = ScriptableObject.CreateInstance<Asset>();
            var cur0 = ScriptableObject.CreateInstance<Asset>();
            var stale0 = ScriptableObject.CreateInstance<OtherAsset>();
            var former1 = ScriptableObject.CreateInstance<Asset>();
            ulong layer1Pos0 = (1UL << 32) | 0UL;
            ulong layer1Pos1 = (1UL << 32) | 1UL;
            ulong layer2Pos0 = (2UL << 32) | 0UL;
            var body = TestYaml.DocumentBody(
                $"MonoBehaviour:\n"
                + $"  entries:\n"
                + $"  - target: {{fileID: 10}}\n    oldTarget: {{fileID: 20}}\n"
                + $"  - target: {{fileID: 1}}\n    oldTarget: {{fileID: 30}}\n"
                + $"  {PrefabLinks.ModificationLayers}:\n"
                + $"    layer: 2\n"
                + $"    fields:\n"
                + $"      entries:\n"
                + $"      - target: {layer1Pos0}\n        oldTarget: {layer1Pos1}\n"
                + $"      - oldTarget: {layer2Pos0}\n");
            var host = ScriptableObject.CreateInstance<CompositeArrayHost>();
            new YamlReader(new MapResolver((1, baseA), (10, cur0), (20, stale0), (30, former1))).ReadScriptObject(host, body);
            Assert.Equal(2, host.entries.Length);
            Assert.Same(cur0, host.entries[0].target);
            Assert.Same(former1, host.entries[1].target);
        }

        /// <summary>ScanScriptObject (used by field-coverage scans) reads m_UnboundModificationLayers.fields
        /// consistently with ReadScriptObject so newer-layer former-name overrides are covered.</summary>
        [Fact]
        public void ScanScriptObjectUsesNestedModificationLayerFields()
        {
            ulong layer1Pos0 = (1UL << 32) | 0UL;
            var body = TestYaml.DocumentBody(
                $"MonoBehaviour:\n"
                + $"  pair:\n    a: 1\n    b: 2\n"
                + $"  oldPair:\n    b: 5\n"
                + $"  {PrefabLinks.ModificationLayers}:\n"
                + $"    layer: 1\n"
                + $"    fields:\n"
                + $"      oldPair:\n        b: {layer1Pos0}\n");
            FieldCoverage.Track(body);
            new YamlReader(null).ScanScriptObject(typeof(Asset), body);
            var paths = new System.Collections.Generic.List<string>();
            FieldCoverage.Leaves(body, "", paths);
            Assert.Contains("pair.a", paths);
            Assert.Contains("oldPair.b", paths);
        }

        sealed class MapResolver : IReferenceResolver
        {
            readonly (long Id, Object Obj)[] m_Entries;
            public MapResolver(params (long Id, Object Obj)[] entries) => m_Entries = entries;
            public Object Resolve(ObjectRef reference, Type expected)
            {
                foreach (var (id, obj) in m_Entries)
                    if (id == reference.FileId) return obj;
                return null;
            }
        }

        sealed class Refs : IReferenceResolver
        {
            public Object Local, Foreign;
            public Object Resolve(ObjectRef reference, Type expected) =>
                reference.FileId == 7 && reference.Guid == null ? Local : reference.Guid != null ? Foreign : null;
        }

        sealed class OneObject : IReferenceResolver
        {
            public long Id;
            public Object Object;
            public Object Resolve(ObjectRef reference, Type expected) => reference.FileId == Id ? Object : null;
        }
    }
}
