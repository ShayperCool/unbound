using System;
using System.IO;
using System.Text.Json;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class EditorFileIconTests
    {
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void UnmeasuredReleaseReportsFileIconAsUnsupported(bool useDefault)
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            CheckDiagnostic(useDefault, "Button.cs", "unmeasured Unity release family");
        }

        [Theory]
        [InlineData(false, "Assets/A.asset")]
        [InlineData(true, "Assets/A.asset")]
        [InlineData(false, "Assets/A.mp4")]
        [InlineData(true, "Assets/A.mp4")]
        [InlineData(false, "assets/a.ASSET")]
        [InlineData(true, "Assets\\A.asset")]
        [InlineData(false, "Assets/Folder.asset")]
        [InlineData(false, "Assets//A.asset")]
        [InlineData(true, "Assets///A.mp4")]
        [InlineData(false, "Assets/\\A.mp4")]
        [InlineData(true, "Assets\\\\Folder.asset")]
        public void IndexedPathsReportUnavailableCachedIcons(bool useDefault, string path)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            using var listing = AssetDatabase.ListForTests("""
                [
                  {"guid":"10000000000000000000000000000001","path":"Assets/A.asset","kind":"asset","importer":"NativeFormatImporter","labels":[]},
                  {"guid":"10000000000000000000000000000002","path":"Assets/A.mp4","kind":"video","importer":"VideoClipImporter","labels":[]},
                  {"guid":"10000000000000000000000000000003","path":"Assets/Folder.asset","kind":"folder","importer":"DefaultImporter","labels":[]}
                ]
                """);
            CheckDiagnostic(useDefault, path, "per-asset cached icons");
        }

        [Theory]
        [InlineData("ProjectSettings/TagManager.asset", true)]
        [InlineData("projectsettings/tagmanager.asset", true)]
        [InlineData("ProjectSettings/TagManager.ASSET", true)]
        [InlineData("ProjectSettings///TagManager.asset", true)]
        [InlineData("ProjectSettings\\/TagManager.ASSET", true)]
        [InlineData("ProjectSettings/TagManager.asset//\0Tail.asset", false)]
        public void SettingsIconLookupDoesNotLoadSettingsObject(string alias, bool indexed)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            var project = Directory.CreateTempSubdirectory("unbound-file-icon-settings-");
            string previousProject = ProjectInfo.ProjectPath;
            const string path = "ProjectSettings/TagManager.asset";
            try
            {
                Directory.CreateDirectory(Path.Combine(project.FullName, "ProjectSettings"));
                File.WriteAllText(Path.Combine(project.FullName, path), """
                    %YAML 1.1
                    %TAG !u! tag:unity3d.com,2011:
                    --- !u!78 &1
                    TagManager:
                      serializedVersion: 3
                      tags: []
                    """);
                ProjectInfo.ProjectPath = project.FullName;
                SettingsAssets.Reset();
                int loaded = Resources.FindObjectsOfTypeAll<UnityEditor.TagManager>().Length;

                if (indexed) CheckDiagnostic(useDefault: false, alias, "per-asset cached icons");
                else AssertGenericAssetIcon(alias);

                Assert.Equal(loaded, Resources.FindObjectsOfTypeAll<UnityEditor.TagManager>().Length);
            }
            finally
            {
                ProjectInfo.ProjectPath = previousProject;
                SettingsAssets.Reset();
                project.Delete(recursive: true);
            }
        }

        [Theory]
        [InlineData("/Assets/A.asset")]
        [InlineData("//Assets/A.asset")]
        [InlineData("./Assets/A.asset")]
        [InlineData("Assets/./A.asset")]
        [InlineData("Assets/../Assets/A.asset")]
        public void OutOfIndexPathUsesGenericAssetIcon(string path)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            using var listing = AssetDatabase.ListForTests("""
                [{"guid":"10000000000000000000000000000001","path":"Assets/A.asset","kind":"asset","importer":"NativeFormatImporter","labels":[]}]
                """);
            AssertGenericAssetIcon(path);
        }

        [Theory]
        [InlineData("Assets/Caf\u00E9.asset", "Assets/Cafe\u0301.asset", true)]
        [InlineData("Assets/Caf\u00E9.asset", "Assets/CAFE\u0301.ASSET", false)]
        [InlineData("Assets/CrossE\u0301.asset", "Assets/Cross\u00C9.asset", true)]
        [InlineData("Assets/CrossE\u0301.asset", "Assets/Cross\u00E9.asset", false)]
        [InlineData("Assets/Model\uF900.asset", "Assets/Model\u8C48.asset", true)]
        [InlineData("Assets/\u03A3igma.asset", "Assets/\u03C3igma.asset", false)]
        [InlineData("Assets/\u03A3igma.asset", "Assets/\u03C2igma.asset", false)]
        [InlineData("Assets/KnownK.asset", "Assets/Known\u212A.asset", true)]
        [InlineData("Assets/Sign\u212A.asset", "Assets/SignK.asset", true)]
        public void UnicodeIconAliasesUseMeasuredHostRules(string indexed, string alias, bool matchesOnMac)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            using var listing = ListPath(indexed);
            CheckDiagnostic(useDefault: false, indexed, "per-asset cached icons");

            if (matchesOnMac && OperatingSystem.IsMacOS())
                CheckDiagnostic(useDefault: false, alias, "per-asset cached icons");
            else
                AssertGenericAssetIcon(alias);
        }

        [Fact]
        public void CachedIconInputsFollowThePathStringBoundary()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            using (ListPath("Assets/Probe\uFFFD.asset"))
            {
                CheckDiagnostic(useDefault: false, "Assets/Probe\uDC00.asset", "per-asset cached icons");
                AssertGenericAssetIcon("Assets/Probe\uD800.asset");
            }
            using (ListPath("Assets/ProbePlain.asset"))
            {
                const string terminated = "Assets/ProbePlain.asset\0Tail.asset";
                if (OperatingSystem.IsMacOS())
                    CheckDiagnostic(useDefault: true, terminated, "per-asset cached icons");
                else
                    AssertGenericAssetIcon(terminated);
                AssertGenericAssetIcon("Assets/Probe\0Plain.asset");
            }
        }

        [Theory]
        [InlineData("Assets/ProbePlain.asset", "Assets/ProbePlain.asset/\0Tail.asset")]
        [InlineData("Assets/ProbePlain.asset", "Assets/ProbePlain.asset//\0Tail.asset")]
        [InlineData("Assets/Caf\u00E9.asset", "Assets/Cafe\u0301.asset//\0Tail.asset")]
        public void AssetIconPrefixWithTrailingSeparatorUsesGenericIcon(string indexed, string path)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            using var listing = ListPath(indexed);

            AssertGenericAssetIcon(path);
        }

        [Fact]
        public void UnicodeIconLookupFollowsListingReplacementAndRestore()
        {
            const string path = "Assets/Caf\u00E9.asset";
            using var outer = ListPath(path);
            Assert.True(AssetDatabase.HasIndexedIconPath(path));
            using (AssetDatabase.ListForTests("[]")) Assert.False(AssetDatabase.HasIndexedIconPath(path));
            Assert.True(AssetDatabase.HasIndexedIconPath(path));
        }

        static IDisposable ListPath(string path) => AssetDatabase.ListForTests(JsonSerializer.Serialize(new[]
        {
            new { guid = "10000000000000000000000000000001", path, kind = "folder", importer = "DefaultImporter", labels = Array.Empty<string>() },
        }));

        static void AssertGenericAssetIcon(string path)
        {
            var generic = EditorGUIUtility.FindTexture("GameManager Icon");

            Assert.NotNull(generic);
            Assert.Same(generic, InternalEditorUtility.FindIconForFile(path));
            Assert.Same(generic, InternalEditorUtility.GetIconForFile(path));
        }

        static void CheckDiagnostic(bool useDefault, string path, string context)
        {
            string api = useDefault ? nameof(InternalEditorUtility.GetIconForFile) : nameof(InternalEditorUtility.FindIconForFile);
            string reason = "UnityEditorInternal.InternalEditorUtility." + api + ": " + context;
            Stubs.Forget(reason);
            using var logs = new RecordedLogs();

            var icon = useDefault ? InternalEditorUtility.GetIconForFile(path) : InternalEditorUtility.FindIconForFile(path);

            Assert.Null(icon);
            Assert.Contains(logs.Logged, message => message.Contains(reason));
        }
    }
}
