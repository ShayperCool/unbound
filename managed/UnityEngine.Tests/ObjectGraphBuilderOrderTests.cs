using System.Collections.Generic;
using System.Text;
using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public class ObjectGraphBuilderOrderTests
    {
        [Fact]
        public void ComponentOrderPreservesListedUnlistedAndTransformFirst()
        {
            const string yaml = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_Name: Holder
  m_Component:
  - component: {fileID: 102}
  - component: {fileID: 101}
  m_IsActive: 1
--- !u!1 &200
GameObject:
  m_Name: Sibling
  m_Component:
  - component: {fileID: 201}
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_GameObject: {fileID: 100}
  m_Father: {fileID: 0}
  m_Children: []
--- !u!33 &102
MeshFilter:
  m_GameObject: {fileID: 100}
--- !u!23 &103
MeshRenderer:
  m_GameObject: {fileID: 100}
--- !u!65 &104
BoxCollider:
  m_GameObject: {fileID: 100}
--- !u!4 &201
Transform:
  m_GameObject: {fileID: 200}
  m_Father: {fileID: 0}
  m_Children: []
--- !u!65 &202
BoxCollider:
  m_GameObject: {fileID: 200}
";
            var scene = SceneRegistry.Create("CompOrderTest", "Assets/CompOrderTest.unity", -1);
            try
            {
                var file = ObjectGraphBuilder.Build(UnityYaml.Parse(yaml), scene.Path, null, ObjectGraphBuilder.Kind.Scene, scene);
                var holder = (GameObject)file.Objects[100];
                var sibling = (GameObject)file.Objects[200];

                Assert.Equal(4, holder.m_Components.Count);
                Assert.Same(file.Objects[101], holder.m_Components[0]);
                Assert.Same(file.Objects[102], holder.m_Components[1]);
                Assert.Same(file.Objects[103], holder.m_Components[2]);
                Assert.Same(file.Objects[104], holder.m_Components[3]);

                Assert.Equal(2, sibling.m_Components.Count);
                Assert.Same(file.Objects[201], sibling.m_Components[0]);
                Assert.Same(file.Objects[202], sibling.m_Components[1]);
            }
            finally
            {
                SceneRegistry.Forget(scene);
            }
        }

        [Fact]
        public void HierarchyPreservesListedAndUnlistedChildrenAndRoots()
        {
            const string yaml = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &10
GameObject:
  m_Name: RootA
  m_Component:
  - component: {fileID: 11}
--- !u!4 &11
Transform:
  m_GameObject: {fileID: 10}
  m_Father: {fileID: 0}
  m_Children:
  - {fileID: 21}
  - {fileID: 21}
  m_RootOrder: 2
--- !u!1 &20
GameObject:
  m_Name: ChildListed
  m_Component:
  - component: {fileID: 21}
--- !u!4 &21
Transform:
  m_GameObject: {fileID: 20}
  m_Father: {fileID: 11}
  m_Children: []
--- !u!1 &30
GameObject:
  m_Name: ChildUnlisted
  m_Component:
  - component: {fileID: 31}
--- !u!4 &31
Transform:
  m_GameObject: {fileID: 30}
  m_Father: {fileID: 11}
  m_Children: []
--- !u!1 &40
GameObject:
  m_Name: RootB
  m_Component:
  - component: {fileID: 41}
--- !u!4 &41
Transform:
  m_GameObject: {fileID: 40}
  m_Father: {fileID: 0}
  m_Children: []
  m_RootOrder: 0
--- !u!1 &50
GameObject:
  m_Name: RootNoTransform
  m_Component: []
";
            var scene = SceneRegistry.Create("HierarchyTest", "Assets/HierarchyTest.unity", -1);
            try
            {
                var file = ObjectGraphBuilder.Build(UnityYaml.Parse(yaml), scene.Path, null, ObjectGraphBuilder.Kind.Scene, scene);
                var rootA = (GameObject)file.Objects[10];
                var childListed = (GameObject)file.Objects[20];
                var childUnlisted = (GameObject)file.Objects[30];
                var rootB = (GameObject)file.Objects[40];
                var rootNoTransform = (GameObject)file.Objects[50];

                Assert.Equal(2, rootA.transform.childCount);
                Assert.Same(childListed.transform, rootA.transform.GetChild(0));
                Assert.Same(childUnlisted.transform, rootA.transform.GetChild(1));

                Assert.Equal(3, file.Roots.Count);
                Assert.Same(rootB, file.Roots[0]);
                Assert.Same(rootA, file.Roots[1]);
                Assert.Same(rootNoTransform, file.Roots[2]);
            }
            finally
            {
                SceneRegistry.Forget(scene);
            }
        }

        [Fact]
        public void UnlistedChildrenSortByRootOrderDefaultingToMinusOneWhileListedStayAuthoritative()
        {
            const string yaml = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &10
GameObject:
  m_Name: Parent
  m_Component:
  - component: {fileID: 11}
--- !u!4 &11
Transform:
  m_GameObject: {fileID: 10}
  m_Father: {fileID: 0}
  m_Children:
  - {fileID: 21}
  - {fileID: 31}
--- !u!1 &20
GameObject:
  m_Name: ListedFirstOrder1
  m_Component:
  - component: {fileID: 21}
--- !u!4 &21
Transform:
  m_GameObject: {fileID: 20}
  m_Father: {fileID: 11}
  m_Children: []
  m_RootOrder: 1
--- !u!1 &30
GameObject:
  m_Name: ListedSecondOrder0
  m_Component:
  - component: {fileID: 31}
--- !u!4 &31
Transform:
  m_GameObject: {fileID: 30}
  m_Father: {fileID: 11}
  m_Children: []
  m_RootOrder: 0
--- !u!1 &40
GameObject:
  m_Name: UnlistedOrder1
  m_Component:
  - component: {fileID: 41}
--- !u!4 &41
Transform:
  m_GameObject: {fileID: 40}
  m_Father: {fileID: 11}
  m_Children: []
  m_RootOrder: 1
--- !u!1 &50
GameObject:
  m_Name: UnlistedMissing
  m_Component:
  - component: {fileID: 51}
--- !u!4 &51
Transform:
  m_GameObject: {fileID: 50}
  m_Father: {fileID: 11}
  m_Children: []
--- !u!1 &60
GameObject:
  m_Name: UnlistedNeg1
  m_Component:
  - component: {fileID: 61}
--- !u!4 &61
Transform:
  m_GameObject: {fileID: 60}
  m_Father: {fileID: 11}
  m_Children: []
  m_RootOrder: -1
--- !u!1 &70
GameObject:
  m_Name: UnlistedNeg2
  m_Component:
  - component: {fileID: 71}
--- !u!4 &71
Transform:
  m_GameObject: {fileID: 70}
  m_Father: {fileID: 11}
  m_Children: []
  m_RootOrder: -2
--- !u!1 &80
GameObject:
  m_Name: UnlistedOrder0
  m_Component:
  - component: {fileID: 81}
--- !u!4 &81
Transform:
  m_GameObject: {fileID: 80}
  m_Father: {fileID: 11}
  m_Children: []
  m_RootOrder: 0
";
            var scene = SceneRegistry.Create("UnlistedRootOrderTest", "Assets/UnlistedRootOrderTest.unity", -1);
            try
            {
                var file = ObjectGraphBuilder.Build(UnityYaml.Parse(yaml), scene.Path, null, ObjectGraphBuilder.Kind.Scene, scene);
                var parent = ((GameObject)file.Objects[10]).transform;
                var names = new List<string>(parent.childCount);
                for (int i = 0; i < parent.childCount; i++)
                    names.Add(parent.GetChild(i).name);
                Assert.Equal(
                    new[]
                    {
                        "ListedFirstOrder1",
                        "ListedSecondOrder0",
                        "UnlistedNeg2",
                        "UnlistedMissing",
                        "UnlistedNeg1",
                        "UnlistedOrder0",
                        "UnlistedOrder1",
                    },
                    names);
            }
            finally
            {
                SceneRegistry.Forget(scene);
            }
        }

        [Fact]
        public void LargeSceneBuildsAllComponentsLinearly()
        {
            const int count = 2000;
            var sb = new StringBuilder(count * 260);
            sb.Append("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n");
            for (int i = 0; i < count; i++)
            {
                long goId = 1000 + i * 10L;
                long trId = goId + 1;
                long mfId = goId + 2;
                long mrId = goId + 3;
                sb.Append("--- !u!1 &").Append(goId).Append("\nGameObject:\n  m_Name: GO_").Append(i)
                  .Append("\n  m_Component:\n  - component: {fileID: ").Append(trId)
                  .Append("}\n  - component: {fileID: ").Append(mfId).Append("}\n");
                sb.Append("--- !u!4 &").Append(trId).Append("\nTransform:\n  m_GameObject: {fileID: ").Append(goId)
                  .Append("}\n  m_Father: {fileID: 0}\n  m_Children: []\n");
                sb.Append("--- !u!33 &").Append(mfId).Append("\nMeshFilter:\n  m_GameObject: {fileID: ").Append(goId).Append("}\n");
                sb.Append("--- !u!23 &").Append(mrId).Append("\nMeshRenderer:\n  m_GameObject: {fileID: ").Append(goId).Append("}\n");
            }
            var docs = UnityYaml.Parse(sb.ToString());
            var scene = SceneRegistry.Create("LargeSceneTest", "Assets/LargeSceneTest.unity", -1);
            try
            {
                var file = ObjectGraphBuilder.Build(docs, scene.Path, null, ObjectGraphBuilder.Kind.Scene, scene);
                Assert.Equal(count, file.Roots.Count);
                for (int i = 0; i < count; i++)
                {
                    var go = file.Roots[i];
                    Assert.Equal(3, go.m_Components.Count);
                    Assert.IsType<Transform>(go.m_Components[0]);
                    Assert.IsType<MeshFilter>(go.m_Components[1]);
                    Assert.IsType<MeshRenderer>(go.m_Components[2]);
                }
            }
            finally
            {
                SceneRegistry.Forget(scene);
            }
        }
    }
}
