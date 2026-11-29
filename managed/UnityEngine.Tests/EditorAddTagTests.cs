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
