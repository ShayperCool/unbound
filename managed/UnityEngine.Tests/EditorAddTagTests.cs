using System;
using System.IO;
using Unbound.Runtime;
using UnityEditor;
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
            Assert.Equal("A_B", YText.Scalar("\"A\\_B\"").Text);
            Assert.Equal("U0001F48E", YText.Scalar("\"\\U0001F48E\"").Text);
            Assert.Equal("abvfeNLP", YText.Scalar("\"\\a\\b\\v\\f\\e\\N\\L\\P\"").Text);
        }

        [Theory]
        [InlineData("")]
        [InlineData("  m_RenderingLayers:\n")]
        [InlineData("  m_RenderingLayers: []\n")]
        public void MissingOrEmptyRenderingLayersExposeTheDefault(string rendering)
        {
            WithTagManager("  tags: []\n" + rendering, (_, file) =>
            {
                using var settings = new SerializedObject(file.Object);
                var names = settings.FindProperty("m_RenderingLayers");
                Assert.Equal(1, names.arraySize);
                Assert.Equal("Default", names.GetArrayElementAtIndex(0).stringValue);
                Assert.Equal(rendering.Length == 0, file.Body.Get("m_RenderingLayers") == null);
            });
        }

        [Fact]
        public void SavingAnInterruptedTagManagerQuoteWritesBothRecoveredObjects()
        {
            WithTagManager("  tags:\n  - 'Lead\n---  !u!78 &2'\n  - Following\n", (path, file) =>
            {
                var priorTags = InternalEditorUtility.tags;
                try
                {
                    InternalEditorUtility.AddTag("RecoveredTag");
                    AssetDatabase.SaveAssets();
                    string saved = File.ReadAllText(path);

                    Assert.False(file.Dirty);
                    Assert.Contains("  tags:\n  - 'Lead '\n  - RecoveredTag\n  layers:\n", saved);
                    Assert.Contains("--- !u!78 &2\nTagManager:\n  serializedVersion: 3\n  tags: []\n  layers:\n", saved);
                    Assert.DoesNotContain("Following", saved);
                }
                finally { Unbound.Runtime.TagManager.SetProjectTags(priorTags, replace: true); }
            });
        }

        [Fact]
        public void AddTagCreatesTheFirstEntryWhenTheFieldWasAbsent()
        {
            WithTagManager("  serializedVersion: 3\n  m_RenderingLayers: [Default, Custom]\n", (path, file) =>
            {
                const string tag = "First measured tag";
                var priorTags = InternalEditorUtility.tags;
                string original = File.ReadAllText(path);
                using var settings = new SerializedObject(file.Object);
                Assert.Equal(0, settings.FindProperty("tags").arraySize);
                try
                {
                    InternalEditorUtility.AddTag(tag);
                    settings.Update();

                    Assert.Contains(tag, InternalEditorUtility.tags);
                    Assert.Equal(tag, settings.FindProperty("tags").GetArrayElementAtIndex(0).stringValue);
                    Assert.Equal(original, File.ReadAllText(path));

                    AssetDatabase.SaveAssets();
                    var document = Assert.Single(UnityYamlText.Parse(File.ReadAllText(path)));
                    Assert.Equal(tag, Assert.Single(document.Body.Get("tags").Items).Text);
                    Assert.Equal("Custom", document.Body.Get("m_RenderingLayers").Items[1].Text);
                }
                finally { Unbound.Runtime.TagManager.SetProjectTags(priorTags, replace: true); }
            });
        }

        [Theory]
        [InlineData("--- # trailing separator\n")]
        [InlineData("--- &2\nTagManager:\n  tags:\n  - Second\n")]
        public void SavingTagManagerOmitsTrailingUntaggedDocuments(string trailing)
        {
            const string body = "  tags:\n  - Ordinary\n";
            WithTagManager(body + trailing, (path, file) =>
            {
                file.Dirty = true;

                SettingsAssets.Save(file);

                Assert.False(file.Dirty);
                var saved = Assert.Single(UnityYamlText.Parse(File.ReadAllText(path)));
                Assert.Equal(1, saved.FileId);
                Assert.Equal("Ordinary", Assert.Single(saved.Body.Get("tags").Items).Text);
                Assert.Equal(32, saved.Body.Get("layers").Items.Count);
            });
        }

        [Fact]
        public void RemoveTagUnmeasuredInvalidAndMissingSettingsReportDiagnostics()
        {
            using (TestRelease.Pin(TestRelease.Unmeasured))
                CheckRemoveDiagnostic("SomeTag", "unmeasured Unity release family");

            using (TestRelease.Pin(TestRelease.Measured))
            using (MainThreadCheck.Engine())
            {
                CheckRemoveDiagnostic("Nul\0Tail", "embedded NUL or invalid UTF-16 in a tag name");
                CheckRemoveDiagnostic("Invalid\uD800", "embedded NUL or invalid UTF-16 in a tag name");
            }

            // Non-sequence tags field in TagManager.asset reports diagnostic instead of throwing.
            WithTagManager("  serializedVersion: 3\n  tags: not-a-list\n", (_, _) =>
            {
                CheckRemoveDiagnostic("AnyTag", "TagManager settings without a tag list");
            });

            // Unreadable TagManager.asset reports diagnostic.
            using (TestRelease.Pin(TestRelease.Measured))
            using (MainThreadCheck.Engine())
            {
                var directory = Directory.CreateTempSubdirectory("unbound-removetag-").FullName;
                var previousProject = ProjectInfo.ProjectPath;
                ProjectInfo.ProjectPath = directory;
                SettingsAssets.Reset();
                try
                {
                    var settings = Directory.CreateDirectory(Path.Combine(directory, "ProjectSettings"));
                    var path = Path.Combine(settings.FullName, "TagManager.asset");
                    File.WriteAllText(path, UnityYamlText.Preamble + "--- !u!78 &1\nTagManager:\n  tags: []\n");
                    using var locked = File.Open(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None);
                    CheckRemoveDiagnostic("AnyTag", "cannot read TagManager settings");
                }
                finally
                {
                    ProjectInfo.ProjectPath = previousProject;
                    SettingsAssets.Reset();
                    Directory.Delete(directory, true);
                }
            }
        }

        [Fact]
        public void RemoveTagEnforcesMainThreadEvenForNullAndEmpty()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var mainThread = typeof(PlayerLoopDriver).GetField("s_MainThreadId", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
            var prevMain = mainThread.GetValue(null);
            mainThread.SetValue(null, Environment.CurrentManagedThreadId);
            try
            {
                Exception exNull = null;
                Exception exValue = null;
                var worker = new System.Threading.Thread(() =>
                {
                    try { InternalEditorUtility.RemoveTag(null); } catch (Exception e) { exNull = e; }
                    try { InternalEditorUtility.RemoveTag("Alpha"); } catch (Exception e) { exValue = e; }
                });
                worker.Start();
                Assert.True(worker.Join(TimeSpan.FromSeconds(10)));
                Assert.IsType<UnityException>(exNull);
                Assert.Contains("RemoveTag can only be called from the main thread.", exNull.Message);
                Assert.IsType<UnityException>(exValue);
                Assert.Contains("RemoveTag can only be called from the main thread.", exValue.Message);
            }
            finally
            {
                mainThread.SetValue(null, prevMain);
            }
        }

        [Fact]
        public void RemoveTagUpdatesLiveAndSerializedTagsGameObjectAccessAndBuiltinRestore()
        {
            WithTagManager("  tags:\n  - Alpha\n  - Beta\n", (path, file) =>
            {
                var priorTags = InternalEditorUtility.tags;
                Unbound.Runtime.TagManager.SetProjectTags(new[] { "Alpha", "Beta" }, replace: true);
                var goA = new GameObject("A") { tag = "Alpha" };
                var goB = new GameObject("B") { tag = "Beta" };
                try
                {
                    // Null, empty, and missing tags do not dirty TagManager; missing logs.
                    using (var logs = new RecordedLogs())
                    {
                        InternalEditorUtility.RemoveTag(null);
                        InternalEditorUtility.RemoveTag("");
                        Assert.Empty(logs.Logged);
                        Assert.False(file.Dirty);

                        InternalEditorUtility.RemoveTag("Missing");
                        Assert.Contains(logs.Logged, m => m == "Log: Tag Missing not found.");
                        Assert.False(file.Dirty);
                    }

                    // Removing Beta updates live tags, SerializedObject, dirty state, and GameObject/Component views.
                    InternalEditorUtility.RemoveTag("Beta");
                    Assert.True(file.Dirty);
                    Assert.DoesNotContain("Beta", InternalEditorUtility.tags);
                    Assert.Contains("Alpha", InternalEditorUtility.tags);
                    Assert.Equal("Alpha", goA.tag);
                    Assert.Equal("Undefined", goB.tag);
                    Assert.Equal("Undefined", goB.transform.tag);

                    var engineLogs = new System.Collections.Generic.List<string>();
                    Application.LogCallback onEngineLog = (msg, _, type) => engineLogs.Add(type + ": " + msg);
                    Application.logMessageReceived += onEngineLog;
                    try
                    {
                        Assert.False(goB.CompareTag("Beta"));
                        Assert.False(goB.transform.CompareTag("Beta"));
                        Assert.Equal(2, engineLogs.Count);
                        Assert.All(engineLogs, m => Assert.Equal("Error: Tag: Beta is not defined.", m));

                        // Unmeasured family keeps the legacy unmeasured GameObject.tag / CompareTag behavior.
                        engineLogs.Clear();
                        using (TestRelease.Pin(TestRelease.Unmeasured))
                        {
                            Assert.Equal("Beta", goB.tag);
                            Assert.True(goB.CompareTag("Beta"));
                            Assert.Empty(engineLogs);
                        }
                    }
                    finally
                    {
                        Application.logMessageReceived -= onEngineLog;
                    }

                    // Removing built-in tag removes it live until SaveAssets restores canonical built-ins;
                    // removing the final custom tag serializes tags: [].
                    InternalEditorUtility.RemoveTag("Player");
                    Assert.DoesNotContain("Player", InternalEditorUtility.tags);
                    InternalEditorUtility.RemoveTag("Alpha");
                    AssetDatabase.SaveAssets();

                    Assert.False(file.Dirty);
                    Assert.Contains("Player", InternalEditorUtility.tags);
                    Assert.Equal("Untagged", InternalEditorUtility.tags[0]);
                    Assert.Contains("  tags: []\n", File.ReadAllText(path));
                }
                finally
                {
                    Object.DestroyImmediate(goA);
                    Object.DestroyImmediate(goB);
                    Unbound.Runtime.TagManager.SetProjectTags(priorTags, replace: true);
                }
            });
        }

        [Fact]
        public void RemoveTagInPlayModeRevertsOnRestoreWhileKeepingEditRemoval()
        {
            WithTagManager("  tags:\n  - Keep\n  - PlayDrop\n  - EditDrop\n", (_, file) =>
            {
                var priorTags = InternalEditorUtility.tags;
                Unbound.Runtime.TagManager.SetProjectTags(new[] { "Keep", "PlayDrop", "EditDrop" }, replace: true);
                try
                {
                    InternalEditorUtility.RemoveTag("EditDrop");
                    Assert.True(file.Dirty);
                    Assert.DoesNotContain("EditDrop", InternalEditorUtility.tags);

                    EditorSession.IsPlaying = true;
                    InternalEditorUtility.RemoveTag("PlayDrop");
                    Assert.DoesNotContain("PlayDrop", InternalEditorUtility.tags);

                    SettingsAssets.RestorePlayTagManager();
                    EditorSession.IsPlaying = false;

                    Assert.True(file.Dirty);
                    Assert.Contains("Keep", InternalEditorUtility.tags);
                    Assert.Contains("PlayDrop", InternalEditorUtility.tags);
                    Assert.DoesNotContain("EditDrop", InternalEditorUtility.tags);
                }
                finally
                {
                    EditorSession.IsPlaying = false;
                    SettingsAssets.RestorePlayTagManager();
                    Unbound.Runtime.TagManager.SetProjectTags(priorTags, replace: true);
                }
            });
        }

        static void CheckRemoveDiagnostic(string tag, string context)
        {
            string reason = "UnityEditorInternal.InternalEditorUtility.RemoveTag: " + context;
            Stubs.Forget(reason);
            using var logs = new RecordedLogs();
            var tags = InternalEditorUtility.tags;

            InternalEditorUtility.RemoveTag(tag);

            Assert.Equal(tags, InternalEditorUtility.tags);
            Assert.Contains(logs.Logged, message => message.Contains(reason));
        }

        static void WithTagManager(string body, Action<string, SettingsFile> check)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            var directory = Directory.CreateTempSubdirectory("unbound-addtag-").FullName;
            var previousProject = ProjectInfo.ProjectPath;
            bool previousPlaying = EditorSession.IsPlaying;
            bool previousReadOnly = ProjectInfo.ReadOnly;
            ProjectInfo.ProjectPath = directory;
            EditorSession.IsPlaying = false;
            ProjectInfo.ReadOnly = false;
            SettingsAssets.Reset();
            try
            {
                var settings = Directory.CreateDirectory(Path.Combine(directory, "ProjectSettings"));
                var path = Path.Combine(settings.FullName, "TagManager.asset");
                File.WriteAllText(path, UnityYamlText.Preamble + "--- !u!78 &1\nTagManager:\n" + body);
                check(path, SettingsAssets.AtPath("ProjectSettings/TagManager.asset"));
            }
            finally
            {
                ProjectInfo.ReadOnly = previousReadOnly;
                EditorSession.IsPlaying = previousPlaying;
                ProjectInfo.ProjectPath = previousProject;
                SettingsAssets.Reset();
                Directory.Delete(directory, true);
            }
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
