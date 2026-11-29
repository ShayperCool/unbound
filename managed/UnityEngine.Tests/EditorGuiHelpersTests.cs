using System;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Emit;
using Unity.Properties;
using UnityEditor;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class EditorGuiHelpersTests
    {
        sealed class Capture : ILogHandler
        {
            public readonly List<string> Lines = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(string.Format(format, args));
            public void LogException(Exception exception, Object context) => Lines.Add(exception.ToString());
        }

        sealed class SampleShaderGUI : ShaderGUI
        {
            public static MaterialProperty CallFind(string name, MaterialProperty[] props) => FindProperty(name, props);
            public static MaterialProperty CallFind(string name, MaterialProperty[] props, bool mandatory) => FindProperty(name, props, mandatory);
        }

        abstract class AbstractShaderGUI : ShaderGUI { }

        [Fact]
        public void ShaderGuiFindPropertyAssignAndUtilityWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            static MaterialProperty MakeProp(string name)
            {
                var p = new MaterialProperty();
                typeof(MaterialProperty).GetField("m_Name", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(p, name);
                return p;
            }
            var propA = MakeProp("_Color");
            var propB = MakeProp("_MainTex");
            var arr = new[] { null, propA, propB };

            Assert.Same(propA, SampleShaderGUI.CallFind("_Color", arr));
            Assert.Same(propB, SampleShaderGUI.CallFind("_MainTex", arr, false));
            Assert.Null(SampleShaderGUI.CallFind("_Missing", arr, false));

            var ex = Assert.Throws<ArgumentException>(() => SampleShaderGUI.CallFind("_Missing", arr));
            Assert.Equal("Could not find MaterialProperty: '_Missing', Num properties: 3", ex.Message);
            Assert.Throws<NullReferenceException>(() => SampleShaderGUI.CallFind("_Color", null, false));

            var sh1 = Shader.Create("Test/S1", 2000);
            var sh2 = Shader.Create("Test/S2", 2000);
            var mat = new Material(sh1);
            var gui = new SampleShaderGUI();
            try
            {
                gui.OnClosed(mat);
                gui.AssignNewShaderToMaterial(mat, sh1, sh2);
                Assert.Same(sh2, mat.shader);

                Assert.IsType<StandardShaderGUI>(ShaderGUIUtility.CreateShaderGUI("StandardShaderGUI"));
                Assert.IsType<StandardShaderGUI>(ShaderGUIUtility.CreateShaderGUI("UnityEditor.StandardShaderGUI"));

                var assemblies = (List<Assembly>)typeof(Unbound.Runtime.GameDomain)
                    .GetField("s_Assemblies", BindingFlags.NonPublic | BindingFlags.Static)!.GetValue(null)!;
                assemblies.Add(typeof(EditorGuiHelpersTests).Assembly);
                try
                {
                    var created = ShaderGUIUtility.CreateShaderGUI(typeof(SampleShaderGUI).FullName);
                    Assert.IsType<SampleShaderGUI>(created);
                    Assert.Throws<MissingMethodException>(() => ShaderGUIUtility.CreateShaderGUI(typeof(AbstractShaderGUI).FullName));
                }
                finally { assemblies.Remove(typeof(EditorGuiHelpersTests).Assembly); }
                Assert.Null(ShaderGUIUtility.CreateShaderGUI(null));
                Assert.Null(ShaderGUIUtility.CreateShaderGUI(""));
                Assert.Null(ShaderGUIUtility.CreateShaderGUI("NoSuchShaderGUI_Test"));

                // Default virtual methods delegate to MaterialEditor's default GUI methods.
                var prevHandler = Debug.unityLogger.logHandler;
                var capture = new Capture();
                Debug.unityLogger.logHandler = capture;
                string[] matStubs =
                {
                    "UnityEditor.MaterialEditor.DefaultPreviewGUI",
                    "UnityEditor.MaterialEditor.DefaultPreviewSettingsGUI",
                };
                foreach (var s in matStubs) Unbound.Runtime.Stubs.Forget(s);
                var matEditor = (MaterialEditor)Editor.CreateEditor(mat);
                float savedFw = EditorGUIUtility.fieldWidth;
                float savedLw = EditorGUIUtility.labelWidth;
                var prevEvent = Event.current;
                var darkPopupField = typeof(EditorStyles).GetField("s_DarkPopup", BindingFlags.Static | BindingFlags.NonPublic)!;
                var lightPopupField = typeof(EditorStyles).GetField("s_LightPopup", BindingFlags.Static | BindingFlags.NonPublic)!;
                var savedDarkPopup = darkPopupField.GetValue(null);
                var savedLightPopup = lightPopupField.GetValue(null);
                var fakePopup = new GUIStyle { name = "MiniPopup", fixedHeight = 18 };
                darkPopupField.SetValue(null, fakePopup);
                lightPopupField.SetValue(null, fakePopup);
                EditorStyles.SetToggleForTests(new GUIStyle { name = "toggle", fixedWidth = 14, fixedHeight = 14 });
                try
                {
                    gui.OnMaterialPreviewGUI(matEditor, new Rect(0, 0, 64, 64), GUIStyle.none);
                    gui.OnMaterialInteractivePreviewGUI(matEditor, new Rect(0, 0, 64, 64), GUIStyle.none);
                    gui.OnMaterialPreviewSettingsGUI(matEditor);
                    foreach (var s in matStubs)
                        Assert.Contains(capture.Lines, l => l.Contains(s + " is not implemented yet"));

                    // ShaderGUI.OnGUI delegates to MaterialEditor.PropertiesDefaultGUI (which calls SetDefaultGUIWidths).
                    EditorGUIUtility.fieldWidth = 123f;
                    foreach (var evType in new[] { EventType.Layout, EventType.Repaint })
                    {
                        Event.current = new Event { type = evType };
                        GUIUtility.BeginGUI(0, 991, 1);
                        try
                        {
                            GUILayout.BeginArea(new Rect(0, 0, 300, 100));
                            gui.OnGUI(matEditor, Array.Empty<MaterialProperty>());
                            GUILayout.EndArea();
                        }
                        finally
                        {
                            GUIUtility.EndGUI(1);
                        }
                    }
                    Assert.Equal(64f, EditorGUIUtility.fieldWidth);
                }
                finally
                {
                    darkPopupField.SetValue(null, savedDarkPopup);
                    lightPopupField.SetValue(null, savedLightPopup);
                    EditorStyles.SetToggleForTests(null);
                    Event.current = prevEvent;
                    EditorGUIUtility.fieldWidth = savedFw;
                    EditorGUIUtility.labelWidth = savedLw;
                    foreach (var s in matStubs) Unbound.Runtime.Stubs.Forget(s);
                    Debug.unityLogger.logHandler = prevHandler;
                    Object.DestroyImmediate(matEditor);
                }
            }
            finally
            {
                Object.DestroyImmediate(mat);
                Object.DestroyImmediate(sh1);
                Object.DestroyImmediate(sh2);
            }
        }

        [Fact]
        public void L10nAndEditorGuiUtilityIconsAndContentWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            var tex = new Texture2D(2, 2, TextureFormat.RGBA32, false) { name = "UnitTex" };
            tex.SetPixel(0, 0, new Color(0.8f, 0.2f, 0.1f, 0.5f));
            tex.Apply();
            try
            {
                // LoadIcon does not log on missing; LoadIconRequired logs Unity's error.
                Assert.NotNull(EditorGUIUtility.LoadIcon("Transform Icon"));
                Assert.Null(EditorGUIUtility.LoadIcon("__MissingIcon_NoLog__"));
                Assert.Empty(capture.Lines);

                Assert.Null(EditorGUIUtility.LoadIconRequired("__MissingIcon_Req__"));
                Assert.Single(capture.Lines);
                Assert.StartsWith("Unable to load the icon: '__MissingIcon_Req__'.", capture.Lines[0]);

                // L10n.TextContent caches and loads icons by name.
                var c1 = L10n.TextContent("UnitL10nA", "TipA");
                var c2 = L10n.TextContent("UnitL10nA", "TipA");
                Assert.Same(c1, c2);
                Assert.Equal("UnitL10nA", c1.text);
                Assert.Equal("TipA", c1.tooltip);

                var cIcon = L10n.TextContent("UnitL10nIcon", "TipI", "Transform Icon");
                Assert.NotNull(cIcon.image);
                Assert.Equal("UnitL10nIcon", cIcon.text);
                Assert.Equal("TipI", cIcon.tooltip);

                var wiTex = L10n.TextContentWithIcon("WI_Tex", "TipW", tex);
                Assert.Same(tex, wiTex.image);
                var wiNone = L10n.TextContentWithIcon("WI_None", MessageType.None);
                Assert.Null(wiNone.image);

                var ic1 = L10n.IconContent("Transform Icon", "UnitIconTip");
                var ic2 = L10n.IconContent("Transform Icon", "UnitIconTip");
                Assert.Same(ic1, ic2);
                Assert.NotNull(ic1.image);
                Assert.Equal("UnitIconTip", ic1.tooltip);

                var icTex = L10n.IconContent(tex, "UnitTexTip");
                Assert.Same(tex, icTex.image);
                Assert.Equal("UnitTexTip", icTex.tooltip);

                var icGen = EditorGUIUtility.TrIconContent<Transform>("UnitGenTip");
                Assert.NotNull(icGen.image);
                Assert.Equal("UnitGenTip", icGen.tooltip);

                var lightened = EditorGUIUtility.LightenTexture(tex);
                Assert.NotNull(lightened);
                Assert.NotSame(tex, lightened);
                Assert.Equal(HideFlags.HideAndDontSave, lightened.hideFlags);
                var lp = lightened.GetPixel(0, 0);
                Assert.Equal(0.8f, lp.r, 2);
                Assert.Equal(0.8f, lp.g, 2);
                Assert.Equal(0.8f, lp.b, 2);
                Assert.Equal(0.5f, lp.a, 2);
                Object.DestroyImmediate(lightened);

                Assert.Throws<ArgumentNullException>(() => EditorGUIUtility.FindTexture((Type)null));

                // LoadIconRequired logs error for missing, empty, and null names.
                int beforeEmpty = capture.Lines.Count;
                Assert.Null(EditorGUIUtility.LoadIconRequired(""));
                Assert.Equal(beforeEmpty + 1, capture.Lines.Count);
                Assert.Contains("Unable to load the icon: ''", capture.Lines[^1]);
                Assert.Null(EditorGUIUtility.LoadIconRequired(null));
                Assert.Equal(beforeEmpty + 2, capture.Lines.Count);

                // L10n.TextContentWithIcon(string, string) splits "Label|Tip" and trims.
                var piped = L10n.TextContentWithIcon(" Label | Tip ", "Transform Icon");
                Assert.Equal("Label", piped.text);
                Assert.Equal("Tip", piped.tooltip);
                Assert.NotNull(piped.image);
                var parts = EditorGUIUtility.GetNameAndTooltipString("A | B");
                Assert.Equal(new[] { "A", "A", "B" }, parts);
                int beforeTooMany = capture.Lines.Count;
                EditorGUIUtility.GetNameAndTooltipString("A|B|C");
                Assert.Equal(beforeTooMany + 1, capture.Lines.Count);
                Assert.Contains("Too many strings", capture.Lines[^1]);

                // TempContent(string) reuses a single buffer; L10n.TempContent(texts, tooltips) follows enableEditorLocalization.
                var t1 = L10n.TempContent("First");
                Assert.Equal("First", t1.text);
                var t2 = L10n.TempContent("Second");
                Assert.Same(t1, t2);
                Assert.Equal("Second", t2.text);

                bool origLoc = LocalizationDatabase.enableEditorLocalization;
                try
                {
                    LocalizationDatabase.enableEditorLocalization = false;
                    var l10nArrOff = L10n.TempContent(new[] { "A", "B" }, new[] { "TA", "TB" });
                    Assert.Equal(2, l10nArrOff.Length);
                    Assert.Equal("A", l10nArrOff[0].text);
                    Assert.Equal("TA", l10nArrOff[0].tooltip);
                    Assert.Equal("TB", l10nArrOff[1].tooltip);

                    LocalizationDatabase.enableEditorLocalization = true;
                    var l10nArrOn = L10n.TempContent(new[] { "A", "B" }, new[] { "TA", "TB" });
                    Assert.Equal(2, l10nArrOn.Length);
                    Assert.Equal("A", l10nArrOn[0].text);
                    Assert.Equal("", l10nArrOn[0].tooltip);
                }
                finally { LocalizationDatabase.enableEditorLocalization = origLoc; }

                var trArr = EditorGUIUtility.TrTempContent(new[] { "A", "B" }, new[] { "TA", "TB" });
                Assert.Equal("TA", trArr[0].tooltip);
                Assert.Equal("TB", trArr[1].tooltip);

                // Dynamic assembly carrying [assembly: UnityEditor.LocalizationAttribute]:
                // when enableEditorLocalization is true, L10n skips '|' splitting, returns uncached
                // instances, and preserves tooltips in TempContent(texts, tooltips); when false,
                // it splits '|', caches, and preserves tooltips.
                var dynAsm = AssemblyBuilder.DefineDynamicAssembly(
                    new AssemblyName("DynamicLocalizedProbeAsm"),
                    AssemblyBuilderAccess.Run,
                    new[] { new CustomAttributeBuilder(typeof(LocalizationAttribute).GetConstructor(new[] { typeof(string) })!, new object[] { "TestGroup" }) });
                var dynMod = dynAsm.DefineDynamicModule("Main");
                var dynType = dynMod.DefineType("Caller", TypeAttributes.Public | TypeAttributes.Abstract | TypeAttributes.Sealed);
                void EmitForward(string name, MethodInfo target, Type[] paramTypes)
                {
                    var mb = dynType.DefineMethod(name, MethodAttributes.Public | MethodAttributes.Static, target.ReturnType, paramTypes);
                    var il = mb.GetILGenerator();
                    for (int i = 0; i < paramTypes.Length; i++) il.Emit(OpCodes.Ldarg, i);
                    il.Emit(OpCodes.Call, target);
                    il.Emit(OpCodes.Ret);
                }
                EmitForward("WithIcon", typeof(L10n).GetMethod(nameof(L10n.TextContentWithIcon), new[] { typeof(string), typeof(string) })!, new[] { typeof(string), typeof(string) });
                EmitForward("Text", typeof(L10n).GetMethod(nameof(L10n.TextContent), new[] { typeof(string), typeof(string), typeof(Texture) })!, new[] { typeof(string), typeof(string), typeof(Texture) });
                EmitForward("TempSingle", typeof(L10n).GetMethod(nameof(L10n.TempContent), new[] { typeof(string) })!, new[] { typeof(string) });
                EmitForward("TempArr", typeof(L10n).GetMethod(nameof(L10n.TempContent), new[] { typeof(string[]) })!, new[] { typeof(string[]) });
                EmitForward("Temp", typeof(L10n).GetMethod(nameof(L10n.TempContent), new[] { typeof(string[]), typeof(string[]) })!, new[] { typeof(string[]), typeof(string[]) });
                var built = dynType.CreateType()!;
                var callWithIcon = built.GetMethod("WithIcon")!;
                var callText = built.GetMethod("Text")!;
                var callTempSingle = built.GetMethod("TempSingle")!;
                var callTempArr = built.GetMethod("TempArr")!;
                var callTemp = built.GetMethod("Temp")!;
                try
                {
                    LocalizationDatabase.enableEditorLocalization = true;
                    var locPipe1 = (GUIContent)callWithIcon.Invoke(null, new object[] { "DynLabel|DynTip", "Transform Icon" })!;
                    var locPipe2 = (GUIContent)callWithIcon.Invoke(null, new object[] { "DynLabel|DynTip", "Transform Icon" })!;
                    Assert.Equal("DynLabel|DynTip", locPipe1.text);
                    Assert.Equal("", locPipe1.tooltip);
                    Assert.NotSame(locPipe1, locPipe2);

                    var locText1 = (GUIContent)callText.Invoke(null, new object[] { "DynA", "DynB", null })!;
                    var locText2 = (GUIContent)callText.Invoke(null, new object[] { "DynA", "DynB", null })!;
                    Assert.Equal("DynA", locText1.text);
                    Assert.Equal("DynB", locText1.tooltip);
                    Assert.NotSame(locText1, locText2);

                    var locNullTip = (GUIContent)callText.Invoke(null, new object[] { "DynNullTip", null, null })!;
                    Assert.Equal("DynNullTip", locNullTip.text);
                    Assert.Equal("", locNullTip.tooltip);

                    var locTemp = (GUIContent[])callTemp.Invoke(null, new object[] { new[] { "DX" }, new[] { "DTX" } })!;
                    Assert.Equal("DTX", locTemp[0].tooltip);

                    // Null normalization across all 3 L10n.TempContent overloads when localized + grouped.
                    var locTempSingleNull = (GUIContent)callTempSingle.Invoke(null, new object[] { null })!;
                    Assert.Equal("", locTempSingleNull.text);
                    var locTempArrNull = (GUIContent[])callTempArr.Invoke(null, new object[] { new string[] { null } })!;
                    Assert.Equal("", locTempArrNull[0].text);
                    var locTempPairNull = (GUIContent[])callTemp.Invoke(null, new object[] { new string[] { null }, new string[] { null } })!;
                    Assert.Equal("", locTempPairNull[0].text);
                    Assert.Equal("", locTempPairNull[0].tooltip);

                    LocalizationDatabase.enableEditorLocalization = false;
                    var offPipe1 = (GUIContent)callWithIcon.Invoke(null, new object[] { "DynLabel|DynTip", "Transform Icon" })!;
                    var offPipe2 = (GUIContent)callWithIcon.Invoke(null, new object[] { "DynLabel|DynTip", "Transform Icon" })!;
                    Assert.Equal("DynLabel", offPipe1.text);
                    Assert.Equal("DynTip", offPipe1.tooltip);
                    Assert.Same(offPipe1, offPipe2);

                    var offText1 = (GUIContent)callText.Invoke(null, new object[] { "DynA", "DynB", null })!;
                    var offText2 = (GUIContent)callText.Invoke(null, new object[] { "DynA", "DynB", null })!;
                    Assert.Same(offText1, offText2);

                    var offTempSingleNull = (GUIContent)callTempSingle.Invoke(null, new object[] { null })!;
                    Assert.Null(offTempSingleNull.text);
                    var offTempArrNull = (GUIContent[])callTempArr.Invoke(null, new object[] { new string[] { null } })!;
                    Assert.Null(offTempArrNull[0].text);
                    var offTempPairNull = (GUIContent[])callTemp.Invoke(null, new object[] { new string[] { null }, new string[] { null } })!;
                    Assert.Null(offTempPairNull[0].text);
                    Assert.Null(offTempPairNull[0].tooltip);
                }
                finally { LocalizationDatabase.enableEditorLocalization = origLoc; }

                // IconContent caches by name, logs missing icons once, throws on null key, and supports generic <T>.
                var iconCache = (Dictionary<string, GUIContent>)typeof(EditorGUIUtility)
                    .GetField("s_IconGUIContents", BindingFlags.NonPublic | BindingFlags.Static)!.GetValue(null)!;
                iconCache.Remove("Transform Icon");
                try
                {
                    var icCached1 = EditorGUIUtility.IconContent("Transform Icon", "|CachedTip");
                    var icCached2 = EditorGUIUtility.IconContent("Transform Icon");
                    Assert.Same(icCached1, icCached2);
                    Assert.Equal("CachedTip", icCached2.tooltip);
                }
                finally { iconCache.Remove("Transform Icon"); }
                Assert.Throws<ArgumentNullException>(() => EditorGUIUtility.IconContent((string)null));
                int beforeIcMiss = capture.Lines.Count;
                var icMiss1 = EditorGUIUtility.IconContent("__NoSuchCachedIcon_Test__");
                var icMiss2 = EditorGUIUtility.IconContent("__NoSuchCachedIcon_Test__");
                Assert.Same(icMiss1, icMiss2);
                Assert.Equal(beforeIcMiss + 1, capture.Lines.Count);
                var icSilent = EditorGUIUtility.IconContent("__NoSuchSilentIcon_Test__", "|SilentTip", false);
                Assert.Equal("SilentTip", icSilent.tooltip);
                Assert.Equal(beforeIcMiss + 1, capture.Lines.Count);
                var icGeneric = EditorGUIUtility.IconContent<Transform>("|GenIconTip");
                Assert.NotNull(icGeneric.image);
                Assert.Equal("GenIconTip", icGeneric.tooltip);

                // HiDPI pixelsPerPoint > 1 emits Stubs.Ignored notice in LoadIcon.
                float origPpp = GUIUtility.pixelsPerPoint;
                Unbound.Runtime.Stubs.Forget("UnityEditor.EditorGUIUtility.LoadIcon.HiDPI");
                try
                {
                    GUIUtility.pixelsPerPoint = 2f;
                    int beforeHiDpi = capture.Lines.Count;
                    EditorGUIUtility.LoadIcon("Transform Icon");
                    Assert.Contains(capture.Lines.GetRange(beforeHiDpi, capture.Lines.Count - beforeHiDpi),
                        l => l.Contains("@2x icons"));
                }
                finally
                {
                    GUIUtility.pixelsPerPoint = origPpp;
                    Unbound.Runtime.Stubs.Forget("UnityEditor.EditorGUIUtility.LoadIcon.HiDPI");
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void FromToRectNormalizesAllQuadrants()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Assert.Equal(new Rect(10, 20, 40, 60), EditorGUIExt.FromToRect(new Vector2(10, 20), new Vector2(50, 80)));
            Assert.Equal(new Rect(10, 20, 40, 60), EditorGUIExt.FromToRect(new Vector2(50, 80), new Vector2(10, 20)));
            Assert.Equal(new Rect(10, 20, 40, 60), EditorGUIExt.FromToRect(new Vector2(50, 20), new Vector2(10, 80)));
            Assert.Equal(new Rect(10, 20, 40, 60), EditorGUIExt.FromToRect(new Vector2(10, 80), new Vector2(50, 20)));
            Assert.Equal(new Rect(10, 20, 0, 0), EditorGUIExt.FromToRect(new Vector2(10, 20), new Vector2(10, 20)));
            Assert.Equal(new Rect(-40, -10, 25, 15), EditorGUIExt.FromToRect(new Vector2(-15, 5), new Vector2(-40, -10)));
        }

        [Fact]
        public void EditorLockTrackerNotifiesAndSyncsWithActiveTracker()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var tracker = new EditorGUIUtility.EditorLockTracker();
            var seen = new List<bool>();
            tracker.lockStateChanged.AddListener(seen.Add);

            Assert.False(tracker.isLocked);
            tracker.isLocked = true;
            tracker.isLocked = true;
            tracker.isLocked = false;
            Assert.Equal(new[] { true, false }, seen);

            var menuEnabled = new GenericMenu();
            tracker.AddItemsToMenu(menuEnabled, disabled: false);
            Assert.Equal(1, menuEnabled.GetItemCount());

            var menuDisabled = new GenericMenu();
            tracker.AddItemsToMenu(menuDisabled, disabled: true);
            Assert.Equal(1, menuDisabled.GetItemCount());

            // Sync with a focused ActiveEditorTracker (m_FocusedTargets != null).
            var go = new GameObject("LockedTarget");
            try
            {
                var aet = new ActiveEditorTracker(go);
                Assert.True(aet.isLocked);
                var withAet = new EditorGUIUtility.EditorLockTrackerWithActiveEditorTracker();
                var aetEvents = new List<bool>();
                withAet.lockStateChanged.AddListener(aetEvents.Add);

                withAet.tracker = aet;
                Assert.True(withAet.isLocked);
                Assert.Equal(new[] { true }, aetEvents);

                withAet.isLocked = false;
                Assert.False(aet.isLocked);
                Assert.Equal(new[] { true, false }, aetEvents);

                aet.isLocked = true;
                Assert.True(withAet.isLocked);
                Assert.Equal(new[] { true, false, true }, aetEvents);
            }
            finally { Object.DestroyImmediate(go); }
        }

        [Fact]
        public void SplitterStateConstraintsAndLegacyMigrationWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var s = new SplitterState(new[] { 0.2f, 0.5f, 0.3f }, new[] { 50, 50, 50 }, new[] { 150, 0, 0 }, 8);
            Assert.True(s.IsValid());
            Assert.Equal(8f, s.splitSize);
            Assert.Equal(-1, s.currentActiveSplitter);

            s.RelativeToRealSizes(300f);
            Assert.Equal(new[] { 60f, 150f, 90f }, s.realSizes);

            s.DoSplitter(0, 1, 25f);
            Assert.Equal(new[] { 85f, 125f, 90f }, s.realSizes);

            // Min constraint clamp
            s.DoSplitter(0, 1, -100f);
            Assert.Equal(new[] { 50f, 160f, 90f }, s.realSizes);

            // Max constraint + cascade into pane 2
            s.DoSplitter(0, 1, 200f);
            Assert.Equal(new[] { 200f, 50f, 50f }, s.realSizes);

            s.RealToRelativeSizes();
            Assert.Equal(2f / 3f, s.relativeSizes[0], 4);
            Assert.Equal(1f / 6f, s.relativeSizes[1], 4);
            Assert.Equal(1f / 6f, s.relativeSizes[2], 4);

            // Zero absolute sizes fall back to equal relative sizes.
            var z = SplitterState.FromAbsolute(new[] { 0f, 0f }, null, null);
            Assert.Equal(new[] { 0.5f, 0.5f }, z.relativeSizes);

            // Overflow borrowing when totalSpace < sum of minSizes.
            var small = SplitterState.FromRelative(new[] { 0.5f, 0.5f }, new[] { 80f, 80f }, null);
            small.RelativeToRealSizes(120f);
            Assert.Equal(new[] { 80f, 80f }, small.realSizes);

            // Legacy m_Version == 0 deserialization migrates int[] fields to float[].
            var legacy = SplitterState.FromRelative(new[] { 0.5f, 0.5f });
            typeof(SplitterState).GetField("m_Version", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(legacy, 0);
            typeof(SplitterState).GetField("oldRealSizes", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(legacy, new[] { 120, 180 });
            typeof(SplitterState).GetField("oldSplitSize", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(legacy, 10);
            legacy.realSizes = null;
            legacy.OnAfterDeserialize();
            Assert.Equal(new[] { 120f, 180f }, legacy.realSizes);
            Assert.Equal(10f, legacy.splitSize);

            typeof(SplitterState).GetField("m_Version", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(legacy, 0);
            legacy.OnBeforeSerialize();
            Assert.Equal(1, (int)typeof(SplitterState).GetField("m_Version", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(legacy)!);
        }

        sealed class CullingModel
        {
            [CreateProperty]
            public bool flag;
        }

        [Fact]
        public void ImGuiContainerCullingEnabledNotifiesRepaintAndBindingAndUnmeasuredStaysStubbed()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                using var panel = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);
                var model = new CullingModel();
                var c = new IMGUIContainer { dataSource = model };
                c.SetBinding(nameof(IMGUIContainer.cullingEnabled), new DataBinding
                {
                    dataSourcePath = new PropertyPath(nameof(CullingModel.flag)),
                    bindingMode = BindingMode.ToSource,
                    updateTrigger = BindingUpdateTrigger.OnSourceChanged,
                });
                panel.visualTree.Add(c);
                panel.uaDataBinding.Update();

                Assert.False(c.cullingEnabled);
                Assert.False(model.flag);

                uint v0 = panel.uaVersion;
                c.cullingEnabled = true;
                Assert.True(c.cullingEnabled);
                Assert.True(panel.uaVersion > v0, "cullingEnabled setter must increment repaint version");
                panel.uaDataBinding.Update();
                Assert.True(model.flag, "cullingEnabled setter must call NotifyPropertyChanged");

                // Same-value assignment must not increment version or notify bindings.
                uint v1 = panel.uaVersion;
                model.flag = false;
                c.cullingEnabled = true;
                Assert.Equal(v1, panel.uaVersion);
                panel.uaDataBinding.Update();
                Assert.False(model.flag);

                model.flag = true;
                c.cullingEnabled = false;
                Assert.False(c.cullingEnabled);
                Assert.True(panel.uaVersion > v1);
                panel.uaDataBinding.Update();
                Assert.False(model.flag);

                // Unmeasured helpers kept as stubs even on 6000.0.
                var prevHandler = Debug.unityLogger.logHandler;
                var cap = new Capture();
                Debug.unityLogger.logHandler = cap;
                string[] keptStubs =
                {
                    "UnityEditor.ShaderGUIUtility.ValidateMaterial",
                    "UnityEditor.EditorGUIUtility.EditorLockTracker.ShowButton",
                    "UnityEditor.EditorGUIUtility.EditorLockTracker.PingIcon",
                    "UnityEditor.EditorGUIUtility.EditorLockTracker.StopPingIcon",
                };
                foreach (var k in keptStubs) Unbound.Runtime.Stubs.Forget(k);
                try
                {
                    ShaderGUIUtility.ValidateMaterial(null);
                    var lt = new EditorGUIUtility.EditorLockTracker();
                    lt.PingIcon();
                    lt.StopPingIcon();
                    lt.ShowButton(Rect.zero, GUIStyle.none);
                    foreach (var k in keptStubs)
                        Assert.Contains(cap.Lines, l => l.Contains(k + " is not implemented yet"));
                }
                finally
                {
                    foreach (var k in keptStubs) Unbound.Runtime.Stubs.Forget(k);
                    Debug.unityLogger.logHandler = prevHandler;
                }
            }

            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var prevHandler = Debug.unityLogger.logHandler;
                var capture = new Capture();
                Debug.unityLogger.logHandler = capture;
                string[] keys =
                {
                    "UnityEditor.L10n.TextContent",
                    "UnityEditor.ShaderGUI.FindProperty",
                    "UnityEditor.EditorGUIExt.FromToRect",
                    "UnityEditor.SplitterState.FromRelative",
                    "UnityEngine.UIElements.IMGUIContainer.cullingEnabled",
                    "UnityEditor.EditorGUIUtility.LightenTexture",
                    "UnityEditor.EditorGUIUtility.LightenColor",
                    "UnityEditor.EditorGUIUtility.TextContentWithIcon",
                    "UnityEditor.EditorGUIUtility.GetNameAndTooltipString",
                    "UnityEditor.EditorGUIUtility.IconContent",
                };
                foreach (var k in keys) Unbound.Runtime.Stubs.Forget(k);
                try
                {
                    Assert.Null(L10n.TextContent("A"));
                    Assert.Null(SampleShaderGUI.CallFind("_X", Array.Empty<MaterialProperty>(), true));
                    Assert.Equal(default, EditorGUIExt.FromToRect(Vector2.zero, Vector2.one));
                    Assert.Null(SplitterState.FromRelative(0.5f, 0.5f));
                    var c = new IMGUIContainer();
                    Assert.False(c.cullingEnabled);
                    Assert.Null(EditorGUIUtility.LightenTexture(null));
                    Assert.Equal(default, EditorGUIUtility.LightenColor(Color.red));
                    Assert.Null(EditorGUIUtility.TextContentWithIcon("A|B", "Transform Icon"));
                    Assert.Empty(EditorGUIUtility.GetNameAndTooltipString("A|B"));
                    Assert.Null(EditorGUIUtility.IconContent("Transform Icon", "|Tip", false));
                    Assert.Null(EditorGUIUtility.IconContent<Transform>("|Tip"));
                    foreach (var k in keys)
                        Assert.Contains(capture.Lines, l => l.Contains(k + " is not implemented yet"));

                    // Also check IconContent(string, string, bool) individually logs Stubs.NotImplemented.
                    Unbound.Runtime.Stubs.Forget("UnityEditor.EditorGUIUtility.IconContent");
                    int beforeIc3 = capture.Lines.Count;
                    Assert.Null(EditorGUIUtility.IconContent("Transform Icon", "|Tip", false));
                    Assert.Contains(capture.Lines.GetRange(beforeIc3, capture.Lines.Count - beforeIc3),
                        l => l.Contains("UnityEditor.EditorGUIUtility.IconContent is not implemented yet"));

                    // Pre-existing 1-arg and 2-arg IconContent overloads keep their EditorIcons.Load fallback without Stubs.NotImplemented.
                    Unbound.Runtime.Stubs.Forget("UnityEditor.EditorGUIUtility.IconContent");
                    int beforeLegacyIc = capture.Lines.Count;
                    Assert.NotNull(EditorGUIUtility.IconContent("Transform Icon")?.image);
                    Assert.NotNull(EditorGUIUtility.IconContent("Transform Icon", "|Tip")?.image);
                    Assert.NotNull(EditorGUIUtility.IconContent("Transform Icon", false)?.image);
                    Assert.DoesNotContain(capture.Lines.GetRange(beforeLegacyIc, capture.Lines.Count - beforeLegacyIc),
                        l => l.Contains("UnityEditor.EditorGUIUtility.IconContent is not implemented yet"));
                }
                finally
                {
                    foreach (var k in keys) Unbound.Runtime.Stubs.Forget(k);
                    Debug.unityLogger.logHandler = prevHandler;
                }
            }
        }
    }
}
