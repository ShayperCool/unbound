#define UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorGuiPrefsHelpersTests
    {
        [Icon("Assets/Icons/UnitBase.png")]
        sealed class UnitIconBase : MonoBehaviour { }

        [Icon("Assets/Icons/UnitParent.png")]
        class UnitIconParent : MonoBehaviour { }

        sealed class UnitIconChild : UnitIconParent { }

        sealed class UnitNoIcon : MonoBehaviour { }

        sealed class UnitAsset : ScriptableObject { }

        static int StubHits(string member) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        sealed class IsolatedEditorPrefs : IDisposable
        {
            const BindingFlags k_Static = BindingFlags.NonPublic | BindingFlags.Static;
            static readonly FieldInfo s_ValuesField = typeof(EditorPrefs).GetField("s_Values", k_Static);
            static readonly FieldInfo s_DeletedField = typeof(EditorPrefs).GetField("s_Deleted", k_Static);
            static readonly FieldInfo s_SkinIndexField = typeof(EditorGUIUtility).GetField("s_SkinIndex", k_Static);

            readonly object m_OldValues;
            readonly object m_OldDeleted;
            readonly object m_OldSkinIndex;
            readonly string m_PrevPrefsDir;
            public string Dir { get; }

            public IsolatedEditorPrefs(string prefix)
            {
                m_OldValues = s_ValuesField.GetValue(null);
                m_OldDeleted = s_DeletedField.GetValue(null);
                m_OldSkinIndex = s_SkinIndexField.GetValue(null);
                m_PrevPrefsDir = Environment.GetEnvironmentVariable("UNBOUND_EDITOR_PREFS");
                Dir = Path.Combine(Path.GetTempPath(), prefix + System.Guid.NewGuid().ToString("N"));
                Directory.CreateDirectory(Dir);
                Environment.SetEnvironmentVariable("UNBOUND_EDITOR_PREFS", Dir);
                s_ValuesField.SetValue(null, null);
                s_DeletedField.SetValue(null, null);
                EditorGUIUtility.ResetSkinIndexForTests();
            }

            public void Dispose()
            {
                Environment.SetEnvironmentVariable("UNBOUND_EDITOR_PREFS", m_PrevPrefsDir);
                s_ValuesField.SetValue(null, m_OldValues);
                s_DeletedField.SetValue(null, m_OldDeleted);
                s_SkinIndexField.SetValue(null, m_OldSkinIndex);
                try { Directory.Delete(Dir, true); } catch { }
            }
        }

        [Fact]
        public void EditorPrefsEventsAndSyncMatchUnity6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            using var prefs = new IsolatedEditorPrefs("unbound-ep-s10-");
            var events = new List<string>();
            EditorPrefs.ValueWasUpdated handler = key => events.Add(key);
            EditorPrefs.onValueWasUpdated += handler;
            try
            {
                EditorPrefs.SetInt("s10.int", 7);
                EditorPrefs.SetInt("s10.int", 7); // repeat value still fires in Unity 6000.0
                EditorPrefs.SetFloat("s10.float", 1.5f);
                EditorPrefs.SetString("s10.str", "ok");
                EditorPrefs.SetBool("s10.bool", true);

                string prefsFile = Path.Combine(prefs.Dir, "EditorPrefs");
                Assert.True(File.Exists(prefsFile));
                File.Delete(prefsFile);
                Assert.False(File.Exists(prefsFile));

                EditorPrefs.Sync();
                Assert.True(File.Exists(prefsFile));
                Assert.Contains("s10.int", File.ReadAllText(prefsFile));

                Assert.Equal(7, EditorPrefs.GetInt("s10.int"));
                Assert.Equal("ok", EditorPrefs.GetString("s10.str"));
                Assert.Equal(new[] { "s10.int", "s10.int", "s10.float", "s10.str", "s10.bool" }, events);

                int beforeDelete = events.Count;
                EditorPrefs.DeleteKey("s10.int");
                Assert.Equal(beforeDelete, events.Count);
            }
            finally
            {
                EditorPrefs.onValueWasUpdated -= handler;
            }
        }

        [Fact]
        public void EditorGuiUtilityLayoutSizingAndColorsMatchUnity6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

