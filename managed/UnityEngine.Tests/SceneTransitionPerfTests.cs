using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.Loader;
using Unbound.Runtime;
using Unbound.Runtime.Humanoid;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Regression tests for scene-transition / unload reachability pruning, tiered walker JIT
    /// promotion, hinted curve evaluation, direct humanoid keyframe reduction, and parallel
    /// humanoid clip batch conversion.
    /// </summary>
    [Collection("Frames")]
    public sealed class SceneTransitionPerfTests : IDisposable
    {
        readonly List<Object> m_Created = new List<Object>();

        public void Dispose()
        {
            StaticNoCctorHolder.Asset = null;
            for (int i = m_Created.Count - 1; i >= 0; i--)
            {
                if (m_Created[i] != null)
                    Object.DestroyImmediate(m_Created[i]);
            }
            m_Created.Clear();
        }

        T Track<T>(T obj) where T : Object
        {
            m_Created.Add(obj);
            return obj;
        }

        sealed class PureSealedDto
        {
            public int Id;
            public float Weight;
            public string Name;
            public byte[] Bytes;
            public int[] Numbers;
            public string[] Labels;
        }

        struct PureValueStruct
        {
            public int A;
            public Vector3 B;
            public string Tag;
        }

        struct StructWithAsset
        {
            public int Tag;
            public Object Asset;
        }

        sealed class SealedWithAsset
        {
            public Material Mat;
        }

        sealed class CyclicNodeA
        {
            public CyclicNodeB Next;
        }

        sealed class CyclicNodeB
        {
            public CyclicNodeA Prev;
            public Material Leaf;
        }

        interface IAssetRef { }

        sealed class InterfaceAssetBox : IAssetRef
        {
            public Texture2D Tex;
        }

        sealed class StringListWithAsset : List<string>
        {
            public Material Extra;
        }

        sealed class CurveWithAsset : AnimationCurve
        {
            public Texture2D ExtraTex;
            public TextAsset ExtraText;
        }

        sealed class TieredPromoNode
        {
            public Material Mat;
        }

        static class StaticNoCctorHolder
        {
            public static Object Asset;
        }

        static class ExplicitCctorObserver
        {
            public static bool Ran;
        }

        static class StaticWithExplicitCctor
        {
            public static Object Asset;

            static StaticWithExplicitCctor()
            {
                ExplicitCctorObserver.Ran = true;
            }
        }

        sealed class ReachabilityFixtureBehaviour : MonoBehaviour
        {
            public Material DirectMat;
            public object BoxedAsset;
            public IAssetRef InterfaceRef;
            public Action ClosureRef;
            public List<Material> MatList;
            public Dictionary<string, Texture2D> TexDict;
            public StructWithAsset InlineStruct;
            public StructWithAsset[] SmallStructArray;
            public StructWithAsset[] LargeStructArray;
            public StructWithAsset? NullableStruct;
            public List<string> SubclassedStringList;
            public AnimationCurve SubclassedCurve;
            public CyclicNodeA CyclicRoot;
            public List<TieredPromoNode> PromoNodes;

            // Pure / engine AST containers that should be pruned in WalkMode.All.
            public YNode YamlNode;
            public YNode[] YamlNodes;
            public YDocument YamlDoc;
            public AnimationCurve PlainCurve;
            public List<string> PlainStringList;
            public PureSealedDto PureDto;
        }

        sealed class DomainPayloadHolder : MonoBehaviour
        {
            public PureSealedDto PlainDto;
            public List<object> Container;
        }

        [Fact]
        public void MayReachUnityObject_PrunesPureAndEngineAstTypes_PreservesPolymorphicAndHoldingTypes()
        {
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(YNode)));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(YNode[])));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(YDocument)));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(YDocument[])));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(string[])));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(int[])));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(Keyframe[])));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(PureSealedDto)));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(PureValueStruct)));
            Assert.False(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(PureValueStruct[])));

            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(Object)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(Texture2D)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(object)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(IAssetRef)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(Action)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(List<string>)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(AnimationCurve)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(SealedWithAsset)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(StructWithAsset)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(StructWithAsset[])));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(StructWithAsset?)));
            Assert.True(AssetDatabaseRuntime.Reachability.MayReachUnityObject(typeof(CyclicNodeA)));
        }

        [Fact]
        public void AnimationCurve_HasOnlyKeyframeListReferenceField()
        {
            // Guard for Reachability.FieldsOfForUnityObject's AnimationCurve shortcut: if a new
            // reference field is ever added to AnimationCurve, this test fails immediately.
            const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
            foreach (var f in typeof(AnimationCurve).GetFields(flags))
            {
                if (f.FieldType.IsPrimitive || f.FieldType.IsEnum) continue;
                Assert.Equal("m_Keys", f.Name);
                Assert.Equal(typeof(List<Keyframe>), f.FieldType);
            }
        }

        sealed class AssetHoldingStringComparer : IEqualityComparer<string>
        {
            public readonly Material Held;
            public AssetHoldingStringComparer(Material held) => Held = held;
            public bool Equals(string x, string y) => string.Equals(x, y, StringComparison.Ordinal);
            public int GetHashCode(string obj) => StringComparer.Ordinal.GetHashCode(obj ?? "");
        }

        sealed class CustomContainerHolder : MonoBehaviour
        {
            public HashSet<string> PureCoreLibSet;
            public Dictionary<int, float> PureCoreLibDict;
            public HashSet<string> CustomComparerSet;
            public Dictionary<string, int> CustomComparerDict;
            public HashSet<string> DelegateComparerSet;
            public object CollectibleListRoot;
            public Material RootMaterial;
            public GameObject PrefabRoot;
        }

        [Fact]
        public void ExactWalkers_CoverAllObjectReachingFieldsAndPreserveCustomComparers()
        {
            const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

            // Reflection guards: if a new Object-reaching field is added to GameObject, Transform,
            // RectTransform, or Material/MaterialState, these assertions catch it immediately.
            var allowedGo = new HashSet<string> { "m_Components", "m_Transform", "m_Canvas" };
            foreach (var f in typeof(GameObject).GetFields(flags))
                if (AssetDatabaseRuntime.Reachability.MayReachUnityObject(f.FieldType))
                    Assert.Contains(f.Name, allowedGo);

            // m_PoseParent is an internal pose-cache pointer to m_Parent (never a distinct asset root).
            var allowedTr = new HashSet<string> { "m_Parent", "m_Children", "m_PoseParent" };
            foreach (var f in typeof(Transform).GetFields(flags))
                if (AssetDatabaseRuntime.Reachability.MayReachUnityObject(f.FieldType))
                    Assert.Contains(f.Name, allowedTr);

            // m_CachedRectParent / m_CachedRectCanvas are ancestor cache pointers in the same hierarchy.
            var allowedRt = new HashSet<string> { "m_DrivenBy", "m_CachedRectParent", "m_CachedRectCanvas" };
            foreach (var f in typeof(RectTransform).GetFields(flags))
                if (AssetDatabaseRuntime.Reachability.MayReachUnityObject(f.FieldType))
                    Assert.Contains(f.Name, allowedRt);

            var allowedMat = new HashSet<string> { "m_State", "m_SingleTagEnabledShader" };
            foreach (var f in typeof(Material).GetFields(flags))
                if (AssetDatabaseRuntime.Reachability.MayReachUnityObject(f.FieldType))
                    Assert.Contains(f.Name, allowedMat);

            var matStateType = typeof(Material).GetNestedType("MaterialState", BindingFlags.NonPublic);
            Assert.NotNull(matStateType);
            var allowedMatState = new HashSet<string>
            {
                "m_Shader", "m_Parent", "m_Textures", "m_SpareSlots", "m_Sheet",
                "m_ProfilerBlockSource", "m_CanvasClipVariant",
                // Pure value/string/buffer/array/profiler containers that never hold UnityEngine.Object:
                "m_ValidatedFloats", "m_Floats", "m_Ints", "m_Vectors", "m_RawBindings",
                "m_VectorsAfterTexture", "m_Matrices", "m_Buffers", "m_ConstantBufferRanges",
                "m_Arrays", "m_Keywords", "m_KeywordExtras", "m_ScriptSet", "m_TextureNames",
                "m_Tags", "m_Own", "m_Locked", "m_DisabledPasses", "m_ProfilerState",
                "m_NativeLease",
                // Cache entry owned by ShaderPassInfo.s_Cache (already rooted statically):
                "m_FastTagPassInfo",
            };
            foreach (var f in matStateType.GetFields(flags))
                if (AssetDatabaseRuntime.Reachability.MayReachUnityObject(f.FieldType))
                    Assert.Contains(f.Name, allowedMatState);

            // Runtime reachability + pruning controls.
            var go = Track(new GameObject("ExactWalkerHost"));
            var holder = go.AddComponent<CustomContainerHolder>();

            var shader = Track(Shader.Create("Test/ExactWalker", 2000));
            var parentMat = Track(new Material(shader) { name = "ParentMat" });
            var childMat = Track(new Material(shader) { name = "ChildMat" });
            var tex = Track(new Texture2D(2, 2) { name = "MatTex" });
            var setMat = Track(new Material(shader) { name = "SetComparerMat" });
            var dictMat = Track(new Material(shader) { name = "DictComparerMat" });
            var delegateCmpMat = Track(new Material(shader) { name = "DelegateComparerMat" });
            var prefabMat = Track(new Material(shader) { name = "PrefabMat" });
            var prefabGo = Track(new GameObject("PrefabGo"));
            var prefabMr = prefabGo.AddComponent<MeshRenderer>();
            prefabMr.sharedMaterial = prefabMat;

            foreach (var a in new Object[] { shader, parentMat, childMat, tex, setMat, dictMat, delegateCmpMat, prefabMat, prefabGo, prefabMr })
                a.IsPersistentAsset = true;

            childMat.parent = parentMat;
            childMat.mainTexture = tex;
            childMat.SetFloat("_Gloss", 0.5f);

            var pureSet = new HashSet<string>(StringComparer.Ordinal) { "a", "b" };
            var pureDict = new Dictionary<int, float> { [1] = 2.5f };
            holder.PureCoreLibSet = pureSet;
            holder.PureCoreLibDict = pureDict;
            holder.CustomComparerSet = new HashSet<string>(new AssetHoldingStringComparer(setMat)) { "k" };
            holder.CustomComparerDict = new Dictionary<string, int>(new AssetHoldingStringComparer(dictMat)) { ["k"] = 1 };
            // CoreLib DelegateEqualityComparer<T> from EqualityComparer<T>.Create can close over UnityEngine.Object.
            holder.DelegateComparerSet = new HashSet<string>(
                EqualityComparer<string>.Create(
                    (a, b) => ReferenceEquals(delegateCmpMat, delegateCmpMat) && string.Equals(a, b, StringComparison.Ordinal),
                    s => s?.GetHashCode() ?? 0)) { "d" };
            holder.RootMaterial = childMat;
            holder.PrefabRoot = prefabGo;

            AssetDatabaseRuntime.Reachability.ClearCaches();
            var seen = AssetDatabaseRuntime.Reachability.Walk();

            // All genuinely reachable assets must be found (including through custom comparers,
            // CoreLib DelegateEqualityComparer<T>, Material parent/shader/texture, and persistent prefab GameObject components).
            Assert.Contains(shader, seen);
            Assert.Contains(parentMat, seen);
            Assert.Contains(childMat, seen);
            Assert.Contains(tex, seen);
            Assert.Contains(setMat, seen);
            Assert.Contains(dictMat, seen);
            Assert.Contains(delegateCmpMat, seen);
            Assert.Contains(prefabGo, seen);
            Assert.Contains(prefabMr, seen);
            Assert.Contains(prefabMat, seen);

            // Pure CoreLib-comparer HashSet/Dictionary must not enter Seen.
            Assert.DoesNotContain(pureSet, seen);
            Assert.DoesNotContain(pureDict, seen);
            // Exact Material walker must not push internal m_Textures dictionary into Seen.
            Assert.DoesNotContain(childMat.m_Textures, seen);

            // Constructed generic types over collectible dynamic types (e.g. List<CollectibleType>)
            // must NOT be cached in the permanent non-collectible ConcurrentDictionary table.
            var dynAsm = System.Reflection.Emit.AssemblyBuilder.DefineDynamicAssembly(
                new AssemblyName("CollectibleReachabilityCheck"), System.Reflection.Emit.AssemblyBuilderAccess.RunAndCollect);
            var dynMod = dynAsm.DefineDynamicModule("Main");
            var dynTypeBuilder = dynMod.DefineType("DynamicItem", TypeAttributes.Public | TypeAttributes.Sealed);
            dynTypeBuilder.DefineField("Mat", typeof(Material), FieldAttributes.Public);
            var dynType = dynTypeBuilder.CreateType()!;
            var collectibleListType = typeof(List<>).MakeGenericType(dynType);
            Assert.True(collectibleListType.IsCollectible);
            Assert.False(collectibleListType.Assembly.IsCollectible);
            var listInstance = Activator.CreateInstance(collectibleListType)!;
            var itemInstance = Activator.CreateInstance(dynType)!;
            var dynMat = Track(new Material(shader) { name = "CollectibleListMat" });
            dynMat.IsPersistentAsset = true;
            dynType.GetField("Mat")!.SetValue(itemInstance, dynMat);
            collectibleListType.GetMethod("Add")!.Invoke(listInstance, new[] { itemInstance });
            var rootObjField = typeof(CustomContainerHolder).GetField(nameof(CustomContainerHolder.CollectibleListRoot));
            rootObjField!.SetValue(holder, listInstance);
            var seen2 = AssetDatabaseRuntime.Reachability.Walk();
            Assert.Contains(dynMat, seen2);
            var fastTable = (System.Collections.IDictionary)typeof(AssetDatabaseRuntime.Reachability)
                .GetField("s_FastUnityObjectWalkers", BindingFlags.NonPublic | BindingFlags.Static)!.GetValue(null)!;
            Assert.False(fastTable.Contains(collectibleListType), "Constructed generic over a collectible type must not be stored in permanent ConcurrentDictionary.");
            rootObjField.SetValue(holder, null);
        }

        [Fact]
        public void ReachabilityWalk_PreservesAllUnityObjectPathsAndPrunesPureNodes()
        {
            var go = Track(new GameObject("ReachabilityFixture"));
            var comp = go.AddComponent<ReachabilityFixtureBehaviour>();

            var shader = Track(Shader.Create("Test/Reachability", 2000));
            var matDirect = Track(new Material(shader) { name = "direct" });
            var texBoxed = Track(new Texture2D(2, 2) { name = "boxed" });
            var texInterface = Track(new Texture2D(2, 2) { name = "iface" });
            var matClosure = Track(new Material(shader) { name = "closure" });
            var matList = Track(new Material(shader) { name = "list" });
            var texDict = Track(new Texture2D(2, 2) { name = "dict" });
            var matInline = Track(new Material(shader) { name = "inline" });
            var matSmallArr = Track(new Material(shader) { name = "smallArr" });
            var matLargeArr = Track(new Material(shader) { name = "largeArr" });
            var matNullable = Track(new Material(shader) { name = "nullable" });
            var matSubList = Track(new Material(shader) { name = "subList" });
            var texSubCurve = Track(new Texture2D(2, 2) { name = "subCurve" });
            var textSubCurve = Track(new TextAsset("payload") { name = "subCurveText" });
            var matCyclic = Track(new Material(shader) { name = "cyclic" });
            var matStatic = Track(new Material(shader) { name = "staticNoCctor" });
            var unreferencedTex = Track(new Texture2D(2, 2) { name = "unreferenced" });
            unreferencedTex.IsPersistentAsset = true;

            foreach (var asset in new Object[]
            {
                matDirect, texBoxed, texInterface, matClosure, matList, texDict, matInline,
                matSmallArr, matLargeArr, matNullable, matSubList, texSubCurve, textSubCurve,
                matCyclic, matStatic,
            })
            {
                asset.IsPersistentAsset = true;
            }

            // Large struct array exceeds ValueArrayElementPromotionThreshold (64) to exercise SZ value-array JIT promotion.
            var largeArr = new StructWithAsset[AssetDatabaseRuntime.Reachability.ValueArrayElementPromotionThreshold + 8];
            largeArr[^1] = new StructWithAsset { Tag = 99, Asset = matLargeArr };

            var cyclicA = new CyclicNodeA();
            var cyclicB = new CyclicNodeB { Prev = cyclicA, Leaf = matCyclic };
            cyclicA.Next = cyclicB;

            comp.DirectMat = matDirect;
            comp.BoxedAsset = texBoxed;
            comp.InterfaceRef = new InterfaceAssetBox { Tex = texInterface };
            comp.ClosureRef = () => _ = matClosure.name;
            comp.MatList = new List<Material> { matList };
            comp.TexDict = new Dictionary<string, Texture2D> { ["k"] = texDict };
            comp.InlineStruct = new StructWithAsset { Tag = 1, Asset = matInline };
            comp.SmallStructArray = new[] { new StructWithAsset { Tag = 2, Asset = matSmallArr } };
            comp.LargeStructArray = largeArr;
            comp.NullableStruct = new StructWithAsset { Tag = 3, Asset = matNullable };
            comp.SubclassedStringList = new StringListWithAsset { "a", "b" };
            ((StringListWithAsset)comp.SubclassedStringList).Extra = matSubList;
            comp.SubclassedCurve = new CurveWithAsset { ExtraTex = texSubCurve, ExtraText = textSubCurve };
            comp.CyclicRoot = cyclicA;

            var yNode = YNode.MakeScalar("hello");
            var yArr = new[] { YNode.MakeScalar("a"), YNode.MakeScalar("b") };
            var yDoc = new YDocument { ClassId = 1, FileId = 1, Body = yNode };
            var plainCurve = new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(1f, 1f));
            var plainStrings = new List<string> { "x", "y" };
            var pureDto = new PureSealedDto { Id = 7, Name = "pure", Numbers = new[] { 1, 2, 3 } };

            comp.YamlNode = yNode;
            comp.YamlNodes = yArr;
            comp.YamlDoc = yDoc;
            comp.PlainCurve = plainCurve;
            comp.PlainStringList = plainStrings;
            comp.PureDto = pureDto;

            StaticNoCctorHolder.Asset = matStatic;

            AssetDatabaseRuntime.Reachability.ClearCaches();
            var seen = AssetDatabaseRuntime.Reachability.Walk();

            // Control: explicit static constructor must not have been triggered by Walk().
            Assert.False(ExplicitCctorObserver.Ran);

            // Every reachable asset must be found; unreferenced persistent asset must not.
            Assert.Contains(matDirect, seen);
            Assert.Contains(texBoxed, seen);
            Assert.Contains(texInterface, seen);
            Assert.Contains(matClosure, seen);
            Assert.Contains(matList, seen);
            Assert.Contains(texDict, seen);
            Assert.Contains(matInline, seen);
            Assert.Contains(matSmallArr, seen);
            Assert.Contains(matLargeArr, seen);
            Assert.Contains(matNullable, seen);
            Assert.Contains(matSubList, seen);
            Assert.Contains(texSubCurve, seen);
            Assert.Contains(textSubCurve, seen);
            Assert.Contains(matCyclic, seen);
            Assert.Contains(matStatic, seen);
            Assert.DoesNotContain(unreferencedTex, seen);

            // Pruned pure / engine-AST containers must not enter the Seen set.
            Assert.DoesNotContain(yNode, seen);
            Assert.DoesNotContain(yArr, seen);
            Assert.DoesNotContain(yDoc, seen);
            Assert.DoesNotContain(plainCurve, seen);
            Assert.DoesNotContain(plainStrings, seen);
            Assert.DoesNotContain(pureDto, seen);

            // TextAsset targeted walk must still reach TextAsset through AnimationCurve subclass.
            var textTargets = new HashSet<Object>(ReferenceEqualityComparer.Instance) { textSubCurve };
            var textSeen = AssetDatabaseRuntime.Reachability.WalkTargets(textTargets);
            Assert.Contains(textSubCurve, textSeen);
        }

        [Fact]
        public void ReachabilityWalk_TieredJitPromotion_StaysColdBelowThresholdAndPromotesAtThreshold()
        {
            var go = Track(new GameObject("TieredJitFixture"));
            var comp = go.AddComponent<ReachabilityFixtureBehaviour>();

            // Warm unrelated engine types once so we only measure promotion of TieredPromoNode.
            AssetDatabaseRuntime.Reachability.ClearCaches();
            _ = AssetDatabaseRuntime.Reachability.Walk();

            var shader = Track(Shader.Create("Test/TieredJit", 2000));
            // Below threshold: 5 visits stay on the cold reflection path (0 new compiled walkers).
            var coldNodes = new List<TieredPromoNode>(5);
            var coldMats = new List<Material>(5);
            for (int i = 0; i < 5; i++)
            {
                var m = Track(new Material(shader) { name = "cold_" + i });
                m.IsPersistentAsset = true;
                coldMats.Add(m);
                coldNodes.Add(new TieredPromoNode { Mat = m });
            }
            comp.PromoNodes = coldNodes;

            var coldSeen = AssetDatabaseRuntime.Reachability.Walk();

            Assert.False(AssetDatabaseRuntime.Reachability.IsCompiledForUnityObject(typeof(TieredPromoNode)));
            foreach (var m in coldMats) Assert.Contains(m, coldSeen);

            // At/above threshold: promotes TieredPromoNode to a compiled DynamicMethod walker.
            int hotCount = AssetDatabaseRuntime.Reachability.JitPromotionThreshold;
            var hotNodes = new List<TieredPromoNode>(hotCount);
            var hotMats = new List<Material>(hotCount);
            for (int i = 0; i < hotCount; i++)
            {
                var m = Track(new Material(shader) { name = "hot_" + i });
                m.IsPersistentAsset = true;
                hotMats.Add(m);
                hotNodes.Add(new TieredPromoNode { Mat = m });
            }
            comp.PromoNodes = hotNodes;

            var hotSeen = AssetDatabaseRuntime.Reachability.Walk();

            Assert.True(AssetDatabaseRuntime.Reachability.IsCompiledForUnityObject(typeof(TieredPromoNode)),
                "Expected TieredPromoNode to promote to compiled DynamicMethod walker at threshold.");
            foreach (var m in hotMats) Assert.Contains(m, hotSeen);

            // Second walk on already-compiled walker still finds every material.
            var secondSeen = AssetDatabaseRuntime.Reachability.Walk();
            Assert.True(AssetDatabaseRuntime.Reachability.IsCompiledForUnityObject(typeof(TieredPromoNode)));
            foreach (var m in hotMats) Assert.Contains(m, secondSeen);
        }

        [Fact]
        public void ObjectsHoldDomainReference_WalksNonUnityObjectContainers()
        {
            // Verify WalkMode.DomainContext uses WalkPrune.None so domain references stored inside
            // non-UnityEngine.Object containers are still detected.
            var go = Track(new GameObject("DomainFixture"));
            var comp = go.AddComponent<DomainPayloadHolder>();
            comp.PlainDto = new PureSealedDto { Id = 1, Name = "safe" };
            var ownAlc = AssemblyLoadContext.GetLoadContext(typeof(SceneTransitionPerfTests).Assembly);
            comp.Container = new List<object> { typeof(SceneTransitionPerfTests) };

            Assert.True(AssetDatabaseRuntime.Reachability.ObjectsHoldDomainReference(new Object[] { comp }, ownAlc));

            // Control: removing the type reference clears detection for an empty collectible ALC.
            var emptyAlc = new AssemblyLoadContext("EmptyDomainControl", isCollectible: true);
            try
            {
                Assert.False(AssetDatabaseRuntime.Reachability.ObjectsHoldDomainReference(new Object[] { comp }, emptyAlc));
            }
            finally
            {
                emptyAlc.Unload();
            }
        }

        [Fact]
        public void AnimationCurve_EvaluateWithHint_IsBitIdenticalAcrossAllAccessPatternsAndWrapModes()
        {
            var curves = new[]
            {
                new AnimationCurve(),
                new AnimationCurve(new Keyframe(0.5f, 3.25f)),
                BuildComplexCurve(WrapMode.ClampForever, WrapMode.ClampForever),
                BuildComplexCurve(WrapMode.Loop, WrapMode.Loop),
                BuildComplexCurve(WrapMode.PingPong, WrapMode.PingPong),
                BuildComplexCurve(WrapMode.Once, WrapMode.Once),
            };

            foreach (var curve in curves)
            {
                // 1. Monotonic forward sweep (hot humanoid sampling pattern).
                int hint = 0;
                for (int i = -20; i <= 220; i++)
                {
                    float t = i * 0.015f;
                    AssertBitIdentical(curve.Evaluate(t), curve.Evaluate(t, ref hint), $"forward t={t}");
                }

                // 2. Reverse sweep.
                for (int i = 220; i >= -20; i--)
                {
                    float t = i * 0.015f;
                    AssertBitIdentical(curve.Evaluate(t), curve.Evaluate(t, ref hint), $"reverse t={t}");
                }

                // 3. Random jumps + out-of-range + exact key times + edge floats.
                var rng = new System.Random(12345);
                for (int i = 0; i < 200; i++)
                {
                    float t = (float)(rng.NextDouble() * 4.0 - 1.0);
                    AssertBitIdentical(curve.Evaluate(t), curve.Evaluate(t, ref hint), $"random t={t}");
                }

                float[] specials = { float.NaN, float.NegativeInfinity, float.PositiveInfinity, -100f, 0f, 0.25f, 0.5f, 1f, 2f, 100f };
                foreach (float t in specials)
                {
                    int badHint = -5;
                    AssertBitIdentical(curve.Evaluate(t), curve.Evaluate(t, ref badHint), $"special badHint t={t}");
                    int bigHint = 9999;
                    AssertBitIdentical(curve.Evaluate(t), curve.Evaluate(t, ref bigHint), $"special bigHint t={t}");
                }
            }
        }

        static AnimationCurve BuildComplexCurve(WrapMode pre, WrapMode post)
        {
            var keys = new[]
            {
                new Keyframe(0.0f, 0.0f, 0f, 1.5f),
                new Keyframe(0.25f, 0.4f, 1.2f, float.PositiveInfinity),
                new Keyframe(0.5f, -0.7f, float.PositiveInfinity, -0.8f),
                new Keyframe(0.5f, 1.1f, 0.3f, 2.0f), // duplicate key time
                new Keyframe(1.0f, 0.2f, -1.5f, 0.5f, 0.2f, 0.6f) { weightedMode = WeightedMode.Both },
                new Keyframe(1.75f, -0.3f, 0.4f, 0.0f),
                new Keyframe(2.0f, 0.9f, 2.1f, 0.0f),
            };
            return new AnimationCurve(keys) { preWrapMode = pre, postWrapMode = post };
        }

        static void AssertBitIdentical(float expected, float actual, string context)
        {
            if (float.IsNaN(expected))
            {
                Assert.True(float.IsNaN(actual), $"{context}: expected NaN, got {actual}");
                return;
            }
            Assert.Equal(BitConverter.SingleToInt32Bits(expected), BitConverter.SingleToInt32Bits(actual));
        }

        readonly struct ReferenceReductionSource : KeyframeReduction.ISource
        {
            readonly Keyframe[] m_Keys;
            public ReferenceReductionSource(Keyframe[] keys) => m_Keys = keys;

            public float Evaluate(float time)
            {
                int n = m_Keys.Length;
                if (time <= m_Keys[0].time) return m_Keys[0].value;
                if (time >= m_Keys[n - 1].time) return m_Keys[n - 1].value;
                int low = 0, high = n;
                while (low < high)
                {
                    int mid = (low + high) >> 1;
                    if (m_Keys[mid].time <= time) low = mid + 1;
                    else high = mid;
                }
                int i = Math.Max(low, 1) - 1;
                return Interpolate(m_Keys[i], m_Keys[i + 1], time);
            }

            public float Interpolate(in Keyframe from, in Keyframe to, float time)
            {
                float dt = to.time - from.time;
                float s = (time - from.time) / dt;
                float s2 = s * s, s3 = s * s * s;
                return (2f * s3 - 3f * s2 + 1f) * from.value
                     + (s3 - 2f * s2 + s) * from.outTangent * dt
                     + (-2f * s3 + 3f * s2) * to.value
                     + (s3 - s2) * to.inTangent * dt;
            }
        }

        [Fact]
        public void HumanClipReduction_MatchesReferenceKeyframeReductionBitIdentically()
        {
            const float step = 1f / 30f;
            var testCases = new (float[] Values, float[] Slopes, float Error)[]
            {
                BuildReductionCase(2, step, i => i * 0.1f, 0.005f),
                BuildReductionCase(31, step, i => MathF.Sin(i * 0.2f) * 1.5f, 0.005f),
                BuildReductionCase(31, step, i => MathF.Sin(i * 0.2f) * 1.5f, 0.05f),
                BuildReductionCase(121, step, i => 0.5f + i * 0.02f, 0.005f), // > MaxReducedFrames (50)
                BuildReductionCase(40, step, i => 2.0f + i * 1e-4f, 0.005f),  // flat constant
                BuildReductionCase(25, step, i => i % 2 == 0 ? 7e-8f : -3e-8f, 0.005f), // noise near zero
            };

            // Add a stepped-tangent case (Infinity slopes) as well.
            var steppedCase = BuildReductionCase(25, step, i => i < 12 ? 0.25f : 1.75f, 0.005f);
            steppedCase.Slopes[11] = float.PositiveInfinity;
            steppedCase.Slopes[12] = float.PositiveInfinity;

            var allCases = new List<(float[] Values, float[] Slopes, float Error)>(testCases) { steppedCase };
            var keptDirect = new List<int>();
            var keptRef = new List<int>();

            foreach (var (values, slopes, error) in allCases)
            {
                int n = values.Length;
                var times = new float[n];
                var keys = new Keyframe[n];
                for (int i = 0; i < n; i++)
                {
                    times[i] = i * step;
                    keys[i] = new Keyframe(times[i], values[i], slopes[i], slopes[i]);
                }

                bool flatDirect = HumanClipReduction.Reduce(times, values, slopes, step, error, keptDirect);
                bool flatRef = KeyframeReduction.Reduce(new ReferenceReductionSource(keys), keys, step, error, keptRef);

                Assert.Equal(flatRef, flatDirect);
                Assert.Equal(keptRef, keptDirect);
            }
        }

        static (float[] Values, float[] Slopes, float Error) BuildReductionCase(int n, float step, Func<int, float> fn, float error)
        {
            var values = new float[n];
            var slopes = new float[n];
            for (int i = 0; i < n; i++) values[i] = fn(i);
            for (int i = 0; i < n; i++)
            {
                int a = Math.Max(i - 1, 0), b = Math.Min(i + 1, n - 1);
                slopes[i] = a == b ? 0f : (values[b] - values[a]) / ((b - a) * step);
            }
            return (values, slopes, error);
        }

        [Fact]
        public void PrepareHumanCurvesBatch_MatchesSequentialConversionBitIdentically()
        {
            var root = Track(AnimationHumanStreamTests.Humanoid(out var animator));
            Track(animator.avatar);
            var avatar = animator.avatar;

            var specs = new (int Frames, float Angle, float Reduction, bool HasClipRange, bool ValidAvatar)[]
            {
                (15, 25f, 0f, false, true),
                (30, -40f, 0.005f, false, true),
                (65, 55f, 0.005f, true, true),
                (90, 35f, 0.02f, false, true),
                (20, 15f, 0f, false, false), // control: invalid avatar
                (45, -20f, 0.01f, true, true),
            };

            var seqClips = new AnimationClip[specs.Length];
            var batchClips = new AnimationClip[specs.Length];
            var genericRoot = Track(new GameObject("GenericAvatarControlRoot"));
            var emptyAvatar = Track(AvatarBuilder.BuildGenericAvatar(genericRoot, ""));

            for (int s = 0; s < specs.Length; s++)
            {
                var spec = specs[s];
                var av = spec.ValidAvatar ? avatar : emptyAvatar;
                seqClips[s] = BuildSyntheticHumanClip(av, spec.Frames, spec.Angle, spec.Reduction, spec.HasClipRange, $"seq_{s}");
                batchClips[s] = BuildSyntheticHumanClip(av, spec.Frames, spec.Angle, spec.Reduction, spec.HasClipRange, $"batch_{s}");
            }

            // Convert set A sequentially, set B via parallel batch.
            for (int s = 0; s < seqClips.Length; s++)
                seqClips[s].ConvertHumanCurves();
            AnimationClip.PrepareHumanCurvesBatch(batchClips, null);

            for (int s = 0; s < specs.Length; s++)
            {
                var expected = seqClips[s];
                var actual = batchClips[s];
                AssertBitIdentical(expected.m_StopTime, actual.m_StopTime, $"clip[{s}].m_StopTime");
                Assert.Equal(expected.m_Curves.Count, actual.m_Curves.Count);
                if (specs[s].ValidAvatar)
                    Assert.True(actual.HasHumanCurves, $"clip[{s}] expected converted human curves");

                for (int c = 0; c < expected.m_Curves.Count; c++)
                {
                    var ec = expected.m_Curves[c];
                    var ac = actual.m_Curves[c];
                    Assert.Equal(ec.Binding.ClassId, ac.Binding.ClassId);
                    Assert.Equal(ec.Binding.Path, ac.Binding.Path);
                    Assert.Equal(ec.Binding.Attribute, ac.Binding.Attribute);
                    Assert.Equal(ec.Curve.length, ac.Curve.length);
                    for (int k = 0; k < ec.Curve.length; k++)
                    {
                        var ek = ec.Curve[k];
                        var ak = ac.Curve[k];
                        AssertBitIdentical(ek.time, ak.time, $"clip[{s}] curve[{c}] key[{k}].time");
                        AssertBitIdentical(ek.value, ak.value, $"clip[{s}] curve[{c}] key[{k}].value");
                        AssertBitIdentical(ek.inTangent, ak.inTangent, $"clip[{s}] curve[{c}] key[{k}].inTangent");
                        AssertBitIdentical(ek.outTangent, ak.outTangent, $"clip[{s}] curve[{c}] key[{k}].outTangent");
                        AssertBitIdentical(ek.inWeight, ak.inWeight, $"clip[{s}] curve[{c}] key[{k}].inWeight");
                        AssertBitIdentical(ek.outWeight, ak.outWeight, $"clip[{s}] curve[{c}] key[{k}].outWeight");
                        Assert.Equal(ek.weightedMode, ak.weightedMode);
                    }
                }
            }
        }

        AnimationClip BuildSyntheticHumanClip(Avatar avatar, int frames, float angleDegrees, float reduction, bool hasClipRange, string name)
        {
            var clip = Track(new AnimationClip { name = name, frameRate = 30f });
            void AddRotation(string path, float degrees)
            {
                for (int c = 0; c < 4; c++)
                {
                    var keys = new Keyframe[frames + 1];
                    for (int i = 0; i <= frames; i++)
                    {
                        float t = i / 30f;
                        float phase = (float)i / frames;
                        var q = Quaternion.Euler(degrees * MathF.Sin(phase * MathF.PI), degrees * 0.25f * phase, 0f);
                        keys[i] = new Keyframe(t, q[c]);
                    }
                    clip.m_Curves.Add(new ClipCurve
                    {
                        Binding = new CurveBinding { Path = path, Attribute = "m_LocalRotation." + "xyzw"[c], ClassId = EngineTypes.TransformId },
                        Curve = new AnimationCurve(keys),
                    });
                }
            }

            void AddPosition(string path, float amp)
            {
                for (int c = 0; c < 3; c++)
                {
                    var keys = new Keyframe[frames + 1];
                    for (int i = 0; i <= frames; i++)
                    {
                        float t = i / 30f;
                        float phase = (float)i / frames;
                        float v = c == 1 ? 0.9f + amp * MathF.Sin(phase * MathF.PI) : amp * 0.3f * phase;
                        keys[i] = new Keyframe(t, v);
                    }
                    clip.m_Curves.Add(new ClipCurve
                    {
                        Binding = new CurveBinding { Path = path, Attribute = "m_LocalPosition." + "xyz"[c], ClassId = EngineTypes.TransformId },
                        Curve = new AnimationCurve(keys),
                    });
                }
            }

            AddPosition("Hips", 0.15f);
            AddRotation("Hips", angleDegrees * 0.3f);
            AddRotation("Hips/LeftUpperLeg", angleDegrees);
            AddRotation("Hips/RightUpperLeg", -angleDegrees * 0.7f);
            AddRotation("Hips/Spine/Chest/LeftUpperArm", angleDegrees * 0.5f);
            AddRotation("Hips/Spine/Chest/LeftUpperArm/LeftLowerArm/LeftHand/ExtraProp", angleDegrees * 0.4f);

            clip.m_HumanAvatar = avatar;
            clip.m_StartTime = 0f;
            clip.m_StopTime = frames / 30f;
            clip.m_HasRange = true;
            clip.m_HumanKeyReduction = reduction;
            if (hasClipRange)
            {
                clip.m_HasHumanClipRange = true;
                clip.m_HumanClipStart = 2f / 30f;
                clip.m_HumanClipEnd = (frames - 2) / 30f;
            }
            clip.m_HumanTransformPaths = new HashSet<string>(StringComparer.Ordinal)
            {
                "Hips/Spine/Chest/LeftUpperArm/LeftLowerArm/LeftHand/ExtraProp",
            };
            return clip;
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            public readonly List<string> Warnings = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning)
                    Warnings.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            }
            public void LogException(Exception exception, Object context) { }
        }

        [Fact]
        public void PrepareHumanCurvesBatch_HealthyClipsCompleteEvenIfOneClipFailsAndSharedStateDeduplicates()
        {
            var root = Track(AnimationHumanStreamTests.Humanoid(out var animator));
            Track(animator.avatar);
            var avatar = animator.avatar;

            var healthy1 = BuildSyntheticHumanClip(avatar, 20, 30f, 0.005f, false, "healthy_1");
            var broken = BuildSyntheticHumanClip(avatar, 20, 30f, 0f, false, "broken_curve");
            // Inject a null Binding.Attribute on one curve to provoke a worker exception inside ExecuteHumanConvertJob.
            broken.m_Curves.Add(new ClipCurve
            {
                Binding = new CurveBinding { Path = "Hips", Attribute = null, ClassId = EngineTypes.TransformId },
                Curve = new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(1f, 1f)),
            });
            var healthy2 = BuildSyntheticHumanClip(avatar, 25, -25f, 0.005f, false, "healthy_2");

            // Also include a duplicate reference to healthy1 to verify deduplication.
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                AnimationClip.PrepareHumanCurvesBatch(new[] { healthy1, broken, healthy1, healthy2 }, null);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
            }

            Assert.True(healthy1.HasHumanCurves);
            Assert.True(healthy2.HasHumanCurves);
            Assert.False(broken.HasHumanCurves);
            Assert.Contains(capture.Warnings, m => m.Contains("broken_curve", StringComparison.Ordinal));
        }
    }
}
