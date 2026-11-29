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
    public class EditorJsonBuildHelpersTests
    {
        sealed class TestPoco
        {
            public int Number = 9;
            public string Name { get; set; } = "demo";
        }

        static int StubHits(string member) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        [Fact]
        public void JsonDeserializeAndSerializeMatchUnity6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            Assert.Null(Json.Deserialize(null));
            Assert.Throws<OverflowException>(() => Json.Deserialize(""));
            Assert.Throws<OverflowException>(() => Json.Deserialize("{"));
            Assert.Throws<OverflowException>(() => Json.Deserialize("[1"));
            Assert.Null(Json.Deserialize("   \t\r\n  "));
            Assert.Equal(true, Json.Deserialize("true"));
            Assert.Equal(false, Json.Deserialize("false"));
            Assert.Null(Json.Deserialize("null"));
            Assert.Equal(42L, Json.Deserialize("42"));
            Assert.Equal(-1234567890123L, Json.Deserialize("-1234567890123"));
            Assert.Equal(1500L, Json.Deserialize("1.5e3"));
            Assert.Equal(3.14159d, Assert.IsType<double>(Json.Deserialize("3.14159")), 5);
            Assert.Equal("hello\n\t\"\\/\b\f\u3041", Json.Deserialize("\"hello\\n\\t\\\"\\\\\\/\\b\\f\\u3041\""));

            var list = Assert.IsType<List<object>>(Json.Deserialize("[1, 2,]"));
            Assert.Equal(new object[] { 1L, 2L }, list);
            var obj = Assert.IsType<Dictionary<string, object>>(Json.Deserialize("{\"a\":1,}"));
            Assert.Equal(1L, obj["a"]);

            Assert.Equal("null", Json.Serialize(null));
            Assert.Equal("null", Json.Serialize((Action)(() => { })));
            Assert.Equal("true", Json.Serialize(true));
            Assert.Equal("\"Z\"", Json.Serialize('Z'));
            Assert.Equal("\"a\\\"b\\\\c\\bd\\fe\\nf\\rg\\th\\u3041\"", Json.Serialize("a\"b\\c\bd\fe\nf\rg\th\u3041"));
            Assert.Equal("[]", Json.Serialize(new List<object>(), true));
            Assert.Equal("{}", Json.Serialize(new Dictionary<string, object>(), true));
            Assert.Equal("{\"Number\":9,\"Name\":\"demo\"}", Json.Serialize(new TestPoco()));

            var nested = new Dictionary<string, object>
            {
                ["num"] = 10,
                ["list"] = new List<object> { true, "hi" },
            };
            Assert.Equal("{\n  \"num\": 10,\n  \"list\": [\n    true,\n    \"hi\"\n  ]\n}", Json.Serialize(nested, true));
            Assert.Equal("{\n\t\"num\": 10,\n\t\"list\": [\n\t\ttrue,\n\t\t\"hi\"\n\t]\n}", Json.Serialize(nested, true, "\t"));
        }

        [Fact]
        public void BuildTargetConverterMapsMeasuredTargetsAndThrowsForUnmapped()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            Assert.Equal(RuntimePlatform.OSXPlayer, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.StandaloneOSX));
            Assert.Equal(RuntimePlatform.WindowsPlayer, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.StandaloneWindows));
            Assert.Equal(RuntimePlatform.WindowsPlayer, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.StandaloneWindows64));
            Assert.Equal(RuntimePlatform.LinuxPlayer, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.StandaloneLinux64));
            Assert.Equal(RuntimePlatform.LinuxPlayer, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.LinuxHeadlessSimulation));
            Assert.Equal(RuntimePlatform.IPhonePlayer, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.iOS));
            Assert.Equal(RuntimePlatform.Android, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.Android));
            Assert.Equal(RuntimePlatform.WebGLPlayer, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.WebGL));
            Assert.Equal(RuntimePlatform.WSAPlayerARM, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.WSAPlayer));
            Assert.Equal(RuntimePlatform.EmbeddedLinuxArm64, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.EmbeddedLinux));
            Assert.Equal(RuntimePlatform.QNXArm64, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.QNX));
            Assert.Equal(RuntimePlatform.GameCoreXboxSeries, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.GameCoreXboxSeries));
            Assert.Equal(RuntimePlatform.PS5, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.PS5));
            Assert.Equal(RuntimePlatform.Switch2, BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.Switch2));
            Assert.Equal((RuntimePlatform)999, BuildTargetConverter.TryConvertToRuntimePlatform((BuildTarget)999));
            Assert.Throws<ArgumentException>(() => BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.NoTarget));
            Assert.Throws<ArgumentException>(() => BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.Kepler));
        }

        [Fact]
        public void PostprocessBuildPlayerBootConfigAndManifestPathWork()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var tmpProject = Path.Combine(Path.GetTempPath(), "unbound-pbp-" + System.Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tmpProject);
            var prevProject = ProjectInfo.ProjectPath;
            try
            {
                ProjectInfo.ProjectPath = tmpProject;
                PostprocessBuildPlayer.ClearProjectBootConfigEntries();
                Assert.False(PostprocessBuildPlayer.GetProjectBootConfigKeyValue("k", out var v));
                Assert.Null(v);

                PostprocessBuildPlayer.AddProjectBootConfigKey("flag");
                Assert.True(PostprocessBuildPlayer.GetProjectBootConfigKeyValue("flag", out v));
                Assert.Null(v);

                PostprocessBuildPlayer.AddProjectBootConfigKeyValue("k", "v1");
                Assert.True(PostprocessBuildPlayer.GetProjectBootConfigKeyValue("k", out v));
                Assert.Equal("v1", v);
                PostprocessBuildPlayer.AddProjectBootConfigKeyValue("k", "v2");
                Assert.True(PostprocessBuildPlayer.GetProjectBootConfigKeyValue("k", out v));
                Assert.Equal("v2", v);

                Assert.True(PostprocessBuildPlayer.RemoveProjectBootConfigKey("k"));
                Assert.False(PostprocessBuildPlayer.RemoveProjectBootConfigKey("k"));
                PostprocessBuildPlayer.ClearProjectBootConfigEntries();
                Assert.False(PostprocessBuildPlayer.GetProjectBootConfigKeyValue("flag", out _));

                Assert.Equal("", PostprocessBuildPlayer.GetStreamingAssetsBundleManifestPath());
                var sa = Path.Combine(tmpProject, "Assets", "StreamingAssets");
                Directory.CreateDirectory(sa);
                File.WriteAllText(Path.Combine(sa, "StreamingAssets.manifest"), "ManifestFileVersion: 0\n");
                Assert.Equal(Path.Combine("Assets/StreamingAssets", "StreamingAssets.manifest"),
                    PostprocessBuildPlayer.GetStreamingAssetsBundleManifestPath());
            }
            finally
            {
                PostprocessBuildPlayer.ClearProjectBootConfigEntries();
                ProjectInfo.ProjectPath = prevProject;
                try { Directory.Delete(tmpProject, true); } catch { }
            }
        }

        [Fact]
        public void EditorBuildSettingsAndEditorUtilityHelpersMatchUnity6000()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);

            // EditorBuildSettings internal helpers
            int fired = 0;
            Action onChanged = () => fired++;
            EditorBuildSettings.sceneListChanged += onChanged;
            EditorBuildSettings.Configure(Array.Empty<EditorBuildSettingsScene>(), new Dictionary<string, (string, long)>());
            try
            {
                EditorBuildSettings.SceneListChanged();
                Assert.Equal(1, fired);
                Assert.Null(EditorBuildSettings.GetActiveBuildProfileSceneList());

                var next = new[] { new EditorBuildSettingsScene { path = "Assets/Scenes/UnitDummy.unity", enabled = true } };
                EditorBuildSettings.SetEditorBuildSettingsSceneIgnoreProfile(next);
                Assert.Equal(1, fired); // IgnoreProfile does not raise sceneListChanged
                var got = EditorBuildSettings.GetEditorBuildSettingsSceneIgnoreProfile();
                Assert.Single(got);
                Assert.Equal("Assets/Scenes/UnitDummy.unity", got[0].path);
            }
            finally
            {
                EditorBuildSettings.Reset();
                EditorBuildSettings.sceneListChanged -= onChanged;
            }

            // EditorUtility paths & state
            var root = new GameObject("Root");
            var child = new GameObject("Child");
            child.transform.SetParent(root.transform, false);
            try
            {
                Assert.Equal("/Root", EditorUtility.GetTransformPath(root.transform));
                Assert.Equal("/Root/Child", EditorUtility.GetTransformPath(child.transform));
                Assert.Equal("", EditorUtility.GetHierarchyPath(null));
                Assert.Equal("/Root/Child", EditorUtility.GetHierarchyPath(child, includeScene: false));
                var expectedScenePrefix = root.scene.name == string.Empty ? "Unsaved Scene" : (root.scene.name ?? "");
                Assert.Equal(expectedScenePrefix + "/Root/Child", EditorUtility.GetHierarchyPath(child, includeScene: true));
            }
            finally
            {
                Object.DestroyImmediate(root);
            }

            Assert.True(EditorUtility.IsUnityExtensionsInitialized());
            Assert.False(EditorUtility.isInSafeMode);
            Assert.False(EditorUtility.audioProfilingEnabled);
            Assert.Equal(OperatingSystem.IsWindowsVersionAtLeast(10), EditorUtility.IsWindows10OrGreater());
            Assert.Equal("/?<>\\:*|\"", EditorUtility.GetInvalidFilenameChars());