#pragma warning disable 618
            Assert.Equal(FocusType.Keyboard, EditorGUIUtility.native);

            // Call [Obsolete(..., true)] RGBToHSV / HSVToRGB via reflection
            var egu = typeof(EditorGUIUtility);
            var rgb2hsv = egu.GetMethod("RGBToHSV", BindingFlags.Static | BindingFlags.Public);
            var hsv2rgb3 = egu.GetMethod("HSVToRGB", BindingFlags.Static | BindingFlags.Public, null, new[] { typeof(float), typeof(float), typeof(float) }, null);
            var hsv2rgb4 = egu.GetMethod("HSVToRGB", BindingFlags.Static | BindingFlags.Public, null, new[] { typeof(float), typeof(float), typeof(float), typeof(bool) }, null);

            var args = new object[] { new Color(1f, 0f, 0f, 1f), 0f, 0f, 0f };
            rgb2hsv.Invoke(null, args);
            Assert.Equal(0f, (float)args[1], 3);
            Assert.Equal(1f, (float)args[2], 3);
            Assert.Equal(1f, (float)args[3], 3);

            var cyan = (Color)hsv2rgb3.Invoke(null, new object[] { 0.5f, 1f, 1f });
            Assert.Equal(0f, cyan.r, 3);
            Assert.Equal(1f, cyan.g, 3);
            Assert.Equal(1f, cyan.b, 3);

            var hdrTrue = (Color)hsv2rgb4.Invoke(null, new object[] { 0f, 1f, 2f, true });
            var hdrFalse = (Color)hsv2rgb4.Invoke(null, new object[] { 0f, 1f, 2f, false });
            Assert.Equal(2f, hdrTrue.r, 3);
            Assert.Equal(1f, hdrFalse.r, 3);

            float savedLabel = EditorGUIUtility.labelWidth;
            float savedField = EditorGUIUtility.fieldWidth;
            try
            {
                EditorGUIUtility.LookLikeControls(180f, 75f);
                Assert.Equal(180f, EditorGUIUtility.labelWidth);
                Assert.Equal(75f, EditorGUIUtility.fieldWidth);

                EditorGUIUtility.LookLikeControls(210f);
                Assert.Equal(210f, EditorGUIUtility.labelWidth);
                Assert.Equal(50f, EditorGUIUtility.fieldWidth);

                EditorGUIUtility.LookLikeControls();
                Assert.Equal(150f, EditorGUIUtility.labelWidth);
                Assert.Equal(50f, EditorGUIUtility.fieldWidth);

                EditorGUIUtility.LookLikeControls(190f, 80f);
                EditorGUIUtility.LookLikeInspector();
                Assert.Equal(150f, EditorGUIUtility.labelWidth);
                Assert.Equal(50f, EditorGUIUtility.fieldWidth);

                EditorGUIUtility.labelWidth = 175f;
                var r = new Rect(10f, 20f, 300f, 18f);
                Assert.Equal(new Rect(10f, 20f, 175f, 18f), EditorGUIUtility.DragZoneRect(r));
                Assert.Equal(new Rect(10f, 20f, 0f, 18f), EditorGUIUtility.DragZoneRect(r, hasLabel: false));
            }
            finally
            {
                EditorGUIUtility.labelWidth = savedLabel;
                EditorGUIUtility.fieldWidth = savedField;
            }
