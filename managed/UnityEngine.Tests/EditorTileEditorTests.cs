using System;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.Tilemaps;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorTileEditorTests
    {
        static int StubHits(string id) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == id).Value;

        static void GuiPass(Event ev, Action body, int instanceId = 731)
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

        sealed class TestCustomTile : TileBase
        {
            public Sprite SpriteToReturn;
            public Color ColorToReturn = Color.white;
            public Matrix4x4 TransformToReturn = Matrix4x4.identity;
            public bool ThrowInGetTileData;
            public bool Called;
            public Vector3Int ObservedPos;
            public string ObservedGoName;
            public bool ObservedHasGrid;
            public bool ObservedHasTilemap;
            public bool ObservedHasRenderer;
            public TileData ObservedInitialData;

            public override void GetTileData(Vector3Int position, ITilemap tilemap, ref TileData tileData)
            {
                Called = true;
                ObservedPos = position;
                ObservedInitialData = tileData;
                var tm = tilemap.GetComponent<Tilemap>();
                ObservedHasTilemap = tm != null;
                ObservedGoName = tm != null ? tm.gameObject.name : null;
                ObservedHasGrid = tm != null && tm.GetComponent<Grid>() != null;
                ObservedHasRenderer = tm != null && tm.GetComponent<TilemapRenderer>() != null;
                if (ThrowInGetTileData)
                    throw new InvalidOperationException("tile-boom");
                tileData.sprite = SpriteToReturn;
                tileData.color = ColorToReturn;
                tileData.transform = TransformToReturn;
            }
        }

        static Sprite MakeSprite(out Texture2D tex)
        {
            tex = new Texture2D(8, 8, TextureFormat.RGBA32, false);
            var px = new Color32[64];
            for (int i = 0; i < px.Length; i++) px[i] = new Color32(200, 100, 50, 255);
            tex.SetPixels32(px);
            tex.Apply(false, false);
            return Sprite.Create(tex, new Rect(0, 0, 8, 8), new Vector2(0.5f, 0.5f), 8f);
        }

        [Fact]
        public void CustomEditorResolutionAndTargetlessInstantiationMatchUnity6000_0()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var tile1 = ScriptableObject.CreateInstance<Tile>();
            var tile2 = ScriptableObject.CreateInstance<Tile>();
            var custom1 = ScriptableObject.CreateInstance<TestCustomTile>();
            var custom2 = ScriptableObject.CreateInstance<TestCustomTile>();

            Editor edTile = null, edTileMulti = null, edCustom = null, edCustomMulti = null;
            TileBaseEditor targetlessBase = null;
            TileEditor targetlessTile = null;
            try
            {
                edTile = Editor.CreateEditor(tile1);
                edTileMulti = Editor.CreateEditor(new Object[] { tile1, tile2 });
                edCustom = Editor.CreateEditor(custom1);
                edCustomMulti = Editor.CreateEditor(new Object[] { custom1, custom2 });

                Assert.IsType<TileEditor>(edTile);
                Assert.IsType<TileEditor>(edTileMulti);
                Assert.IsType<TileBaseEditor>(edCustom);
                Assert.IsType<TileBaseEditor>(edCustomMulti);
                Assert.True(Attribute.IsDefined(typeof(TileBaseEditor), typeof(CanEditMultipleObjects), false));
                Assert.True(Attribute.IsDefined(typeof(TileEditor), typeof(CanEditMultipleObjects), false));

                // Targetless creation (defaultstate): neither constructor nor OnEnable throws.
                targetlessBase = ScriptableObject.CreateInstance<TileBaseEditor>();
                targetlessTile = ScriptableObject.CreateInstance<TileEditor>();
                Assert.NotNull(targetlessBase);
                Assert.NotNull(targetlessTile);
                Assert.Throws<NullReferenceException>(() => targetlessBase.RenderStaticPreview("", null, 32, 32));
                Assert.Null(GameObject.Find("Preview"));
                Assert.Throws<NullReferenceException>(() => targetlessTile.RenderStaticPreview("", null, 32, 32));
            }
            finally
            {
                if (targetlessBase != null) Object.DestroyImmediate(targetlessBase);
                if (targetlessTile != null) Object.DestroyImmediate(targetlessTile);
                if (edTile != null) Object.DestroyImmediate(edTile);
                if (edTileMulti != null) Object.DestroyImmediate(edTileMulti);
                if (edCustom != null) Object.DestroyImmediate(edCustom);
                if (edCustomMulti != null) Object.DestroyImmediate(edCustomMulti);
                Object.DestroyImmediate(tile1);
                Object.DestroyImmediate(tile2);
                Object.DestroyImmediate(custom1);
                Object.DestroyImmediate(custom2);
            }
        }

        [Fact]
        public void TileBaseEditorRenderStaticPreviewCreatesAndCleansUpPreviewTilemap()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var custom = ScriptableObject.CreateInstance<TestCustomTile>();
            var ed = Editor.CreateEditor(custom);
            try
            {
                custom.SpriteToReturn = null;
                var prevNull = ed.RenderStaticPreview("", null, 32, 32);
                Assert.Null(prevNull);
                Assert.True(custom.Called);
                Assert.Equal(Vector3Int.zero, custom.ObservedPos);
                Assert.Equal("Preview", custom.ObservedGoName);
                Assert.True(custom.ObservedHasGrid);
                Assert.True(custom.ObservedHasTilemap);
                Assert.True(custom.ObservedHasRenderer);
                Assert.Equal(new Color(0f, 0f, 0f, 0f), custom.ObservedInitialData.color);
                Assert.Null(GameObject.Find("Preview"));

                // Throwing inside GetTileData still destroys the temporary Preview GameObject.
                custom.ThrowInGetTileData = true;
                Assert.Throws<InvalidOperationException>(() => ed.RenderStaticPreview("", null, 32, 32));
                Assert.Null(GameObject.Find("Preview"));
            }
            finally
            {
                Object.DestroyImmediate(ed);
                Object.DestroyImmediate(custom);
            }
        }

        [Fact]
        public void TileEditorOnEnableBindsAllPropertiesAndOnInspectorGuiRespectsLockTransformAndSetDirty()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var spr = MakeSprite(out var tex);
            var tile = ScriptableObject.CreateInstance<Tile>();
            tile.sprite = spr;
            tile.color = Color.white;
            tile.flags = TileFlags.LockTransform;
            tile.transform = Matrix4x4.TRS(
                new Vector3(1.23456f, 2.34567f, 3.45678f),
                Quaternion.identity,
                new Vector3(2.12345f, 1.56789f, 0.54321f));
            var ed = (TileEditor)Editor.CreateEditor(tile);

            bool prevWide = EditorGUIUtility.wideMode;
            try
            {
                var bf = BindingFlags.Instance | BindingFlags.NonPublic;
                foreach (var name in new[] { "m_Color", "m_ColliderType", "m_Sprite", "m_InstancedGameObject", "m_Flags", "m_Transform" })
                {
                    var sp = typeof(TileEditor).GetField(name, bf)?.GetValue(ed) as SerializedProperty;
                    Assert.NotNull(sp);
                    Assert.Equal(name, sp.propertyPath);
                }

                // Null sprite skips DoTilePreview (0 height) and RenderStaticPreview returns null
                // without spawning a temporary Preview GameObject.
                Rect rNull = default;
                GuiPass(new Event { type = EventType.Layout }, () =>
                {
                    rNull = EditorGUILayout.BeginVertical();
                    TileEditor.DoTilePreview(null, Color.white, Matrix4x4.identity);
                    EditorGUILayout.EndVertical();
                });
                GuiPass(new Event { type = EventType.Repaint }, () =>
                {
                    rNull = EditorGUILayout.BeginVertical();
                    TileEditor.DoTilePreview(null, Color.white, Matrix4x4.identity);
                    EditorGUILayout.EndVertical();
                });
                Assert.Equal(0f, rNull.height);

                tile.sprite = null;
                Assert.Null(ed.RenderStaticPreview("", null, 32, 32));
                Assert.Null(GameObject.Find("Preview"));

                // Exercise TileEditor.OnInspectorGUI() directly (with null sprite so headless tests
                // do not require native editor checker textures; non-null sprite preview + "Sprite
                // Editor" button click are verified against Unity 6000.0.71f1 in tests/projects/tileeditor).
                var area = new Rect(0, 0, 320, 320);
                EditorGUIUtility.wideMode = true;
                var darkPopupField = typeof(EditorStyles).GetField("s_DarkPopup", BindingFlags.Static | BindingFlags.NonPublic);
                var lightPopupField = typeof(EditorStyles).GetField("s_LightPopup", BindingFlags.Static | BindingFlags.NonPublic);
                var savedDarkPopup = darkPopupField?.GetValue(null);
                var savedLightPopup = lightPopupField?.GetValue(null);
                var fakePopup = new GUIStyle { name = "MiniPopup", fixedHeight = 18 };
                darkPopupField?.SetValue(null, fakePopup);
                lightPopupField?.SetValue(null, fakePopup);
                void WithBtnHeight(Action inner)
                {
                    float prevBtnH = GUI.skin.button.fixedHeight;
                    float prevBtnW = GUI.skin.button.fixedWidth;
                    GUI.skin.button.fixedHeight = 20f;
                    GUI.skin.button.fixedWidth = 100f;
                    try { inner(); }
                    finally
                    {
                        GUI.skin.button.fixedHeight = prevBtnH;
                        GUI.skin.button.fixedWidth = prevBtnW;
                    }
                }
                try
                {
                    Rect inspRect = default;
                    Rect lastScaleRect = default;
                    GuiPass(new Event { type = EventType.Layout }, () => WithBtnHeight(() =>
                    {
                        GUILayout.BeginArea(area);
                        inspRect = EditorGUILayout.BeginVertical();
                        ed.OnInspectorGUI();
                        lastScaleRect = GUILayoutUtility.GetLastRect();
                        EditorGUILayout.EndVertical();
                        GUILayout.EndArea();
                    }), instanceId: 731);
                    GuiPass(new Event { type = EventType.Repaint }, () => WithBtnHeight(() =>
                    {
                        GUILayout.BeginArea(area);
                        inspRect = EditorGUILayout.BeginVertical();
                        ed.OnInspectorGUI();
                        lastScaleRect = GUILayoutUtility.GetLastRect();
                        EditorGUILayout.EndVertical();
                        GUILayout.EndArea();
                    }), instanceId: 731);
                    Assert.True(inspRect.height > 80f, $"inspRect={inspRect}");
                    Assert.True(lastScaleRect.height > 0f, $"lastScaleRect={lastScaleRect}");

                    // 1. With LockTransform OFF (LockColor), TransformMatrixOnGUI sits inside a
                    //    DisabledGroupScope: editing Scale.x must NOT change tile.transform or dirty tile.
                    float xFieldX = EditorGUIUtility.labelWidth + 25f;
                    float scaleRowY = lastScaleRect.y + lastScaleRect.height * 0.5f;

                    tile.flags = TileFlags.LockColor;
                    EditorUtility.ClearDirty(tile);
                    GUIUtility.keyboardControl = 0;
                    GUIUtility.hotControl = 0;
                    EditorGUI.s_RecycledEditor.EndEditing();
                    var beforeLocked = tile.transform;
                    foreach (var ev in new[]
                    {
                        new Event { type = EventType.Layout },
                        new Event { type = EventType.Repaint },
                        new Event { type = EventType.MouseDown, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                        new Event { type = EventType.MouseUp, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                        new Event { type = EventType.KeyDown, character = '9' },
                        Event.KeyboardEvent("return"),
                    })
                    {
                        GuiPass(ev, () => WithBtnHeight(() =>
                        {
                            GUILayout.BeginArea(area);
                            EditorGUILayout.BeginVertical();
                            ed.OnInspectorGUI();
                            EditorGUILayout.EndVertical();
                            GUILayout.EndArea();
                        }), instanceId: 731);
                    }
                    Assert.Equal(beforeLocked, tile.transform);
                    Assert.False(EditorUtility.IsDirty(tile));

                    // 2. With LockTransform ON, editing Scale.x at the exact same coordinates updates
                    //    tile.transform (with 3-decimal rounding) and marks tile dirty via SetDirty(tile).
                    tile.flags = TileFlags.LockTransform;
                    EditorUtility.ClearDirty(tile);
                    GUIUtility.keyboardControl = 0;
                    GUIUtility.hotControl = 0;
                    EditorGUI.s_RecycledEditor.EndEditing();
                    foreach (var ev in new[]
                    {
                        new Event { type = EventType.Layout },
                        new Event { type = EventType.Repaint },
                        new Event { type = EventType.MouseDown, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                        new Event { type = EventType.MouseUp, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                        new Event { type = EventType.KeyDown, character = '9' },
                        Event.KeyboardEvent("return"),
                    })
                    {
                        GuiPass(ev, () => WithBtnHeight(() =>
                        {
                            GUILayout.BeginArea(area);
                            EditorGUILayout.BeginVertical();
                            ed.OnInspectorGUI();
                            EditorGUILayout.EndVertical();
                            GUILayout.EndArea();
                        }), instanceId: 731);
                    }
                    Assert.Equal(9f, tile.transform.lossyScale.x, 6);
                    Assert.Equal(2.346f, tile.transform.GetColumn(3).y, 6);
                    Assert.True(EditorUtility.IsDirty(tile));
                }
                finally
                {
                    darkPopupField?.SetValue(null, savedDarkPopup);
                    lightPopupField?.SetValue(null, savedLightPopup);
                    GUIUtility.keyboardControl = 0;
                    GUIUtility.hotControl = 0;
                    EditorGUI.s_RecycledEditor.EndEditing();
                }
            }
            finally
            {
                EditorGUIUtility.wideMode = prevWide;
                Object.DestroyImmediate(ed);
                Object.DestroyImmediate(tile);
                Object.DestroyImmediate(spr);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void TransformMatrixOnGuiResetsInvalidMatrixOnClickAndPreservesUneditedValidTrs()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            // Valid TRS with >3 decimals stays exact when no edit occurs.
            var validIn = Matrix4x4.TRS(
                new Vector3(1.23456f, -2.34567f, 3.45678f),
                Quaternion.Euler(15f, 30f, 45f),
                new Vector3(2f, 1.5f, 0.5f));
            Matrix4x4 validOut = default;
            GuiPass(new Event { type = EventType.Layout }, () =>
            {
                GUILayout.BeginArea(new Rect(0, 0, 320, 240));
                validOut = TileEditor.TransformMatrixOnGUI(validIn);
                GUILayout.EndArea();
            }, instanceId: 732);
            GuiPass(new Event { type = EventType.Repaint }, () =>
            {
                GUILayout.BeginArea(new Rect(0, 0, 320, 240));
                validOut = TileEditor.TransformMatrixOnGUI(validIn);
                GUILayout.EndArea();
            }, instanceId: 732);
            Assert.Equal(validIn, validOut);

            // Invalid TRS (zero matrix): clicking "Reset Matrix" button returns Matrix4x4.identity.
            var zeroIn = Matrix4x4.zero;
            Rect area = new Rect(0, 0, 320, 240);
            Rect boxRect = default;
            float prevLabelH = 0f, prevBtnH = 0f;
            void WithTestSkinHeights(Action inner)
            {
                prevLabelH = GUI.skin.label.fixedHeight;
                prevBtnH = GUI.skin.button.fixedHeight;
                GUI.skin.label.fixedHeight = 16f;
                GUI.skin.button.fixedHeight = 20f;
                try { inner(); }
                finally
                {
                    GUI.skin.label.fixedHeight = prevLabelH;
                    GUI.skin.button.fixedHeight = prevBtnH;
                }
            }
            GuiPass(new Event { type = EventType.Layout }, () => WithTestSkinHeights(() =>
            {
                GUILayout.BeginArea(area);
                boxRect = EditorGUILayout.BeginVertical();
                TileEditor.TransformMatrixOnGUI(zeroIn);
                EditorGUILayout.EndVertical();
                GUILayout.EndArea();
            }), instanceId: 733);
            GuiPass(new Event { type = EventType.Repaint }, () => WithTestSkinHeights(() =>
            {
                GUILayout.BeginArea(area);
                boxRect = EditorGUILayout.BeginVertical();
                TileEditor.TransformMatrixOnGUI(zeroIn);
                EditorGUILayout.EndVertical();
                GUILayout.EndArea();
            }), instanceId: 733);
            Assert.True(boxRect.height >= 36f, $"boxRect={boxRect}");

            // Click near the bottom of the vertical group where the "Reset Matrix" button sits.
            var btnPoint = new Vector2(boxRect.x + 20f, boxRect.yMax - 10f);
            Matrix4x4 resetOut = zeroIn;
            GuiPass(new Event { type = EventType.MouseDown, mousePosition = btnPoint, button = 0, clickCount = 1 }, () => WithTestSkinHeights(() =>
            {
                GUILayout.BeginArea(area);
                EditorGUILayout.BeginVertical();
                resetOut = TileEditor.TransformMatrixOnGUI(zeroIn);
                EditorGUILayout.EndVertical();
                GUILayout.EndArea();
            }), instanceId: 733);
            GuiPass(new Event { type = EventType.MouseUp, mousePosition = btnPoint, button = 0, clickCount = 1 }, () => WithTestSkinHeights(() =>
            {
                GUILayout.BeginArea(area);
                EditorGUILayout.BeginVertical();
                resetOut = TileEditor.TransformMatrixOnGUI(zeroIn);
                EditorGUILayout.EndVertical();
                GUILayout.EndArea();
            }), instanceId: 733);
            Assert.Equal(Matrix4x4.identity, resetOut);

            // Valid TRS edit via keyboard on Offset.x updates TRS with 3-decimal rounding on every
            // component, editing Scale.x to '3' updates scale (confirming the click focuses Scale.x),
            // and editing Scale.x to '0' at the same coordinates rejects the change.
            GUIUtility.keyboardControl = 0;
            GUIUtility.hotControl = 0;
            EditorGUI.s_RecycledEditor.EndEditing();
            var editMat = Matrix4x4.TRS(
                new Vector3(1.23456f, 2.34567f, 3.45678f),
                Quaternion.identity,
                new Vector3(2.12345f, 1.56789f, 0.54321f));
            Rect editBox = default;

            // First Vector3Field (Offset) is at the top of editBox; third (Scale) is near the bottom.
            // With wideMode = true, label + X/Y/Z share a single 18px row per Vector3Field.
            bool prevWide = EditorGUIUtility.wideMode;
            EditorGUIUtility.wideMode = true;
            try
            {
                Rect scaleRect = default;
                GuiPass(new Event { type = EventType.Layout }, () =>
                {
                    GUILayout.BeginArea(area);
                    editBox = EditorGUILayout.BeginVertical();
                    TileEditor.TransformMatrixOnGUI(editMat);
                    scaleRect = GUILayoutUtility.GetLastRect();
                    EditorGUILayout.EndVertical();
                    GUILayout.EndArea();
                }, instanceId: 734);
                GuiPass(new Event { type = EventType.Repaint }, () =>
                {
                    GUILayout.BeginArea(area);
                    editBox = EditorGUILayout.BeginVertical();
                    TileEditor.TransformMatrixOnGUI(editMat);
                    scaleRect = GUILayoutUtility.GetLastRect();
                    EditorGUILayout.EndVertical();
                    GUILayout.EndArea();
                }, instanceId: 734);

                float xFieldX = EditorGUIUtility.labelWidth + 25f;
                float offsetRowY = editBox.y + 9f;
                float scaleRowY = scaleRect.y + scaleRect.height * 0.5f;
                Matrix4x4 edited = editMat;
                foreach (var ev in new[]
                {
                    new Event { type = EventType.MouseDown, mousePosition = new Vector2(xFieldX, offsetRowY), button = 0, clickCount = 1 },
                    new Event { type = EventType.MouseUp, mousePosition = new Vector2(xFieldX, offsetRowY), button = 0, clickCount = 1 },
                    new Event { type = EventType.KeyDown, character = '7' },
                    Event.KeyboardEvent("return"),
                })
                {
                    GuiPass(ev, () =>
                    {
                        GUILayout.BeginArea(area);
                        EditorGUILayout.BeginVertical();
                        edited = TileEditor.TransformMatrixOnGUI(edited);
                        EditorGUILayout.EndVertical();
                        GUILayout.EndArea();
                    }, instanceId: 734);
                }
                Assert.Equal(7f, edited.GetColumn(3).x, 6);
                Assert.Equal(2.346f, edited.GetColumn(3).y, 6);
                Assert.Equal(3.457f, edited.GetColumn(3).z, 6);
                Assert.Equal(2.123f, edited.lossyScale.x, 6);
                Assert.Equal(1.568f, edited.lossyScale.y, 6);
                Assert.Equal(0.543f, edited.lossyScale.z, 6);

                // Confirm (xFieldX, scaleRowY) actually focuses Scale X by editing it to '3'.
                GUIUtility.keyboardControl = 0;
                GUIUtility.hotControl = 0;
                EditorGUI.s_RecycledEditor.EndEditing();
                Matrix4x4 scaleEdited = edited;
                int scaleFocusId = 0;
                foreach (var ev in new[]
                {
                    new Event { type = EventType.MouseDown, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                    new Event { type = EventType.MouseUp, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                    new Event { type = EventType.KeyDown, character = '3' },
                    Event.KeyboardEvent("return"),
                })
                {
                    var origType = ev.type;
                    GuiPass(ev, () =>
                    {
                        GUILayout.BeginArea(area);
                        EditorGUILayout.BeginVertical();
                        scaleEdited = TileEditor.TransformMatrixOnGUI(scaleEdited);
                        EditorGUILayout.EndVertical();
                        GUILayout.EndArea();
                    }, instanceId: 734);
                    if (origType == EventType.MouseDown)
                        scaleFocusId = GUIUtility.keyboardControl;
                }
                Assert.NotEqual(0, scaleFocusId);
                Assert.Equal(3f, scaleEdited.lossyScale.x, 6);

                // Now edit Scale X at the same coordinates to '0' -> must reject zero scale and keep 'scaleEdited'.
                GUIUtility.keyboardControl = 0;
                GUIUtility.hotControl = 0;
                EditorGUI.s_RecycledEditor.EndEditing();
                Matrix4x4 zeroScaleAttempt = scaleEdited;
                int zeroFocusId = 0;
                foreach (var ev in new[]
                {
                    new Event { type = EventType.MouseDown, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                    new Event { type = EventType.MouseUp, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                    new Event { type = EventType.KeyDown, character = '0' },
                    Event.KeyboardEvent("return"),
                })
                {
                    var origType = ev.type;
                    GuiPass(ev, () =>
                    {
                        GUILayout.BeginArea(area);
                        EditorGUILayout.BeginVertical();
                        zeroScaleAttempt = TileEditor.TransformMatrixOnGUI(zeroScaleAttempt);
                        EditorGUILayout.EndVertical();
                        GUILayout.EndArea();
                    }, instanceId: 734);
                    if (origType == EventType.MouseDown)
                        zeroFocusId = GUIUtility.keyboardControl;
                }
                Assert.Equal(scaleFocusId, zeroFocusId);
                Assert.Equal(scaleEdited, zeroScaleAttempt);
            }
            finally
            {
                EditorGUIUtility.wideMode = prevWide;
                GUIUtility.keyboardControl = 0;
                GUIUtility.hotControl = 0;
                EditorGUI.s_RecycledEditor.EndEditing();
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplementedForTileEditors()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);

            var baseCtorBefore = StubHits("UnityEditor.TileBaseEditor.ctor");
            var baseRspBefore = StubHits("UnityEditor.TileBaseEditor.RenderStaticPreview");
            var tileCtorBefore = StubHits("UnityEditor.TileEditor.ctor");
            var tileOnEnableBefore = StubHits("UnityEditor.TileEditor.OnEnable");
            var tileInspBefore = StubHits("UnityEditor.TileEditor.OnInspectorGUI");
            var tilePrevBefore = StubHits("UnityEditor.TileEditor.DoTilePreview");
            var tileXformBefore = StubHits("UnityEditor.TileEditor.TransformMatrixOnGUI");
            var tileRspBefore = StubHits("UnityEditor.TileEditor.RenderStaticPreview");

            var tile = ScriptableObject.CreateInstance<Tile>();
            var custom = ScriptableObject.CreateInstance<TestCustomTile>();
            Editor edFallbackBase = null, edFallbackTile = null, edBase = null, edTile = null;
            try
            {
                // On unmeasured releases, custom editor lookup skips TileBaseEditor/TileEditor
                // so Editor.CreateEditor falls back to GenericInspector (matching pre-change behavior).
                Assert.Null(CustomEditorAttributes.FindCustomEditorTypeByType(typeof(Tile), false));
                Assert.Null(CustomEditorAttributes.FindCustomEditorTypeByType(typeof(Tile), true));
                Assert.Null(CustomEditorAttributes.FindCustomEditorTypeByType(typeof(TestCustomTile), false));
                Assert.Null(CustomEditorAttributes.FindCustomEditorTypeByType(typeof(TestCustomTile), true));

                edFallbackBase = Editor.CreateEditor(custom);
                edFallbackTile = Editor.CreateEditor(tile);
                Assert.Equal("UnityEditor.GenericInspector", edFallbackBase.GetType().FullName);
                Assert.Equal("UnityEditor.GenericInspector", edFallbackTile.GetType().FullName);
                Assert.Equal(baseCtorBefore, StubHits("UnityEditor.TileBaseEditor.ctor"));
                Assert.Equal(tileCtorBefore, StubHits("UnityEditor.TileEditor.ctor"));

                // Direct / explicit construction still emits Stubs.NotImplemented on every member.
                edBase = Editor.CreateEditor(custom, typeof(TileBaseEditor));
                Assert.IsType<TileBaseEditor>(edBase);
                Assert.Null(edBase.RenderStaticPreview("", null, 32, 32));
                Assert.False(custom.Called);
                Assert.Null(GameObject.Find("Preview"));

                edTile = Editor.CreateEditor(tile, typeof(TileEditor));
                Assert.IsType<TileEditor>(edTile);
                edTile.OnInspectorGUI();
                Assert.Null(edTile.RenderStaticPreview("", null, 32, 32));
                TileEditor.DoTilePreview(null, Color.white, Matrix4x4.identity);
                Assert.Equal(default(Matrix4x4), TileEditor.TransformMatrixOnGUI(Matrix4x4.identity));

                Assert.True(StubHits("UnityEditor.TileBaseEditor.ctor") > baseCtorBefore);
                Assert.True(StubHits("UnityEditor.TileBaseEditor.RenderStaticPreview") > baseRspBefore);
                Assert.True(StubHits("UnityEditor.TileEditor.ctor") > tileCtorBefore);
                Assert.True(StubHits("UnityEditor.TileEditor.OnEnable") > tileOnEnableBefore);
                Assert.True(StubHits("UnityEditor.TileEditor.OnInspectorGUI") > tileInspBefore);
                Assert.True(StubHits("UnityEditor.TileEditor.DoTilePreview") > tilePrevBefore);
                Assert.True(StubHits("UnityEditor.TileEditor.TransformMatrixOnGUI") > tileXformBefore);
                Assert.True(StubHits("UnityEditor.TileEditor.RenderStaticPreview") > tileRspBefore);
            }
            finally
            {
                if (edFallbackBase != null) Object.DestroyImmediate(edFallbackBase);
                if (edFallbackTile != null) Object.DestroyImmediate(edFallbackTile);
                if (edBase != null) Object.DestroyImmediate(edBase);
                if (edTile != null) Object.DestroyImmediate(edTile);
                Object.DestroyImmediate(tile);
                Object.DestroyImmediate(custom);
            }
        }
    }
}
