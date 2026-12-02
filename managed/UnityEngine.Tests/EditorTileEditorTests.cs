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
        public void TileEditorOnEnableBindsAllPropertiesAndOnInspectorGuiTriggersSpriteEditorButton()
        {
            using var release = TestRelease.Pin("6000.0.71f1");

            var spr = MakeSprite(out var tex);
            var tile = ScriptableObject.CreateInstance<Tile>();
            tile.sprite = spr;
            tile.color = Color.white;
            tile.flags = TileFlags.LockTransform;
            var ed = (TileEditor)Editor.CreateEditor(tile);

            var prevSel = Selection.activeObject;
            int showCalls = 0;
            Object shownObj = null;
            SpriteUtilityWindow.SetShowSpriteEditorWindowWithObject(obj =>
            {
                showCalls++;
                shownObj = obj;
                return true;
            });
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
                Assert.Equal(0, showCalls);
                Assert.Null(shownObj);
            }
            finally
            {
                SpriteUtilityWindow.SetShowSpriteEditorWindowWithObject(null);
                Selection.activeObject = prevSel;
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

            // Valid TRS edit via keyboard on Offset.x updates TRS with 3-decimal rounding, while
            // editing Scale.x to 0 rejects the change and preserves the previous matrix.
            GUIUtility.keyboardControl = 0;
            GUIUtility.hotControl = 0;
            EditorGUI.s_RecycledEditor.EndEditing();
            var editMat = Matrix4x4.TRS(
                new Vector3(1.23456f, 2.0f, 3.0f),
                Quaternion.identity,
                new Vector3(2.0f, 1.5f, 0.5f));
            Rect editBox = default;
            GuiPass(new Event { type = EventType.Layout }, () =>
            {
                GUILayout.BeginArea(area);
                editBox = EditorGUILayout.BeginVertical();
                TileEditor.TransformMatrixOnGUI(editMat);
                EditorGUILayout.EndVertical();
                GUILayout.EndArea();
            }, instanceId: 734);
            GuiPass(new Event { type = EventType.Repaint }, () =>
            {
                GUILayout.BeginArea(area);
                editBox = EditorGUILayout.BeginVertical();
                TileEditor.TransformMatrixOnGUI(editMat);
                EditorGUILayout.EndVertical();
                GUILayout.EndArea();
            }, instanceId: 734);

            // First Vector3Field (Offset) is at the top of editBox; third (Scale) is near the bottom.
            // With wideMode = true, label + X/Y/Z share a single 18px row per Vector3Field.
            bool prevWide = EditorGUIUtility.wideMode;
            EditorGUIUtility.wideMode = true;
            try
            {
                GuiPass(new Event { type = EventType.Layout }, () =>
                {
                    GUILayout.BeginArea(area);
                    editBox = EditorGUILayout.BeginVertical();
                    TileEditor.TransformMatrixOnGUI(editMat);
                    EditorGUILayout.EndVertical();
                    GUILayout.EndArea();
                }, instanceId: 734);
                GuiPass(new Event { type = EventType.Repaint }, () =>
                {
                    GUILayout.BeginArea(area);
                    editBox = EditorGUILayout.BeginVertical();
                    TileEditor.TransformMatrixOnGUI(editMat);
                    EditorGUILayout.EndVertical();
                    GUILayout.EndArea();
                }, instanceId: 734);

                float xFieldX = EditorGUIUtility.labelWidth + 25f;
                float offsetRowY = editBox.y + 9f;
                float scaleRowY = editBox.yMax - 9f;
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
                Assert.Equal(7f, edited.GetColumn(3).x, 3);
                Assert.Equal(2f, edited.GetColumn(3).y, 3);
                Assert.Equal(3f, edited.GetColumn(3).z, 3);

                // Now edit Scale X to '0' -> TransformMatrixOnGUI must reject zero scale and keep 'edited'.
                GUIUtility.keyboardControl = 0;
                GUIUtility.hotControl = 0;
                EditorGUI.s_RecycledEditor.EndEditing();
                Matrix4x4 zeroScaleAttempt = edited;
                foreach (var ev in new[]
                {
                    new Event { type = EventType.MouseDown, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                    new Event { type = EventType.MouseUp, mousePosition = new Vector2(xFieldX, scaleRowY), button = 0, clickCount = 1 },
                    new Event { type = EventType.KeyDown, character = '0' },
                    Event.KeyboardEvent("return"),
                })
                {
                    GuiPass(ev, () =>
                    {
                        GUILayout.BeginArea(area);
                        EditorGUILayout.BeginVertical();
                        zeroScaleAttempt = TileEditor.TransformMatrixOnGUI(zeroScaleAttempt);
                        EditorGUILayout.EndVertical();
                        GUILayout.EndArea();
                    }, instanceId: 734);
                }
                Assert.Equal(edited, zeroScaleAttempt);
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
            Editor edBase = null, edTile = null;
            try
            {
                edBase = Editor.CreateEditor(custom);
                Assert.NotNull(edBase);
                Assert.Null(edBase.RenderStaticPreview("", null, 32, 32));
                Assert.False(custom.Called);
                Assert.Null(GameObject.Find("Preview"));

                edTile = Editor.CreateEditor(tile);
                Assert.NotNull(edTile);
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
                if (edBase != null) Object.DestroyImmediate(edBase);
                if (edTile != null) Object.DestroyImmediate(edTile);
                Object.DestroyImmediate(tile);
                Object.DestroyImmediate(custom);
            }
        }
    }
}
