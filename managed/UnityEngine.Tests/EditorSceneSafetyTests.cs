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
            using (File.Open(file, FileMode.Open, FileAccess.ReadWrite, FileShare.None))
            {
                Session.Request(false);
                var error = Assert.Throws<IOException>(Session.ApplyRequest);
                Assert.Contains(file, error.Message);
                Assert.True(Session.IsPlaying && playingRoot != null && File.Exists(file));
            }
            Session.Request(false);
            Session.ApplyRequest();
            Assert.False(Session.IsPlaying || File.Exists(file));
            Assert.True(playingRoot == null);
            Assert.Equal(new[] { "First", "Second" }, SceneRegistry.Loaded.Select(s => Assert.Single(s.Roots).name));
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
