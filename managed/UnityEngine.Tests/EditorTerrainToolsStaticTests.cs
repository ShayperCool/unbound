using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.EditorTools;
using UnityEditor.TerrainTools;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.TerrainUtils;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public sealed class EditorTerrainToolsStaticTests : IDisposable
    {
        readonly List<Object> m_Created = new List<Object>();
        readonly RenderPipelineAsset m_PrevDefaultRp;
        readonly Object m_PrevSelection;

        public EditorTerrainToolsStaticTests()
        {
            m_PrevDefaultRp = GraphicsSettings.defaultRenderPipeline;
            m_PrevSelection = Selection.activeObject;
        }

        public void Dispose()
        {
            GraphicsSettings.defaultRenderPipeline = m_PrevDefaultRp;
            Selection.activeObject = m_PrevSelection;
            UnityEditorInternal.SpriteMaskUtility.ClearDomainState();
            PaintDetailsToolUtility.ResetDetailsUtilityData();
            for (int i = m_Created.Count - 1; i >= 0; i--)
                if (m_Created[i] != null) Object.DestroyImmediate(m_Created[i]);
        }

        T Track<T>(T obj) where T : Object
        {
            m_Created.Add(obj);
            return obj;
        }

        Terrain MakeTerrain(string name, Vector3 pos, int groupId, bool autoConnect)
        {
            var go = Track(new GameObject(name));
            go.transform.position = pos;
            var td = Track(new TerrainData());
            td.heightmapResolution = 33;
            td.size = new Vector3(100f, 50f, 100f);
            var t = go.AddComponent<Terrain>();
            t.terrainData = td;
            t.groupingID = groupId;
            t.allowAutoConnect = autoConnect;
            return t;
        }

        sealed class TestLegacyTool : TerrainPaintTool<TestLegacyTool>
        {
            public override string GetName() => "TestLegacy";
            public override string GetDescription() => "DescLegacy";
        }

        sealed class TestOverlayTool : TerrainPaintToolWithOverlays<TestOverlayTool>
        {
            public int EnterCalls;
            public int ExitCalls;
            public override string GetName() => "TestOverlay";
            public override string GetDescription() => "DescOverlay";
            public override void OnEnterToolMode() => EnterCalls++;
            public override void OnExitToolMode() => ExitCalls++;
        }

        sealed class MinimalOverlayIface : ITerrainPaintToolWithOverlays
        {
            public string OnIcon => "on.png";
            public string OffIcon => "off.png";
            public string GetName() => "Min";
            public string GetDescription() => "MinDesc";
            public void OnEnable() { }
            public void OnDisable() { }
            public void OnEnterToolMode() { }
            public void OnExitToolMode() { }
            public void OnSceneGUI(Terrain terrain, IOnSceneGUI editContext) { }
            public void OnRenderBrushPreview(Terrain terrain, IOnSceneGUI editContext) { }
            public void OnInspectorGUI(Terrain terrain, IOnInspectorGUI editContext) { }
            public void OnInspectorGUI(Terrain terrain, IOnInspectorGUI editContext, bool overlays) { }
            public void OnToolSettingsGUI(Terrain terrain, IOnInspectorGUI editContext) { }
            public void OnToolSettingsGUI(Terrain terrain, IOnInspectorGUI editContext, bool overlays) { }
            public bool OnPaint(Terrain terrain, IOnPaint editContext) => false;
        }

        sealed class TestRpAsset : RenderPipelineAsset<TestRp>
        {
            public Material DefaultMat;
            public Material TerrainMat;
            public Shader DefaultSh;
            public Shader DetailLitSh;
            public override Material defaultMaterial => DefaultMat;
            public override Material defaultTerrainMaterial => TerrainMat;
            public override Shader defaultShader => DefaultSh;
            public override Shader terrainDetailLitShader => DetailLitSh;
            protected override RenderPipeline CreatePipeline() => new TestRp();
        }

        sealed class TestRp : RenderPipeline
        {
            protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
        }

        [Fact]
        public void SpriteMaskUtility_And_TerrainUtility_Internals_WorkOnMeasuredRelease()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            Assert.False(UnityEditorInternal.SpriteMaskUtility.s_DebugModeEnabled);
            UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(true);
            Assert.True(UnityEditorInternal.SpriteMaskUtility.s_DebugModeEnabled);
            UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(false);
            Assert.False(UnityEditorInternal.SpriteMaskUtility.s_DebugModeEnabled);

            Assert.False(TerrainUtility.ValidTerrainsExist());
            Assert.Null(TerrainUtility.CollectTerrains(true));
            Assert.Null(TerrainUtility.CollectTerrains(false));
            TerrainUtility.ClearConnectivity();

            var t0 = MakeTerrain("T0", new Vector3(0, 0, 0), 0, true);
            var t1 = MakeTerrain("T1", new Vector3(100, 0, 0), 0, true);
            var tManual = MakeTerrain("TManual", new Vector3(200, 0, 0), 0, false);
            var tGroup5 = MakeTerrain("TG5", new Vector3(0, 0, 0), 5, true);

            Assert.True(TerrainUtility.ValidTerrainsExist());
            t0.SetNeighbors(null, null, t1, null);
            tManual.SetNeighbors(t1, null, null, null);
            TerrainUtility.ClearConnectivity();
            Assert.Null(t0.rightNeighbor);
            Assert.Same(t1, tManual.leftNeighbor);

            var autoGroups = TerrainUtility.CollectTerrains(true);
            Assert.NotNull(autoGroups);
            Assert.Equal(2, autoGroups.Count);
            Assert.Equal(2, autoGroups[0].terrainTiles.Count);
            Assert.Single(autoGroups[5].terrainTiles);

            var allGroups = TerrainUtility.CollectTerrains(false);
            Assert.NotNull(allGroups);
            Assert.Equal(3, allGroups[0].terrainTiles.Count);
            Assert.Same(tManual, allGroups[0].GetTerrain(2, 0));
        }

        [Fact]
        public void TerrainPaintTool_BrushesOverlay_And_DetailsTreesUtilities_MatchMeasuredBehavior()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            // ITerrainPaintToolWithOverlays defaults
            ITerrainPaintToolWithOverlays minIface = new MinimalOverlayIface();
            Assert.Equal(0, minIface.IconIndex);
            Assert.Equal(TerrainCategory.CustomBrushes, minIface.Category);
            Assert.False(minIface.HasBrushMask);
            Assert.False(minIface.HasBrushAttributes);
            Assert.False(minIface.HasToolSettings);

            // Legacy TerrainPaintTool<T>
            var legacy = Track(ScriptableSingleton<TestLegacyTool>.instance);
            Assert.Equal("TestLegacy", legacy.GetName());
            Assert.False(legacy.OnPaint(null, null));

            // Overlay tool base
            var overlay = Track(ScriptableObject.CreateInstance<TestOverlayTool>());
            Assert.Equal("TerrainOverlays/CustomBrushes_On.png", overlay.OnIcon);
            Assert.Equal("TerrainOverlays/CustomBrushes.png", overlay.OffIcon);
            Assert.Equal(0, overlay.IconIndex);
            Assert.Equal(TerrainCategory.CustomBrushes, overlay.Category);
            Assert.False(overlay.HasToolSettings);
            Assert.False(overlay.HasBrushMask);
            Assert.False(overlay.HasBrushAttributes);
            Assert.False(overlay.OnPaint(null, null));

            overlay.OnActivated();
            Assert.Equal(1, overlay.EnterCalls);
            overlay.OnWillBeDeactivated();
            Assert.Equal(1, overlay.ExitCalls);

            var t1 = MakeTerrain("P1", Vector3.zero, 0, true);
            var t2 = MakeTerrain("P2", new Vector3(100, 0, 0), 0, true);
            var plainGo = Track(new GameObject("Plain"));

            // OnToolGUI null throws NRE (after clearing Terrain); SceneView returns cleanly when no active TerrainInspector
            overlay.Terrain = t1;
            Assert.Throws<NullReferenceException>(() => overlay.OnToolGUI(null));
            Assert.Null(overlay.Terrain);

            var sv = Track(ScriptableObject.CreateInstance<SceneView>());
            overlay.Terrain = t1;
            overlay.OnToolGUI(sv);
            Assert.Null(overlay.Terrain);

            // BrushesOverlay
            Selection.activeObject = null;
            Assert.False(BrushesOverlay.IsSelectedObjectTerrain());
            Selection.activeObject = plainGo;
            Assert.False(BrushesOverlay.IsSelectedObjectTerrain());
            Selection.activeObject = t1.gameObject;
            Assert.True(BrushesOverlay.IsSelectedObjectTerrain());

            TerrainPaintToolWithOverlaysBase toolRef = overlay;
            Assert.True(BrushesOverlay.IsToolValid(ref toolRef));
            Assert.Same(t1, overlay.Terrain);

            // PaintDetailsToolUtility
            var texA = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "TexA" });
            var texB = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "TexB" });
            var dp0 = new DetailPrototype { prototypeTexture = texA };
            var dp1 = new DetailPrototype { prototypeTexture = texB };
            t1.terrainData.detailPrototypes = new[] { dp0, dp1 };
            t2.terrainData.detailPrototypes = new[] { new DetailPrototype(dp1) };

            Assert.Equal(-1, PaintDetailsToolUtility.FindDetailPrototype(t2, t1, -1));
            Assert.Equal(-1, PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 2));
            Assert.Throws<IndexOutOfRangeException>(() => PaintDetailsToolUtility.FindDetailPrototype(t2, t1, -2));
            Assert.Equal(1, PaintDetailsToolUtility.FindDetailPrototype(t1, t1, 1));
            Assert.Equal(0, PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 1));
            Assert.Equal(-1, PaintDetailsToolUtility.FindDetailPrototype(t2, t1, 0));

            int copiedDetail = PaintDetailsToolUtility.CopyDetailPrototype(t2, t1, 0);
            Assert.Equal(1, copiedDetail);
            Assert.Equal(2, t2.terrainData.detailPrototypes.Length);
            Assert.NotSame(t1.terrainData.detailPrototypes[0], t2.terrainData.detailPrototypes[1]);

            t1.terrainData.SetDetailResolution(64, 16);
            t1.terrainData.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
            Assert.Equal(4096, PaintDetailsToolUtility.GetMaxDetailInstancesPerPatch(t1.terrainData));

            var icons = PaintDetailsToolUtility.LoadDetailIcons(new[] { dp0, new DetailPrototype() });
            Assert.Equal(2, icons.Length);
            Assert.Equal("TexA", icons[0].text);
            Assert.Same(texA, icons[0].image);
            Assert.Equal("Missing", icons[1].text);
            Assert.Null(icons[1].image);

            // TerrainEditorUtility + PaintTreesUtils + TerrainInspectorUtil
            var lodGo = Track(new GameObject("LodTree"));
            var lodGroup = lodGo.AddComponent<LODGroup>();
            var lodChild = new GameObject("LodChild");
            lodChild.transform.SetParent(lodGo.transform, false);
            var mesh = Track(new Mesh());
            mesh.vertices = new[] { new Vector3(-1, 0, -2), new Vector3(1, 0, -2), new Vector3(1, 4, 2), new Vector3(-1, 4, 2) };
            mesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            mesh.RecalculateBounds();
            lodChild.AddComponent<MeshFilter>().sharedMesh = mesh;
            var cmr = lodChild.AddComponent<MeshRenderer>();
            lodGroup.SetLODs(new[] { new LOD(0.1f, new Renderer[] { cmr }) });

            var childOnlyGo = Track(new GameObject("ChildOnly"));
            var childMeshGo = new GameObject("Sub");
            childMeshGo.transform.SetParent(childOnlyGo.transform, false);
            childMeshGo.AddComponent<MeshFilter>().sharedMesh = mesh;
            childMeshGo.AddComponent<MeshRenderer>();

            Assert.False(TerrainEditorUtility.IsLODTreePrototype(null));
            Assert.False(TerrainEditorUtility.IsLODTreePrototype(plainGo));
            Assert.True(TerrainEditorUtility.IsLODTreePrototype(lodGo));

            t1.terrainData.treePrototypes = new[]
            {
                new TreePrototype { prefab = null },
                new TreePrototype { prefab = plainGo },
                new TreePrototype { prefab = lodGo },
                new TreePrototype { prefab = childOnlyGo },
            };
            Assert.Equal(4, TerrainInspectorUtil.GetPrototypeCount(t1.terrainData));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 0));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 1));
            Assert.True(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 2));
            Assert.False(TerrainInspectorUtil.PrototypeIsRenderable(t1.terrainData, 3));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 0).x));
            Assert.True(float.IsNaN(TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 3).x));
            Assert.Equal(new Vector3(1f, 2f, 2f), TerrainInspectorUtil.GetPrototypeExtent(t1.terrainData, 2));

            Assert.False(PaintTreesUtils.ValidateTreePrototype(t1, -1));
            Assert.False(PaintTreesUtils.ValidateTreePrototype(t1, 4));
            Assert.True(PaintTreesUtils.ValidateTreePrototype(t1, 2));
            Assert.False(PaintTreesUtils.ValidateTreePrototype(t1, 3));

            int copiedTree = PaintTreesUtils.CopyTreePrototype(t2, t1, 2);
            Assert.Equal(0, copiedTree);
            Assert.Equal(0, PaintTreesUtils.FindTreePrototype(t2, t1, 2));
            PaintTreesUtils.PlaceTree(t1, 2, new Vector3(0.25f, 0f, 0.75f), Color.red, 1.5f, 1.2f, 0.5f);
            Assert.Equal(1, t1.terrainData.treeInstanceCount);

            TerrainEditorUtility.RemoveTree(t1, 0);
            Assert.Equal(3, t1.terrainData.treePrototypes.Length);
            TerrainEditorUtility.RemoveDetail(t1, 0);
            Assert.Single(t1.terrainData.detailPrototypes);
        }

        [Fact]
        public void GraphicsSettings_And_ShaderUtil_HasTangentChannel_WorkOnMeasuredRelease()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            GraphicsSettings.defaultRenderPipeline = null;
            Assert.Null(GraphicsSettings.GetDefaultMaterial(DefaultMaterialType.Terrain));
            Assert.Null(GraphicsSettings.GetDefaultShader(DefaultShaderType.Default));

            var rp = Track(ScriptableObject.CreateInstance<TestRpAsset>());
            var mat = Track(new Material(Shader.Find("Hidden/InternalErrorShader")));
            var sh = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/NoTan\" { SubShader { Pass { CGPROGRAM\nstruct a { float4 v : POSITION; };\nENDCG } } }", false));
            var shTan = Track(ShaderUtil.CreateShaderAsset("Shader \"Test/Tan\" { SubShader { Pass { CGPROGRAM\nstruct a { float4 v : POSITION; float4 t : TANGENT; };\nENDCG } } }", false));
            rp.DefaultMat = mat;
            rp.TerrainMat = mat;
            rp.DefaultSh = sh;
            rp.DetailLitSh = shTan;
            GraphicsSettings.defaultRenderPipeline = rp;

            Assert.Same(mat, GraphicsSettings.GetDefaultMaterial(DefaultMaterialType.Default));
            Assert.Same(mat, GraphicsSettings.GetDefaultMaterial(DefaultMaterialType.Terrain));
            Assert.Throws<NotImplementedException>(() => GraphicsSettings.GetDefaultMaterial((DefaultMaterialType)999));
            Assert.Same(sh, GraphicsSettings.GetDefaultShader(DefaultShaderType.Default));
            Assert.Same(shTan, GraphicsSettings.GetDefaultShader(DefaultShaderType.TerrainDetailLit));
            Assert.Throws<NotImplementedException>(() => GraphicsSettings.GetDefaultShader((DefaultShaderType)999));

            Assert.Throws<ArgumentNullException>(() => ShaderUtil.HasTangentChannel(null));
            Assert.False(ShaderUtil.HasTangentChannel(sh));
            Assert.True(ShaderUtil.HasTangentChannel(shTan));
        }

        [Fact]
        public void UnmeasuredRelease_ReportsNotImplemented()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.False(Compat.EditorTerrainToolsStaticMeasured);

            static int HitsOf(string key)
            {
                foreach (var kv in Stubs.HitReport())
                    if (kv.Key == key) return kv.Value;
                return 0;
            }

            string[] keys =
            {
                "UnityEditorInternal.SpriteMaskUtility.EnableDebugMode",
                "UnityEngine.TerrainUtils.TerrainUtility.ValidTerrainsExist",
                "UnityEngine.Rendering.GraphicsSettings.GetDefaultMaterial",
                "UnityEditor.ShaderUtil.HasTangentChannel",
                "UnityEditor.TerrainTools.BrushesOverlay.IsSelectedObjectTerrain",
                "UnityEditor.TerrainTools.PaintDetailsToolUtility.ResetDetailsUtilityData",
                "UnityEditor.TerrainTools.TerrainInspectorUtility.TerrainShaderValidationGUI",
                "UnityEditor.TerrainEditorUtility.IsLODTreePrototype",
            };
            foreach (var k in keys) Stubs.Forget(k);

            UnityEditorInternal.SpriteMaskUtility.EnableDebugMode(true);
            _ = TerrainUtility.ValidTerrainsExist();
            _ = GraphicsSettings.GetDefaultMaterial(DefaultMaterialType.Terrain);
            _ = ShaderUtil.HasTangentChannel(null);
            _ = BrushesOverlay.IsSelectedObjectTerrain();
            PaintDetailsToolUtility.ResetDetailsUtilityData();
            TerrainInspectorUtility.TerrainShaderValidationGUI(null);
            _ = TerrainEditorUtility.IsLODTreePrototype(null);

            foreach (var k in keys)
                Assert.True(HitsOf(k) > 0, $"Expected Stubs.NotImplemented hit for {k} on unmeasured release");
        }
    }
}
