using System.IO;
using Unbound.Runtime;
using UnityEditorInternal;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class EditorAddTagTests
    {
        [Fact]
        public void UnmeasuredFamilyReportsUnsupportedAddition()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            CheckDiagnostic("New tag", "unmeasured Unity release family");
        }

        [Fact]
        public void InvalidTagStorageReportsUnsupportedInput()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            CheckDiagnostic("Nul\0Tail", "embedded NUL or invalid UTF-16 in a tag name");
            CheckDiagnostic("Invalid\uD800", "embedded NUL or invalid UTF-16 in a tag name");
        }

        [Fact]
        public void UnreadableTagManagerReportsUnsupportedAddition()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            var directory = Directory.CreateTempSubdirectory("unbound-addtag-").FullName;
            var previousProject = ProjectInfo.ProjectPath;
            ProjectInfo.ProjectPath = directory;
            SettingsAssets.Reset();
            try
            {
                var settings = Directory.CreateDirectory(Path.Combine(directory, "ProjectSettings"));
                var path = Path.Combine(settings.FullName, "TagManager.asset");
                File.WriteAllText(path, UnityYamlText.Preamble + "--- !u!78 &1\nTagManager:\n  tags: []\n");
                using var locked = File.Open(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None);
                Assert.ThrowsAny<IOException>(() => File.ReadAllText(path));
                CheckDiagnostic("New tag", "cannot read TagManager settings");
            }
            finally
            {
                ProjectInfo.ProjectPath = previousProject;
                SettingsAssets.Reset();
                Directory.Delete(directory, true);
            }
        }

        [Theory]
        [InlineData("EscapedFirst💎", "\"EscapedFirst\\U0001F48E\"")]
        [InlineData("EscapedSecond\u00a0", "\"EscapedSecond\\_\"")]
        public void SerializedEditorStringsRoundTripTheMeasuredEscapes(string text, string yaml)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Assert.Equal(yaml, YamlScalars.Text(text, 0, 0, breaks: false));
            Assert.Equal(text, YText.Scalar(yaml).Text);
        }

        [Fact]
        public void UnmeasuredEditorYamlKeepsCodeUnitEscapes()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.Equal("\"EscapedFirst\\uD83D\\uDC8E\"", YamlScalars.Text("EscapedFirst💎", 0, 0, breaks: false));
        }

        static void CheckDiagnostic(string tag, string context)
        {
            string reason = "UnityEditorInternal.InternalEditorUtility.AddTag: " + context;
            Stubs.Forget(reason);
            using var logs = new RecordedLogs();
            var tags = InternalEditorUtility.tags;

            InternalEditorUtility.AddTag(tag);

            Assert.Equal(tags, InternalEditorUtility.tags);
            Assert.Contains(logs.Logged, message => message.Contains(reason));
        }
    }
}
