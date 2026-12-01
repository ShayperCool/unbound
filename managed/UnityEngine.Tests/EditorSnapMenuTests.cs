#define UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorSnapMenuTests
    {
        static int StubHits(string member) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            internal readonly List<(LogType Type, string Message)> Logs = new();
            public CapturingLogHandler(ILogHandler inner) => m_Inner = inner;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                string msg = args == null || args.Length == 0 ? format : string.Format(format, args);
                Logs.Add((logType, msg));
                m_Inner.LogFormat(logType, context, format, args);
            }
            public void LogException(Exception exception, Object context) => m_Inner.LogException(exception, context);
        }

        [Fact]
        public void SavedPrefsLoadLazilyAndWriteOnlyOnChange()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string kBool = "Tests.Slice12.Bool";
            const string kFloat = "Tests.Slice12.Float";
            const string kInt = "Tests.Slice12.Int";
            const string kLazy = "Tests.Slice12.Lazy";
            EditorPrefs.DeleteKey(kBool);
            EditorPrefs.DeleteKey(kFloat);
            EditorPrefs.DeleteKey(kInt);
            EditorPrefs.DeleteKey(kLazy);
            try
            {
                var sb = new SavedBool(kBool, true);
                Assert.False(EditorPrefs.HasKey(kBool));
                Assert.True(sb.value);
                Assert.True((bool)sb);
                Assert.False(EditorPrefs.HasKey(kBool));
                sb.value = true;
                Assert.False(EditorPrefs.HasKey(kBool));
                sb.value = false;
                Assert.True(EditorPrefs.HasKey(kBool));
                Assert.False(EditorPrefs.GetBool(kBool, true));
                Assert.False(new SavedBool(kBool, true).value);

                var sf = new SavedFloat(kFloat, 2.5f);
                Assert.Equal(2.5f, (float)sf);
                sf.value = 2.5f;
                Assert.False(EditorPrefs.HasKey(kFloat));
                sf.value = 7.25f;
                Assert.Equal(7.25f, EditorPrefs.GetFloat(kFloat, 0f));
                Assert.Equal(7.25f, new SavedFloat(kFloat, 1f).value);

                var si = new SavedInt(kInt, 11);
                Assert.Equal(11, (int)si);
                si.value = 11;
                Assert.False(EditorPrefs.HasKey(kInt));
                si.value = -42;
                Assert.Equal(-42, EditorPrefs.GetInt(kInt, 0));
                Assert.Equal(-42, new SavedInt(kInt, 99).value);

                var lazy = new SavedInt(kLazy, 5);
                EditorPrefs.SetInt(kLazy, 77);
                Assert.Equal(77, lazy.value);
            }
            finally
            {
                EditorPrefs.DeleteKey(kBool);
                EditorPrefs.DeleteKey(kFloat);
                EditorPrefs.DeleteKey(kInt);
                EditorPrefs.DeleteKey(kLazy);
            }
        }

        [Fact]
        public void EditorSnapAndGridSettingsMatchUnity6000BehaviorAndEvents()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            bool origGridSnap = EditorSnapSettings.gridSnapEnabled;
            bool origSnap = EditorSnapSettings.snapEnabled;
            float origRot = EditorSnapSettings.rotate;
            float origScale = EditorSnapSettings.scale;
            Tool origTool = Tools.current;
            PivotRotation origPivot = Tools.pivotRotation;

            EditorPrefs.DeleteKey("GridSizeX");
            EditorPrefs.DeleteKey("GridSizeY");
            EditorPrefs.DeleteKey("GridSizeZ");
            EditorPrefs.DeleteKey("GridMultiplier");
            GridSettings.ResetPrefCachesForTests();

            int gCount = 0, sCount = 0, rCount = 0, scCount = 0, sizeCount = 0;
            float lastRot = 0f, lastScale = 0f;
            Vector3 lastSize = Vector3.zero;
            Action onG = () => gCount++;
            Action onS = () => sCount++;
            Action<float> onR = v => { rCount++; lastRot = v; };
            Action<float> onSc = v => { scCount++; lastScale = v; };
            Action<Vector3> onSize = v => { sizeCount++; lastSize = v; };

            try
            {
                EditorSnapSettings.ResetSnapSettings();
                EditorSnapSettings.snapEnabled = false;
                Assert.True(EditorSnapSettings.gridSnapEnabled);
                Assert.False(EditorSnapSettings.snapEnabled);
                Assert.Equal(new Vector3(1f, 1f, 1f), EditorSnapSettings.gridSize);
                Assert.Equal(15f, EditorSnapSettings.rotate);
                Assert.Equal(1f, EditorSnapSettings.scale);

                // Tool + pivotRotation matrix for activeToolGridSnapEnabled / gridSnapActive / incrementalSnapActive.
                EditorSnapSettings.snapEnabled = true;
                EditorSnapSettings.gridSnapEnabled = true;
                Tools.pivotRotation = PivotRotation.Local;
                foreach (var tool in new[] { Tool.Move, Tool.Rotate, Tool.Scale, Tool.Rect, Tool.Transform, Tool.View, Tool.None })
                {
                    Tools.current = tool;
                    Assert.False(EditorSnapSettings.activeToolGridSnapEnabled);
                    Assert.False(EditorSnapSettings.gridSnapActive);
                    Assert.True(EditorSnapSettings.incrementalSnapActive);
                }

                Tools.pivotRotation = PivotRotation.Global;
                foreach (var tool in new[] { Tool.Move, Tool.Rotate, Tool.Scale, Tool.Rect, Tool.Transform, Tool.View, Tool.None })
                {
                    Tools.current = tool;
                    bool expected = tool == Tool.Move || tool == Tool.Transform;
                    Assert.Equal(expected, EditorSnapSettings.activeToolGridSnapEnabled);
                    Assert.Equal(expected, EditorSnapSettings.gridSnapActive);
                    Assert.Equal(!expected, EditorSnapSettings.incrementalSnapActive);
                }

                // Events: gridSnapEnabled fires even on same value; snapEnabled/rotate/scale fire only on change.
                EditorSnapSettings.gridSnapEnabled = true;
                EditorSnapSettings.snapEnabled = false;
                EditorSnapSettings.gridSnapEnabledChanged += onG;
                EditorSnapSettings.snapEnabledChanged += onS;
                EditorSnapSettings.rotateChanged += onR;
                EditorSnapSettings.scaleChanged += onSc;
                GridSettings.sizeChanged += onSize;

                EditorSnapSettings.gridSnapEnabled = false;
                EditorSnapSettings.gridSnapEnabled = false;
                Assert.Equal(2, gCount);

                EditorSnapSettings.snapEnabled = true;
                EditorSnapSettings.snapEnabled = true;
                Assert.Equal(1, sCount);

                EditorSnapSettings.rotate = 30f;
                EditorSnapSettings.rotate = 30f;
                EditorSnapSettings.rotate = 45f;
                Assert.Equal(2, rCount);
                Assert.Equal(45f, lastRot);

                EditorSnapSettings.scale = 2.5f;
                EditorSnapSettings.scale = 2.5f;
                EditorSnapSettings.scale = 0.5f;
                Assert.Equal(2, scCount);
                Assert.Equal(0.5f, lastScale);

                // ResetSnapSettings resets snapSettings without changing snapEnabled or gridSize or firing events.
                EditorSnapSettings.gridSize = new Vector3(2f, 3f, 4f);
                int gBefore = gCount, sBefore = sCount, rBefore = rCount, scBefore = scCount;
                EditorSnapSettings.ResetSnapSettings();
                Assert.True(EditorSnapSettings.gridSnapEnabled);
                Assert.True(EditorSnapSettings.snapEnabled);
                Assert.Equal(15f, EditorSnapSettings.rotate);
                Assert.Equal(1f, EditorSnapSettings.scale);
                Assert.Equal(new Vector3(2f, 3f, 4f), EditorSnapSettings.gridSize);
                Assert.Equal((0, 0, 0, 0), (gCount - gBefore, sCount - sBefore, rCount - rBefore, scCount - scBefore));

                // vertexSnapActive, hotkeyActive, and snapEnabled inversion while actionKey is held.
                bool origVertex = Tools.vertexDragging;
                var origEvent = Event.current;
                try
                {
                    Tools.vertexDragging = false;
                    Assert.False(EditorSnapSettings.vertexSnapActive);
                    Tools.vertexDragging = true;
                    Assert.True(EditorSnapSettings.vertexSnapActive);
                    Tools.vertexDragging = false;

                    Event.current = null;
                    EditorSnapSettings.snapEnabled = false;
                    Assert.False(EditorSnapSettings.hotkeyActive);
                    Assert.False(EditorSnapSettings.snapEnabled);

                    // Action key (Command on macOS, Control elsewhere) inverts snapEnabled getter.
                    Event.current = new Event { command = true, control = true };
                    Assert.True(EditorSnapSettings.hotkeyActive);
                    Assert.True(EditorSnapSettings.snapEnabled);
                    int sBeforeHotkey = sCount;
                    // Setting snapEnabled to the currently inverted value (true) is a no-op (if (snapEnabled != value)).
                    EditorSnapSettings.snapEnabled = true;
                    Assert.Equal(sBeforeHotkey, sCount);
                    // Setting snapEnabled to false differs from inverted true, stores false and fires snapEnabledChanged.
                    EditorSnapSettings.snapEnabled = false;
                    Assert.Equal(sBeforeHotkey + 1, sCount);
                    // Releasing action key reveals stored false.
                    Event.current = null;
                    Assert.False(EditorSnapSettings.hotkeyActive);
                    Assert.False(EditorSnapSettings.snapEnabled);
                }
                finally
                {
                    Tools.vertexDragging = origVertex;
                    Event.current = origEvent;
                }

                // GridSettings clamping, linked, multiplier & reset.
                sizeCount = 0;
                EditorSnapSettings.move = new Vector3(2f, 2f, 2f);
                Assert.True(GridSettings.linked);
                Assert.Equal(1, sizeCount);
                Assert.Equal(new Vector3(2f, 2f, 2f), lastSize);
                EditorSnapSettings.gridSize = new Vector3(2f, 2f, 2f);
                Assert.Equal(1, sizeCount);

                EditorSnapSettings.gridSize = new Vector3(-5f, 2000f, 512f);
                Assert.Equal(new Vector3(0f, 1024f, 512f), EditorSnapSettings.gridSize);
                Assert.False(GridSettings.linked);

                EditorSnapSettings.gridSize = new Vector3(2f, 4f, 8f);
                Assert.Equal(0, GridSettings.sizeMultiplier);
                int beforeMul = sizeCount;
                GridSettings.sizeMultiplier = 2;
                Assert.Equal(new Vector3(8f, 16f, 32f), GridSettings.size);
                Assert.Equal(1, sizeCount - beforeMul);
                GridSettings.sizeMultiplier = 2;
                Assert.Equal(2, sizeCount - beforeMul);
                GridSettings.sizeMultiplier = -1;
                Assert.Equal(new Vector3(1f, 2f, 4f), GridSettings.size);

                int beforeResetMul = sizeCount;
                GridSettings.ResetSizeMultiplier();
                Assert.Equal(0, GridSettings.sizeMultiplier);
                Assert.Equal(new Vector3(2f, 4f, 8f), GridSettings.size);
                Assert.Equal(0, sizeCount - beforeResetMul);

                GridSettings.ResetGridSettings();
                Assert.Equal(new Vector3(1f, 1f, 1f), EditorSnapSettings.gridSize);
            }
            finally
            {
                EditorSnapSettings.gridSnapEnabledChanged -= onG;
                EditorSnapSettings.snapEnabledChanged -= onS;
                EditorSnapSettings.rotateChanged -= onR;
                EditorSnapSettings.scaleChanged -= onSc;
                GridSettings.sizeChanged -= onSize;
                Tools.pivotRotation = origPivot;
                Tools.current = origTool;
                EditorSnapSettings.gridSnapEnabled = origGridSnap;
                EditorSnapSettings.snapEnabled = origSnap;
                EditorSnapSettings.rotate = origRot;
                EditorSnapSettings.scale = origScale;
                EditorPrefs.DeleteKey("GridSizeX");
                EditorPrefs.DeleteKey("GridSizeY");
                EditorPrefs.DeleteKey("GridSizeZ");
                EditorPrefs.DeleteKey("GridMultiplier");
                GridSettings.ResetPrefCachesForTests();
            }
        }

        [Fact]
        public void GridSnappingAndHandlesSnapToGridSnapVectorsAndSelection()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            var origSnapPos = GridSnapping.snapPosition;
            var origActive = GridSnapping.activeFunc;
            var origSel = Selection.objects;
            var go = new GameObject("SnapTestGo");
            try
            {
                GridSnapping.snapPosition = null;
                GridSnapping.activeFunc = null;
                Assert.False(GridSnapping.active);
                Assert.Equal(new Vector3(1.3f, 2.7f, -0.4f), GridSnapping.Snap(new Vector3(1.3f, 2.7f, -0.4f)));

                GridSnapping.activeFunc = () => true;
                GridSnapping.snapPosition = v => new Vector3(Mathf.Floor(v.x), Mathf.Floor(v.y), Mathf.Floor(v.z));
                Assert.True(GridSnapping.active);
                Assert.Equal(new Vector3(1f, 2f, -1f), GridSnapping.Snap(new Vector3(1.3f, 2.7f, -0.4f)));

                EditorSnapSettings.gridSize = new Vector3(0.5f, 2f, 1f);
                var vecs = new[] { new Vector3(1.3f, 2.7f, -0.6f), new Vector3(-0.2f, 3.1f, 4.4f) };
                Handles.SnapToGrid(vecs, SnapAxis.All);
                Assert.Equal(new Vector3(1.5f, 2f, -1f), vecs[0]);
                Assert.Equal(new Vector3(0f, 4f, 4f), vecs[1]);

                // Null and empty arrays and null entries do not throw.
                Handles.SnapToGrid((Vector3[])null, SnapAxis.All);
                Handles.SnapToGrid((Transform[])null, SnapAxis.All);
                Handles.SnapToGrid(Array.Empty<Vector3>(), SnapAxis.All);
                Handles.SnapToGrid(Array.Empty<Transform>(), SnapAxis.All);
                Handles.SnapToGrid(new Transform[] { null }, SnapAxis.All);

                go.transform.position = new Vector3(1.3f, 2.7f, -0.6f);
                Selection.activeGameObject = go;
                GridSnapping.SnapSelectionToGrid(SnapAxis.Y | SnapAxis.Z);
                Assert.Equal(new Vector3(1.3f, 2f, -1f), go.transform.position);
            }
            finally
            {
                Selection.objects = origSel;
                Object.DestroyImmediate(go);
                GridSnapping.snapPosition = origSnapPos;
                GridSnapping.activeFunc = origActive;
                EditorPrefs.DeleteKey("GridSizeX");
                EditorPrefs.DeleteKey("GridSizeY");
                EditorPrefs.DeleteKey("GridSizeZ");
                EditorPrefs.DeleteKey("GridMultiplier");
                GridSettings.ResetPrefCachesForTests();
            }
        }

        sealed class DummyPipelineAsset : UnityEngine.Rendering.RenderPipelineAsset
        {
            protected override UnityEngine.Rendering.RenderPipeline CreatePipeline() => null;
        }

        [Fact]
        public void UnsupportedAndMenuHelpersMatchUnity6000()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            bool origSrp = Unsupported.useScriptableRenderPipeline;
            #pragma warning disable 618
            bool origCompress = Unsupported.GetApplicationSettingCompressAssetsOnImport();
            #pragma warning restore 618
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler(prevHandler);
            Debug.unityLogger.logHandler = capture;

            int hierHits = 0;
            int menuChangedHits = 0;
            Action onHier = () => hierHits++;
            Action onMenu = () => menuChangedHits++;
            EditorApplication.hierarchyChanged += onHier;
            Menu.menuChanged += onMenu;
            try
            {
                Assert.True(Unsupported.useScriptableRenderPipeline);
                Unsupported.useScriptableRenderPipeline = false;
                Assert.False(Unsupported.useScriptableRenderPipeline);
                Unsupported.useScriptableRenderPipeline = true;
                Assert.True(Unsupported.useScriptableRenderPipeline);

                // Disabling SRP when an active RenderPipelineAsset is configured logs Stubs.Ignored loudly.
                var origPipeline = UnityEngine.Rendering.GraphicsSettings.defaultRenderPipeline;
                var dummyRp = ScriptableObject.CreateInstance<DummyPipelineAsset>();
                try
                {
                    UnityEngine.Rendering.GraphicsSettings.defaultRenderPipeline = dummyRp;
                    Stubs.Forget("UnityEditor.Unsupported.useScriptableRenderPipeline");
                    Unsupported.useScriptableRenderPipeline = false;
                    Assert.True(StubHits("UnityEditor.Unsupported.useScriptableRenderPipeline") > 0);
                    Unsupported.useScriptableRenderPipeline = true;
                }
                finally
                {
                    UnityEngine.Rendering.GraphicsSettings.defaultRenderPipeline = origPipeline;
                    Object.DestroyImmediate(dummyRp);
                }

                Unsupported.SceneTrackerFlushDirty();
                Unsupported.ClearSkinCache();
                // Drain prior dirty state, then verify TickHierarchyHasChanged fires once per structural/rename change.
                Unsupported.TickHierarchyHasChanged();
                hierHits = 0;
                Unsupported.TickHierarchyHasChanged();
                Assert.Equal(0, hierHits);
                GameObject dirtyGo = null, parentGo = null, instRoot = null, instChild = null;
                try
                {
                    int TickDelta()
                    {
                        int before = hierHits;
                        Unsupported.TickHierarchyHasChanged();
                        return hierHits - before;
                    }
                    dirtyGo = new GameObject("DirtyHierUnit");
                    Assert.Equal(1, TickDelta());
                    Assert.Equal(0, TickDelta());

                    parentGo = new GameObject("DirtyParentUnit");
                    Assert.Equal(1, TickDelta());

                    instRoot = Object.Instantiate(dirtyGo);
                    Assert.Equal(1, TickDelta());

                    instChild = Object.Instantiate(dirtyGo, parentGo.transform);
                    Assert.Equal(1, TickDelta());

                    // SetActive does not mark hierarchy dirty (measured in editorsnapmenu unsup.tickHier.set_active == 0).
                    instChild.SetActive(false);
                    Assert.Equal(0, TickDelta());

                    instRoot.transform.SetParent(parentGo.transform);
                    Assert.Equal(1, TickDelta());

                    instRoot.transform.SetSiblingIndex(0);
                    Assert.Equal(1, TickDelta());

                    instChild.name = "RenamedGo";
                    Assert.Equal(1, TickDelta());

                    instChild.transform.name = "RenamedTransform";
                    Assert.Equal(1, TickDelta());

                    Object.DestroyImmediate(instChild);
                    instChild = null;
                    Assert.Equal(1, TickDelta());

                    Object.DestroyImmediate(dirtyGo);
                    dirtyGo = null;
                    Assert.Equal(1, TickDelta());

                    // Detached helper objects and prefab-asset objects must not dirty scene hierarchy.
                    GameObject detParent = GameObject.CreateDetached("DetParentUnit");
                    GameObject detChild = GameObject.CreateDetached("DetChildUnit");
                    GameObject detClone = null;
                    try
                    {
                        Assert.Equal(0, TickDelta());
                        detParent.name = "DetParentRenamed";
                        detChild.transform.name = "DetChildRenamed";
                        Assert.Equal(0, TickDelta());
                        detChild.transform.SetParent(detParent.transform);
                        Assert.Same(detParent.transform, detChild.transform.parent);
                        detChild.transform.SetSiblingIndex(0);
                        Assert.Equal(0, TickDelta());
                        detClone = Object.Instantiate(detChild, detParent.transform);
                        Assert.Same(detParent.transform, detClone.transform.parent);
                        Assert.Equal(0, TickDelta());
                        Object.DestroyImmediate(detClone);
                        detClone = null;
                        Object.DestroyImmediate(detChild);
                        detChild = null;
                        Object.DestroyImmediate(detParent);
                        detParent = null;
                        Assert.Equal(0, TickDelta());
                    }
                    finally
                    {
                        if (detClone != null) Object.DestroyImmediate(detClone);
                        if (detChild != null) Object.DestroyImmediate(detChild);
                        if (detParent != null) Object.DestroyImmediate(detParent);
                    }

                    GameObject assetParent = null, assetChild = null;
                    capture.Logs.Clear();
                    try
                    {
                        using (ScriptedImports.Scope())
                        {
                            assetParent = new GameObject("AssetParentUnit");
                            assetChild = new GameObject("AssetChildUnit");
                            Assert.True(assetParent.m_IsPrefabAsset);
                            Assert.True(assetChild.m_IsPrefabAsset);
                            Assert.Equal(0, TickDelta());
                            assetParent.name = "AssetParentRenamed";
                            assetChild.transform.name = "AssetChildRenamed";
                            Assert.Equal(0, TickDelta());
                            assetChild.transform.SetParent(assetParent.transform);
                            Assert.Same(assetParent.transform, assetChild.transform.parent);
                            Assert.Empty(capture.Logs);
                            assetChild.transform.SetSiblingIndex(0);
                            Assert.Equal(0, TickDelta());
                            Object.DestroyImmediate(assetChild);
                            assetChild = null;
                            Object.DestroyImmediate(assetParent);
                            assetParent = null;
                            Assert.Equal(0, TickDelta());
                        }
                    }
                    finally
                    {
                        if (assetChild != null) Object.DestroyImmediate(assetChild);
                        if (assetParent != null) Object.DestroyImmediate(assetParent);
                    }
                }
                finally
                {
                    if (instChild != null) Object.DestroyImmediate(instChild);
                    if (instRoot != null) Object.DestroyImmediate(instRoot);
                    if (parentGo != null) Object.DestroyImmediate(parentGo);
                    if (dirtyGo != null) Object.DestroyImmediate(dirtyGo);
                    Unsupported.TickHierarchyHasChanged();
                }

                #pragma warning disable 618
                Assert.Equal(EditorUserSettings.compressAssetsOnImport, Unsupported.GetApplicationSettingCompressAssetsOnImport());
                Unsupported.SetApplicationSettingCompressAssetsOnImport(!origCompress);
                Assert.Equal(!origCompress, EditorUserSettings.compressAssetsOnImport);
                Assert.Equal(!origCompress, Unsupported.GetApplicationSettingCompressAssetsOnImport());

                capture.Logs.Clear();
                typeof(Unsupported).GetMethod("CaptureScreenshotImmediate").Invoke(null, new object[] { "out.png", 0, 0, 1, 1 });
                Assert.Contains(capture.Logs, l => l.Type == LogType.Error && l.Message == "CaptureScreenshotImmediate is deprecated. Use UnityEngine.ScreenCapture.CaptureScreenshot instead.");
                #pragma warning restore 618

                Assert.True(Unsupported.GetFrameTimeCalculatedForEachEditorPlayerLoop() >= 0f);
                Assert.False(Unsupported.IsEditorPlayerLoopWaiting());

                // Menu & ScriptingMenuItem.
                var smi = new ScriptingMenuItem("A/B", 42, true);
                Assert.Equal(("A/B", 42, true), (smi.path, smi.priority, smi.isSeparator));
                var smiDef = new ScriptingMenuItem("C/D");
                Assert.Equal(("C/D", -1, false), (smiDef.path, smiDef.priority, smiDef.isSeparator));

                Assert.Equal(18, Menu.FindHotkeyStartIndex("Slice12Menu/ItemA _g"));
                Assert.Equal(18, Menu.FindHotkeyStartIndex("Slice12Menu/ItemB %#k"));
                Assert.Equal(17, Menu.FindHotkeyStartIndex("Slice12Menu/Plain"));
                Assert.Equal(2, Menu.FindHotkeyStartIndex("A _"));
                Assert.Equal(2, Menu.FindHotkeyStartIndex("A &x"));
                Assert.Equal(2, Menu.FindHotkeyStartIndex("A ^x"));
                Assert.Equal(2, Menu.FindHotkeyStartIndex("A _g "));
                Assert.Equal(12, Menu.FindHotkeyStartIndex("Tools/Group #1/Open"));
                Assert.Equal(3, Menu.FindHotkeyStartIndex("A x"));
                Assert.Equal(5, Menu.FindHotkeyStartIndex("A _g _h"));
                Assert.Equal(1, Menu.FindHotkeyStartIndex(" _g"));
                Assert.Equal(0, Menu.FindHotkeyStartIndex(""));
                Assert.Equal(0, Menu.FindHotkeyStartIndex(null));

                Exception bgEx = null;
                var mainThreadField = typeof(PlayerLoopDriver).GetField("s_MainThreadId", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                var prevMainThread = mainThreadField.GetValue(null);
                mainThreadField.SetValue(null, Environment.CurrentManagedThreadId);
                try
                {
                    var bg = new System.Threading.Thread(() => { try { Menu.FindHotkeyStartIndex("A _g"); } catch (Exception ex) { bgEx = ex; } });
                    bg.Start();
                    bg.Join();
                }
                finally
                {
                    mainThreadField.SetValue(null, prevMainThread);
                }
                Assert.IsType<UnityException>(bgEx);

                Menu.Clear();
                Menu.AddMenuItem("UnitMenu/Plain", "", false, 40, () => { }, null);
                Menu.AddMenuItem("UnitMenu/ItemA", "_g", false, 10, () => { }, null);
                Menu.AddMenuItem("UnitMenu/Sub/Later", "", false, 50, () => { }, null);
                Menu.AddMenuItem("UnitMenu/Sub/Earlier", "", false, 15, () => { }, null);
                Menu.AddSeparator("UnitMenu/", 25);

                Assert.True(Menu.MenuItemExists("UnitMenu/ItemA"));
                Assert.True(Menu.MenuItemExists("UnitMenu/ItemA _g"));
                Assert.True(Menu.MenuItemExists("UnitMenu"));
                Assert.True(Menu.MenuItemExists("UnitMenu/Sub"));
                Assert.False(Menu.MenuItemExists("UnitMenu/Missing"));
                Assert.False(Menu.MenuItemExists(""));
                Assert.False(Menu.MenuItemExists(null));

                Assert.Equal("_g", Menu.GetHotkey("UnitMenu/ItemA"));
                Assert.Equal("", Menu.GetHotkey("UnitMenu/Plain"));
                Assert.Equal("", Menu.GetHotkey("UnitMenu/Missing"));
                Menu.SetHotkey("UnitMenu/Plain", "_p");
                Assert.Equal("_p", Menu.GetHotkey("UnitMenu/Plain"));
                Menu.SetHotkey("UnitMenu/Plain", "");
                Assert.Equal("", Menu.GetHotkey("UnitMenu/Plain"));

                // Duplicate AddMenuItem updates Checked without overwriting Hotkey.
                Menu.AddMenuItem("UnitMenu/ItemA", "_z", true, 10, () => { }, null);
                Assert.True(Menu.GetChecked("UnitMenu/ItemA"));
                Assert.True(Menu.GetChecked("UnitMenu/ItemA _g"));
                Assert.Equal("_g", Menu.GetHotkey("UnitMenu/ItemA"));

                // Unsorted priority-ordered tree output (no sorting in test).
                var submenus = Unsupported.GetSubmenus("UnitMenu");
                Assert.Equal(new[] { "UnitMenu/ItemA", "UnitMenu/Sub/Earlier", "UnitMenu/Sub/Later", "UnitMenu/Plain" }, submenus);

                var withSep = Unsupported.GetSubmenusIncludingSeparators("UnitMenu");
                Assert.Equal(new[] { "UnitMenu/ItemA", "UnitMenu/Sub", "UnitMenu/Sub/Earlier", "UnitMenu/Sub/Later", "UnitMenu", "UnitMenu/Plain" }, withSep);

                var itemsWithSep = Menu.GetMenuItems("UnitMenu", true, false);
                Assert.Equal(6, itemsWithSep.Length);
                Assert.Equal(("UnitMenu/Sub", true, 15), (itemsWithSep[1].path, itemsWithSep[1].isSeparator, itemsWithSep[1].priority));
                Assert.Equal(("UnitMenu", true, 25), (itemsWithSep[4].path, itemsWithSep[4].isSeparator, itemsWithSep[4].priority));

                var names = new List<string> { "stale" };
                var shortcuts = new List<string> { "stale" };
                Menu.GetMenuItemDefaultShortcuts(names, shortcuts);
                Assert.DoesNotContain("stale", names);
                Assert.Equal(names.Count, shortcuts.Count);
                Assert.Equal("_g", shortcuts[names.IndexOf("UnitMenu/ItemA")]);
                Assert.Equal("", shortcuts[names.IndexOf("UnitMenu/Plain")]);
                Assert.Throws<NullReferenceException>(() => Menu.GetMenuItemDefaultShortcuts(null, shortcuts));

                Menu.RemoveMenuItem("UnitMenu/ItemA");
                Assert.False(Menu.MenuItemExists("UnitMenu/ItemA"));

                // Removing lowest-priority child keeps submenu priority; removing all children hides submenu from GetMenuItems while MenuItemExists stays true.
                Menu.AddMenuItem("UnitRem/Sub/Low", "", false, 10, () => { }, null);
                Menu.AddMenuItem("UnitRem/Sub/High", "", false, 50, () => { }, null);
                Menu.AddMenuItem("UnitRem/Mid", "", false, 20, () => { }, null);
                Menu.RemoveMenuItem("UnitRem/Sub/Low");
                var afterLow = Menu.GetMenuItems("UnitRem", true, false);
                Assert.Equal(new[] { ("UnitRem/Sub", true, 10), ("UnitRem/Sub/High", false, 50), ("UnitRem/Mid", false, 20) },
                    afterLow.Select(i => (i.path, i.isSeparator, i.priority)).ToArray());
                Menu.RemoveMenuItem("UnitRem/Sub/High");
                Assert.True(Menu.MenuItemExists("UnitRem/Sub"));
                Assert.Equal(new[] { "UnitRem/Mid" }, Menu.GetMenuItems("UnitRem", true, false).Select(i => i.path).ToArray());

                // Embedded-hotkey collision reconciliation & non-leaf modifier preservation ("Group #1/Open") with sibling control.
                int openCalls = 0, keepCalls = 0;
                Menu.AddMenuItem("UnitCol/Group/Keep", "", true, 5, () => keepCalls++, null);
                Menu.AddMenuItem("UnitCol/Item _e", "", false, 10, () => { }, null);
                Menu.AddMenuItem("UnitCol/Item", "_a", false, 10, () => { }, null);
                Menu.AddMenuItem("UnitCol/Group #1/Open", "", true, 20, () => openCalls++, null);
                var colItems = Menu.GetMenuItems("UnitCol", false, false);
                Assert.Equal(new[] { "UnitCol/Group/Keep", "UnitCol/Item", "UnitCol/Group #1/Open" }, colItems.Select(i => i.path).ToArray());
                Assert.True(Menu.MenuItemExists("UnitCol/Group #1"));
                Assert.True(Menu.MenuItemExists("UnitCol/Group #1/Open"));
                Assert.True(Menu.GetChecked("UnitCol/Group #1/Open"));
                Assert.True(Menu.GetEnabled("UnitCol/Group #1/Open"));
                Assert.Equal("", Menu.GetHotkey("UnitCol/Group #1/Open"));
                Assert.True(EditorApplication.ExecuteMenuItem("UnitCol/Group #1/Open"));
                Assert.Equal(1, openCalls);
                // Removing the submenu "Group #1" (even repeatedly) must not delete the unrelated sibling subtree "Group".
                Menu.RemoveMenuItem("UnitCol/Group #1");
                Menu.RemoveMenuItem("UnitCol/Group #1");
                Assert.False(Menu.MenuItemExists("UnitCol/Group #1"));
                Assert.False(Menu.MenuItemExists("UnitCol/Group #1/Open"));
                Assert.True(Menu.MenuItemExists("UnitCol/Group"));
                Assert.True(Menu.MenuItemExists("UnitCol/Group/Keep"));
                Assert.True(Menu.GetChecked("UnitCol/Group/Keep"));
                Assert.True(EditorApplication.ExecuteMenuItem("UnitCol/Group/Keep"));
                Assert.Equal(1, keepCalls);

                // Solo submenu whose own name ends in a modifier token agrees between MenuItemExists and GetMenuItems.
                Menu.AddMenuItem("UnitSolo/Group #1/Open", "", false, 20, () => { }, null);
                Assert.True(Menu.MenuItemExists("UnitSolo/Group #1"));
                Assert.Equal(new[] { "UnitSolo/Group #1/Open" }, Menu.GetMenuItems("UnitSolo/Group #1", false, false).Select(i => i.path).ToArray());

                // 2-level nested empty submenu skipped recursively in GetMenuItems.
                Menu.AddMenuItem("UnitRem2/Sub/Deep/Leaf", "", false, 10, () => { }, null);
                Menu.AddMenuItem("UnitRem2/Mid", "", false, 20, () => { }, null);
                Menu.RemoveMenuItem("UnitRem2/Sub/Deep/Leaf");
                Assert.Equal(new[] { "UnitRem2/Mid" }, Menu.GetMenuItems("UnitRem2", true, false).Select(i => i.path).ToArray());

                // Mixed leaf + submenu path preserves both leaf and nested descendants in either insertion order,
                // and reverse-order leaf promotion propagates lower priority to ancestor submenus.
                Menu.AddMenuItem("UnitMix/Foo", "", false, 10, () => { }, null);
                Menu.AddMenuItem("UnitMix/Foo/Bar/Baz", "", false, 20, () => { }, null);
                Assert.Equal(new[] { "UnitMix/Foo", "UnitMix/Foo/Bar/Baz" }, Menu.GetMenuItems("UnitMix", false, false).Select(i => i.path).ToArray());

                int revCalls = 0;
                Menu.AddMenuItem("UnitMix2/Sub/Foo/Bar", "", false, 20, () => { }, null);
                Menu.AddMenuItem("UnitMix2/Mid", "", false, 15, () => { }, null);
                Menu.AddMenuItem("UnitMix2/Sub/Foo", "", false, 10, () => revCalls++, null);
                var mix2 = Menu.GetMenuItems("UnitMix2", true, false);
                Assert.Equal(new[] { ("UnitMix2/Sub", true, 10), ("UnitMix2/Sub/Foo", false, 10), ("UnitMix2/Sub/Foo/Bar", false, 20), ("UnitMix2/Mid", false, 15) },
                    mix2.Select(i => (i.path, i.isSeparator, i.priority)).ToArray());
                Assert.True(EditorApplication.ExecuteMenuItem("UnitMix2/Sub/Foo"));
                Assert.Equal(1, revCalls);

                Menu.RebuildAllMenus();
                Assert.Equal(1, menuChangedHits);
            }
            finally
            {
                Menu.menuChanged -= onMenu;
                EditorApplication.hierarchyChanged -= onHier;
                Debug.unityLogger.logHandler = prevHandler;
                Unsupported.useScriptableRenderPipeline = origSrp;
                #pragma warning disable 618
                Unsupported.SetApplicationSettingCompressAssetsOnImport(origCompress);
                #pragma warning restore 618
                Menu.Clear();
            }
        }

        [Fact]
        public void UnmeasuredReleaseFamilyReportsNotImplemented()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);

            Stubs.Forget("UnityEditor.EditorSnapSettings.gridSnapEnabled");
            Stubs.Forget("UnityEditor.EditorSnapSettings.gridSnapEnabledChanged");
            Stubs.Forget("UnityEditor.EditorSnapSettings.snapEnabledChanged");
            Stubs.Forget("UnityEditor.SavedBool.ctor");
            Stubs.Forget("UnityEditor.SavedBool.value");
            Stubs.Forget("UnityEditor.SavedFloat.ctor");
            Stubs.Forget("UnityEditor.SavedFloat.value");
            Stubs.Forget("UnityEditor.SavedInt.ctor");
            Stubs.Forget("UnityEditor.SavedInt.value");
            Stubs.Forget("UnityEditor.SnapSettings.ctor");
            Stubs.Forget("UnityEditor.SnapSettings.rotation");
            Stubs.Forget("UnityEditor.GridSettings.size");
            Stubs.Forget("UnityEditor.GridSettings.sizeMultiplier");
            Stubs.Forget("UnityEditor.GridSettings.sizeChanged");
            Stubs.Forget("UnityEditor.GridSnapping.Snap");
            Stubs.Forget("UnityEditor.GridSnapping.SnapSelectionToGrid");
            Stubs.Forget("UnityEditor.Handles.SnapToGrid");
            Stubs.Forget("UnityEditor.Unsupported.useScriptableRenderPipeline");
            Stubs.Forget("UnityEditor.Menu.MenuItemExists");
            Stubs.Forget("UnityEditor.ScriptingMenuItem.ctor");
            Stubs.Forget("UnityEditor.ScriptingMenuItem.path");
            Stubs.Forget("UnityEditor.ScriptingMenuItem.priority");
            Stubs.Forget("UnityEditor.ScriptingMenuItem.isSeparator");

            Assert.False(EditorSnapSettings.gridSnapEnabled);
            Assert.True(StubHits("UnityEditor.EditorSnapSettings.gridSnapEnabled") > 0);
            Action noop = () => { };
            Action<Vector3> noopV = _ => { };
            EditorSnapSettings.gridSnapEnabledChanged += noop;
            EditorSnapSettings.snapEnabledChanged += noop;
            Assert.True(StubHits("UnityEditor.EditorSnapSettings.gridSnapEnabledChanged") > 0);
            Assert.True(StubHits("UnityEditor.EditorSnapSettings.snapEnabledChanged") > 0);

            var sb = new SavedBool("Unmeasured.Bool", true);
            Assert.False(sb.value);
            Assert.True(StubHits("UnityEditor.SavedBool.ctor") > 0);
            Assert.True(StubHits("UnityEditor.SavedBool.value") > 0);

            var sf = new SavedFloat("Unmeasured.Float", 1.5f);
            Assert.Equal(0f, sf.value);
            Assert.True(StubHits("UnityEditor.SavedFloat.ctor") > 0);
            Assert.True(StubHits("UnityEditor.SavedFloat.value") > 0);

            var si = new SavedInt("Unmeasured.Int", 7);
            Assert.Equal(0, si.value);
            Assert.True(StubHits("UnityEditor.SavedInt.ctor") > 0);
            Assert.True(StubHits("UnityEditor.SavedInt.value") > 0);

            var ss = new SnapSettings();
            Assert.Equal(0f, ss.rotation);
            Assert.True(StubHits("UnityEditor.SnapSettings.ctor") > 0);
            Assert.True(StubHits("UnityEditor.SnapSettings.rotation") > 0);

            Assert.Equal(Vector3.zero, GridSettings.size);
            Assert.True(StubHits("UnityEditor.GridSettings.size") > 0);
            GridSettings.sizeMultiplier = 2;
            Assert.True(StubHits("UnityEditor.GridSettings.sizeMultiplier") > 0);
            GridSettings.sizeChanged += noopV;
            Assert.True(StubHits("UnityEditor.GridSettings.sizeChanged") > 0);

            Assert.Equal(Vector3.zero, GridSnapping.Snap(new Vector3(1f, 2f, 3f)));
            Assert.True(StubHits("UnityEditor.GridSnapping.Snap") > 0);
            GridSnapping.SnapSelectionToGrid(SnapAxis.All);
            Assert.True(StubHits("UnityEditor.GridSnapping.SnapSelectionToGrid") > 0);

            var v = new[] { new Vector3(1.3f, 2.7f, -0.6f) };
            Handles.SnapToGrid(v, SnapAxis.All);
            Assert.Equal(new Vector3(1.3f, 2.7f, -0.6f), v[0]);
            Assert.True(StubHits("UnityEditor.Handles.SnapToGrid") > 0);

            Assert.False(Unsupported.useScriptableRenderPipeline);
            Assert.True(StubHits("UnityEditor.Unsupported.useScriptableRenderPipeline") > 0);

            Assert.False(Menu.MenuItemExists("Edit/Play"));
            Assert.True(StubHits("UnityEditor.Menu.MenuItemExists") > 0);

            // Unmeasured release families keep exact-key Menu.AddMenuItem/GetChecked/RemoveMenuItem behavior.
            try
            {
                Menu.AddMenuItem("UnitUnm/Cmd _g", "", true, 10, () => { }, null);
                Assert.True(Menu.GetChecked("UnitUnm/Cmd _g"));
                Menu.RemoveMenuItem("UnitUnm/Cmd _g");
                Assert.False(Menu.GetChecked("UnitUnm/Cmd _g"));
            }
            finally
            {
                Menu.Clear();
            }

            var smi = new ScriptingMenuItem("A/B", 10, true);
            Assert.Null(smi.path);
            Assert.Equal(0, smi.priority);
            Assert.False(smi.isSeparator);
            Assert.True(StubHits("UnityEditor.ScriptingMenuItem.ctor") > 0);
            Assert.True(StubHits("UnityEditor.ScriptingMenuItem.path") > 0);
            Assert.True(StubHits("UnityEditor.ScriptingMenuItem.priority") > 0);
            Assert.True(StubHits("UnityEditor.ScriptingMenuItem.isSeparator") > 0);
        }
    }
}
