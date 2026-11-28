using Unbound.Runtime;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class TextureImporterCompatibilityTests
    {
        [Fact]
        public void DefaultPlatformNameKeepsDiagnosticOnUnmeasuredFamilies()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            const string member = "UnityEditor.TextureImporter.defaultPlatformName";
            Stubs.Forget(member);
            using var logs = new RecordedLogs();

            Assert.Null(TextureImporter.defaultPlatformName);
            Assert.Contains(logs.Logged, message => message.Contains(member + " is not implemented yet"));
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void GrayscaleAliasKeepsDiagnosticOnUnmeasuredFamilies(bool assign)
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            const string member = "UnityEditor.TextureImporter.grayscaleToAlpha";
            Stubs.Forget(member);
            using var logs = new RecordedLogs();
            var importer = new TextureImporter();

            if (assign) importer.grayscaleToAlpha = true;
            else Assert.False(importer.grayscaleToAlpha);

            Assert.Contains(logs.Logged, message => message.Contains(member + " is not implemented yet"));
        }
    }
}
