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
