using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.ShortcutManagement;
using UnityEditor.TerrainTools;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection(CollectibleContexts.Name)]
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

        sealed class ClickableWizard : ScriptableWizard
        {
            public readonly List<string> Events = new();
            void OnWizardCreate() => Events.Add("OnWizardCreate");
            void OnWizardOtherButton() => Events.Add("OnWizardOtherButton");
            protected override bool DrawWizardGUI() => false;
        }

        sealed class MissingHandlersWizard : ScriptableWizard
        {
            protected override bool DrawWizardGUI() => false;
        }

        sealed class NullBillboardShaderPipelineAsset : RenderPipelineAsset
        {
            protected override RenderPipeline CreatePipeline() => null;
        }

        static void GuiPass(Event ev, Action body, int instanceId = 741)
        {
            var prev = Event.current;
            Event.current = ev;
            GUIUtility.BeginGUI(0, instanceId, 1);
            try
            {
                body();
            }
            finally
            {
                GUIUtility.EndGUI(1);
                Event.current = prev;
            }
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
        public void TerrainLayer_SerializedProperty_RoundTripsAll14Fields()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            var diffuseA = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false));
            var normalA = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false));
            var maskA = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false));
            var diffuseB = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false));
            var normalB = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false));
            var maskB = Track(new Texture2D(4, 4, TextureFormat.RGBA32, false));

            var layer = Track(new TerrainLayer());
            var so = new SerializedObject(layer);

            so.FindProperty("m_DiffuseTexture").objectReferenceValue = diffuseA;
            so.FindProperty("m_NormalMapTexture").objectReferenceValue = normalA;
            so.FindProperty("m_MaskMapTexture").objectReferenceValue = maskA;
            so.FindProperty("m_TileSize").vector2Value = new Vector2(3.25f, 4.5f);
            so.FindProperty("m_TileOffset").vector2Value = new Vector2(-1.5f, 2.75f);
            so.FindProperty("m_Specular").colorValue = new Color(0.1f, 0.2f, 0.3f, 0.4f);
            so.FindProperty("m_Metallic").floatValue = 0.625f;
            so.FindProperty("m_Smoothness").floatValue = 0.875f;
            so.FindProperty("m_NormalScale").floatValue = 1.75f;
            so.FindProperty("m_DiffuseRemapMin").vector4Value = new Vector4(0.05f, 0.15f, 0.25f, 0.35f);
            so.FindProperty("m_DiffuseRemapMax").vector4Value = new Vector4(0.45f, 0.55f, 0.65f, 0.75f);
            so.FindProperty("m_MaskMapRemapMin.x").floatValue = 0.11f;
            so.FindProperty("m_MaskMapRemapMin.y").floatValue = 0.22f;
            so.FindProperty("m_MaskMapRemapMin.z").floatValue = 0.33f;
            so.FindProperty("m_MaskMapRemapMin.w").floatValue = 0.44f;
            so.FindProperty("m_MaskMapRemapMax.x").floatValue = 0.55f;
            so.FindProperty("m_MaskMapRemapMax.y").floatValue = 0.66f;
            so.FindProperty("m_MaskMapRemapMax.z").floatValue = 0.77f;
            so.FindProperty("m_MaskMapRemapMax.w").floatValue = 0.88f;
            so.FindProperty("m_SmoothnessSource").intValue = (int)TerrainLayerSmoothnessSource.DiffuseAlphaChannel;
            Assert.True(so.ApplyModifiedProperties());

            Assert.Same(diffuseA, layer.diffuseTexture);
            Assert.Same(normalA, layer.normalMapTexture);
            Assert.Same(maskA, layer.maskMapTexture);
            Assert.Equal(new Vector2(3.25f, 4.5f), layer.tileSize);
            Assert.Equal(new Vector2(-1.5f, 2.75f), layer.tileOffset);
            Assert.Equal(new Color(0.1f, 0.2f, 0.3f, 0.4f), layer.specular);
            Assert.Equal(0.625f, layer.metallic, 4);
            Assert.Equal(0.875f, layer.smoothness, 4);
            Assert.Equal(1.75f, layer.normalScale, 4);
            Assert.Equal(new Vector4(0.05f, 0.15f, 0.25f, 0.35f), layer.diffuseRemapMin);
            Assert.Equal(new Vector4(0.45f, 0.55f, 0.65f, 0.75f), layer.diffuseRemapMax);
            Assert.Equal(new Vector4(0.11f, 0.22f, 0.33f, 0.44f), layer.maskMapRemapMin);
            Assert.Equal(new Vector4(0.55f, 0.66f, 0.77f, 0.88f), layer.maskMapRemapMax);
            Assert.Equal(TerrainLayerSmoothnessSource.DiffuseAlphaChannel, layer.smoothnessSource);

            layer.diffuseTexture = diffuseB;
            layer.normalMapTexture = normalB;
            layer.maskMapTexture = maskB;
            layer.tileSize = new Vector2(9f, 11f);
            layer.tileOffset = new Vector2(0.5f, -0.25f);
            layer.specular = new Color(0.9f, 0.8f, 0.7f, 0.6f);
            layer.metallic = 0.125f;
            layer.smoothness = 0.375f;
            layer.normalScale = 2.5f;
            layer.diffuseRemapMin = new Vector4(0.01f, 0.02f, 0.03f, 0.04f);
            layer.diffuseRemapMax = new Vector4(0.91f, 0.92f, 0.93f, 0.94f);
            layer.maskMapRemapMin = new Vector4(0.12f, 0.23f, 0.34f, 0.45f);
            layer.maskMapRemapMax = new Vector4(0.56f, 0.67f, 0.78f, 0.89f);
            layer.smoothnessSource = TerrainLayerSmoothnessSource.Constant;
            so.Update();

            Assert.Same(diffuseB, so.FindProperty("m_DiffuseTexture").objectReferenceValue);
            Assert.Same(normalB, so.FindProperty("m_NormalMapTexture").objectReferenceValue);
            Assert.Same(maskB, so.FindProperty("m_MaskMapTexture").objectReferenceValue);
            Assert.Equal(new Vector2(9f, 11f), so.FindProperty("m_TileSize").vector2Value);
            Assert.Equal(new Vector2(0.5f, -0.25f), so.FindProperty("m_TileOffset").vector2Value);
            Assert.Equal(new Color(0.9f, 0.8f, 0.7f, 0.6f), so.FindProperty("m_Specular").colorValue);
            Assert.Equal(0.125f, so.FindProperty("m_Metallic").floatValue, 4);
            Assert.Equal(0.375f, so.FindProperty("m_Smoothness").floatValue, 4);
            Assert.Equal(2.5f, so.FindProperty("m_NormalScale").floatValue, 4);
            Assert.Equal(new Vector4(0.01f, 0.02f, 0.03f, 0.04f), so.FindProperty("m_DiffuseRemapMin").vector4Value);
            Assert.Equal(new Vector4(0.91f, 0.92f, 0.93f, 0.94f), so.FindProperty("m_DiffuseRemapMax").vector4Value);
            Assert.Equal(new Vector4(0.12f, 0.23f, 0.34f, 0.45f), so.FindProperty("m_MaskMapRemapMin").vector4Value);
            Assert.Equal(new Vector4(0.56f, 0.67f, 0.78f, 0.89f), so.FindProperty("m_MaskMapRemapMax").vector4Value);
            Assert.Equal((int)TerrainLayerSmoothnessSource.Constant, so.FindProperty("m_SmoothnessSource").intValue);
        }

        [Fact]
        public void TerrainDetailTextureWizard_SrpNullBillboardShader_DefaultsToGrass()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            var go = Track(new GameObject("SrpTexTerrain"));
            var terrain = go.AddComponent<Terrain>();
            var td = Track(new TerrainData());
            terrain.terrainData = td;
            var tex = Track(new Texture2D(8, 8, TextureFormat.RGBA32, false));

            var prevDefault = GraphicsSettings.defaultRenderPipeline;
            var prevOverride = QualitySettings.renderPipeline;
            var rp = Track(ScriptableObject.CreateInstance<NullBillboardShaderPipelineAsset>());
            var tw = TerrainWizard.DisplayTerrainWizard<TerrainDetailTextureWizard>("SrpTex", "Add");
            try
            {
                GraphicsSettings.defaultRenderPipeline = null;
                QualitySettings.renderPipeline = null;
                tw.ResetDefaults(terrain, -1);
                Assert.True((bool)GetPrivateField(tw, "m_Billboard"));

                GraphicsSettings.defaultRenderPipeline = rp;
                tw.ResetDefaults(terrain, -1);
                Assert.False((bool)GetPrivateField(tw, "m_Billboard"));

                SetPrivateField(tw, "m_DetailTexture", tex);
                tw.OnWizardUpdate();
                InvokePrivate(tw, "OnWizardCreate");
                Assert.Single(td.detailPrototypes);
                Assert.Equal(DetailRenderMode.Grass, td.detailPrototypes[0].renderMode);
            }
            finally
            {
                GraphicsSettings.defaultRenderPipeline = prevDefault;
                QualitySettings.renderPipeline = prevOverride;
                tw.Close();
            }
        }

        [Fact]
        public void ScriptableWizard_OnGUI_ButtonDispatch_And_MissingHandlerErrors()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Assert.False(Menu.MenuItemExists("Assets/Create/Terrain/Terrain Layer"));

            var area = new Rect(0, 0, 400, 260);
            void RunOnGui(ScriptableWizard w, Event ev, int id)
            {
                GuiPass(ev, () =>
                {
                    float prevBtnH = GUI.skin.button.fixedHeight;
                    float prevLblH = GUI.skin.label.fixedHeight;
                    GUI.skin.button.fixedHeight = 20f;
                    GUI.skin.label.fixedHeight = 18f;
                    try
                    {
                        GUILayout.BeginArea(area);
                        try { InvokePrivate(w, "OnGUI"); }
                        catch (TargetInvocationException tie) when (tie.InnerException != null)
                        {
                            System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(tie.InnerException).Throw();
                        }
                        GUILayout.EndArea();
                    }
                    finally
                    {
                        GUI.skin.button.fixedHeight = prevBtnH;
                        GUI.skin.label.fixedHeight = prevLblH;
                    }
                }, instanceId: id);
            }

            // Layout + click coordinates: right-aligned 100px Create button and 100px Other button
            // sit just above GUILayout.Space(8) at the bottom of the 400x260 area.
            var otherPt = new Vector2(245f, 238f);
            var createPt = new Vector2(350f, 238f);

            var wiz = ScriptableWizard.DisplayWizard<ClickableWizard>("Click", "Go", "Alt");
            try
            {
                // Disabled when isValid == false: clicking neither button fires handlers or closes.
                wiz.isValid = false;
                RunOnGui(wiz, new Event { type = EventType.Layout }, 741);
                RunOnGui(wiz, new Event { type = EventType.MouseDown, mousePosition = otherPt, button = 0, clickCount = 1 }, 741);
                RunOnGui(wiz, new Event { type = EventType.MouseUp, mousePosition = otherPt, button = 0, clickCount = 1 }, 741);
                RunOnGui(wiz, new Event { type = EventType.MouseDown, mousePosition = createPt, button = 0, clickCount = 1 }, 741);
                RunOnGui(wiz, new Event { type = EventType.MouseUp, mousePosition = createPt, button = 0, clickCount = 1 }, 741);
                Assert.Empty(wiz.Events);
                Assert.True(wiz != null);

                // Enabled Other button invokes OnWizardOtherButton + ExitGUIException and leaves wizard open.
                wiz.isValid = true;
                RunOnGui(wiz, new Event { type = EventType.Layout }, 741);
                RunOnGui(wiz, new Event { type = EventType.MouseDown, mousePosition = otherPt, button = 0, clickCount = 1 }, 741);
                Assert.Throws<ExitGUIException>(() =>
                    RunOnGui(wiz, new Event { type = EventType.MouseUp, mousePosition = otherPt, button = 0, clickCount = 1 }, 741));
                Assert.Equal(new[] { "OnWizardOtherButton" }, wiz.Events);
                Assert.True(wiz != null);

                // Enabled Create button invokes OnWizardCreate, closes wizard, and throws ExitGUIException.
                RunOnGui(wiz, new Event { type = EventType.Layout }, 741);
                RunOnGui(wiz, new Event { type = EventType.MouseDown, mousePosition = createPt, button = 0, clickCount = 1 }, 741);
                Assert.Throws<ExitGUIException>(() =>
                    RunOnGui(wiz, new Event { type = EventType.MouseUp, mousePosition = createPt, button = 0, clickCount = 1 }, 741));
                Assert.Equal(new[] { "OnWizardOtherButton", "OnWizardCreate" }, wiz.Events);
                Assert.True(wiz == null);
            }
            finally
            {
                if (wiz != null) wiz.Close();
            }

            // Missing handlers log errors; Other does NOT ExitGUI or close, Create DOES close + ExitGUI.
            var missing = ScriptableWizard.DisplayWizard<MissingHandlersWizard>("Missing", "Go", "Alt");
            try
            {
                using var logs = new RecordedLogs();
                RunOnGui(missing, new Event { type = EventType.Layout }, 742);
                RunOnGui(missing, new Event { type = EventType.MouseDown, mousePosition = otherPt, button = 0, clickCount = 1 }, 742);
                RunOnGui(missing, new Event { type = EventType.MouseUp, mousePosition = otherPt, button = 0, clickCount = 1 }, 742);
                Assert.Contains("Error: OnWizardOtherButton has not been implemented in script", logs.Logged);
                Assert.True(missing != null);

                RunOnGui(missing, new Event { type = EventType.Layout }, 742);
                RunOnGui(missing, new Event { type = EventType.MouseDown, mousePosition = createPt, button = 0, clickCount = 1 }, 742);
                Assert.Throws<ExitGUIException>(() =>
                    RunOnGui(missing, new Event { type = EventType.MouseUp, mousePosition = createPt, button = 0, clickCount = 1 }, 742));
                Assert.Contains("Error: OnWizardCreate has not been implemented in script", logs.Logged);
                Assert.True(missing == null);
            }
            finally
            {
                if (missing != null) missing.Close();
            }
        }

        [Fact]
        public void UnmeasuredRelease_ReportsNotImplemented_And_DomainReloadClearIsQuiet()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);

            var keys = new[]
            {
                "UnityEditor.ScriptableWizard.ctor",
                "UnityEditor.ScriptableWizard.DrawWizardGUI",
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
                "UnityEditor.DetailWizardSharedStyles.ctor",
                "UnityEditor.DetailWizardSharedStyles.Instance",
                "UnityEditor.TerrainDetailMeshWizard.ctor",
                "UnityEditor.TerrainDetailMeshWizard.OnEnable",
                "UnityEditor.TerrainDetailMeshWizard.ResetDefaults",
                "UnityEditor.TerrainDetailMeshWizard.OnWizardUpdate",
                "UnityEditor.TerrainDetailMeshWizard.DrawWizardGUI",
                "UnityEditor.TerrainDetailTextureWizard.ctor",
                "UnityEditor.TerrainDetailTextureWizard.OnEnable",
                "UnityEditor.TerrainDetailTextureWizard.ResetDefaults",
                "UnityEditor.TerrainDetailTextureWizard.OnWizardUpdate",
                "UnityEditor.TerrainDetailTextureWizard.DrawWizardGUI",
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
            Assert.False(Menu.MenuItemExists("Assets/Create/Terrain/Terrain Layer"));

            var sw = Track(ScriptableObject.CreateInstance<ScriptableWizard>());
            _ = InvokePrivate(sw, "DrawWizardGUI");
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
            var unmeasuredEd = Track(Editor.CreateEditor(unmeasuredLayer));
            Assert.IsNotType<TerrainLayerInspector>(unmeasuredEd);
            Assert.Equal(0, HitsOf("UnityEditor.TerrainLayerInspector.ctor"));

            var tw = Track(ScriptableObject.CreateInstance<TerrainWizard>());
            _ = TerrainWizard.DisplayTerrainWizard<TestTerrainWizard>("T", "B");
            tw.ResetDefaults(null);
            _ = tw.terrainData;
            _ = tw.TerrainDataIsPersistent;
            tw.OnWizardUpdate();
            tw.FlushHeightmapModification();

            _ = new DetailWizardSharedStyles();
            Assert.Null(DetailWizardSharedStyles.Instance);

            var mw = Track(ScriptableObject.CreateInstance<TerrainDetailMeshWizard>());
            mw.OnEnable();
            mw.ResetDefaults(null, -1);
            mw.OnWizardUpdate();
            _ = InvokePrivate(mw, "DrawWizardGUI");

            var dtw = Track(ScriptableObject.CreateInstance<TerrainDetailTextureWizard>());
            dtw.OnEnable();
            dtw.ResetDefaults(null, -1);
            dtw.OnWizardUpdate();
            _ = InvokePrivate(dtw, "DrawWizardGUI");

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
