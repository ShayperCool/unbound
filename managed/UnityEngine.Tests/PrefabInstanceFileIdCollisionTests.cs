using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using Unbound.Tests;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class PrefabInstanceFileIdCollisionTests : IDisposable
    {
        public class PanelBehaviour : MonoBehaviour
        {
            [SerializeField] GameObject container;
            [SerializeField] Component siblingComponent;

            public GameObject Container => container;
            public Component SiblingComponent => siblingComponent;
        }

        public class SceneMarkerBehaviour : MonoBehaviour
        {
            public string tagValue = "scene";
        }

        const string PanelScriptGuid = "aaaa1111aaaa1111aaaa1111aaaa1111";
        const string MarkerScriptGuid = "bbbb2222bbbb2222bbbb2222bbbb2222";
        const string PrefabGuid = "cccc3333cccc3333cccc3333cccc3333";

        static readonly Dictionary<string, Type> s_ScriptsByGuid =
            (Dictionary<string, Type>)typeof(GameDomain)
                .GetField("s_ScriptsByGuid", BindingFlags.Static | BindingFlags.NonPublic)
                .GetValue(null);

        readonly Dictionary<string, Type> m_SavedScripts;
        readonly List<SceneData> m_Scenes = new List<SceneData>();

        public PrefabInstanceFileIdCollisionTests()
        {
            m_SavedScripts = new Dictionary<string, Type>(s_ScriptsByGuid, StringComparer.OrdinalIgnoreCase);
            s_ScriptsByGuid[PanelScriptGuid] = typeof(PanelBehaviour);
            s_ScriptsByGuid[MarkerScriptGuid] = typeof(SceneMarkerBehaviour);
        }

        public void Dispose()
        {
            foreach (var scene in m_Scenes)
            {
                foreach (var root in scene.Roots.ToArray())
                    if (root != null) Object.DestroyImmediate(root);
                if (SceneRegistry.Get(scene.Handle) != null) SceneRegistry.Forget(scene);
            }
            s_ScriptsByGuid.Clear();
            foreach (var kv in m_SavedScripts) s_ScriptsByGuid[kv.Key] = kv.Value;
        }

        SceneData MakeScene(string name)
        {
            var scene = SceneRegistry.Create(name, $"Assets/{name}.unity", -1);
            m_Scenes.Add(scene);
            return scene;
        }

        [Fact]
        public void PrefabInstanceGameObjectFieldResolvesWhenCollisionFallbackReassignsFileId()
        {
            const long p = 6966201273671299470L;
            const long sContainer = p ^ 308L;
            var used = new HashSet<long> { 292L, 293L, 308L, 900L, 901L, p };
            long remappedContainerId = PrefabAssets.AllocInstanceId(p, sContainer, used);
            Assert.NotEqual(0L, remappedContainerId);
            Assert.NotEqual(308L, remappedContainerId);

            long rootGoId = PrefabAssets.AllocInstanceId(p, p ^ 741L, used);
            long rootTId = PrefabAssets.AllocInstanceId(p, p ^ 3066L, used);
            long panelMbId = PrefabAssets.AllocInstanceId(p, p ^ 4703L, used);
            long containerTId = PrefabAssets.AllocInstanceId(p, p ^ 2635L, used);

            string yaml = $@"%YAML 1.1
--- !u!1 &292
GameObject:
  m_Component:
  - component: {{fileID: 293}}
  - component: {{fileID: 308}}
  m_Name: SceneOwner
  m_IsActive: 1
--- !u!4 &293
Transform:
  m_GameObject: {{fileID: 292}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!114 &308
MonoBehaviour:
  m_GameObject: {{fileID: 292}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {MarkerScriptGuid}, type: 3}}
  tagValue: kept308
--- !u!1 &900
GameObject:
  m_Component:
  - component: {{fileID: 901}}
  m_Name: OverrideTarget
  m_IsActive: 1
--- !u!4 &901
Transform:
  m_GameObject: {{fileID: 900}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!1001 &{p}
PrefabInstance:
  m_SourcePrefab: {{fileID: 100100000, guid: {PrefabGuid}, type: 3}}
--- !u!1 &{rootGoId}
GameObject:
  m_CorrespondingSourceObject: {{fileID: {p ^ 741L}, guid: {PrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: {p}}}
  m_Component:
  - component: {{fileID: {rootTId}}}
  - component: {{fileID: {panelMbId}}}
  m_Name: Panel
  m_IsActive: 1
--- !u!4 &{rootTId}
Transform:
  m_CorrespondingSourceObject: {{fileID: {p ^ 3066L}, guid: {PrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: {p}}}
  m_GameObject: {{fileID: {rootGoId}}}
  m_Children:
  - {{fileID: {containerTId}}}
  m_Father: {{fileID: 0}}
--- !u!114 &{panelMbId}
MonoBehaviour:
  m_CorrespondingSourceObject: {{fileID: {p ^ 4703L}, guid: {PrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: {p}}}
  m_GameObject: {{fileID: {rootGoId}}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {PanelScriptGuid}, type: 3}}
  container: {{fileID: {remappedContainerId}}}
  siblingComponent: {{fileID: {containerTId}}}
--- !u!1 &{remappedContainerId}
GameObject:
  m_CorrespondingSourceObject: {{fileID: {sContainer}, guid: {PrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: {p}}}
  m_Component:
  - component: {{fileID: {containerTId}}}
  m_Name: Container
  m_IsActive: 1
--- !u!4 &{containerTId}
Transform:
  m_CorrespondingSourceObject: {{fileID: {p ^ 2635L}, guid: {PrefabGuid}, type: 3}}
  m_PrefabInstance: {{fileID: {p}}}
  m_GameObject: {{fileID: {remappedContainerId}}}
  m_Children: []
  m_Father: {{fileID: {rootTId}}}
";

            var scene = MakeScene("CollisionResolve");
            var file = SceneLoader.BuildPrepared(scene, UnityYaml.Parse(yaml));

            var marker = Assert.IsType<SceneMarkerBehaviour>(file.Objects[308L]);
            Assert.Equal("kept308", marker.tagValue);

            var panel = Assert.IsType<PanelBehaviour>(file.Objects[panelMbId]);
            Assert.NotNull(panel.Container);
            Assert.Equal("Container", panel.Container.name);
            Assert.Same(file.Objects[remappedContainerId], panel.Container);
            Assert.NotNull(panel.SiblingComponent);
            Assert.Same(panel.Container.transform, panel.SiblingComponent);
        }

        [Theory]
        [InlineData(0L, null)]
        [InlineData(900L, "OverrideTarget")]
        public void PrefabInstanceGameObjectFieldOverrideControl(long overrideFileId, string expectedName)
        {
            string yaml = $@"%YAML 1.1
--- !u!1 &900
GameObject:
  m_Component:
  - component: {{fileID: 901}}
  m_Name: OverrideTarget
  m_IsActive: 1
--- !u!4 &901
Transform:
  m_GameObject: {{fileID: 900}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!1 &1000
GameObject:
  m_Component:
  - component: {{fileID: 1001}}
  - component: {{fileID: 1002}}
  m_Name: Panel
  m_IsActive: 1
--- !u!4 &1001
Transform:
  m_GameObject: {{fileID: 1000}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!114 &1002
MonoBehaviour:
  m_GameObject: {{fileID: 1000}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {PanelScriptGuid}, type: 3}}
  container: {{fileID: {overrideFileId}}}
  siblingComponent: {{fileID: 1001}}
";

            var scene = MakeScene($"OverrideControl_{overrideFileId}");
            var file = SceneLoader.BuildPrepared(scene, UnityYaml.Parse(yaml));
            var panel = Assert.IsType<PanelBehaviour>(file.Objects[1002L]);
            if (expectedName == null)
            {
                Assert.True(panel.Container == null);
            }
            else
            {
                Assert.NotNull(panel.Container);
                Assert.Equal(expectedName, panel.Container.name);
                Assert.Same(file.Objects[overrideFileId], panel.Container);
            }
        }

        [Fact]
        public void AllocInstanceIdAvoidsZeroAndCollisionsDeterministically()
        {
            const long p = 6966201273671299470L;
            var usedA = new HashSet<long> { 308L };
            var usedB = new HashSet<long> { 308L };

            // Non-colliding ID keeps (p ^ s) & long.MaxValue.
            Assert.Equal(741L, PrefabAssets.AllocInstanceId(p, p ^ 741L, usedA));
            Assert.Equal(741L, PrefabAssets.AllocInstanceId(p, p ^ 741L, usedB));

            // Colliding ID (p ^ s == 308) gets a deterministic positive fallback != 308.
            long fallbackA = PrefabAssets.AllocInstanceId(p, p ^ 308L, usedA);
            long fallbackB = PrefabAssets.AllocInstanceId(p, p ^ 308L, usedB);
            Assert.Equal(fallbackA, fallbackB);
            Assert.True(fallbackA > 0);
            Assert.NotEqual(308L, fallbackA);

            // Zero XOR (p == s) gets a deterministic positive fallback != 0.
            long zeroA = PrefabAssets.AllocInstanceId(p, p, usedA);
            long zeroB = PrefabAssets.AllocInstanceId(p, p, usedB);
            Assert.Equal(zeroA, zeroB);
            Assert.True(zeroA > 0);
            Assert.NotEqual(fallbackA, zeroA);
        }
    }
}
