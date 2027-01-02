using System;
using System.IO;
using System.Linq;
using System.Text;
using Unbound.Host;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine.SceneManagement;
using Xunit;
using Session = Unbound.Editor.EditorSession;
using View = Unbound.Editor.EditModeView;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class EditorSceneSafetyTests : IDisposable
    {
        readonly IDisposable release = TestRelease.Pin(TestRelease.Measured);
        readonly string previousData = ProjectInfo.UnboundDirectoryPath;
        readonly string previousRoot = ProjectInfo.ProjectPath;
        readonly string root = Path.Combine(Path.GetTempPath(), "scene-safety-" + Guid.NewGuid().ToString("N"));
        readonly SceneData[] previousScenes = SceneRegistry.Loaded.ToArray();
        readonly SceneData previousActive = SceneRegistry.Active;
        readonly bool playing = Session.IsPlaying, interactive = Session.InteractiveEditMode, started = Session.StartedInEditMode;
        readonly bool playModeEntry = AnimationSystem.IsPlayModeEntry;

        public EditorSceneSafetyTests()
        {
            Directory.CreateDirectory(Path.Combine(root, "Assets"));
            ProjectInfo.ProjectPath = root;
            ProjectInfo.UnboundDirectoryPath = Path.Combine(root, "ProjectData");
            SceneRegistry.Loaded.Clear();
            SceneRegistry.Active = null;
            Session.IsPlaying = false;
            Session.InteractiveEditMode = Session.StartedInEditMode = true;
            AssetDatabase.Refresh();
        }

        public void Dispose()
        {
            Undo.ClearAll();
            foreach (var s in SceneRegistry.Loaded.ToArray())
            {
                foreach (var go in s.Roots.ToArray()) if (go != null) Object.DestroyImmediate(go);
                SceneRegistry.Forget(s);
            }
            SceneRegistry.Loaded.AddRange(previousScenes);
            SceneRegistry.Active = previousActive;
            Session.IsPlaying = playing;
            Session.InteractiveEditMode = interactive;
            Session.StartedInEditMode = started;
            if (playModeEntry) AnimationSystem.BeginPlayMode();
            else AnimationSystem.EndPlayModeEntry();
            ProjectInfo.ProjectPath = previousRoot;
            ProjectInfo.UnboundDirectoryPath = previousData;
            AssetDatabase.Invalidate();
            Directory.Delete(root, true);
            release.Dispose();
        }

        static (Scene Scene, GameObject Marker) Dirty(string name)
        {
            // The public API refuses NewScene(Additive) next to an untitled scene.
            // Seed the registry directly to exercise multiple unpathed documents.
            var scene = SceneManagerInternal.NewEmpty(additive: SceneRegistry.Loaded.Count != 0);
            Assert.True(SceneManager.SetActiveScene(scene));
            var marker = new GameObject(name);
            EditorSceneManager.MarkSceneDirty(scene);
            return (scene, marker);
        }

        internal static void Str(BinaryWriter w, string value)
        {
            byte[] bytes = Encoding.UTF8.GetBytes(value);
            w.Write(bytes.Length);
            w.Write(bytes);
        }

        static string Read(BinaryReader r) => Encoding.UTF8.GetString(r.ReadBytes(r.ReadInt32()));

        internal static byte[] Gui(int op, Action<BinaryWriter> write = null)
        {
            using var stream = new MemoryStream();
            using var w = new BinaryWriter(stream);
            w.Write(0x31514255u);
            write?.Invoke(w);
            var response = EditorGuiNativeBridge.ExecuteGuiOpBytesForTests(op, stream.ToArray());
            Assert.Equal(0x31524255u, BitConverter.ToUInt32(response));
            return response;
        }

        internal static (int Handle, int Revision, string Path, string Suggested)[] Prompt(byte[] response)
        {
            Assert.Equal(2, response[4]);
            using var r = new BinaryReader(new MemoryStream(response, 5, response.Length - 5));
            return Enumerable.Range(0, r.ReadInt32()).Select(_ => (r.ReadInt32(), r.ReadInt32(), Read(r), Read(r))).ToArray();
        }

        internal static void Confirm(BinaryWriter w, byte[] prompt, bool save, params string[] paths)
        {
            var docs = Prompt(prompt);
            w.Write(save ? (byte)1 : (byte)2);
            w.Write(docs.Length);
            for (int i = 0; i < docs.Length; i++)
            {
                w.Write(docs[i].Handle);
                w.Write(docs[i].Revision);
                Str(w, docs[i].Path);
                Str(w, i < paths.Length ? paths[i] : docs[i].Suggested);
            }
        }

        static byte[] Save(string scene, string path) => Gui(44, w =>
        {
            w.Write(true);
            Str(w, scene);
            w.Write(path != null);
            if (path != null) Str(w, path);
        });

        [Fact]
        public unsafe void NavigationPreservesSavedAndUntitledScenesAndBothHistoryStacks()
        {
            var (saved, marker) = Dirty("First");
            Assert.True(EditorSceneManager.SaveScene(saved, "Assets/First.unity"));
            var (untitled, _) = Dirty("Other");
            Assert.False(saved.isDirty);
            Assert.True(untitled.isDirty);
            var camera = View.EnsureCamera();
            var position = camera.transform.position;
            var rotation = camera.transform.rotation;
            var pivot = View.Pivot;
            View.CancelInteraction();
            Undo.ClearForDomainReload();
            try
            {
                Undo.RecordObject(marker.transform, "Move");
                marker.transform.position = Vector3.right;
                Undo.FlushUndoRecordObjects();
                Assert.True(saved.isDirty);
                Assert.True(EditorSceneManager.SaveScene(saved));
                Assert.False(saved.isDirty);
                Assert.True(untitled.isDirty);
                Undo.IncrementCurrentGroup();
                Undo.SetCurrentGroupName("Other edit");
                Undo.PerformUndo();
                var undo = Undo.UndoRecords;
                var redo = Undo.RedoRecords;
                Assert.Equal("Move", undo.Latest);
                Assert.Equal("Other edit", redo.Latest);
                int group = Undo.GetCurrentGroup();
                int cleanRevision = saved.dirtyID, dirtyRevision = untitled.dirtyID;
                EditorGuiNativeBridge.ReadStatusBytesForTests();
                Assert.Equal(80, sizeof(EditorGuiNativeBridge.NativeCameraMotion));
                var frame = new FrameInput { MouseButtons = 2, PointerKnown = 1, FixedStep = 0.033 };
                long allocations = 0;
                for (int i = 0; i < 80; i++)
                {
                    frame.MouseX = 400 + i;
                    Input.BeginFrame(&frame);
                    long before = GC.GetAllocatedBytesForCurrentThread();
                    View.ProcessInput(&frame);
                    bool incremental = EditorGuiNativeBridge.TryReadCameraMotion(out var motion);
                    if (i >= 8) allocations += GC.GetAllocatedBytesForCurrentThread() - before;
                    Assert.True(incremental);
                    Assert.Equal(camera.transform.position, motion.Position);
                    Assert.Equal(camera.transform.rotation, motion.Rotation);
                    Assert.Equal(View.Pivot, motion.Pivot);
                }
                Assert.Equal(0, allocations);
                Assert.NotEqual(rotation, camera.transform.rotation);
                Assert.Equal((group, undo, redo), (Undo.GetCurrentGroup(), Undo.UndoRecords, Undo.RedoRecords));
                Assert.Equal((false, true, cleanRevision, dirtyRevision),
                    (saved.isDirty, untitled.isDirty, saved.dirtyID, untitled.dirtyID));

                // A clean-to-dirty transition on an inactive scene must refresh the full status.
                EditorSceneManager.MarkSceneDirty(saved);
                Assert.False(EditorGuiNativeBridge.TryReadCameraMotion(out _));
                EditorGuiNativeBridge.ReadStatusBytesForTests();
                Assert.True(EditorGuiNativeBridge.TryReadCameraMotion(out _));
                Assert.True(EditorSceneManager.SaveScene(saved));
                Assert.False(EditorGuiNativeBridge.TryReadCameraMotion(out _));
                EditorGuiNativeBridge.ReadStatusBytesForTests();
                Assert.True(SceneManager.SetActiveScene(saved));
                Assert.False(EditorGuiNativeBridge.TryReadCameraMotion(out _));
                EditorGuiNativeBridge.ReadStatusBytesForTests();
                Undo.PerformRedo();
                Assert.False(EditorGuiNativeBridge.TryReadCameraMotion(out _));
                EditorGuiNativeBridge.ReadStatusBytesForTests();
                Undo.PerformUndo();
                Undo.PerformUndo();
                Assert.Equal(Vector3.zero, marker.transform.position);
                Assert.False(EditorGuiNativeBridge.TryReadCameraMotion(out _));
                Undo.PerformRedo();
                Assert.Equal(Vector3.right, marker.transform.position);
                Assert.True(untitled.isDirty);
            }
            finally
            {
                FrameInput release = default;
                Input.BeginFrame(&release);
                View.CancelInteraction();
                camera.transform.SetPositionAndRotation(position, rotation);
                View.SyncFromCameraTransform();
                View.Pivot = pivot;
                Undo.ClearForDomainReload();
            }
        }

        [Fact]
        public void UntitledCollision()
        {
            var (first, _) = Dirty("FirstMarker");
            const string path = "Assets/NewObject.unity";
            Assert.Equal(0, Save("", path)[4]);
            var file = Path.Combine(root, path);
            var yaml = File.ReadAllBytes(file);
            // The standalone managed fixture has no native importer to create the sidecar.
            File.WriteAllText(file + ".meta", $"fileFormatVersion: 2\nguid: {Guid.NewGuid():N}\n");
            var meta = File.ReadAllBytes(file + ".meta");
            var (second, _) = Dirty("SecondMarker");
            Assert.Equal(1, Save("", path)[4]);
            Assert.True(second.isDirty);
            Assert.Empty(second.path);
            Directory.CreateDirectory(Path.Combine(root, "Assets/Blocked.unity"));
            Assert.Equal(1, Save("", "Assets/Blocked.unity")[4]);
            Assert.True(second.isDirty);
            Assert.Empty(second.path);
            Assert.Equal(yaml, File.ReadAllBytes(file));
            Assert.Equal(meta, File.ReadAllBytes(file + ".meta"));
            Assert.Equal(path, first.path);
        }

        [Fact]
        public void CleanUntitledSaveDoesNotClaimAnExistingTemporaryFile()
        {
            var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene);
            var prompt = Gui(45);
            var doc = Assert.Single(Prompt(prompt));
            var sibling = Path.Combine(root, "Assets", "." + Path.GetFileName(doc.Suggested) + ".unbound-save");
            File.WriteAllText(sibling, "Existing file");
            Assert.Equal(0, Gui(45, w => Confirm(w, prompt, true))[4]);
            Assert.Equal(doc.Suggested, scene.path);
            Assert.Equal("Existing file", File.ReadAllText(sibling));
        }

        [Fact]
        public void SaveAsCannotOverwriteAFileCreatedBySavingCallback()
        {
            var (scene, _) = Dirty("Marker");
            var prompt = Gui(47, w => w.Write(false));
            var doc = Assert.Single(Prompt(prompt));
            Assert.Equal(scene.handle, doc.Handle);
            var path = Path.Combine(root, doc.Suggested);
            void Claim(Scene source, string destination) => File.WriteAllText(path, "Other writer");
            EditorSceneManager.sceneSaving += Claim;
            try { Assert.Equal(1, Save($"scene:{doc.Handle}", doc.Suggested)[4]); }
            finally { EditorSceneManager.sceneSaving -= Claim; }
            Assert.Equal("Other writer", File.ReadAllText(path));
            Assert.True(scene.isDirty);
            Assert.Empty(scene.path);
        }

        [Fact]
        public void SaveAllPromptsForDistinctUntitledDestinations()
        {
            var (first, _) = Dirty("First");
            var (second, _) = Dirty("Second");
            var prompt = Gui(45);
            var docs = Prompt(prompt);
            Assert.Equal(2, docs.Length);
            Assert.NotEqual(docs[0].Suggested, docs[1].Suggested);
            Assert.Equal(0, Gui(45, w => Confirm(w, prompt, true))[4]);
            Assert.False(first.isDirty || second.isDirty);
            Assert.Contains("First", File.ReadAllText(Path.Combine(root, first.path)));
            Assert.Contains("Second", File.ReadAllText(Path.Combine(root, second.path)));
        }

        [Fact]
        public void UntitledIdentity()
        {
            var (first, _) = Dirty("FirstMarker");
            var (second, _) = Dirty("SecondMarker");
            var prompt = Save($"scene:{first.handle}", null);
            var doc = Assert.Single(Prompt(prompt));
            Assert.Equal(first.handle, doc.Handle);
            Assert.True(first.isDirty && second.isDirty);
            Assert.False(File.Exists(Path.Combine(root, doc.Suggested))); // cancel
            Assert.Equal(0, Save($"scene:{first.handle}", doc.Suggested)[4]);
            Assert.Contains("FirstMarker", File.ReadAllText(Path.Combine(root, doc.Suggested)));
            Assert.True(second.isDirty);
            var next = Assert.Single(Prompt(Save($"scene:{second.handle}", null)));
            Assert.NotEqual(doc.Suggested, next.Suggested);
            Assert.Equal(0, Save($"scene:{second.handle}", next.Suggested)[4]);
            Assert.Contains("SecondMarker", File.ReadAllText(Path.Combine(root, next.Suggested)));
        }

        [Theory]
        [InlineData(40)]
        [InlineData(41)]
        [InlineData(42)]
        public void DirtyTransition(int op)
        {
            var (first, marker) = Dirty("First");
            var (other, _) = Dirty("Other");
            void Action(BinaryWriter w)
            {
                if (op == 42) { w.Write(true); Str(w, $"scene:{first.handle}"); w.Write(true); }
                else { Str(w, op == 40 ? "EmptyScene" : "Assets/Other.unity"); Str(w, "Single"); }
            }
            if (op == 41) Assert.True(EditorSceneManager.SaveScene(other, "Assets/Other.unity"));
            var prompt = Gui(op, Action);
            Assert.Contains(Prompt(prompt), d => d.Handle == first.handle);
            if (op == 42) Assert.Single(Prompt(prompt));
            Assert.True(marker != null && first.isDirty); // cancel
            EditorSceneManager.MarkSceneDirty(first);
            Assert.Equal(2, Gui(op, w => { Action(w); Confirm(w, prompt, false); })[4]);
            Assert.True(marker != null);
            prompt = Gui(op, Action);
            var reader = SceneLoader.DocumentReader;
            try
            {
                SceneLoader.DocumentReader = path => EditStartupDomainReload.ParseYamlDocuments(File.ReadAllText(Path.Combine(root, path)));
                Assert.Equal(0, Gui(op, w => { Action(w); Confirm(w, prompt, false); })[4]);
                Assert.True(marker == null);
                if (op == 41) Assert.Equal("Other", Assert.Single(SceneManager.GetActiveScene().GetRootGameObjects()).name);
            }
            finally { SceneLoader.DocumentReader = reader; }
        }

        [Fact]
        public void AdditiveAndProgrammatic()
        {
            var (scene, marker) = Dirty("Keep");
            Assert.True(EditorSceneManager.SaveScene(scene, "Assets/Keep.unity"));
            EditorSceneManager.MarkSceneDirty(scene);
            Assert.Equal(0, Gui(40, w => { Str(w, "EmptyScene"); Str(w, "Additive"); })[4]);
            Assert.True(marker != null);
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            Assert.True(marker == null);
        }

        [Fact]
        public void SecondSaveFailure()
        {
            var (first, a) = Dirty("First");
            var (second, b) = Dirty("Second");
            void New(BinaryWriter w) { Str(w, "EmptyScene"); Str(w, "Single"); }
            var prompt = Gui(40, New);
            Assert.Equal(2, Prompt(prompt).Length);
            File.WriteAllText(Path.Combine(root, "Assets/Blocked"), "file");
            Assert.Equal(1, Gui(40, w => { New(w); Confirm(w, prompt, true, "Assets/A.unity", "Assets/Blocked/B.unity"); })[4]);
            Assert.True(a != null && b != null);
            Assert.False(first.isDirty);
            Assert.True(second.isDirty);
            Assert.Empty(second.path);
            Assert.Equal(2, Gui(40, w => { New(w); Confirm(w, prompt, false); })[4]);
            var retry = Gui(40, New);
            Assert.Equal(0, Gui(40, w => { New(w); Confirm(w, retry, true, "Assets/B.unity"); })[4]);
            Assert.True(a == null && b == null);
        }

        [Fact]
        public void StopPlayValidatesAllBackupsBeforeTeardownAndCanRetry()
        {
            Dirty("First");
            Dirty("Second");
            Session.PlayModeOptionsOverride = EnterPlayModeOptions.DisableDomainReload;
            Session.Request(true);
            Session.ApplyRequest();
            var playingRoot = GameObject.Find("First");
            Assert.NotNull(playingRoot);
            string file = Assert.Single(Directory.GetFiles(root, "scene_1.unity", SearchOption.AllDirectories));
            EditorShutdownTests.AssertPlayExitWithPendingLoad(() =>
            {
                using var locked = File.Open(file, FileMode.Open, FileAccess.ReadWrite, FileShare.None);
                Session.Request(false);
                var error = Assert.Throws<IOException>(Session.ApplyRequest);
                Assert.Contains(file, error.Message);
                Assert.True(Session.IsPlaying && playingRoot != null && File.Exists(file));
            });
            Assert.False(Session.IsPlaying || File.Exists(file));
            Assert.True(playingRoot == null);
            Assert.Equal(new[] { "First", "Second" }, SceneRegistry.Loaded.Select(s => Assert.Single(s.Roots).name));
        }

        [Fact]
        public void StopRetryAfterSecondSceneSettingsFailureDoesNotRunPlayOrQuitTwice()
        {
            Dirty("First");
            Dirty("Second");
            Session.PlayModeOptionsOverride = EnterPlayModeOptions.DisableDomainReload;
            Session.Request(true);
            Session.ApplyRequest();
            int quits = 0, settings = 0;
            void CountQuit(PlayModeStateChange state)
            {
                if (state == PlayModeStateChange.ExitingPlayMode) quits++;
            }
            void FailSecond(YDocument doc)
            {
                if (doc.ClassId == 104 && ++settings == 2) throw new IOException("Settings failed");
            }
            EditorApplication.playModeStateChanged += CountQuit;
            try
            {
                SceneSettings.Loaded += FailSecond;
                try
                {
                    Assert.Equal(1, Gui(11)[4]);
                    Assert.False(Session.IsPlaying);
                    Assert.True(Session.PlayRestorePending);
                    Assert.Empty(SceneRegistry.Loaded);
                    // Exercise the first camera initialization even when another test has read status.
                    if (Unbound.Editor.EditModeView.CameraObject != null)
                        Object.DestroyImmediate(Unbound.Editor.EditModeView.CameraObject);
                    using var status = new BinaryReader(new MemoryStream(EditorGuiNativeBridge.ReadStatusBytesForTests()));
                    status.ReadUInt32();
                    Assert.Equal("ExitingPlay", Read(status));
                    Assert.Equal(3, status.ReadByte()); // Match the suspended frame's Play and Pause bits.
                    Assert.Empty(SceneRegistry.Loaded);
                    Assert.Equal(2, Directory.GetFiles(root, "*.unity", SearchOption.AllDirectories).Length);
                    Assert.Equal(1, Gui(45)[4]);
                }
                finally { SceneSettings.Loaded -= FailSecond; }
                Assert.Equal(0, Gui(11)[4]);
                Assert.False(Session.PlayRestorePending);
                Assert.Equal(1, quits);
                Assert.Equal(new[] { "First", "Second" }, SceneRegistry.Loaded.Select(s => Assert.Single(s.Roots).name));
            }
            finally
            {
                EditorApplication.playModeStateChanged -= CountQuit;
                if (Session.PlayRestorePending || Session.IsPlaying) Gui(11);
            }
        }

        [Fact]
        public void EmptyAndUnloadedScenesRemainDistinct()
        {
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene);
            var unloaded = SceneRegistry.Create("Closed", "Assets/Closed.unity", -1);
            SceneRegistry.Loaded.Add(unloaded);
            var snapshot = Session.CaptureOpenScenesSnapshot("Safety");
            Session.RestoreOpenScenesSnapshot(snapshot, false, true);
            Assert.True(SceneRegistry.Loaded[0].IsLoaded);
            Assert.Empty(SceneRegistry.Loaded[0].Roots);
            Assert.False(SceneRegistry.Loaded[1].IsLoaded);
        }

        [Theory]
        [InlineData("missing")]
        [InlineData("locked")]
        [InlineData("corrupt")]
        public void SnapshotRetry(string fault)
        {
            var (_, first) = Dirty("First");
            var (_, second) = Dirty("Second");
            var snapshot = Session.CaptureOpenScenesSnapshot("Safety");
            string file = snapshot.Entries[1].SnapshotFile;
            var bytes = File.ReadAllBytes(file);
            if (fault == "missing") File.Delete(file);
            if (fault == "corrupt") File.WriteAllText(file, "not a scene");
            using (fault == "locked" ? File.Open(file, FileMode.Open, FileAccess.ReadWrite, FileShare.None) : null)
                Assert.ThrowsAny<IOException>(() => Session.RestoreOpenScenesSnapshot(snapshot, false, true));
            Assert.True(first != null && second != null);
            Assert.True(File.Exists(snapshot.Entries[0].SnapshotFile));
            if (fault != "missing") Assert.True(File.Exists(file));
            File.WriteAllBytes(file, bytes);
            Session.RestoreOpenScenesSnapshot(snapshot, false, true);
            Assert.False(Directory.Exists(snapshot.Directory));
            Assert.Equal(new[] { "First", "Second" }, SceneRegistry.Loaded.Select(s => Assert.Single(s.Roots).name));
            Assert.All(SceneRegistry.Loaded, s => Assert.True(s.IsLoaded && s.IsDirty));
            Assert.Equal("Second", SceneManager.GetActiveScene().GetRootGameObjects().Single().name);
        }
    }
}
