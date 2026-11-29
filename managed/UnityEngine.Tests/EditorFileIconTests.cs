using System.IO;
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
        [InlineData("ProjectSettings/TagManager.asset")]
        [InlineData("projectsettings/tagmanager.asset")]
        [InlineData("ProjectSettings/TagManager.ASSET")]
        [InlineData("ProjectSettings///TagManager.asset")]
        [InlineData("ProjectSettings\\/TagManager.ASSET")]
        public void IndexedSettingsPathDoesNotLoadSettingsObject(string alias)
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

                CheckDiagnostic(useDefault: false, alias, "per-asset cached icons");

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
