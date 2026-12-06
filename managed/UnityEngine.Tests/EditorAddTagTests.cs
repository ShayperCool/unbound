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

        [Fact]
        public void TagHandleAndReAddAfterRemoveTagMatchMeasured6000AndFallbackOnUnmeasured()
        {
            WithTagManager("  tags:\n  - Alpha\n  - Beta\n  - Gamma\n", (_, _) =>
            {
                var priorTags = InternalEditorUtility.tags;
                Unbound.Runtime.TagManager.SetProjectTags(new[] { "Alpha", "Beta", "Gamma" }, replace: true);
                var goU = new GameObject("TH_U");
                var goP = new GameObject("TH_P") { tag = "Player" };
                var goA = new GameObject("TH_A") { tag = "Alpha" };
                var goB = new GameObject("TH_B") { tag = "Beta" };
                var goC = new GameObject("TH_C") { tag = "Gamma" };
                var goDead = new GameObject("TH_Dead") { tag = "Alpha" };
                try
                {
                    TagHandle defH = default;
                    var hU = TagHandle.GetExistingTag("Untagged");
                    var hP = TagHandle.GetExistingTag("Player");
                    var hA = TagHandle.GetExistingTag("Alpha");
                    var hB = TagHandle.GetExistingTag("Beta");
                    var hC = TagHandle.GetExistingTag("Gamma");

                    Assert.Equal("Untagged", defH.ToString());
                    Assert.True(defH.Equals(hU));
                    Assert.True(goU.CompareTag(defH));
                    Assert.False(goA.CompareTag(defH));
                    Assert.Equal("Tag: MissingTag is not defined.", Assert.Throws<UnityException>(() => TagHandle.GetExistingTag("MissingTag")).Message);
                    Assert.Equal("Tag: tag name is null or empty.", Assert.Throws<ArgumentException>(() => TagHandle.GetExistingTag("")).Message);
                    Assert.Equal("Tag: tag name is null or empty.", Assert.Throws<ArgumentException>(() => TagHandle.GetExistingTag(null)).Message);

                    // Worker thread checks for TagHandle.GetExistingTag, ToString, and CompareTag(TagHandle).
                    var mainThread = typeof(PlayerLoopDriver).GetField("s_MainThreadId", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                    var prevMain = mainThread.GetValue(null);
                    mainThread.SetValue(null, Environment.CurrentManagedThreadId);
                    try
                    {
                        Exception exGet = null, exStr = null, exCmp = null;
                        var worker = new System.Threading.Thread(() =>
                        {
                            try { TagHandle.GetExistingTag("Alpha"); } catch (Exception e) { exGet = e; }
                            try { _ = hA.ToString(); } catch (Exception e) { exStr = e; }
                            try { _ = goA.CompareTag(hA); } catch (Exception e) { exCmp = e; }
                        });
                        worker.Start();
                        Assert.True(worker.Join(TimeSpan.FromSeconds(10)));
                        Assert.Contains("ExtractTagThrowing can only be called from the main thread.", Assert.IsType<UnityException>(exGet).Message);
                        Assert.Contains("TagToString can only be called from the main thread.", Assert.IsType<UnityException>(exStr).Message);
                        Assert.Contains("CompareTagHandle_Internal can only be called from the main thread.", Assert.IsType<UnityException>(exCmp).Message);
                    }
                    finally
                    {
                        mainThread.SetValue(null, prevMain);
                    }

                    // Destroyed GameObject throws MissingReferenceException on CompareTag(TagHandle) in measured mode.
                    Object.DestroyImmediate(goDead);
                    Assert.Throws<MissingReferenceException>(() => goDead.CompareTag(hA));

                    // Removing Beta keeps cached TagHandle index matching goB while ToString returns "" and tag returns "Undefined".
                    InternalEditorUtility.RemoveTag("Beta");
                    Assert.Equal("", hB.ToString());
                    Assert.Equal("Undefined", goB.tag);
                    Assert.True(goB.CompareTag(hB));
                    Assert.True(goB.transform.CompareTag(hB));
                    Assert.False(goB.CompareTag(hA));
                    Assert.False(goB.CompareTag(defH));
                    Assert.Throws<UnityException>(() => TagHandle.GetExistingTag("Beta"));
                    Assert.True(hC.Equals(TagHandle.GetExistingTag("Gamma")));

                    // Adding a different tag or re-adding Beta allocates a new tag index without reviving goB.
                    InternalEditorUtility.AddTag("Epsilon");
                    var hE = TagHandle.GetExistingTag("Epsilon");
                    Assert.False(hB.Equals(hE));
                    Assert.Equal("Undefined", goB.tag);
                    Assert.False(goB.CompareTag("Epsilon"));
                    Assert.False(goB.CompareTag(hE));
                    Assert.True(goB.CompareTag(hB));

                    InternalEditorUtility.AddTag("Beta");
                    var hB2 = TagHandle.GetExistingTag("Beta");
                    Assert.False(hB.Equals(hB2));
                    Assert.Equal("Undefined", goB.tag);
                    Assert.False(goB.CompareTag("Beta"));
                    Assert.False(goB.CompareTag(hB2));
                    Assert.True(goB.CompareTag(hB));
                    Assert.Null(GameObject.FindWithTag("Beta"));

                    goB.tag = "Beta";
                    Assert.Equal("Beta", goB.tag);
                    Assert.True(goB.CompareTag("Beta"));
                    Assert.False(goB.CompareTag(hB));
                    Assert.True(goB.CompareTag(hB2));
                    Assert.Same(goB, GameObject.FindWithTag("Beta"));

                    // Built-in removal restores canonical index on SaveAssets.
                    InternalEditorUtility.RemoveTag("Player");
                    Assert.Equal("Undefined", goP.tag);
                    Assert.Equal("", hP.ToString());
                    Assert.True(goP.CompareTag(hP));
                    AssetDatabase.SaveAssets();
                    Assert.Equal("Player", goP.tag);
                    Assert.Equal("Player", hP.ToString());
                    Assert.True(hP.Equals(TagHandle.GetExistingTag("Player")));
                    Assert.True(goP.CompareTag(hP));

                    // SaveAssets compacts custom tags densely from 20000; tail and full removals reuse next index.
                    foreach (var t in InternalEditorUtility.tags)
                        if (Array.IndexOf(new[] { "Untagged", "Respawn", "Finish", "EditorOnly", "MainCamera", "Player", "GameController" }, t) < 0)
                            InternalEditorUtility.RemoveTag(t);
                    AssetDatabase.SaveAssets();
                    InternalEditorUtility.AddTag("T0");
                    InternalEditorUtility.AddTag("T1");
                    InternalEditorUtility.AddTag("T2");
                    AssetDatabase.SaveAssets();
                    var g0 = new GameObject("C0") { tag = "T0" };
                    var g1 = new GameObject("C1") { tag = "T1" };
                    var g2 = new GameObject("C2") { tag = "T2" };
                    var t1H = TagHandle.GetExistingTag("T1");
                    var t2H = TagHandle.GetExistingTag("T2");
                    try
                    {
                        InternalEditorUtility.RemoveTag("T1");
                        AssetDatabase.SaveAssets();
                        Assert.Equal("T0", g0.tag);
                        Assert.Equal("T2", g1.tag);
                        Assert.Equal("Undefined", g2.tag);
                        Assert.True(t1H.Equals(TagHandle.GetExistingTag("T2")));
                        Assert.True(g2.CompareTag(t2H));

                        InternalEditorUtility.AddTag("T3");
                        var t3H = TagHandle.GetExistingTag("T3");
                        Assert.Equal("T3", g2.tag);
                        Assert.True(t2H.Equals(t3H));

                        InternalEditorUtility.RemoveTag("T3");
                        InternalEditorUtility.AddTag("T4");
                        Assert.Equal("T4", g2.tag);
                    }
                    finally
                    {
                        Object.DestroyImmediate(g0);
                        Object.DestroyImmediate(g1);
                        Object.DestroyImmediate(g2);
                    }

                    // Unmeasured release family preserves prior TagHandle exception type and CompareTag fallback.
                    using (TestRelease.Pin(TestRelease.Unmeasured))
                    {
                        Assert.Equal("Tag \"NoSuchTag\" is not defined.", Assert.Throws<ArgumentException>(() => TagHandle.GetExistingTag("NoSuchTag")).Message);
                        var uH = TagHandle.GetExistingTag("T0");
                        Assert.Equal("T0", uH.ToString());
                        Assert.False(goDead.CompareTag(uH));
                    }
                }
                finally
                {
                    Object.DestroyImmediate(goU);
                    Object.DestroyImmediate(goP);
                    Object.DestroyImmediate(goA);
                    Object.DestroyImmediate(goB);
                    Object.DestroyImmediate(goC);
                    if (goDead != null) Object.DestroyImmediate(goDead);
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
