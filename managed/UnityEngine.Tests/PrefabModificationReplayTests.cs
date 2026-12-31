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
    }
}
