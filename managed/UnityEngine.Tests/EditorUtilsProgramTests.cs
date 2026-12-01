#define UNITY_EDITOR
#pragma warning disable CS0618
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Utils;
using UnityEngine;
using Xunit;
using Debug = UnityEngine.Debug;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorUtilsProgramTests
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

        sealed class ProtectedProgramSubclass : Program
        {
            public ProtectedProgramSubclass() : base() { }
        }

        sealed class AwakeHideFlagsComponent : MonoBehaviour
        {
            internal static HideFlags LastSeenGoFlags;
            internal static HideFlags LastSeenTransformFlags;
            internal static HideFlags LastSeenCompFlags;
            internal static bool LastSeenSceneValid;
            void Awake()
            {
                LastSeenGoFlags = gameObject.hideFlags;
                LastSeenTransformFlags = transform.hideFlags;
                LastSeenCompFlags = hideFlags;
                LastSeenSceneValid = gameObject.scene.IsValid();
            }
        }

        [Fact]
        public void ProcessOutputStreamReaderReadsLinesAndHandlesDispose()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            bool exited = false;
            using var ms = new MemoryStream(Encoding.UTF8.GetBytes("one\ntwo\r\nthree\n"));
            using var sr = new StreamReader(ms, Encoding.UTF8);
            using var reader = new ProcessOutputStreamReader(() => exited, sr);
            exited = true;
            var lines = reader.GetOutput();
            Assert.Equal(new[] { "one", "two", "three" }, lines);
            Assert.Equal(3, reader.lines.Count);
        }

        [Fact]
        public void ProgramRunsProcessStreamsCallbacksKillAndStartInfo()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            // Protected default ctor, HasExited before Start, null _process
            using (var def = new ProtectedProgramSubclass())
            {
                Assert.NotNull(def._process);
                Assert.True(def.HasExited);
                var orig = def._process;
                def._process = null;
                var ex = Assert.Throws<InvalidOperationException>(() => _ = def.HasExited);
                Assert.Equal("You cannot call HasExited before calling Start", ex.Message);
                Assert.Equal(new List<string> { "Failed to retrieve process startInfo" }, def.RetrieveProcessStartInfo());
                def._process = orig;
            }

            // Stdout, stderr, exit code, exit callback, RetrieveProcessStartInfo & LogProcessStartInfo
            var si = new ProcessStartInfo("/bin/sh", "-c \"printf 'a1\\na2\\n'; printf 'e1\\n' >&2; exit 5\"");
            si.EnvironmentVariables["MONO_UNIT_TEST_KEY"] = "val42";
            using (var prog = new Program(si))
            {
                Assert.Same(si, prog.GetProcessStartInfo());
                var info = prog.RetrieveProcessStartInfo();
                Assert.Equal("Filename: /bin/sh", info[0]);
                Assert.Contains("MONO_UNIT_TEST_KEY: val42", info);

                var prevOut = Console.Out;
                var sw = new StringWriter();
                Console.SetOut(sw);
                try { prog.LogProcessStartInfo(); }
                finally { Console.SetOut(prevOut); }
                var printed = sw.ToString().Replace("\r\n", "\n").Split('\n', StringSplitOptions.RemoveEmptyEntries);
                Assert.Equal(info, printed);

                using var exitedSignal = new ManualResetEventSlim(false);
                prog.Start((_, _) => exitedSignal.Set());
                prog.WaitForExit();
                Assert.True(exitedSignal.Wait(5000));
                Assert.True(prog.HasExited);
                Assert.Equal(5, prog.ExitCode);
                Assert.True(prog.Id > 0);
                Assert.Equal(new[] { "a1", "a2" }, prog.GetStandardOutput());
                Assert.Equal("a1\na2\n", prog.GetStandardOutputAsString().Replace("\r\n", "\n"));
                Assert.Equal(new[] { "e1" }, prog.GetErrorOutput());
                Assert.Equal("e1\n", prog.GetErrorOutputAsString().Replace("\r\n", "\n"));
                Assert.Equal("stdout:\na1\na2\nstderr:\ne1\n", prog.GetAllOutput().Replace("\r\n", "\n"));
            }

            // StandardInput round-trip + WaitForExit(ms) true
            using (var cat = new Program(new ProcessStartInfo("/bin/sh", "-c \"cat\"")))
            {
                cat.Start();
                var stdin = cat.GetStandardInput();
                byte[] bytes = Encoding.UTF8.GetBytes("hello\nworld\n");
                stdin.Write(bytes, 0, bytes.Length);
                stdin.Flush();
                stdin.Close();
                Assert.True(cat.WaitForExit(5000));
                Assert.Equal(new[] { "hello", "world" }, cat.GetStandardOutput());
                Assert.Equal(0, cat.ExitCode);
            }

            // WaitForExit(ms) false + Kill
            using (var sleeper = new Program(new ProcessStartInfo("/bin/sh", "-c \"sleep 30\"")))
            {
                sleeper.Start();
                Assert.False(sleeper.WaitForExit(25));
                Assert.False(sleeper.HasExited);
                sleeper.Kill();
                Assert.True(sleeper.HasExited);
            }
        }

        [Fact]
        public void PathsValidationTempDirMakeValidAndRelativePathMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            Assert.Contains('\0', Paths.invalidFilenameChars);
            Assert.Contains(Path.DirectorySeparatorChar, Paths.invalidFilenameChars);

            Assert.True(Paths.AreEqual(null, null, false));
            Assert.True(Paths.AreEqual("", "", false));
            Assert.False(Paths.AreEqual(null, "", false));
            Assert.False(Paths.AreEqual("", null, false));

            string tmp1 = Paths.CreateTempDirectory();
            string tmp2 = Paths.CreateTempDirectory();
            try
            {
                Assert.True(Directory.Exists(tmp1));
                Assert.True(Directory.Exists(tmp2));
                Assert.NotEqual(tmp1, tmp2);

                string sub = Path.Combine(tmp1, "FolderA");
                Directory.CreateDirectory(sub);
                string file = Path.Combine(sub, "doc.txt");
                File.WriteAllText(file, "hi");
                Assert.Equal("doc.txt", Paths.GetFileOrFolderName(file));
                Assert.Equal("FolderA", Paths.GetFileOrFolderName(sub));
                Assert.Equal("FolderA", Paths.GetFileOrFolderName(sub + "/"));
                Assert.Throws<ArgumentException>(() => Paths.GetFileOrFolderName(Path.Combine(tmp1, "missing")));

                var prev = Debug.unityLogger.logHandler;
                var cap = new CapturingLogHandler(prev);
                Debug.unityLogger.logHandler = cap;
                try
                {
                    Assert.True(Paths.CheckValidAssetPathAndThatDirectoryExists(Path.Combine(sub, "ok.mat"), ".mat"));
                    Assert.Empty(cap.Logs);

                    string missingParent = Path.Combine(tmp1, "NoSuchSub", "ok.mat");
                    Assert.False(Paths.CheckValidAssetPathAndThatDirectoryExists(missingParent, ".mat"));
                    Assert.Contains(cap.Logs, l => l.Type == LogType.Error && l.Message == "Parent directory must exist before creating asset at: " + missingParent);

                    cap.Logs.Clear();
                    Assert.False(Paths.IsValidAssetPathWithErrorLogging("Assets/.dot", null));
                    Assert.Contains(cap.Logs, l => l.Type == LogType.Error && l.Message == "Asset path error: '.dot' is not valid: Do not prefix asset name with '.'");
                }
                finally
                {
                    Debug.unityLogger.logHandler = prev;
                }
            }
            finally
            {
                if (Directory.Exists(tmp1)) Directory.Delete(tmp1, true);
                if (Directory.Exists(tmp2)) Directory.Delete(tmp2, true);
            }

            Assert.True(Paths.IsValidAssetPath("Assets/Foo/Bar.mat"));
            Assert.True(Paths.IsValidAssetPath("Assets/Foo/Bar.MAT", ".mat"));
            Assert.False(Paths.IsValidAssetPath("Assets/Foo/Bar.txt", ".mat", out string extErr));
            Assert.Equal("Asset path error: 'Bar.txt' is not valid: Incorrect extension. Required extension is: '.mat'", extErr);

            Assert.False(Paths.IsValidAssetPath("Assets/a\0b.txt", null, out string nulErr));
            Assert.Equal("Asset path error: 'Assets/a\\0b.txt' is not valid: Illegal characters in path.", nulErr);

            Assert.False(Paths.IsValidFilename("Sub/File.txt", null, out string slashErr));
            Assert.Equal("Asset path error: 'Sub/File.txt' is not valid: The filename contains invalid characters", slashErr);

            Assert.Equal("helloworld", Paths.MakeValidFileName("  hello/world\0  "));
            Assert.Equal("café", Paths.MakeValidFileName("caf\u00e9"));
            Assert.Equal("résumé", Paths.MakeValidFileName("re\u0301sume\u0301"));
            Assert.Equal("abc", Paths.MakeValidFileName("\u0301abc"));
            Assert.Equal("hi\uD83D\uDE00ok", Paths.MakeValidFileName("hi\uD83D\uDE00/ok"));

            Assert.Equal("..\\d\\e.txt", Paths.MakeRelativePath("/a/b/c", "/a/b/d/e.txt"));
            Assert.Equal("c", Paths.MakeRelativePath("/A/B", "/a/b/c"));
            Assert.Equal("", Paths.MakeRelativePath("/a/b/c", "/a/b/c"));
            Assert.Equal("..\\baz\\qux.cs", Paths.MakeRelativePath("C:\\Foo\\Bar", "C:\\foo\\baz\\qux.cs"));
        }

        [Fact]
        public void EditorUtilityDialogOptOutComplexValidationAndHelpersMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string kMachine = "Tests.Slice14.OptOut.Machine";
            const string kSession = "Tests.Slice14.OptOut.Session";
            EditorPrefs.DeleteKey(kMachine);
            SessionState.EraseBool(kSession);
            bool prevPlaying = EditorSession.IsPlaying;
            try
            {
                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, kMachine));
                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession));

                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, kMachine, true);
                Assert.True(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, kMachine));
                Assert.True(EditorPrefs.GetBool(kMachine, false));
                Assert.True(EditorUtility.DisplayDialog("", "", "", DialogOptOutDecisionType.ForThisMachine, kMachine));

                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession, true);
                Assert.True(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.True(SessionState.GetBool(kSession, false));
                Assert.True(EditorUtility.DisplayDialog("", "", "", "", DialogOptOutDecisionType.ForThisSession, kSession));

                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession, false);
                Assert.False(EditorUtility.DisplayDialog("T", "M", "OK", DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialog("", "", "OK", "Cancel", DialogOptOutDecisionType.ForThisSession, kSession));

                Assert.Throws<NotImplementedException>(() => EditorUtility.GetDialogOptOutDecision((DialogOptOutDecisionType)99, kMachine));
                Assert.Throws<NotImplementedException>(() => EditorUtility.SetDialogOptOutDecision((DialogOptOutDecisionType)99, kMachine, true));

                Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialogComplex("T", "M", "", null, ""));
                Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialogComplex("", null, "OK", "C", "A"));
                Assert.Equal(1, EditorUtility.DisplayDialogComplex("T", "M", "OK", "C", "A"));
                Assert.Equal(2, EditorUtility.DisplayDialogComplex("T", "M", "Yes", "No", "Cancel"));
                Assert.Equal(2, EditorUtility.DisplayDialogComplex("T", "M", "OK", "Cancel", "cancel"));

                Assert.Equal("", EditorUtility.GetAssetPath(null));
                Assert.False(EditorUtility.BuildResourceFile(null, "Assets/a.unity3d"));
                Assert.False(EditorUtility.ReconnectToLastPrefab(null));
                Assert.False(EditorUtility.IsAutoRefreshEnabled());

                var compileMi = typeof(EditorUtility).GetMethod("CompileCSharp", BindingFlags.Static | BindingFlags.Public);
                var obs = compileMi.GetCustomAttribute<ObsoleteAttribute>();
                Assert.NotNull(obs);
                Assert.True(obs.IsError);
                var tie = Assert.Throws<TargetInvocationException>(() => compileMi.Invoke(null, new object[] { null, null, null, null }));
                Assert.IsType<NotSupportedException>(tie.InnerException);

                EditorUtility.UnloadUnusedAssets();
                EditorUtility.UnloadUnusedAssetsIgnoreManagedReferences();

                // activePlayModeTint & PlayModeTintResolver: Edit -> white, Play -> PrefColor("Playmode tint")
                bool hadTint = EditorPrefs.HasKey("Playmode tint");
                string oldTint = EditorPrefs.GetString("Playmode tint", "");
                try
                {
                    EditorPrefs.DeleteKey("Playmode tint");
                    EditorSession.IsPlaying = false;
                    PlayModeTintResolver.ResetForTests();
                    Assert.Equal(Color.white, EditorUtility.activePlayModeTint);
                    Assert.Equal(Color.white, PlayModeTintResolver.activePlayModeTint);

                    var tintEvents = new List<Color>();
                    Action<Color> onTint = c => tintEvents.Add(c);
                    PlayModeTintResolver.activePlayModeTintChanged += onTint;
                    try
                    {
                        EditorSession.IsPlaying = true;
                        // Reading activePlayModeTint before playModeStateChanged must not swallow the event.
                        Assert.Equal(Color.white, EditorUtility.activePlayModeTint);
                        EditorApplication.Internal_PlayModeStateChanged(PlayModeStateChange.EnteredPlayMode);
                        Assert.Equal(new Color(0.8f, 0.8f, 0.8f, 1f), EditorUtility.activePlayModeTint);
                        Assert.Equal(new Color(0.8f, 0.8f, 0.8f, 1f), PlayModeTintResolver.activePlayModeTint);
                        Assert.Contains(new Color(0.8f, 0.8f, 0.8f, 1f), tintEvents);

                        EditorSession.IsPlaying = false;
                        EditorApplication.Internal_PlayModeStateChanged(PlayModeStateChange.EnteredEditMode);
                        Assert.Equal(Color.white, EditorUtility.activePlayModeTint);
                        Assert.Equal(Color.white, tintEvents[tintEvents.Count - 1]);
                    }
                    finally
                    {
                        PlayModeTintResolver.activePlayModeTintChanged -= onTint;
                    }

                    // Pre-configured "Playmode tint" EditorPref is respected via PrefColor
                    EditorPrefs.SetString("Playmode tint", "Playmode tint;0.5;0.25;0.75;1");
                    EditorSession.IsPlaying = true;
                    PlayModeTintResolver.ResetForTests();
                    Assert.Equal(new Color(0.5f, 0.25f, 0.75f, 1f), EditorUtility.activePlayModeTint);
                    Assert.Equal(new Color(0.5f, 0.25f, 0.75f, 1f), PlayModeTintResolver.activePlayModeTint);
                }
                finally
                {
                    if (hadTint) EditorPrefs.SetString("Playmode tint", oldTint);
                    else EditorPrefs.DeleteKey("Playmode tint");
                    PlayModeTintResolver.ResetForTests();
                }
            }
            finally
            {
                EditorSession.IsPlaying = prevPlaying;
                EditorPrefs.DeleteKey(kMachine);
                SessionState.EraseBool(kSession);
            }
        }

        [Fact]
        public void EditorUtilityGameObjectInspectorNaturalCompareAndGameObjectUtilityMatchUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);

            // Internal_CreateGameObjectWithHideFlags creates a bare GO without Transform or scene
            var raw = EditorUtility.Internal_CreateGameObjectWithHideFlags("BareGo", HideFlags.DontSaveInEditor);
            var rawDestroy = EditorUtility.Internal_CreateGameObjectWithHideFlags("BareDestroyGo", HideFlags.None);
            AwakeHideFlagsComponent.LastSeenGoFlags = HideFlags.None;
            AwakeHideFlagsComponent.LastSeenTransformFlags = HideFlags.None;
            AwakeHideFlagsComponent.LastSeenCompFlags = HideFlags.None;
            AwakeHideFlagsComponent.LastSeenSceneValid = true;
            var hdsGo = EditorUtility.CreateGameObjectWithHideFlags("AwakeHdsGo", HideFlags.HideAndDontSave, typeof(MeshFilter), typeof(AwakeHideFlagsComponent));
            var hiGo = EditorUtility.CreateGameObjectWithHideFlags("AwakeHiGo", HideFlags.HideInInspector, typeof(MeshFilter));
            var g2 = new GameObject("Item2");
            var g10 = new GameObject("Item10");
            var hiddenGo = new GameObject("HiddenGo") { hideFlags = HideFlags.HideInInspector };
            var hideAndDontSaveGo = new GameObject("HideDontSave") { hideFlags = HideFlags.HideAndDontSave };
            var parent = new GameObject("Parent") { layer = 6 };
            parent.transform.position = new Vector3(5, 6, 7);
            var existingChild = new GameObject("ExistingChild");
            existingChild.transform.SetParent(parent.transform, false);
            var newNoAlign = new GameObject("NewNoAlign");
            newNoAlign.transform.position = new Vector3(1, 2, 3);
            var newAlign = new GameObject("NewAlign");
            newAlign.transform.position = new Vector3(1, 2, 3);
            var newNullParent = new GameObject("NewNullParent");
            Editor normalEd = null;
            Editor hiddenEd = null;
            try
            {
                Assert.Equal("BareGo", raw.name);
                Assert.Equal(HideFlags.DontSaveInEditor, raw.hideFlags);
                Assert.Empty(raw.GetComponents<Component>());
                Assert.Null(raw.GetComponent<Transform>());
                Assert.False(raw.scene.IsValid());
                Assert.Null(GameObject.Find("BareGo"));

                // Destroying a bare GO without ever adding Transform must not throw
                Object.DestroyImmediate(rawDestroy);
                Assert.True(rawDestroy == null);

                Assert.NotNull(raw.AddComponent<Transform>());
                Assert.NotNull(raw.GetComponent<Transform>());
                Assert.Equal(HideFlags.DontSaveInEditor, raw.transform.hideFlags);
                Assert.True(raw.scene.IsValid());
                Assert.Same(raw, GameObject.Find("BareGo"));

                // HideAndDontSave propagates to Transform + components before Awake and detaches from active scene
                Assert.Equal(HideFlags.HideAndDontSave, AwakeHideFlagsComponent.LastSeenGoFlags);
                Assert.Equal(HideFlags.HideAndDontSave, AwakeHideFlagsComponent.LastSeenTransformFlags);
                Assert.Equal(HideFlags.HideAndDontSave, AwakeHideFlagsComponent.LastSeenCompFlags);
                Assert.False(AwakeHideFlagsComponent.LastSeenSceneValid);
                Assert.Equal(HideFlags.HideAndDontSave, hdsGo.transform.hideFlags);
                Assert.Equal(HideFlags.HideAndDontSave, hdsGo.GetComponent<MeshFilter>().hideFlags);
                Assert.False(hdsGo.scene.IsValid());

                // HideInInspector propagates to Transform + components and stays in active scene
                Assert.Equal(HideFlags.HideInInspector, hiGo.transform.hideFlags);
                Assert.Equal(HideFlags.HideInInspector, hiGo.GetComponent<MeshFilter>().hideFlags);
                Assert.True(EditorUtility.IsHiddenInInspector(hiGo.GetComponent<MeshFilter>()));
                Assert.True(hiGo.scene.IsValid());

                Assert.True(EditorUtility.NaturalCompareObjectNames(g2, g10) < 0);
                Assert.True(EditorUtility.NaturalCompareObjectNames(g10, g2) > 0);
                Assert.Equal(0, EditorUtility.NaturalCompareObjectNames(g2, g2));
                Assert.Equal(0, EditorUtility.NaturalCompareObjectNames(null, null));

                var ex = Assert.Throws<ArgumentNullException>(() => EditorUtility.GetPrefabType(null));
                Assert.Equal("componentOrGameObject", ex.ParamName);
                Assert.Equal(PrefabType.None, EditorUtility.GetPrefabType(g2));
                Assert.Null(EditorUtility.GetPrefabParent(g2));
                Assert.Same(g2, EditorUtility.FindPrefabRoot(g2));

                Assert.True(EditorUtility.IsHiddenInInspector((Object)null));
                Assert.False(EditorUtility.IsHiddenInInspector(g2));
                Assert.True(EditorUtility.IsHiddenInInspector(hiddenGo));
                Assert.False(EditorUtility.IsHiddenInInspector(hideAndDontSaveGo));

                Assert.True(EditorUtility.IsHiddenInInspector((Editor)null));
                normalEd = Editor.CreateEditor(g2);
                hiddenEd = Editor.CreateEditor(hiddenGo);
                Assert.False(EditorUtility.IsHiddenInInspector(normalEd));
                Assert.True(EditorUtility.IsHiddenInInspector(hiddenEd));
                normalEd.hideInspector = true;
                Assert.True(EditorUtility.IsHiddenInInspector(normalEd));
                normalEd.hideInspector = false;
                var so1 = hiddenEd.serializedObject;
                hiddenEd.inspectorMode = InspectorMode.Normal;
                Assert.Same(so1, hiddenEd.serializedObject);
                hiddenEd.inspectorMode = InspectorMode.Debug;
                Assert.NotSame(so1, hiddenEd.serializedObject);
                Assert.False(EditorUtility.IsHiddenInInspector(hiddenEd));

                // SceneView.GetDefaultParentObjectIfSet + GameObjectUtility helpers
                Assert.Null(SceneView.GetDefaultParentObjectIfSet());
                Assert.Equal(GameObjectUtility.ShouldIncludeChildren.HasNoChildren,
                    GameObjectUtility.DisplayUpdateChildrenDialogIfNeeded(Array.Empty<GameObject>(), "T", "M"));
                Assert.Equal(GameObjectUtility.ShouldIncludeChildren.HasNoChildren,
                    GameObjectUtility.DisplayUpdateChildrenDialogIfNeeded(new[] { g2 }, "T", "M"));
                Assert.Equal(GameObjectUtility.ShouldIncludeChildren.Cancel,
                    GameObjectUtility.DisplayUpdateChildrenDialogIfNeeded(new[] { parent }, "T", "M"));

                GameObjectUtility.SetDefaultParentForNewObject(newNoAlign, parent.transform, false);
                Assert.Same(parent.transform, newNoAlign.transform.parent);
                Assert.Equal(new Vector3(1, 2, 3), newNoAlign.transform.position);

                GameObjectUtility.SetDefaultParentForNewObject(newAlign, parent.transform, true);
                Assert.Same(parent.transform, newAlign.transform.parent);
                Assert.Equal(Vector3.zero, newAlign.transform.localPosition);
                Assert.Equal(6, newAlign.layer);

                GameObjectUtility.SetDefaultParentForNewObject(newNullParent, null, false);
                Assert.Null(newNullParent.transform.parent);

                // Internal DisplayCustomMenu* overloads reset Tools.s_ButtonDown & GUIUtility.hotControl
                int origBtn = Tools.s_ButtonDown;
                int origHot = GUIUtility.hotControl;
                try
                {
                    Tools.s_ButtonDown = 2;
                    GUIUtility.hotControl = 55;
                    EditorUtility.DisplayCustomMenu(new Rect(0, 0, 10, 10), new[] { "A" }, new[] { 0 }, null, null);
                    Assert.Equal(-1, Tools.s_ButtonDown);
                    Assert.Equal(0, GUIUtility.hotControl);

                    Tools.s_ButtonDown = 2;
                    GUIUtility.hotControl = 55;
                    EditorUtility.DisplayCustomMenuWithSeparatorsWithScreenSpacePosition(
                        new Rect(0, 0, 10, 10), new[] { "A" }, new[] { true }, new[] { false }, new[] { 0 }, null, null, false, false, false);
                    Assert.Equal(-1, Tools.s_ButtonDown);
                    Assert.Equal(0, GUIUtility.hotControl);
                }
                finally
                {
                    Tools.s_ButtonDown = origBtn;
                    GUIUtility.hotControl = origHot;
                }
            }
            finally
            {
                if (normalEd != null) Object.DestroyImmediate(normalEd);
                if (hiddenEd != null) Object.DestroyImmediate(hiddenEd);
                Object.DestroyImmediate(raw);
                if (rawDestroy != null) Object.DestroyImmediate(rawDestroy);
                Object.DestroyImmediate(hdsGo);
                Object.DestroyImmediate(hiGo);
                Object.DestroyImmediate(g2);
                Object.DestroyImmediate(g10);
                Object.DestroyImmediate(hiddenGo);
                Object.DestroyImmediate(hideAndDontSaveGo);
                Object.DestroyImmediate(newNoAlign);
                Object.DestroyImmediate(newAlign);
                Object.DestroyImmediate(newNullParent);
                Object.DestroyImmediate(parent);
            }
        }

        [Fact]
        public void UnmeasuredReleaseFamilyReportsStubsAndPreservesPriorDefaults()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);

            int progBefore = StubHits("UnityEditor.Utils.Program.ctor");
            using (var prog = new Program(new ProcessStartInfo("/bin/sh", "-c true")))
            {
                Assert.Null(prog._process);
            }
            Assert.True(StubHits("UnityEditor.Utils.Program.ctor") > progBefore);

            int pathsBefore = StubHits("UnityEditor.Utils.Paths.IsValidAssetPath");
            Assert.False(Paths.IsValidAssetPath("Assets/Ok.mat"));
            Assert.True(StubHits("UnityEditor.Utils.Paths.IsValidAssetPath") > pathsBefore);
            Assert.False(Paths.AreEqual(null, null, false));

            int optOutBefore = StubHits("UnityEditor.EditorUtility.GetDialogOptOutDecision");
            Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, "k"));
            Assert.True(StubHits("UnityEditor.EditorUtility.GetDialogOptOutDecision") > optOutBefore);

            // Unmeasured DisplayDialogComplex preserves prior no-validation return of 1.
            Assert.Equal(1, EditorUtility.DisplayDialogComplex("", "", "", "", "Cancel"));

            // Unmeasured PrefabUtility.GetPrefabType(null) preserves prior PrefabType.None.
            Assert.Equal(PrefabType.None, PrefabUtility.GetPrefabType(null));

            int goUtilBefore = StubHits("UnityEditor.GameObjectUtility.DisplayUpdateChildrenDialogIfNeeded");
            Assert.Equal((GameObjectUtility.ShouldIncludeChildren)0,
                GameObjectUtility.DisplayUpdateChildrenDialogIfNeeded(Array.Empty<GameObject>(), "T", "M"));
            Assert.True(StubHits("UnityEditor.GameObjectUtility.DisplayUpdateChildrenDialogIfNeeded") > goUtilBefore);

            int svBefore = StubHits("UnityEditor.SceneView.GetDefaultParentObjectIfSet");
            Assert.Null(SceneView.GetDefaultParentObjectIfSet());
            Assert.True(StubHits("UnityEditor.SceneView.GetDefaultParentObjectIfSet") > svBefore);

            int tintBefore = StubHits("UnityEditor.PlayModeTintResolver.activePlayModeTint");
            Assert.Equal(default(Color), PlayModeTintResolver.activePlayModeTint);
            Assert.True(StubHits("UnityEditor.PlayModeTintResolver.activePlayModeTint") > tintBefore);
        }
    }
}