#pragma warning restore 618

            Assert.Equal(new Rect(0f, 0f, 1000f, 600f), EditorGUIUtility.GetMainWindowPosition());
            Assert.Equal(new Rect(300f, 200f, 400f, 300f),
                EditorGUIUtility.GetCenteredWindowPosition(new Rect(100f, 50f, 800f, 600f), new Vector2(400f, 300f)));
            Assert.Equal(new Rect(140f, 80f, 720f, 540f),
                EditorGUIUtility.GetCenteredWindowPosition(new Rect(100f, 50f, 800f, 600f), new Vector2(900f, 700f)));

            var fixedStyle = new GUIStyle { fixedWidth = 40f, fixedHeight = 16f };
            Assert.Empty(EditorGUIUtility.GetFlowLayoutedRects(new Rect(10f, 20f, 100f, 200f), fixedStyle, 5f, 4f, new List<string>()));
            var rects = EditorGUIUtility.GetFlowLayoutedRects(
                new Rect(10f, 20f, 100f, 200f), fixedStyle, 5f, 4f, new List<string> { "A", "B", "C", "D" });
            Assert.Equal(new[]
            {
                new Rect(10f, 20f, 40f, 16f),
                new Rect(55f, 20f, 40f, 16f),
                new Rect(10f, 40f, 40f, 16f),
                new Rect(55f, 40f, 40f, 16f),
            }, rects);

            var origComp = EditorGUIUtility.comparisonViewMode;
            float origMargin = EditorGUIUtility.leftMarginCoord;
            try
            {
                Assert.Equal(EditorGUIUtility.ComparisonViewMode.None, origComp);
                EditorGUIUtility.comparisonViewMode = EditorGUIUtility.ComparisonViewMode.Original;
                Assert.Equal(EditorGUIUtility.ComparisonViewMode.Original, EditorGUIUtility.comparisonViewMode);
                EditorGUIUtility.comparisonViewMode = EditorGUIUtility.ComparisonViewMode.Modified;
                Assert.Equal(EditorGUIUtility.ComparisonViewMode.Modified, EditorGUIUtility.comparisonViewMode);

                EditorGUIUtility.leftMarginCoord = 42.5f;
                Assert.Equal(42.5f, EditorGUIUtility.leftMarginCoord);
            }
            finally
            {
                EditorGUIUtility.comparisonViewMode = origComp;
                EditorGUIUtility.leftMarginCoord = origMargin;
            }

            Assert.Equal((EventType)1000, EditorGUIUtility.magnifyGestureEventType);
            Assert.Equal((EventType)1001, EditorGUIUtility.swipeGestureEventType);
            Assert.Equal((EventType)1002, EditorGUIUtility.rotateGestureEventType);
        }

        [Fact]
        public void EditorGuiUtilityContentsSkinCallbacksAndObjectsMatchUnity6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            // TextContent
            var tc1 = EditorGUIUtility.TextContent("PlainUnit");
            var tc2 = EditorGUIUtility.TextContent("PlainUnit");
            Assert.Same(tc1, tc2);
            Assert.Equal("PlainUnit", tc1.text);
            Assert.Equal("", tc1.tooltip);
            var tcTip = EditorGUIUtility.TextContent("  Title  |  Hint  ");
            Assert.Equal("Title", tcTip.text);
            Assert.Equal("Hint", tcTip.tooltip);
            var tcNull = EditorGUIUtility.TextContent(null);
            Assert.Equal("", tcNull.text);

            // TempContent overloads and singleton reuse
            var texA = new Texture2D(2, 2);
            var texB = new Texture2D(2, 2);
            try
            {
                var g1 = EditorGUIUtility.TempContent("one");
                var g2 = EditorGUIUtility.TempContent("lbl", "tip");
                Assert.Same(g1, g2);
                Assert.Equal("lbl", g2.text);
                Assert.Equal("tip", g2.tooltip);
                Assert.Null(g2.image);

                var gImg = EditorGUIUtility.TempContent(texA);
                Assert.NotSame(g2, gImg);
                Assert.Same(texA, gImg.image);
                Assert.Null(gImg.text);
                Assert.Null(gImg.tooltip);

                var gStrImg = EditorGUIUtility.TempContent("cap", texB);
                Assert.NotSame(gImg, gStrImg);
                Assert.Equal("cap", gStrImg.text);
                Assert.Same(texB, gStrImg.image);
                Assert.Null(gStrImg.tooltip);

                var arr1 = EditorGUIUtility.TempContent(new[] { "a", "b" });
                Assert.Equal(2, arr1.Length);
                Assert.Equal("a", arr1[0].text);
                Assert.Equal("b", arr1[1].text);

                var arr2 = EditorGUIUtility.TempContent(new[] { "x", "y" }, new[] { "tx", "ty" });
                Assert.Equal("x", arr2[0].text);
                Assert.Equal("tx", arr2[0].tooltip);
                Assert.Equal("y", arr2[1].text);
                Assert.Equal("ty", arr2[1].tooltip);

                var st1 = EditorGUIUtility.GetBasicTextureStyle(texA);
                Assert.Same(texA, st1.normal.background);
                var st2 = EditorGUIUtility.GetBasicTextureStyle(texB);
                Assert.Same(st1, st2);
                Assert.Same(texB, st2.normal.background);
            }
            finally
            {
                Object.DestroyImmediate(texA);
                Object.DestroyImmediate(texB);
            }

            // GetIconPathFromAttribute
            Assert.Equal("Assets/Icons/UnitBase.png", EditorGUIUtility.GetIconPathFromAttribute(typeof(UnitIconBase)));
            Assert.Equal("Assets/Icons/UnitParent.png", EditorGUIUtility.GetIconPathFromAttribute(typeof(UnitIconChild)));
            Assert.Null(EditorGUIUtility.GetIconPathFromAttribute(typeof(UnitNoIcon)));

            // skinIndex, Internal_SwitchSkin, GetHyperlinkColorForSkin, isProSkin & UserSkin interaction
            using (new IsolatedEditorPrefs("unbound-skin-s10-"))
            {
                var skinPrefEvents = new List<string>();
                EditorPrefs.ValueWasUpdated skinPrefHandler = k => skinPrefEvents.Add(k);
                EditorPrefs.onValueWasUpdated += skinPrefHandler;
                try
                {
                    Assert.Equal(1, EditorGUIUtility.skinIndex);
                    Assert.True(EditorGUIUtility.isProSkin);

                    EditorGUIUtility.skinIndex = 0;
                    Assert.Equal(0, EditorGUIUtility.skinIndex);
                    Assert.False(EditorGUIUtility.isProSkin);
                    Assert.Equal("#0000FF", EditorGUIUtility.GetHyperlinkColorForSkin());
                    Assert.Equal(0, EditorPrefs.GetInt("UserSkin", -999));
                    Assert.Empty(skinPrefEvents);

                    EditorGUIUtility.Internal_SwitchSkin();
                    Assert.Equal(1, EditorGUIUtility.skinIndex);
                    Assert.True(EditorGUIUtility.isProSkin);
                    Assert.Equal("#40a0ff", EditorGUIUtility.GetHyperlinkColorForSkin());
                    Assert.Equal(1, EditorPrefs.GetInt("UserSkin", -999));
                    Assert.Empty(skinPrefEvents);

                    // Updating UserSkin via EditorPrefs after skinIndex initialization does not alter live skinIndex.
                    EditorPrefs.SetInt("UserSkin", 0);
                    Assert.Equal(1, EditorGUIUtility.skinIndex);
                    Assert.True(EditorGUIUtility.isProSkin);
                    Assert.Equal(0, EditorPrefs.GetInt("UserSkin", -999));
                    Assert.Equal(new[] { "UserSkin" }, skinPrefEvents);

                    skinPrefEvents.Clear();
                    EditorGUIUtility.Internal_SwitchSkin();
                    Assert.Equal(0, EditorGUIUtility.skinIndex);
                    Assert.False(EditorGUIUtility.isProSkin);
                    Assert.Equal("#0000FF", EditorGUIUtility.GetHyperlinkColorForSkin());
                    Assert.Equal(0, EditorPrefs.GetInt("UserSkin", -999));
                    Assert.Empty(skinPrefEvents);
                }
                finally
                {
                    EditorPrefs.onValueWasUpdated -= skinPrefHandler;
                }
            }

            // BeginPropertyCallback & contextualPropertyMenu / ContextualPropertyMenuCallback
            Rect seenRect = default;
            Action<Rect, SerializedProperty> beginHandler = (r, _) => seenRect = r;
            EditorGUIUtility.beginProperty += beginHandler;
            try
            {
                EditorGUIUtility.BeginPropertyCallback(new Rect(1f, 2f, 3f, 4f), null);
                Assert.Equal(new Rect(1f, 2f, 3f, 4f), seenRect);
            }
            finally
            {
                EditorGUIUtility.beginProperty -= beginHandler;
            }

            var itemCounts = new List<int>();
            Action<GenericMenu, SerializedProperty> ctxHandler = (gm, _) => itemCounts.Add(gm.GetItemCount());
            EditorGUIUtility.contextualPropertyMenu += ctxHandler;
            try
            {
                EditorGUIUtility.ContextualPropertyMenuCallback(new GenericMenu(), null);
                var nonEmpty = new GenericMenu();
                nonEmpty.AddItem(new GUIContent("Item"), false, () => { });
                EditorGUIUtility.ContextualPropertyMenuCallback(nonEmpty, null);
                Assert.Equal(new[] { 0, 2 }, itemCounts);
            }
            finally
            {
                EditorGUIUtility.contextualPropertyMenu -= ctxHandler;
            }

            // GetObjectNameWithInfo (shared with ObjectContent)
            var go = new GameObject("UnitObj");
            var meshRenderer = go.AddComponent<MeshRenderer>();
            var comp = go.AddComponent<UnitNoIcon>();
            var so = ScriptableObject.CreateInstance<UnitAsset>();
            so.name = "MySo";
            var guiSkin = ScriptableObject.CreateInstance<GUISkin>();
            guiSkin.name = "UnitSkin";
            var texObj = new Texture2D(2, 2) { name = "MyTex" };
            var destroyed = new GameObject("Gone");
            Object.DestroyImmediate(destroyed);
            try
            {
                Assert.Equal("", EditorGUIUtility.GetObjectNameWithInfo(null));
                Assert.Equal("", EditorGUIUtility.GetObjectNameWithInfo(destroyed));
                Assert.Equal("UnitObj", EditorGUIUtility.GetObjectNameWithInfo(go));
                Assert.Equal("UnitObj (Transform)", EditorGUIUtility.GetObjectNameWithInfo(go.transform));
                Assert.Equal("UnitObj (Mesh Renderer)", EditorGUIUtility.GetObjectNameWithInfo(meshRenderer));
                Assert.Equal("UnitObj (Unit No Icon)", EditorGUIUtility.GetObjectNameWithInfo(comp));
                Assert.Equal("MySo (Unit Asset)", EditorGUIUtility.GetObjectNameWithInfo(so));
                Assert.Equal("UnitSkin (GUI Skin)", EditorGUIUtility.GetObjectNameWithInfo(guiSkin));
                Assert.Equal("MyTex", EditorGUIUtility.GetObjectNameWithInfo(texObj));
                Assert.Equal(EditorGUIUtility.GetObjectNameWithInfo(comp), EditorGUIUtility.ObjectContent(comp, typeof(UnitNoIcon)).text);
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(so);
                Object.DestroyImmediate(guiSkin);
                Object.DestroyImmediate(texObj);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsNotImplementedForAllGatedMembers()
        {
            using var prefs = new IsolatedEditorPrefs("unbound-ep-unm-");

            int prefEventsWhileUnmeasured = 0;
            EditorPrefs.ValueWasUpdated measuredPrefHandler = _ => prefEventsWhileUnmeasured++;
            using (TestRelease.Pin(TestRelease.Measured))
                EditorPrefs.onValueWasUpdated += measuredPrefHandler;

            var go = new GameObject("UnmObj");
            var tex = new Texture2D(2, 2);
            try
            {
                using var _ = TestRelease.Pin(TestRelease.Unmeasured);

                int epSync = StubHits("UnityEditor.EditorPrefs.Sync");
                int epEvt = StubHits("UnityEditor.EditorPrefs.onValueWasUpdated");
                int skinIdx = StubHits("UnityEditor.EditorGUIUtility.skinIndex");
                int switchSkin = StubHits("UnityEditor.EditorGUIUtility.Internal_SwitchSkin");
                int hyper = StubHits("UnityEditor.EditorGUIUtility.GetHyperlinkColorForSkin");
                int ctxEvt = StubHits("UnityEditor.EditorGUIUtility.contextualPropertyMenu");
                int beginCb = StubHits("UnityEditor.EditorGUIUtility.BeginPropertyCallback");
                int ctxCb = StubHits("UnityEditor.EditorGUIUtility.ContextualPropertyMenuCallback");
                int nameInfo = StubHits("UnityEditor.EditorGUIUtility.GetObjectNameWithInfo");
                int mainWin = StubHits("UnityEditor.EditorGUIUtility.GetMainWindowPosition");
                int centered = StubHits("UnityEditor.EditorGUIUtility.GetCenteredWindowPosition");
                int flow = StubHits("UnityEditor.EditorGUIUtility.GetFlowLayoutedRects");
                int tc = StubHits("UnityEditor.EditorGUIUtility.TextContent");
                int iconAttr = StubHits("UnityEditor.EditorGUIUtility.GetIconPathFromAttribute");
                int temp = StubHits("UnityEditor.EditorGUIUtility.TempContent");
                int basicTex = StubHits("UnityEditor.EditorGUIUtility.GetBasicTextureStyle");
                int lookCtrl = StubHits("UnityEditor.EditorGUIUtility.LookLikeControls");
                int lookInsp = StubHits("UnityEditor.EditorGUIUtility.LookLikeInspector");
                int dragZone = StubHits("UnityEditor.EditorGUIUtility.DragZoneRect");
                int rgb2hsv = StubHits("UnityEditor.EditorGUIUtility.RGBToHSV");
                int hsv2rgb = StubHits("UnityEditor.EditorGUIUtility.HSVToRGB");
                int compMode = StubHits("UnityEditor.EditorGUIUtility.comparisonViewMode");
                int leftMargin = StubHits("UnityEditor.EditorGUIUtility.leftMarginCoord");
                int magnify = StubHits("UnityEditor.EditorGUIUtility.magnifyGestureEventType");
                int swipe = StubHits("UnityEditor.EditorGUIUtility.swipeGestureEventType");
                int rotate = StubHits("UnityEditor.EditorGUIUtility.rotateGestureEventType");

                EditorPrefs.Sync();
                Assert.Equal(epSync + 1, StubHits("UnityEditor.EditorPrefs.Sync"));
                EditorPrefs.ValueWasUpdated noopPref = _ => { };
                EditorPrefs.onValueWasUpdated += noopPref;
                EditorPrefs.onValueWasUpdated -= noopPref;
                Assert.Equal(epEvt + 1, StubHits("UnityEditor.EditorPrefs.onValueWasUpdated"));
                EditorPrefs.SetInt("unm.k", 1);
                Assert.Equal(0, prefEventsWhileUnmeasured);

                Assert.Equal(0, EditorGUIUtility.skinIndex);
                EditorGUIUtility.skinIndex = 1;
                Assert.Equal(skinIdx + 2, StubHits("UnityEditor.EditorGUIUtility.skinIndex"));
                EditorGUIUtility.Internal_SwitchSkin();
                Assert.Equal(switchSkin + 1, StubHits("UnityEditor.EditorGUIUtility.Internal_SwitchSkin"));
                Assert.Null(EditorGUIUtility.GetHyperlinkColorForSkin());
                Assert.Equal(hyper + 1, StubHits("UnityEditor.EditorGUIUtility.GetHyperlinkColorForSkin"));

                Action<GenericMenu, SerializedProperty> noopCtx = (_, _) => { };
                EditorGUIUtility.contextualPropertyMenu += noopCtx;
                EditorGUIUtility.contextualPropertyMenu -= noopCtx;
                Assert.Equal(ctxEvt + 1, StubHits("UnityEditor.EditorGUIUtility.contextualPropertyMenu"));
                EditorGUIUtility.BeginPropertyCallback(default, null);
                Assert.Equal(beginCb + 1, StubHits("UnityEditor.EditorGUIUtility.BeginPropertyCallback"));
                EditorGUIUtility.ContextualPropertyMenuCallback(new GenericMenu(), null);
                Assert.Equal(ctxCb + 1, StubHits("UnityEditor.EditorGUIUtility.ContextualPropertyMenuCallback"));
                Assert.Null(EditorGUIUtility.GetObjectNameWithInfo(go));
                Assert.Equal(nameInfo + 1, StubHits("UnityEditor.EditorGUIUtility.GetObjectNameWithInfo"));
                Assert.Equal(default, EditorGUIUtility.GetMainWindowPosition());
                Assert.Equal(mainWin + 1, StubHits("UnityEditor.EditorGUIUtility.GetMainWindowPosition"));
                Assert.Equal(default, EditorGUIUtility.GetCenteredWindowPosition(default, default));
                Assert.Equal(centered + 1, StubHits("UnityEditor.EditorGUIUtility.GetCenteredWindowPosition"));
                Assert.Empty(EditorGUIUtility.GetFlowLayoutedRects(default, new GUIStyle(), 0f, 0f, new List<string>()));
                Assert.Equal(flow + 1, StubHits("UnityEditor.EditorGUIUtility.GetFlowLayoutedRects"));
                Assert.Null(EditorGUIUtility.TextContent("x"));
                Assert.Equal(tc + 1, StubHits("UnityEditor.EditorGUIUtility.TextContent"));
                Assert.Null(EditorGUIUtility.GetIconPathFromAttribute(typeof(UnitIconBase)));
                Assert.Equal(iconAttr + 1, StubHits("UnityEditor.EditorGUIUtility.GetIconPathFromAttribute"));

                Assert.Null(EditorGUIUtility.TempContent("a", "b"));
                Assert.Null(EditorGUIUtility.TempContent(tex));
                Assert.Null(EditorGUIUtility.TempContent("a", tex));
                Assert.Empty(EditorGUIUtility.TempContent(new[] { "a" }));
                Assert.Empty(EditorGUIUtility.TempContent(new[] { "a" }, new[] { "b" }));
                Assert.Equal(temp + 5, StubHits("UnityEditor.EditorGUIUtility.TempContent"));

                Assert.Null(EditorGUIUtility.GetBasicTextureStyle(tex));
                Assert.Equal(basicTex + 1, StubHits("UnityEditor.EditorGUIUtility.GetBasicTextureStyle"));
#pragma warning disable 618
                EditorGUIUtility.LookLikeControls(10f, 20f);
                EditorGUIUtility.LookLikeControls(10f);
                EditorGUIUtility.LookLikeControls();
                Assert.Equal(lookCtrl + 3, StubHits("UnityEditor.EditorGUIUtility.LookLikeControls"));
                EditorGUIUtility.LookLikeInspector();
                Assert.Equal(lookInsp + 1, StubHits("UnityEditor.EditorGUIUtility.LookLikeInspector"));
#pragma warning restore 618
                Assert.Equal(default, EditorGUIUtility.DragZoneRect(default));
                Assert.Equal(dragZone + 1, StubHits("UnityEditor.EditorGUIUtility.DragZoneRect"));

                var egu = typeof(EditorGUIUtility);
                egu.GetMethod("RGBToHSV", BindingFlags.Static | BindingFlags.Public).Invoke(null, new object[] { Color.red, 0f, 0f, 0f });
                Assert.Equal(rgb2hsv + 1, StubHits("UnityEditor.EditorGUIUtility.RGBToHSV"));
                egu.GetMethod("HSVToRGB", BindingFlags.Static | BindingFlags.Public, null, new[] { typeof(float), typeof(float), typeof(float) }, null).Invoke(null, new object[] { 0f, 1f, 1f });
                egu.GetMethod("HSVToRGB", BindingFlags.Static | BindingFlags.Public, null, new[] { typeof(float), typeof(float), typeof(float), typeof(bool) }, null).Invoke(null, new object[] { 0f, 1f, 1f, true });
                Assert.Equal(hsv2rgb + 2, StubHits("UnityEditor.EditorGUIUtility.HSVToRGB"));

                Assert.Equal(default, EditorGUIUtility.comparisonViewMode);
                EditorGUIUtility.comparisonViewMode = EditorGUIUtility.ComparisonViewMode.Original;
                Assert.Equal(compMode + 2, StubHits("UnityEditor.EditorGUIUtility.comparisonViewMode"));
                Assert.Equal(0f, EditorGUIUtility.leftMarginCoord);
                EditorGUIUtility.leftMarginCoord = 5f;
                Assert.Equal(leftMargin + 2, StubHits("UnityEditor.EditorGUIUtility.leftMarginCoord"));
                Assert.Equal(default, EditorGUIUtility.magnifyGestureEventType);
                Assert.Equal(magnify + 1, StubHits("UnityEditor.EditorGUIUtility.magnifyGestureEventType"));
                Assert.Equal(default, EditorGUIUtility.swipeGestureEventType);
                Assert.Equal(swipe + 1, StubHits("UnityEditor.EditorGUIUtility.swipeGestureEventType"));
                Assert.Equal(default, EditorGUIUtility.rotateGestureEventType);
                Assert.Equal(rotate + 1, StubHits("UnityEditor.EditorGUIUtility.rotateGestureEventType"));
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(tex);
                using (TestRelease.Pin(TestRelease.Measured))
                    EditorPrefs.onValueWasUpdated -= measuredPrefHandler;
            }
        }
    }
}
