using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.ShortcutManagement;
using UnityEditor.TerrainTools;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public sealed class TerrainWizardsLayersTests : IDisposable
    {
        readonly List<Object> m_Created = new();

        T Track<T>(T obj) where T : Object
        {
            if (obj != null) m_Created.Add(obj);
            return obj;
        }

        public void Dispose()
        {
            for (int i = m_Created.Count - 1; i >= 0; i--)
            {
                if (m_Created[i] != null) Object.DestroyImmediate(m_Created[i]);
            }
            m_Created.Clear();
        }

        sealed class TestWizard : ScriptableWizard
        {
            public readonly List<string> Events = new();
            void OnEnable() => Events.Add("OnEnable");
            void OnWizardUpdate() => Events.Add("OnWizardUpdate");
        }

        sealed class TestTerrainWizard : TerrainWizard
        {
            public readonly List<string> Events = new();
            void OnEnable() => Events.Add("OnEnable");
        }

        sealed class TestPaintTool : TerrainPaintTool<TestPaintTool>
        {
            public override string GetName() => "TestPaintTool";
            public override string GetDescription() => "Test";
        }

        sealed class TestOverlayTool : TerrainPaintToolWithOverlays<TestOverlayTool>
        {
            public override string GetName() => "TestOverlayTool";
            public override string GetDescription() => "Test";
        }

        static object GetPrivateField(object target, string name)
        {
            for (var t = target.GetType(); t != null; t = t.BaseType)
            {
                var f = t.GetField(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                if (f != null) return f.GetValue(target);
            }
            throw new MissingFieldException(target.GetType().FullName, name);
        }

        static void SetPrivateField(object target, string name, object value)
        {
            for (var t = target.GetType(); t != null; t = t.BaseType)
            {
                var f = t.GetField(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                if (f != null) { f.SetValue(target, value); return; }
            }
            throw new MissingFieldException(target.GetType().FullName, name);
        }

        static object InvokePrivate(object target, string name, params object[] args)
        {
            for (var t = target.GetType(); t != null; t = t.BaseType)
            {
                var m = t.GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
                if (m != null) return m.Invoke(target, args);
            }
            throw new MissingMethodException(target.GetType().FullName, name);
        }

        static int HitsOf(string key)
        {
            foreach (var kv in Stubs.HitReport())
                if (kv.Key == key) return kv.Value;
            return 0;
        }

        [Fact]
        public void ScriptableWizard_Defaults_Overloads_And_NullHandling_MatchUnity()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            var raw = Track(ScriptableObject.CreateInstance<TestWizard>());
            Assert.Equal("", raw.helpString);
            Assert.Equal("", raw.errorString);
            Assert.Equal("Create", raw.createButtonName);
            Assert.Equal("", raw.otherButtonName);
            Assert.True(raw.isValid);
            Assert.Equal(new[] { "OnEnable" }, raw.Events);

            raw.helpString = null;
            raw.errorString = null;
            raw.createButtonName = null;
            raw.otherButtonName = null;
            Assert.Equal("", raw.helpString);
            Assert.Equal("", raw.errorString);
            Assert.Equal("", raw.createButtonName);
            Assert.Equal("", raw.otherButtonName);

            var w1 = ScriptableWizard.DisplayWizard<TestWizard>("Wizard1");
            try
            {
                Assert.Equal("Wizard1", w1.titleContent.text);
                Assert.Equal("Create", w1.createButtonName);
                Assert.Equal("", w1.otherButtonName);
                Assert.Equal(new[] { "OnEnable", "OnWizardUpdate" }, w1.Events);
            }
            finally { w1.Close(); }

            var wNull = ScriptableWizard.DisplayWizard("WizardNull", typeof(TestWizard), null, null);
            try
            {
                Assert.Null(wNull.createButtonName);
                Assert.Null(wNull.otherButtonName);
            }
            finally { wNull.Close(); }

            Assert.Null(ScriptableWizard.DisplayWizard("NotAWizard", typeof(ScriptableObject)));
        }

        [Fact]
        public void TerrainWizard_DisplaySingletonReuse_And_ResetDefaults()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            var w1 = TerrainWizard.DisplayTerrainWizard<TestTerrainWizard>("First", "Btn1");
            try
            {
                Assert.False(w1.isValid);
                Assert.Equal("Terrain does not exist", w1.errorString);
                w1.otherButtonName = "Other";

                var w2 = TerrainWizard.DisplayTerrainWizard<TestTerrainWizard>("Second", "Btn2");
                Assert.Same(w1, w2);
                Assert.Equal("Second", w2.titleContent.text);
                Assert.Equal("Btn2", w2.createButtonName);
                Assert.Equal("", w2.otherButtonName);

                var go = Track(new GameObject("TwTerrain"));
                var terrain = go.AddComponent<Terrain>();
                w1.ResetDefaults(terrain);
                Assert.False(w1.isValid);
                Assert.Null(w1.terrainData);

                var td = Track(new TerrainData());
                terrain.terrainData = td;
                w1.ResetDefaults(terrain);
                Assert.True(w1.isValid);
                Assert.Equal("", w1.errorString);
                Assert.Same(td, w1.terrainData);
                Assert.False(w1.TerrainDataIsPersistent);
                w1.FlushHeightmapModification();
            }
            finally { w1.Close(); }
        }

        [Fact]
        public void TerrainDetailWizards_ResetDefaults_Clamp_And_Apply()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            var go = Track(new GameObject("DetailWizardTerrain"));
            var terrain = go.AddComponent<Terrain>();
            var td = Track(new TerrainData());
            terrain.terrainData = td;

            var mesh = Track(new Mesh());
            mesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
            mesh.uv = new[] { Vector2.zero, Vector2.right, Vector2.up };
            mesh.triangles = new[] { 0, 1, 2 };
            var shader = Shader.Find("Hidden/Internal-Colored");
            var mat = Track(new Material(shader));
            var prefab = Track(new GameObject("DetailPrefab"));
            prefab.AddComponent<MeshFilter>().sharedMesh = mesh;
            prefab.AddComponent<MeshRenderer>().sharedMaterial = mat;

            var mw = TerrainWizard.DisplayTerrainWizard<TerrainDetailMeshWizard>("Mesh", "Add");
            try
            {
                Assert.Equal(new Vector2(400f, 400f), mw.minSize);
                mw.ResetDefaults(terrain, -1);
                Assert.False(mw.isValid);
                Assert.True((int)GetPrivateField(mw, "m_NoiseSeed") >= 1);

                SetPrivateField(mw, "m_DetailPrefab", prefab);
                SetPrivateField(mw, "m_HoleEdgePadding", 40f);
                SetPrivateField(mw, "m_AlignToGround", 50f);
                SetPrivateField(mw, "positionJitter", 75f);
                SetPrivateField(mw, "m_RenderMode", TerrainDetailMeshRenderMode.Grass);
                SetPrivateField(mw, "m_UseInstancing", true);
                mw.OnWizardUpdate();
                Assert.True(mw.isValid);
                Assert.Empty(td.detailPrototypes);

                InvokePrivate(mw, "OnWizardCreate");
                Assert.Single(td.detailPrototypes);
                Assert.Equal(DetailRenderMode.VertexLit, td.detailPrototypes[0].renderMode);
                Assert.Equal(0.4f, td.detailPrototypes[0].holeEdgePadding, 3);

                td.detailPrototypes = new[]
                {
                    new DetailPrototype
                    {
                        prototype = prefab,
                        usePrototypeMesh = true,
                        useInstancing = false,
                        renderMode = DetailRenderMode.GrassBillboard,
                        holeEdgePadding = 1.5f,
                        alignToGround = -0.2f,
                        positionJitter = 2.0f,
                    }
                };
                mw.ResetDefaults(terrain, 0);
                Assert.Equal(TerrainDetailMeshRenderMode.Grass, (TerrainDetailMeshRenderMode)GetPrivateField(mw, "m_RenderMode"));
                Assert.Equal(100f, (float)GetPrivateField(mw, "m_HoleEdgePadding"));
                Assert.Equal(0f, (float)GetPrivateField(mw, "m_AlignToGround"));
                Assert.Equal(100f, (float)GetPrivateField(mw, "positionJitter"));
                Assert.Equal(DetailRenderMode.Grass, td.detailPrototypes[0].renderMode);
            }
            finally { mw.Close(); }

            var tex = Track(new Texture2D(8, 8, TextureFormat.RGBA32, false));
            var tw = TerrainWizard.DisplayTerrainWizard<TerrainDetailTextureWizard>("Tex", "Add");
            try
            {
                Assert.Equal(new Vector2(400f, 400f), tw.minSize);
                SetPrivateField(tw, "m_MinWidth", -2f);
                SetPrivateField(tw, "m_MaxWidth", -5f);
                SetPrivateField(tw, "m_MinHeight", 3f);
                SetPrivateField(tw, "m_MaxHeight", 1f);
                tw.OnWizardUpdate();
                Assert.Equal(0f, (float)GetPrivateField(tw, "m_MinWidth"));
                Assert.Equal(0f, (float)GetPrivateField(tw, "m_MaxWidth"));
                Assert.Equal(3f, (float)GetPrivateField(tw, "m_MinHeight"));
                Assert.Equal(3f, (float)GetPrivateField(tw, "m_MaxHeight"));

                tw.ResetDefaults(terrain, -1);
                Assert.False(tw.isValid);
                SetPrivateField(tw, "m_DetailTexture", tex);
                SetPrivateField(tw, "m_Billboard", false);
                tw.OnWizardUpdate();
                Assert.True(tw.isValid);
                InvokePrivate(tw, "OnWizardCreate");
                Assert.Equal(2, td.detailPrototypes.Length);
                Assert.Equal(DetailRenderMode.Grass, td.detailPrototypes[1].renderMode);
            }
            finally { tw.Close(); }
        }

        [Fact]
        public void TerrainLayerInspector_And_ShortcutContext_MatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            var layer = Track(new TerrainLayer());
            var so = new SerializedObject(layer);
            Assert.Equal(SerializedPropertyType.ObjectReference, so.FindProperty("m_DiffuseTexture").propertyType);
            Assert.Equal("Vector2", so.FindProperty("m_TileSize").type);
            Assert.Equal("Color", so.FindProperty("m_Specular").type);
            Assert.Equal("Vector4", so.FindProperty("m_MaskMapRemapMin").type);
            Assert.Equal(SerializedPropertyType.Integer, so.FindProperty("m_SmoothnessSource").propertyType);
            var ed = Track(Editor.CreateEditor(layer));
            Assert.IsType<TerrainLayerInspector>(ed);
            Assert.True(ed.HasPreviewGUI());

            Object.DestroyImmediate(layer);
            Assert.False(ed.HasPreviewGUI());

            int prevActive = TerrainInspector.s_activeTerrainInspector;
            try
            {
                var ctxNull = new TerrainToolShortcutContext(null);
                Assert.Null(ctxNull.terrainEditor);
                TerrainInspector.s_activeTerrainInspector = 0;
                Assert.True(((IShortcutContext)ctxNull).active);
                TerrainInspector.s_activeTerrainInspector = 99;
                Assert.Throws<NullReferenceException>(() => { _ = ((IShortcutContext)ctxNull).active; });
                Assert.Throws<NullReferenceException>(() => ctxNull.SelectPaintTool<TestPaintTool>());
                Assert.Throws<NullReferenceException>(() => ctxNull.SelectPaintToolWithOverlays<TestOverlayTool>());

                var ti = Track(ScriptableObject.CreateInstance<TerrainInspector>());
                var ctx = new TerrainToolShortcutContext(ti);
                Assert.Same(ti, ctx.terrainEditor);
                TerrainInspector.s_activeTerrainInspector = 0;
                Assert.True(((IShortcutContext)ctx).active);
                TerrainInspector.s_activeTerrainInspector = ti.GetInstanceID();
                Assert.True(((IShortcutContext)ctx).active);
                TerrainInspector.s_activeTerrainInspector = ti.GetInstanceID() + 1;
                Assert.False(((IShortcutContext)ctx).active);

                Stubs.Forget("UnityEditor.TerrainInspector.SelectToolByType");
                ctx.SelectPaintTool<TestPaintTool>();
                Assert.Equal(1, HitsOf("UnityEditor.TerrainInspector.SelectToolByType"));
                ctx.SelectPaintToolWithOverlays<TestOverlayTool>();
                Assert.Equal(2, HitsOf("UnityEditor.TerrainInspector.SelectToolByType"));
            }
            finally
            {
                TerrainInspector.s_activeTerrainInspector = prevActive;
            }
        }

        [Fact]
        public void UnmeasuredRelease_ReportsNotImplemented_And_DomainReloadClearIsQuiet()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);

            var keys = new[]
            {
                "UnityEditor.ScriptableWizard.ctor",
                "UnityEditor.ScriptableWizard.DisplayWizard",
                "UnityEditor.ScriptableWizard.helpString",
                "UnityEditor.ScriptableWizard.errorString",
                "UnityEditor.ScriptableWizard.createButtonName",
                "UnityEditor.ScriptableWizard.otherButtonName",
                "UnityEditor.ScriptableWizard.isValid",
                "UnityEditor.TerrainWizard.ctor",
                "UnityEditor.TerrainWizard.DisplayTerrainWizard",
                "UnityEditor.TerrainWizard.ResetDefaults",
                "UnityEditor.TerrainWizard.terrainData",
                "UnityEditor.TerrainWizard.TerrainDataIsPersistent",
                "UnityEditor.TerrainWizard.OnWizardUpdate",
                "UnityEditor.TerrainWizard.FlushHeightmapModification",
                "UnityEditor.TerrainDetailMeshWizard.ctor",
                "UnityEditor.TerrainDetailMeshWizard.OnEnable",
                "UnityEditor.TerrainDetailMeshWizard.ResetDefaults",
                "UnityEditor.TerrainDetailMeshWizard.OnWizardUpdate",
                "UnityEditor.TerrainDetailTextureWizard.ctor",
                "UnityEditor.TerrainDetailTextureWizard.OnEnable",
                "UnityEditor.TerrainDetailTextureWizard.ResetDefaults",
                "UnityEditor.TerrainDetailTextureWizard.OnWizardUpdate",
                "UnityEditor.TerrainLayerInspector.ctor",
                "UnityEditor.TerrainLayerInspector.ApplyCustomUI",
                "UnityEditor.TerrainLayerInspector.OnInspectorGUI",
                "UnityEditor.TerrainLayerInspector.HasPreviewGUI",
                "UnityEditor.TerrainLayerInspector.OnPreviewGUI",
                "UnityEditor.TerrainLayerInspector.RenderStaticPreview",
                "UnityEditor.TerrainLayerUtility.ShowTerrainLayerGUI",
                "PreviewGUI.ctor",
                "PreviewGUI.Styles.ctor",
                "PreviewGUI.Styles.Init",
                "PreviewGUI.BeginScrollView",
                "PreviewGUI.EndScrollView",
                "PreviewGUI.CycleButton",
                "PreviewGUI.Drag2D",
                "UnityEditor.TerrainTools.TerrainToolShortcutContext.ctor",
                "UnityEditor.TerrainTools.TerrainToolShortcutContext.active",
                "UnityEditor.TerrainTools.TerrainToolShortcutContext.terrainEditor",
                "UnityEditor.TerrainTools.TerrainToolShortcutContext.SelectPaintTool",
                "UnityEditor.TerrainTools.TerrainToolShortcutContext.SelectPaintToolWithOverlays",
            };
            foreach (var k in keys) Stubs.Forget(k);

            GameDomain.Load(Array.Empty<GameAssembly>(), facadeDir: null, collectible: true);
            Assert.True(EditStartupDomainReload.Reload());
            foreach (var k in keys) Assert.Equal(0, HitsOf(k));

            var sw = Track(ScriptableObject.CreateInstance<ScriptableWizard>());
            _ = ScriptableWizard.DisplayWizard<TestWizard>("T");
            _ = sw.helpString;
            _ = sw.errorString;
            _ = sw.createButtonName;
            _ = sw.otherButtonName;
            _ = sw.isValid;
            foreach (var prop in new[] { "helpString", "errorString", "createButtonName", "otherButtonName", "isValid" })
                Stubs.Forget("UnityEditor.ScriptableWizard." + prop);
            sw.helpString = "h";
            sw.errorString = "e";
            sw.createButtonName = "c";
            sw.otherButtonName = "o";
            sw.isValid = false;
            foreach (var prop in new[] { "helpString", "errorString", "createButtonName", "otherButtonName", "isValid" })
                Assert.True(HitsOf("UnityEditor.ScriptableWizard." + prop) > 0, $"Expected setter Stubs.NotImplemented hit for {prop}");

            var unmeasuredLayer = Track(new TerrainLayer());
            var unmeasuredSo = new SerializedObject(unmeasuredLayer);
            Assert.Null(unmeasuredSo.FindProperty("m_DiffuseTexture"));

            var tw = Track(ScriptableObject.CreateInstance<TerrainWizard>());
            _ = TerrainWizard.DisplayTerrainWizard<TestTerrainWizard>("T", "B");
            tw.ResetDefaults(null);
            _ = tw.terrainData;
            _ = tw.TerrainDataIsPersistent;
            tw.OnWizardUpdate();
            tw.FlushHeightmapModification();

            var mw = Track(ScriptableObject.CreateInstance<TerrainDetailMeshWizard>());
            mw.OnEnable();
            mw.ResetDefaults(null, -1);
            mw.OnWizardUpdate();

            var dtw = Track(ScriptableObject.CreateInstance<TerrainDetailTextureWizard>());
            dtw.OnEnable();
            dtw.ResetDefaults(null, -1);
            dtw.OnWizardUpdate();

            var tli = Track(ScriptableObject.CreateInstance<TerrainLayerInspector>());
            tli.ApplyCustomUI(null, null);
            tli.OnInspectorGUI();
            _ = tli.HasPreviewGUI();
            tli.OnPreviewGUI(new Rect(0, 0, 10, 10), GUIStyle.none);
            _ = tli.RenderStaticPreview("", null, 32, 32);

            Editor layerEd = null;
            TerrainLayerUtility.ShowTerrainLayerGUI(null, null, ref layerEd, null);

            _ = new global::PreviewGUI();
            _ = new global::PreviewGUI.Styles();
            global::PreviewGUI.Styles.Init();
            global::PreviewGUI.BeginScrollView(default, default, default, null, null);
            _ = global::PreviewGUI.EndScrollView();
            _ = global::PreviewGUI.CycleButton(0, Array.Empty<GUIContent>());
            _ = global::PreviewGUI.Drag2D(default, default);

            var ctx = new TerrainToolShortcutContext(null);
            _ = ((IShortcutContext)ctx).active;
            _ = ctx.terrainEditor;
            ctx.SelectPaintTool<TestPaintTool>();
            ctx.SelectPaintToolWithOverlays<TestOverlayTool>();

            foreach (var k in keys)
                Assert.True(HitsOf(k) > 0, $"Expected Stubs.NotImplemented hit for {k} on unmeasured release");
        }
    }
}