#pragma warning disable 618
            Assert.False(EditorUtility.ExtractOggFile(null, ""));
#pragma warning restore 618

            // AudioMasterMute & onAudioMasterMuteWasUpdated
            bool savedMute = EditorUtility.audioMasterMute;
            var events = new List<bool>();
            EditorUtility.AudioMasterMuteWasUpdated handler = v => events.Add(v);
            EditorUtility.onAudioMasterMuteWasUpdated += handler;
            try
            {
                Assert.Equal(savedMute, EditorUtility.Internal_AudioMasterMute);
                EditorUtility.audioMasterMute = !savedMute;
                Assert.Equal(!savedMute, EditorUtility.Internal_AudioMasterMute);
                EditorUtility.audioMasterMute = !savedMute; // unchanged -> no second event
                EditorUtility.audioMasterMute = savedMute;
                Assert.Equal(new[] { !savedMute, savedMute }, events);
            }
            finally
            {
                EditorUtility.onAudioMasterMuteWasUpdated -= handler;
                EditorUtility.audioMasterMute = savedMute;
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsNotImplemented()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);

            int deser = StubHits("UnityEditor.Json.Deserialize");
            int ser = StubHits("UnityEditor.Json.Serialize");
            int btc = StubHits("UnityEditor.BuildTargetConverter.TryConvertToRuntimePlatform");
            int pbp = StubHits("UnityEditor.PostprocessBuildPlayer.GetStreamingAssetsBundleManifestPath");
            int ebs = StubHits("UnityEditor.EditorBuildSettings.SceneListChanged");
            int eu = StubHits("UnityEditor.EditorUtility.GetInvalidFilenameChars");
            int euMuteEvt = StubHits("UnityEditor.EditorUtility.onAudioMasterMuteWasUpdated");

            Assert.Null(Json.Deserialize("{}"));
            Assert.Equal(deser + 1, StubHits("UnityEditor.Json.Deserialize"));
            Assert.Null(Json.Serialize(1));
            Assert.Equal(ser + 1, StubHits("UnityEditor.Json.Serialize"));
            Assert.Equal(default(RuntimePlatform), BuildTargetConverter.TryConvertToRuntimePlatform(BuildTarget.Android));
            Assert.Equal(btc + 1, StubHits("UnityEditor.BuildTargetConverter.TryConvertToRuntimePlatform"));
            Assert.Null(PostprocessBuildPlayer.GetStreamingAssetsBundleManifestPath());
            Assert.Equal(pbp + 1, StubHits("UnityEditor.PostprocessBuildPlayer.GetStreamingAssetsBundleManifestPath"));
            EditorBuildSettings.SceneListChanged();
            Assert.Equal(ebs + 1, StubHits("UnityEditor.EditorBuildSettings.SceneListChanged"));
            Assert.Null(EditorUtility.GetInvalidFilenameChars());
            Assert.Equal(eu + 1, StubHits("UnityEditor.EditorUtility.GetInvalidFilenameChars"));
            EditorUtility.AudioMasterMuteWasUpdated noop = _ => { };
            EditorUtility.onAudioMasterMuteWasUpdated += noop;
            EditorUtility.onAudioMasterMuteWasUpdated -= noop;
            Assert.Equal(euMuteEvt + 1, StubHits("UnityEditor.EditorUtility.onAudioMasterMuteWasUpdated"));
        }
    }
}
