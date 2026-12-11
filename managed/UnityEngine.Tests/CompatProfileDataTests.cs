using System;
using System.IO;
using System.Linq;
using System.Runtime.CompilerServices;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngine.Tests;
using Xunit;

namespace Unbound.Tests
{
    /// <summary>Verifies that the canonical profile tables embedded by <c>UnityEngine.csproj</c>
    /// from <c>data/profiles/</c> stay byte-for-byte in sync with the Unity Editor references under
    /// <c>tests/projects/*/Reference/</c>.</summary>
    [Collection("Project release")]
    public class CompatProfileDataTests
    {
        static string RepoRoot([CallerFilePath] string sourceFile = "")
        {
            // managed/UnityEngine.Tests/CompatProfileDataTests.cs -> repo root (3 levels up)
            var dir = Path.GetDirectoryName(sourceFile);
            return Path.GetFullPath(Path.Combine(dir, "..", ".."));
        }

        [Fact]
        public void ClassIdTablesInDataProfilesMatchReference()
        {
            var root = RepoRoot();
            var refDir = Path.Combine(root, "tests", "projects", "classids", "Reference");
            var profileDir = Path.Combine(root, "data", "profiles");

            var refFiles = Directory.GetFiles(refDir, "unity-*.jsonl")
                .Select(Path.GetFileName)
                .OrderBy(n => n, StringComparer.Ordinal)
                .ToArray();
            var profileFiles = Directory.GetFiles(profileDir, "class-ids-unity-*.jsonl")
                .Select(f => Path.GetFileName(f).Substring("class-ids-".Length))
                .OrderBy(n => n, StringComparer.Ordinal)
                .ToArray();

            Assert.NotEmpty(refFiles);
            Assert.Equal(refFiles, profileFiles);

            foreach (var name in refFiles)
            {
                var expected = File.ReadAllBytes(Path.Combine(refDir, name));
                var actual = File.ReadAllBytes(Path.Combine(profileDir, "class-ids-" + name));
                Assert.Equal(expected, actual);
            }

            // Embedded resource still resolves and parses cleanly.
            var table = ClassCoverage.UnityTable("6000.0.71f1", exact: true);
            Assert.NotNull(table);
            Assert.True(table.Count > 100);
        }

        [Fact]
        public void PropertyIdsInDataProfilesMatchReferenceAndCompatLoad()
        {
            var root = RepoRoot();
            var refPath = Path.Combine(root, "tests", "projects", "propertyids", "Reference", "unity-6000.0.71f1", "values.jsonl");
            var profilePath = Path.Combine(root, "data", "profiles", "property-ids-6000.0.txt");

            string[] expected = null;
            foreach (var line in File.ReadLines(refPath))
            {
                if (line.Length == 0) continue;
                using var doc = JsonDocument.Parse(line);
                if (doc.RootElement.GetProperty("k").GetString() == "builtin/before_project")
                {
                    expected = doc.RootElement.GetProperty("v").GetString().Split('\n');
                    break;
                }
            }
            Assert.NotNull(expected);
            Assert.NotEmpty(expected);

            var actual = File.ReadAllLines(profilePath).Where(l => l.Length > 0).ToArray();
            Assert.Equal(expected, actual);

            using (TestRelease.Pin("6000.0.71f1"))
            {
                Assert.Equal(expected, Compat.EnginePropertyNames);
            }
        }

        [Fact]
        public void DefaultDocumentsInDataProfilesMatchReference()
        {
            var root = RepoRoot();
            var refPath = Path.Combine(root, "tests", "projects", "scenesave", "Reference", "unity-6000.0.71f1", "defaults.unity");
            var profilePath = Path.Combine(root, "data", "profiles", "default-documents-6000.0.unity");

            Assert.Equal(File.ReadAllBytes(refPath), File.ReadAllBytes(profilePath));

            using (TestRelease.Pin("6000.0.71f1"))
            {
                Assert.NotNull(SceneFiles.Defaults.Body("GameObject"));
            }
        }
    }
}
