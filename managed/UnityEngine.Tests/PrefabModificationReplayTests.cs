using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.Tests;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public class PrefabModificationReplayTests
    {
        [Serializable]
        public struct EncodedNode
        {
            public string Name;
            public int Entry;
            public string Data;
        }

        [Serializable]
        public struct CustomSerializationData
        {
            public int SerializedFormat;
            public byte[] SerializedBytes;
            public List<Object> ReferencedUnityObjects;
            public List<EncodedNode> SerializationNodes;
        }

        /// <summary>
        /// Synthetic <see cref="ISerializationCallbackReceiver"/> mirroring Unity Editor vs Play
        /// format selection: writes node entries (<c>SerializedFormat = 2</c>, <c>Entry = 6</c>)
        /// when <see cref="Application.isPlaying"/> is <c>false</c>, and binary format
        /// (<c>SerializedFormat = 0</c>, empty nodes) when <c>true</c>.
        /// </summary>
        public sealed class NodeFormatCallbackBehaviour : MonoBehaviour, ISerializationCallbackReceiver
        {
            [SerializeField]
            public CustomSerializationData serializationData;

            [NonSerialized] public bool SawInvalidEntry;
            [NonSerialized] public bool SawSelfNullInCallback;
            [NonSerialized] public bool SawPlayingInBeforeSerialize;
            [NonSerialized] public int ValidNodeCount;
            [NonSerialized] public string FirstNodeName;

            public void OnBeforeSerialize()
            {
                if (this == null)
                {
                    SawSelfNullInCallback = true;
                    return;
                }
                if (Application.isPlaying)
                {
                    SawPlayingInBeforeSerialize = true;
                    serializationData.SerializedFormat = 0;
                    serializationData.SerializedBytes = new byte[] { 1, 2, 3 };
                    serializationData.SerializationNodes = new List<EncodedNode>();
                }
                else
                {
                    serializationData.SerializedFormat = 2;
                    serializationData.SerializedBytes = Array.Empty<byte>();
                    serializationData.SerializationNodes = new List<EncodedNode>
                    {
                        new EncodedNode { Name = "itemsByVariant", Entry = 6, Data = "ok" },
                    };
                }
            }

            public void OnAfterDeserialize()
            {
                if (this == null)
                {
                    SawSelfNullInCallback = true;
                    return;
                }
                SawInvalidEntry = false;
                ValidNodeCount = 0;
                FirstNodeName = null;
                if (serializationData.SerializedFormat == 2 && serializationData.SerializationNodes != null)
                {
                    for (int i = 0; i < serializationData.SerializationNodes.Count; i++)
                    {
                        var n = serializationData.SerializationNodes[i];
                        if (n.Entry == 0)
                            SawInvalidEntry = true;
                        else
                            ValidNodeCount++;
                    }
                    if (serializationData.SerializationNodes.Count > 0)
                        FirstNodeName = serializationData.SerializationNodes[0].Name;
                }
            }
        }

        [Serializable]
        public sealed class DefaultConfig
        {
            public string Label = "FromCtor";
            public int[] Scores = new[] { 10, 20, 30 };
        }

        public sealed class CtorDefaultNestedBehaviour : MonoBehaviour
        {
            public DefaultConfig Config = new DefaultConfig();
            public Object LinkedAsset;
        }

        const string CallbackScriptGuid = "11112222333344445555666677770001";
        const string CtorScriptGuid = "11112222333344445555666677770002";

        static IDisposable RegisterScript(string guid, Type type)
        {
            var field = typeof(GameDomain).GetField("s_ScriptsByGuid", BindingFlags.Static | BindingFlags.NonPublic);
            var map = (Dictionary<string, Type>)field!.GetValue(null)!;
            map[guid] = type;
            return new ActionScope(() => map.Remove(guid));
        }

        sealed class ActionScope : IDisposable
        {
            readonly Action m_Dispose;
            public ActionScope(Action dispose) => m_Dispose = dispose;
            public void Dispose() => m_Dispose();
        }

        static List<YDocument> BuildReplayPrefabDocs(
            string scriptGuid,
            YNode baseMap,
            (string Path, YNode Value)[][] replayLayers,
            string bodyExtraYaml = "")
        {
            string yaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
  m_Layer: 0
  m_Name: Host
  m_TagString: Untagged
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!114 &102
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {scriptGuid}, type: 3}}
{bodyExtraYaml}";

            var docs = UnityYaml.Parse(yaml);
            var mbDoc = docs.Find(d => d.FileId == 102L)!;
            var layerNodes = new YNode[replayLayers.Length];
            for (int l = 0; l < replayLayers.Length; l++)
            {
                var ops = replayLayers[l];
                var opNodes = new YNode[ops.Length];
                for (int i = 0; i < ops.Length; i++)
                {
                    opNodes[i] = new YNode
                    {
                        Kind = YKind.Seq,
                        Items = new[]
                        {
                            new YNode { Kind = YKind.Scalar, Scalar = ops[i].Path },
                            ops[i].Value,
                        },
                    };
                }
                layerNodes[l] = new YNode { Kind = YKind.Seq, Items = opNodes };
            }
            var modLayersNode = new YNode
            {
                Kind = YKind.Map,
                Keys = new[] { "base", "replay" },
                Values = new[]
                {
                    baseMap ?? new YNode { Kind = YKind.Map, Keys = Array.Empty<string>(), Values = Array.Empty<YNode>() },
                    new YNode { Kind = YKind.Seq, Items = layerNodes },
                },
            };
            var oldBody = mbDoc.Body;
            var keys = new string[oldBody.Keys.Length + 1];
            var vals = new YNode[oldBody.Values.Length + 1];
            Array.Copy(oldBody.Keys, keys, oldBody.Keys.Length);
            Array.Copy(oldBody.Values, vals, oldBody.Values.Length);
            keys[oldBody.Keys.Length] = PrefabLinks.ModificationLayers;
            vals[oldBody.Values.Length] = modLayersNode;
            mbDoc.Body = new YNode { Kind = YKind.Map, Keys = keys, Values = vals };
            return docs;
        }

        static YNode Scalar(string s) => new YNode { Kind = YKind.Scalar, Scalar = s };

        static YNode ObjRef(long fileId) => new YNode
        {
            Kind = YKind.Map,
            Keys = new[] { "fileID" },
            Values = new[] { YNode.MakeInt64(fileId) },
        };

        /// <summary>
        /// Verifies Unity 6000.0.71f1 behavior: when a source prefab omits <c>SerializationNodes</c>
        /// (or stores binary format) and a PrefabInstance overrides <c>SerializedFormat=2</c>,
        /// <c>SerializedBytes.Array.size=0</c>, and <c>SerializationNodes.Array.size=1</c> without
        /// overriding element 0 fields, replay invokes <c>OnBeforeSerialize()</c> in edit mode
        /// (<c>Application.isPlaying == false</c>) so element 0 keeps <c>Entry=6</c> instead of
        /// default-initializing to <c>Entry=0</c>.
        /// </summary>
        [Fact]
        public void Replay_RunsOnBeforeSerializeInEditMode_PreservesNodeEntryWithoutWarnings()
        {
            using var _reg = RegisterScript(CallbackScriptGuid, typeof(NodeFormatCallbackBehaviour));

            // Source prefab stored old binary format with no SerializationNodes;
            // PrefabInstance switches format to Nodes (2) and asserts size=1 without touching [0].
            var baseMap = UnityYaml.Parse(
                "--- !u!114 &1\nMonoBehaviour:\n  serializationData:\n    SerializedFormat: 0\n    SerializedBytes: 0a0b\n")[0].Body;
            var docs = BuildReplayPrefabDocs(
                CallbackScriptGuid,
                baseMap,
                new[]
                {
                    new[]
                    {
                        ("serializationData.SerializedFormat", Scalar("2")),
                        ("serializationData.SerializedBytes.Array.size", Scalar("0")),
                        ("serializationData.SerializationNodes.Array.size", Scalar("1")),
                    },
                },
                bodyExtraYaml:
                    "  serializationData:\n"
                    + "    SerializedFormat: 2\n"
                    + "    SerializedBytes: []\n"
                    + "    SerializationNodes:\n"
                    + "    - {}\n");

            var logs = new List<string>();
            Application.LogCallback onLog = (msg, _, _) => logs.Add(msg);
            Application.logMessageReceived += onLog;
            LoadedFile loaded = null;
            try
            {
                // Control: ensure we are actually in Play mode when loading so this test proves
                // Application.isPlaying is forced false during PrefabModificationReplay.
                Assert.True(Application.isPlaying);

                loaded = ObjectGraphBuilder.Build(
                    docs,
                    "Assets/Prefabs/ReplayCallback.prefab",
                    "aaaa0000000000000000000000000010",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    scene: null);

                var mb = Assert.IsType<NodeFormatCallbackBehaviour>(loaded.Objects[102]);
                Assert.False(mb.SawInvalidEntry, "SerializationNodes[0].Entry must not be default 0");
                Assert.False(mb.SawSelfNullInCallback, "scratch instance must not evaluate equal to null");
                Assert.False(mb.SawPlayingInBeforeSerialize, "replay must run with Application.isPlaying == false");
                Assert.Equal(2, mb.serializationData.SerializedFormat);
                Assert.Empty(mb.serializationData.SerializedBytes);
                Assert.Equal(1, mb.ValidNodeCount);
                Assert.Equal("itemsByVariant", mb.FirstNodeName);
                Assert.DoesNotContain(logs, m => m.Contains("using the 'new' keyword", StringComparison.Ordinal));
            }
            finally
            {
                Application.logMessageReceived -= onLog;
                if (loaded != null)
                {
                    foreach (var obj in loaded.Objects.Values)
                        obj?.MarkDestroyed();
                }
            }
        }

        /// <summary>
        /// Verifies multi-layer replay when source prefab omits the entire field, inner layer sets
        /// <c>Array.size</c>, and outer layer overrides a sub-field of element 0 (preserving the
        /// untouched <c>Entry=6</c> populated by <c>OnBeforeSerialize</c>).
        /// </summary>
        [Fact]
        public void Replay_MultiLayerNestedOverrides_PreservesUntouchedSubfields()
        {
            using var _reg = RegisterScript(CallbackScriptGuid, typeof(NodeFormatCallbackBehaviour));

            var docs = BuildReplayPrefabDocs(
                CallbackScriptGuid,
                baseMap: null,
                new[]
                {
                    new[]
                    {
                        ("serializationData.SerializedFormat", Scalar("2")),
                        ("serializationData.SerializationNodes.Array.size", Scalar("1")),
                    },
                    new[]
                    {
                        ("serializationData.SerializationNodes.Array.data[0].Data", Scalar("overridden")),
                    },
                },
                bodyExtraYaml:
                    "  serializationData:\n"
                    + "    SerializedFormat: 2\n"
                    + "    SerializationNodes:\n"
                    + "    - Data: overridden\n");

            LoadedFile loaded = null;
            try
            {
                loaded = ObjectGraphBuilder.Build(
                    docs,
                    "Assets/Prefabs/NestedReplay.prefab",
                    "aaaa0000000000000000000000000011",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    scene: null);

                var mb = Assert.IsType<NodeFormatCallbackBehaviour>(loaded.Objects[102]);
                Assert.False(mb.SawInvalidEntry);
                Assert.Single(mb.serializationData.SerializationNodes);
                Assert.Equal(6, mb.serializationData.SerializationNodes[0].Entry);
                Assert.Equal("itemsByVariant", mb.serializationData.SerializationNodes[0].Name);
                Assert.Equal("overridden", mb.serializationData.SerializationNodes[0].Data);
            }
            finally
            {
                if (loaded != null)
                {
                    foreach (var obj in loaded.Objects.Values)
                        obj?.MarkDestroyed();
                }
            }
        }

        /// <summary>
        /// Verifies C# field/constructor defaults are materialized before applying an absent nested
        /// <c>Array.size</c> override even on a MonoBehaviour that does NOT implement
        /// <see cref="ISerializationCallbackReceiver"/> (matching Unity 6000.0.71f1 Case 1/5).
        /// </summary>
        [Fact]
        public void Replay_AbsentNestedField_MaterializesCtorDefaultsAndObjectRef()
        {
            using var _reg = RegisterScript(CtorScriptGuid, typeof(CtorDefaultNestedBehaviour));

            // Base prefab YAML omits `Config` completely; PrefabInstance shrinks `Config.Scores`
            // from C# ctor default [10, 20, 30] to size 2 and overrides `LinkedAsset` to {fileID: 100}.
            var docs = BuildReplayPrefabDocs(
                CtorScriptGuid,
                baseMap: null,
                new[]
                {
                    new[]
                    {
                        ("Config.Scores.Array.size", Scalar("2")),
                        ("LinkedAsset", ObjRef(100)),
                    },
                },
                bodyExtraYaml:
                    "  Config:\n"
                    + "    Scores:\n"
                    + "    - 0\n"
                    + "    - 0\n"
                    + "  LinkedAsset: {fileID: 100}\n");

            LoadedFile loaded = null;
            try
            {
                loaded = ObjectGraphBuilder.Build(
                    docs,
                    "Assets/Prefabs/CtorDefaults.prefab",
                    "aaaa0000000000000000000000000012",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    scene: null);

                var mb = Assert.IsType<CtorDefaultNestedBehaviour>(loaded.Objects[102]);
                Assert.NotNull(mb.Config);
                Assert.Equal("FromCtor", mb.Config.Label);
                Assert.Equal(new[] { 10, 20 }, mb.Config.Scores);
                Assert.Same(loaded.Objects[100], mb.LinkedAsset);
            }
            finally
            {
                if (loaded != null)
                {
                    foreach (var obj in loaded.Objects.Values)
                        obj?.MarkDestroyed();
                }
            }
        }

        /// <summary>
        /// Verifies standalone build baking: <see cref="BuildDocumentValidator.FilterSerializationCallbackScripts"/>
        /// detects <see cref="ISerializationCallbackReceiver"/> scripts without <c>OnValidate</c>,
        /// and <see cref="BuildDocumentValidator.ValidateDocuments"/> emits a YAML patch baking the
        /// replayed <c>SerializationNodes</c> so standalone players load valid nodes without runtime replay.
        /// </summary>
        [Fact]
        public void BuildDocumentValidator_BakesReplayedSerializationNodesForStandaloneBuilds()
        {
            using var _reg = RegisterScript(CallbackScriptGuid, typeof(NodeFormatCallbackBehaviour));

            var matches = BuildDocumentValidator.FilterSerializationCallbackScripts(new[]
            {
                (CallbackScriptGuid, 11500000L),
                (CtorScriptGuid, 11500000L),
            });
            Assert.Single(matches);
            Assert.Equal(CallbackScriptGuid, matches[0].Guid);

            var baseMap = UnityYaml.Parse(
                "--- !u!114 &1\nMonoBehaviour:\n  serializationData:\n    SerializedFormat: 0\n    SerializedBytes: 0a0b\n")[0].Body;
            var docs = BuildReplayPrefabDocs(
                CallbackScriptGuid,
                baseMap,
                new[]
                {
                    new[]
                    {
                        ("serializationData.SerializedFormat", Scalar("2")),
                        ("serializationData.SerializedBytes.Array.size", Scalar("0")),
                        ("serializationData.SerializationNodes.Array.size", Scalar("1")),
                    },
                },
                bodyExtraYaml:
                    "  serializationData:\n"
                    + "    SerializedFormat: 2\n"
                    + "    SerializedBytes: []\n"
                    + "    SerializationNodes:\n"
                    + "    - {}\n");

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            try
            {
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                var patches = BuildDocumentValidator.ValidateDocuments(
                    docs,
                    "prefab",
                    "aaaa0000000000000000000000000013",
                    "Assets/Prefabs/BakedReplay.prefab");

                Assert.Single(patches);
                Assert.Equal(102L, patches[0].FileId);
                Assert.Contains("serializationData:", patches[0].FieldsYaml);
                Assert.Contains("Name: itemsByVariant", patches[0].FieldsYaml);
                Assert.Contains("Entry: 6", patches[0].FieldsYaml);
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
            }
        }

        [Serializable]
        public class ManagedRefBase
        {
            public string Label;
        }

        [Serializable]
        public class GenericRefBox<T> : ManagedRefBase
        {
            public T Payload;
        }

        [Serializable]
        public class PlainRefPayload : ManagedRefBase
        {
            public int Code;
        }

        public sealed class TwoManagedRefsBehaviour : MonoBehaviour
        {
            [SerializeReference] public ManagedRefBase FieldA = new GenericRefBox<int> { Label = "GenA", Payload = 42 };
            [SerializeReference] public ManagedRefBase FieldB = new PlainRefPayload { Label = "KeepB", Code = 77 };
        }

        [Serializable]
        public sealed class SelfRefWrapper
        {
            public Object Owner;
            public int Tag = 1;
        }

        public sealed class CurveGradientSelfRefBehaviour : MonoBehaviour, ISerializationCallbackReceiver
        {
            public AnimationCurve Curve = new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(1f, 2f))
            {
                preWrapMode = WrapMode.Loop,
                postWrapMode = WrapMode.PingPong,
                m_RotationOrder = 2,
            };
            public Gradient Grad;
            public SelfRefWrapper Wrapper = new SelfRefWrapper();

            public CurveGradientSelfRefBehaviour()
            {
                Grad = new Gradient { mode = GradientMode.Blend, colorSpace = ColorSpace.Linear };
                Grad.SetKeys(
                    new[] { new GradientColorKey(new Color(0.2f, 0.4f, 0.6f, 1f), 0f), new GradientColorKey(new Color(0.8f, 0.1f, 0.3f, 1f), 1f) },
                    new[] { new GradientAlphaKey(0.15f, 0f), new GradientAlphaKey(0.55f, 0.5f), new GradientAlphaKey(0.85f, 1f) });
            }

            public void OnBeforeSerialize()
            {
                Wrapper ??= new SelfRefWrapper();
                Wrapper.Owner = this;
            }

            public void OnAfterDeserialize() { }
        }

        public sealed class FormerNameCollisionBehaviour : MonoBehaviour, ISerializationCallbackReceiver
        {
            public int oldName = 10;
            [UnityEngine.Serialization.FormerlySerializedAs("oldName")]
            public int newName = 20;

            public void OnBeforeSerialize() { }
            public void OnAfterDeserialize() { }
        }

        [Fact]
        public void Replay_SerializeReference_PreservesUntouchedFieldAndGenericTypeArgs()
        {
            const string scriptGuid = "f0000000000000000000000000000010";
            using var _reg = RegisterScript(scriptGuid, typeof(TwoManagedRefsBehaviour));

            // Base prefab has both managed references; PrefabInstance touches only FieldA's rid
            // (re-pointing it to rid 1001) without touching managedReferences[...]. Untouched
            // FieldB must stay intact and closed generic GenericRefBox<int> must preserve type args.
            string asm = typeof(TwoManagedRefsBehaviour).Assembly.GetName().Name;
            string ns = typeof(TwoManagedRefsBehaviour).Namespace;
            string baseYaml =
                "--- !u!114 &1\n"
                + "MonoBehaviour:\n"
                + "  FieldA:\n"
                + "    rid: 1001\n"
                + "  FieldB:\n"
                + "    rid: 1002\n"
                + "  references:\n"
                + "    version: 2\n"
                + "    RefIds:\n"
                + "    - rid: 1001\n"
                + "      type: {class: 'PrefabModificationReplayTests/GenericRefBox`1[[System.Int32, System.Private.CoreLib]]', ns: " + ns + ", asm: " + asm + "}\n"
                + "      data:\n"
                + "        Label: FromBaseGen\n"
                + "        Payload: 99\n"
                + "    - rid: 1002\n"
                + "      type: {class: PrefabModificationReplayTests/PlainRefPayload, ns: " + ns + ", asm: " + asm + "}\n"
                + "      data:\n"
                + "        Label: FromBaseB\n"
                + "        Code: 123\n";
            var baseMap = UnityYaml.Parse(baseYaml)[0].Body;
            var docs = BuildReplayPrefabDocs(
                scriptGuid,
                baseMap,
                new[]
                {
                    new[]
                    {
                        ("FieldA.rid", Scalar("1001")),
                    },
                },
                bodyExtraYaml: "  FieldA:\n    rid: 1001\n  FieldB:\n    rid: 1002\n");

            LoadedFile loaded = null;
            try
            {
                loaded = ObjectGraphBuilder.Build(
                    docs,
                    "Assets/Prefabs/TwoRefsReplay.prefab",
                    "aaaa0000000000000000000000000020",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    scene: null);

                var mb = Assert.IsType<TwoManagedRefsBehaviour>(loaded.Objects[102]);
                var genA = Assert.IsType<GenericRefBox<int>>(mb.FieldA);
                Assert.Equal("FromBaseGen", genA.Label);
                Assert.Equal(99, genA.Payload);

                var plainB = Assert.IsType<PlainRefPayload>(mb.FieldB);
                Assert.Equal("FromBaseB", plainB.Label);
                Assert.Equal(123, plainB.Code);
            }
            finally
            {
                if (loaded != null)
                    foreach (var obj in loaded.Objects.Values) obj?.MarkDestroyed();
            }
        }

        [Fact]
        public void Replay_AnimationCurveGradientAndSelfRef_PreservesWrapModesAlphasColorSpaceAndTargetIdentity()
        {
            const string scriptGuid = "f0000000000000000000000000000011";
            using var _reg = RegisterScript(scriptGuid, typeof(CurveGradientSelfRefBehaviour));

            // Base omits Curve, Grad, Wrapper so replay materializes them from C# defaults + OnBeforeSerialize.
            var docs = BuildReplayPrefabDocs(
                scriptGuid,
                baseMap: null,
                new[]
                {
                    new[]
                    {
                        ("Curve.m_Curve.Array.data[1].value", Scalar("5")),
                        ("Grad.m_Mode", Scalar("1")),
                        ("Wrapper.Tag", Scalar("43")),
                    },
                },
                bodyExtraYaml: "  Wrapper:\n    Tag: 43\n");

            LoadedFile loaded = null;
            try
            {
                loaded = ObjectGraphBuilder.Build(
                    docs,
                    "Assets/Prefabs/CurveGradReplay.prefab",
                    "aaaa0000000000000000000000000021",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    scene: null);

                var mb = Assert.IsType<CurveGradientSelfRefBehaviour>(loaded.Objects[102]);
                Assert.Equal(WrapMode.Loop, mb.Curve.preWrapMode);
                Assert.Equal(WrapMode.PingPong, mb.Curve.postWrapMode);
                Assert.Equal(2, mb.Curve.m_RotationOrder);
                Assert.Equal(5f, mb.Curve[1].value);

                Assert.Equal(GradientMode.Fixed, mb.Grad.mode);
                Assert.Equal(ColorSpace.Linear, mb.Grad.colorSpace);
                Assert.Equal(3, mb.Grad.alphaKeys.Length);
                Assert.InRange(mb.Grad.alphaKeys[0].alpha, 0.14f, 0.16f);
                Assert.InRange(mb.Grad.alphaKeys[1].alpha, 0.54f, 0.56f);
                Assert.InRange(mb.Grad.alphaKeys[2].alpha, 0.84f, 0.86f);

                Assert.NotNull(mb.Wrapper);
                Assert.Equal(43, mb.Wrapper.Tag);
                Assert.Same(mb, mb.Wrapper.Owner);
            }
            finally
            {
                if (loaded != null)
                    foreach (var obj in loaded.Objects.Values) obj?.MarkDestroyed();
            }
        }

        [Fact]
        public void Replay_FormerNameCollidingWithCurrentMember_DoesNotShadowCurrentField()
        {
            const string scriptGuid = "f0000000000000000000000000000012";
            using var _reg = RegisterScript(scriptGuid, typeof(FormerNameCollisionBehaviour));

            var baseMap = UnityYaml.Parse("--- !u!114 &1\nMonoBehaviour:\n  oldName: 11\n")[0].Body;
            var docs = BuildReplayPrefabDocs(
                scriptGuid,
                baseMap,
                new[]
                {
                    new[]
                    {
                        ("oldName", Scalar("99")),
                    },
                },
                bodyExtraYaml: "  oldName: 99\n");

            LoadedFile loaded = null;
            try
            {
                loaded = ObjectGraphBuilder.Build(
                    docs,
                    "Assets/Prefabs/FormerCollisionReplay.prefab",
                    "aaaa0000000000000000000000000022",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    scene: null);

                var mb = Assert.IsType<FormerNameCollisionBehaviour>(loaded.Objects[102]);
                Assert.Equal(99, mb.oldName);
                // Because `newName` is absent from YAML and has [FormerlySerializedAs("oldName")],
                // Unity falls back to `oldName` (99) instead of shadowing it with stale C# default 20.
                Assert.Equal(99, mb.newName);
            }
            finally
            {
                if (loaded != null)
                    foreach (var obj in loaded.Objects.Values) obj?.MarkDestroyed();
            }
        }

        [Fact]
        public void Replay_AbsentSubFieldUnderExistingRootStruct_MaterializesCtorDefaultArray()
        {
            using var _reg = RegisterScript(CtorScriptGuid, typeof(CtorDefaultNestedBehaviour));

            // Base prefab already has `Config: { Label: FromBase }`, so root key `Config` exists,
            // but `Config.Scores` is absent from `base`. Replay must still trigger and materialize
            // C# default `[10, 20, 30]` before applying `Config.Scores.Array.size = 2`.
            var baseMap = UnityYaml.Parse(
                "--- !u!114 &1\nMonoBehaviour:\n  Config:\n    Label: FromBase\n")[0].Body;
            var docs = BuildReplayPrefabDocs(
                CtorScriptGuid,
                baseMap,
                new[]
                {
                    new[]
                    {
                        ("Config.Scores.Array.size", Scalar("2")),
                    },
                },
                bodyExtraYaml: "  Config:\n    Label: FromBase\n    Scores:\n    - 0\n    - 0\n");

            LoadedFile loaded = null;
            try
            {
                loaded = ObjectGraphBuilder.Build(
                    docs,
                    "Assets/Prefabs/SubAbsentReplay.prefab",
                    "aaaa0000000000000000000000000023",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    scene: null);

                var mb = Assert.IsType<CtorDefaultNestedBehaviour>(loaded.Objects[102]);
                Assert.NotNull(mb.Config);
                Assert.Equal("FromBase", mb.Config.Label);
                Assert.Equal(new[] { 10, 20 }, mb.Config.Scores);
            }
            finally
            {
                if (loaded != null)
                    foreach (var obj in loaded.Objects.Values) obj?.MarkDestroyed();
            }
        }

        [Fact]
        public void Replay_V1HexManagedReferences_MigratesExistingEntriesWhenAddingNewRef()
        {
            const string scriptGuid = "f0000000000000000000000000000013";
            using var _reg = RegisterScript(scriptGuid, typeof(TwoManagedRefsBehaviour));

            string asm = typeof(TwoManagedRefsBehaviour).Assembly.GetName().Name;
            string ns = typeof(TwoManagedRefsBehaviour).Namespace;
            string baseYaml =
                "--- !u!114 &1\n"
                + "MonoBehaviour:\n"
                + "  FieldA:\n"
                + "    rid: 1\n"
                + "  FieldB:\n"
                + "    rid: -2\n"
                + "  references:\n"
                + "    version: 1\n"
                + "    00000001:\n"
                + "      type: {class: PrefabModificationReplayTests/PlainRefPayload, ns: " + ns + ", asm: " + asm + "}\n"
                + "      data:\n"
                + "        Label: LegacyV1\n"
                + "        Code: 55\n";
            var baseMap = UnityYaml.Parse(baseYaml)[0].Body;
            var docs = BuildReplayPrefabDocs(
                scriptGuid,
                baseMap,
                new[]
                {
                    new[]
                    {
                        ("managedReferences[2]", Scalar($"{asm} {ns}.PrefabModificationReplayTests/PlainRefPayload")),
                        ("managedReferences[2].Label", Scalar("AddedV2")),
                        ("managedReferences[2].Code", Scalar("88")),
                        ("FieldB.rid", Scalar("2")),
                    },
                },
                bodyExtraYaml: "  FieldA:\n    rid: 1\n  FieldB:\n    rid: 2\n");

            LoadedFile loaded = null;
            try
            {
                loaded = ObjectGraphBuilder.Build(
                    docs,
                    "Assets/Prefabs/V1RefsReplay.prefab",
                    "aaaa0000000000000000000000000024",
                    ObjectGraphBuilder.Kind.PrefabAsset,
                    scene: null);

                var mb = Assert.IsType<TwoManagedRefsBehaviour>(loaded.Objects[102]);
                var a = Assert.IsType<PlainRefPayload>(mb.FieldA);
                Assert.Equal("LegacyV1", a.Label);
                Assert.Equal(55, a.Code);

                var b = Assert.IsType<PlainRefPayload>(mb.FieldB);
                Assert.Equal("AddedV2", b.Label);
                Assert.Equal(88, b.Code);
            }
            finally
            {
                if (loaded != null)
                    foreach (var obj in loaded.Objects.Values) obj?.MarkDestroyed();
            }
        }
    }
}
