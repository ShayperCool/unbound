using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using PackageInfo = UnityEditor.PackageManager.PackageInfo;
using PackageRegistrationEventArgs = UnityEditor.PackageManager.PackageRegistrationEventArgs;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Dialogs and file panels nobody can answer, as the batch-mode Unity 6000.0.71f1
    /// Editor cancels them (tests/projects/filepanels), and the package registration event data.</summary>
    public sealed class EditorFilePanelTests : IDisposable
    {
        const string Suffix = "\nThis should not be called in batch mode.";

        readonly List<string> m_Logs = new List<string>();
        readonly Application.LogCallback m_OnLog;

        public EditorFilePanelTests()
        {
            m_OnLog = (condition, _, type) => m_Logs.Add(type + ":" + condition);
            Application.logMessageReceived += m_OnLog;
        }

        public void Dispose() => Application.logMessageReceived -= m_OnLog;

        string Cancelled(Func<string> panel)
        {
            m_Logs.Clear();
            Assert.Equal("", panel());
            return Assert.Single(m_Logs);
        }

        [Fact]
        public void EveryPanelIsCancelledWithAnAssertionThatNamesIt()
        {
            Assert.Equal("Assert:Cancelling FileDialog: Save thing Where to save it" + Suffix,
                Cancelled(() => EditorUtility.SaveFilePanelInProject("Save thing", "Thing", "asset", "Where to save it")));
            Assert.Equal("Assert:Cancelling FileDialog: Save thing Where" + Suffix,
                Cancelled(() => EditorUtility.SaveFilePanelInProject("Save thing", "Thing", "asset", "Where", "/tmp")));
            Assert.Equal("Assert:Cancelling FileDialog:  Only a message" + Suffix, Cancelled(() => EditorUtility.SaveFilePanelInProject(null, "Thing", "asset", "Only a message")));
            Assert.Equal("Assert:Cancelling FileDialog:  " + Suffix, Cancelled(() => EditorUtility.SaveFilePanelInProject(null, null, null, null)));
            Assert.Equal("Assert:Cancelling FileDialog: Save file" + Suffix, Cancelled(() => EditorUtility.SaveFilePanel("Save file", "Assets", "File", "txt")));
            Assert.Equal("Assert:Cancelling FileDialog: " + Suffix, Cancelled(() => EditorUtility.SaveFilePanel(null, null, null, null)));
            Assert.Equal("Assert:Cancelling FileDialog: Open file" + Suffix, Cancelled(() => EditorUtility.OpenFilePanel("Open file", "Assets", "txt")));
            // An open panel without a title is named.
            Assert.Equal("Assert:Cancelling FileDialog: Open" + Suffix, Cancelled(() => EditorUtility.OpenFilePanel(null, null, null)));
            Assert.Equal("Assert:Cancelling FileDialog: Open folder" + Suffix, Cancelled(() => EditorUtility.OpenFolderPanel("Open folder", "Assets", "Folder")));
            Assert.Equal("Assert:Cancelling FileDialog: " + Suffix, Cancelled(() => EditorUtility.OpenFolderPanel(null, null, null)));
            Assert.Equal("Assert:Cancelling FileDialog: Save folder" + Suffix, Cancelled(() => EditorUtility.SaveFolderPanel("Save folder", "Assets", "Folder")));
            Assert.Equal("Assert:Cancelling FileDialog: Open file" + Suffix, Cancelled(() => EditorUtility.OpenFilePanelWithFilters("Open file", "Assets", new[] { "Text", "txt" })));
            Assert.Equal("Assert:Cancelling FileDialog: Open file" + Suffix, Cancelled(() => EditorUtility.OpenFilePanelWithFilters("Open file", "Assets", new string[0])));
        }

        [Fact]
        public void FiltersComeInPairs()
        {
            var odd = Assert.Throws<Exception>(() => EditorUtility.OpenFilePanelWithFilters("Open file", "Assets", new[] { "Text", "txt", "All" }));
            Assert.Equal("Filters must be declared in pairs { \"FileType\", \"FileExtension\" }; for instance { \"CSharp\", \"cs\" }. ", odd.Message);
            Assert.Throws<NullReferenceException>(() => EditorUtility.OpenFilePanelWithFilters(null, null, null));
            Assert.Empty(m_Logs);
        }

        [Fact]
        public void ADialogNeedsAButtonAndSomethingToSayAndIsThenCancelled()
        {
            Assert.Equal("Both 'ok' and 'cancel' strings are null or empty", Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialog(null, null, null, null)).Message);
            Assert.Equal("Both 'ok' and 'cancel' strings are null or empty", Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialog("Title", "Message", "", null)).Message);
            Assert.Equal("Both 'title' and 'message' strings are null or empty", Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialog("", null, "OK", "Cancel")).Message);
            Assert.Empty(m_Logs);
            Assert.False(EditorUtility.DisplayDialog("Title", "Message", "OK"));
            Assert.False(EditorUtility.DisplayDialog("Title", null, null, "Cancel"));
            Assert.False(EditorUtility.DisplayDialog(null, "Message", "OK"));
            Assert.Equal(new[]
            {
                "Assert:Cancelling DisplayDialog: Title Message" + Suffix,
                "Assert:Cancelling DisplayDialog: Title " + Suffix,
                "Assert:Cancelling DisplayDialog:  Message" + Suffix,
            }, m_Logs);
        }

        [Fact]
        public void PackageRegistrationDataIsFourReadOnlyLists()
        {
            var one = new PackageInfo[1];
            var args = new PackageRegistrationEventArgs(one, null, null, new PackageInfo[2]);
            Assert.Single(args.added);
            Assert.Empty(args.removed);
            Assert.Empty(args.changedFrom);
            Assert.Equal(2, args.changedTo.Count);
            Assert.Throws<NotSupportedException>(() => ((IList<PackageInfo>)args.removed).Add(null));
        }
    }

    [Collection("Serial")]
    public sealed class EditorDialogsAndMobileTests
    {
        static int StubHits(string member) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        sealed class IsolatedEditorPrefs : IDisposable
        {
            const BindingFlags k_Static = BindingFlags.NonPublic | BindingFlags.Static;
            static readonly FieldInfo s_ValuesField = typeof(EditorPrefs).GetField("s_Values", k_Static);
            static readonly FieldInfo s_DeletedField = typeof(EditorPrefs).GetField("s_Deleted", k_Static);

            readonly object m_OldValues;
            readonly object m_OldDeleted;
            readonly string m_PrevPrefsDir;
            readonly string m_Dir;

            public IsolatedEditorPrefs(string prefix)
            {
                m_OldValues = s_ValuesField.GetValue(null);
                m_OldDeleted = s_DeletedField.GetValue(null);
                m_PrevPrefsDir = Environment.GetEnvironmentVariable("UNBOUND_EDITOR_PREFS");
                m_Dir = Path.Combine(Path.GetTempPath(), prefix + System.Guid.NewGuid().ToString("N"));
                Directory.CreateDirectory(m_Dir);
                Environment.SetEnvironmentVariable("UNBOUND_EDITOR_PREFS", m_Dir);
                s_ValuesField.SetValue(null, null);
                s_DeletedField.SetValue(null, null);
            }

            public void Dispose()
            {
                Environment.SetEnvironmentVariable("UNBOUND_EDITOR_PREFS", m_PrevPrefsDir);
                s_ValuesField.SetValue(null, m_OldValues);
                s_DeletedField.SetValue(null, m_OldDeleted);
                try { Directory.Delete(m_Dir, true); } catch { }
            }
        }

        [Fact]
        public void DisplayDialogComplexValidatesOnMeasuredFamilyAndSkipsOnUnmeasured()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            using (var logs = new RecordedLogs())
            {
                Assert.Equal(1, EditorUtility.DisplayDialogComplex("Title", "Message", "OK", "Cancel", "Alt"));
                Assert.Equal(1, EditorUtility.DisplayDialogComplex("Title", "", "", "Cancel", ""));
                Assert.Equal(1, EditorUtility.DisplayDialogComplex("", "Message", "", "", "Alt"));
                Assert.Equal(
                    "All three 'ok', 'cancel' and 'alt' strings are null or empty",
                    Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialogComplex("Title", "Message", "", null, "")).Message);
                Assert.Equal(
                    "Both 'title' and 'message' strings are null or empty",
                    Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialogComplex("", null, "OK", "", "")).Message);
                Assert.Empty(logs.Logged);
            }

            using (TestRelease.Pin(TestRelease.Unmeasured))
            using (var logs = new RecordedLogs())
            {
                Assert.Equal(1, EditorUtility.DisplayDialogComplex("", "", "", "", ""));
                Assert.Empty(logs.Logged);
            }
        }

        [Fact]
        public void DialogOptOutDecisionAndDisplayDialogMatchMeasured6000()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var prefs = new IsolatedEditorPrefs("unbound-dialog-optout-");
            const string kMachine = "unbound.test.optout.machine";
            const string kSession = "unbound.test.optout.session";
            SessionState.EraseBool(kMachine);
            SessionState.EraseBool(kSession);
            SessionState.EraseBool("");
            try
            {
                using var logs = new RecordedLogs();

                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, kMachine));
                Assert.False(EditorPrefs.HasKey(kMachine));
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, kMachine, true);
                Assert.True(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, kMachine));
                Assert.True(EditorPrefs.GetBool(kMachine, false));
                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kMachine));

                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession, true);
                Assert.True(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.True(SessionState.GetBool(kSession, false));
                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, kSession));

                // Null keys map to the empty-string key in both stores.
                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, null));
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, null, true);
                Assert.True(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, null));
                Assert.True(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, ""));

                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, null));
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, null, true);
                Assert.True(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, null));
                Assert.True(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, ""));

                // Invalid enum values throw NotImplementedException with the exact message.
                Assert.Equal(
                    "The DialogOptOut type named 99 has not been implemented.",
                    Assert.Throws<NotImplementedException>(() => EditorUtility.GetDialogOptOutDecision((DialogOptOutDecisionType)99, kMachine)).Message);
                Assert.Equal(
                    "The DialogOptOut type named -1 has not been implemented.",
                    Assert.Throws<NotImplementedException>(() => EditorUtility.SetDialogOptOutDecision((DialogOptOutDecisionType)(-1), kMachine, true)).Message);
                Assert.Equal(
                    "The DialogOptOut type named 7 has not been implemented.",
                    Assert.Throws<NotImplementedException>(() => EditorUtility.DisplayDialog("T", "M", "OK", (DialogOptOutDecisionType)7, kMachine)).Message);

                // Opted-in dialogs cancel without logging; empty buttons are filled by the cancel/opt-out strings,
                // while empty title+message still throws ArgumentException.
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession, false);
                Assert.False(EditorUtility.DisplayDialog("T", "M", "OK", DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.False(EditorUtility.DisplayDialog("T", "M", "OK", "Cancel", DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.False(EditorUtility.DisplayDialog("T", "M", "", "", DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.Equal(
                    "Both 'title' and 'message' strings are null or empty",
                    Assert.Throws<ArgumentException>(() => EditorUtility.DisplayDialog("", "", "OK", DialogOptOutDecisionType.ForThisSession, kSession)).Message);
                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession));

                // Opted-out dialogs immediately return true without validating arguments.
                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisSession, kSession, true);
                Assert.True(EditorUtility.DisplayDialog("T", "M", "OK", DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.True(EditorUtility.DisplayDialog("", "", "", "", DialogOptOutDecisionType.ForThisSession, kSession));
                Assert.True(EditorUtility.DisplayDialog("T", "M", "OK", "Cancel", DialogOptOutDecisionType.ForThisMachine, kMachine));
                Assert.Empty(logs.Logged);
            }
            finally
            {
                SessionState.EraseBool(kMachine);
                SessionState.EraseBool(kSession);
                SessionState.EraseBool("");
            }
        }

        [Fact]
        public void DialogOptOutStubsOnUnmeasuredFamily()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            using var prefs = new IsolatedEditorPrefs("unbound-dialog-unm-");
            const string key = "unbound.test.optout.unmeasured";
            SessionState.EraseBool(key);
            try
            {
                int getBefore = StubHits("UnityEditor.EditorUtility.GetDialogOptOutDecision");
                int setBefore = StubHits("UnityEditor.EditorUtility.SetDialogOptOutDecision");
                int dlgBefore = StubHits("UnityEditor.EditorUtility.DisplayDialog");

                EditorUtility.SetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, key, true);
                Assert.False(EditorPrefs.HasKey(key));
                Assert.False(EditorUtility.GetDialogOptOutDecision(DialogOptOutDecisionType.ForThisMachine, key));
                Assert.False(EditorUtility.DisplayDialog("T", "M", "OK", DialogOptOutDecisionType.ForThisSession, key));
                Assert.False(EditorUtility.DisplayDialog("T", "M", "OK", "Cancel", DialogOptOutDecisionType.ForThisSession, key));

                Assert.Equal(setBefore + 1, StubHits("UnityEditor.EditorUtility.SetDialogOptOutDecision"));
                Assert.Equal(getBefore + 1, StubHits("UnityEditor.EditorUtility.GetDialogOptOutDecision"));
                Assert.Equal(dlgBefore + 2, StubHits("UnityEditor.EditorUtility.DisplayDialog"));
            }
            finally
            {
                SessionState.EraseBool(key);
            }
        }

        [Fact]
        public void IsMobilePlatformMatchesMeasured6000AndStubsOnUnmeasured()
        {
            var expectedMobile = new HashSet<BuildTarget>
            {
                BuildTarget.iOS,
                BuildTarget.Android,
                BuildTarget.tvOS,
                BuildTarget.EmbeddedLinux,
                BuildTarget.QNX,
                BuildTarget.VisionOS,
                BuildTarget.Kepler,
            };

            using (TestRelease.Pin(TestRelease.Measured))
            {
                foreach (BuildTarget target in Enum.GetValues(typeof(BuildTarget)))
                    Assert.Equal(expectedMobile.Contains(target), InternalEditorUtility.IsMobilePlatform(target));
                foreach (int extra in new[] { -99, -2, -1, 0, 1, 50, 9999 })
                    Assert.False(InternalEditorUtility.IsMobilePlatform((BuildTarget)extra));
            }

            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                int before = StubHits("UnityEditorInternal.InternalEditorUtility.IsMobilePlatform");
                Assert.False(InternalEditorUtility.IsMobilePlatform(BuildTarget.Android));
                Assert.Equal(before + 1, StubHits("UnityEditorInternal.InternalEditorUtility.IsMobilePlatform"));
            }
        }
    }
}
