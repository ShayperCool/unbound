using System;
using Unbound.Runtime;
using UnityEngine;

namespace UnityEditor
{
    public enum DialogOptOutDecisionType
    {
        ForThisMachine = 0,
        ForThisSession = 1,
    }

    /// <summary>
    /// Dialogs and file panels where nobody can answer them: Unbound shows no editor windows, so
    /// each is cancelled as the batch-mode Unity 6000.0.71f1 Editor cancels it, with an assertion
    /// that names it and an answer of "no" or no path (tests/projects/filepanels; the first line
    /// of the dialog's also in tests/projects/editorui; dialog opt-out and DisplayDialogComplex
    /// validation in tests/projects/editordialogstags).
    /// </summary>
    public partial class EditorUtility
    {
        /// <summary>The assertion of a cancelled dialog or panel.</summary>
        internal static void Cancelled(string kind, string text) =>
            Debug.LogAssertion($"Cancelling {kind}: {text}\nThis should not be called in batch mode.");

        static string CancelledPanel(string text)
        {
            Cancelled("FileDialog", text);
            return "";
        }

        public static bool DisplayDialog(string title, string message, string ok, [UnityEngine.Internal.DefaultValue("\"\"")] string cancel)
        {
            if (string.IsNullOrEmpty(ok) && string.IsNullOrEmpty(cancel)) throw new ArgumentException("Both 'ok' and 'cancel' strings are null or empty");
            if (string.IsNullOrEmpty(title) && string.IsNullOrEmpty(message)) throw new ArgumentException("Both 'title' and 'message' strings are null or empty");
            Cancelled("DisplayDialog", title + " " + message);
            return false;
        }

        public static bool DisplayDialog(string title, string message, string ok) => DisplayDialog(title, message, ok, "");

        /// <summary>A complex dialog nobody can answer: validates arguments as Unity 6000.0 does
        /// and answers its cancel button (2 when <paramref name="alt"/> is "Cancel" ignoring ASCII
        /// case, else 1) with no log (measured: tests/projects/editorui,
        /// tests/projects/editordialogstags, tests/projects/editorutilsprogram).</summary>
        [Unbound.EditorFaithful("measured: tests/projects/editorui, tests/projects/editordialogstags, tests/projects/editorutilsprogram EditorUtility.DisplayDialogComplex")]
        public static int DisplayDialogComplex(string title, string message, string ok, string cancel, string alt)
        {
            if (Compat.EditorDialogsTagsMeasured)
            {
                if (string.IsNullOrEmpty(ok) && string.IsNullOrEmpty(cancel) && string.IsNullOrEmpty(alt))
                    throw new ArgumentException("All three 'ok', 'cancel' and 'alt' strings are null or empty");
                if (string.IsNullOrEmpty(title) && string.IsNullOrEmpty(message))
                    throw new ArgumentException("Both 'title' and 'message' strings are null or empty");
            }
            return Compat.EditorUtilsProgramMeasured && string.Equals(alt, "Cancel", StringComparison.OrdinalIgnoreCase) ? 2 : 1;
        }

        /// <summary>Reads a persisted dialog opt-out decision from <see cref="EditorPrefs"/>
        /// (<see cref="DialogOptOutDecisionType.ForThisMachine"/>) or <see cref="SessionState"/>
        /// (<see cref="DialogOptOutDecisionType.ForThisSession"/>) as in Unity 6000.0.71f1
        /// (tests/projects/editordialogstags).</summary>
        [Unbound.ImplementedIn(Compat.EditorDialogsTagsFamily)]
        public static bool GetDialogOptOutDecision(DialogOptOutDecisionType dialogOptOutDecisionType, string dialogOptOutDecisionStorageKey)
        {
            if (!Compat.EditorDialogsTagsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.GetDialogOptOutDecision");
                return false;
            }
            string key = dialogOptOutDecisionStorageKey ?? "";
            return dialogOptOutDecisionType switch
            {
                DialogOptOutDecisionType.ForThisMachine => EditorPrefs.GetBool(key, false),
                DialogOptOutDecisionType.ForThisSession => SessionState.GetBool(key, false),
                _ => throw new NotImplementedException($"The DialogOptOut type named {dialogOptOutDecisionType} has not been implemented."),
            };
        }

        /// <summary>Stores a dialog opt-out decision in <see cref="EditorPrefs"/> or
        /// <see cref="SessionState"/> as in Unity 6000.0.71f1 (tests/projects/editordialogstags).</summary>
        [Unbound.ImplementedIn(Compat.EditorDialogsTagsFamily)]
        public static void SetDialogOptOutDecision(DialogOptOutDecisionType dialogOptOutDecisionType, string dialogOptOutDecisionStorageKey, bool optOutDecision)
        {
            if (!Compat.EditorDialogsTagsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.SetDialogOptOutDecision");
                return;
            }
            string key = dialogOptOutDecisionStorageKey ?? "";
            switch (dialogOptOutDecisionType)
            {
                case DialogOptOutDecisionType.ForThisMachine:
                    EditorPrefs.SetBool(key, optOutDecision);
                    break;
                case DialogOptOutDecisionType.ForThisSession:
                    SessionState.SetBool(key, optOutDecision);
                    break;
                default:
                    throw new NotImplementedException($"The DialogOptOut type named {dialogOptOutDecisionType} has not been implemented.");
            }
        }

        [Unbound.ImplementedIn(Compat.EditorDialogsTagsFamily)]
        public static bool DisplayDialog(string title, string message, string ok, DialogOptOutDecisionType dialogOptOutDecisionType, string dialogOptOutDecisionStorageKey)
        {
            if (!Compat.EditorDialogsTagsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.DisplayDialog");
                return false;
            }
            return DisplayDialog(title, message, ok, string.Empty, dialogOptOutDecisionType, dialogOptOutDecisionStorageKey);
        }

        [Unbound.ImplementedIn(Compat.EditorDialogsTagsFamily)]
        public static bool DisplayDialog(string title, string message, string ok, string cancel, DialogOptOutDecisionType dialogOptOutDecisionType, string dialogOptOutDecisionStorageKey)
        {
            if (!Compat.EditorDialogsTagsMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorUtility.DisplayDialog");
                return false;
            }
            if (GetDialogOptOutDecision(dialogOptOutDecisionType, dialogOptOutDecisionStorageKey))
                return true;

            if (string.IsNullOrEmpty(cancel))
                cancel = "Cancel";
            string optOutText = dialogOptOutDecisionType == DialogOptOutDecisionType.ForThisSession
                ? "Do not show this message again for this session."
                : "Do not show this message again.";
            int result = DisplayDialogComplex(title, message, ok, cancel, string.Format("{0} - {1}", ok, optOutText));
            bool optOutDecision = result == 2;
            bool dialogDecision = result != 1;
            if (dialogDecision && optOutDecision)
                SetDialogOptOutDecision(dialogOptOutDecisionType, dialogOptOutDecisionStorageKey, optOutDecision);
            return dialogDecision;
        }

        /// <summary>A panel without a title is named "Open".</summary>
        public static string OpenFilePanel(string title, string directory, string extension) => CancelledPanel(title ?? "Open");

        public static string OpenFilePanelWithFilters(string title, string directory, string[] filters)
        {
            if (filters == null) throw Unbound.Runtime.MonoExceptions.NullReference();
            if (filters.Length % 2 != 0)
                throw new Exception("Filters must be declared in pairs { \"FileType\", \"FileExtension\" }; for instance { \"CSharp\", \"cs\" }. ");
            return CancelledPanel(title ?? "Open");
        }

        public static string OpenFolderPanel(string title, string folder, string defaultName) => CancelledPanel(title);

        public static string SaveFolderPanel(string title, string folder, string defaultName) => CancelledPanel(title);

        public static string SaveFilePanel(string title, string directory, string defaultName, string extension) => CancelledPanel(title);

        public static string SaveFilePanelInProject(string title, string defaultName, string extension, string message) =>
            SaveFilePanelInProject(title, defaultName, extension, message, "Assets");

        /// <summary>The panel that asks where in the project to save: its assertion has the
        /// message after the title.</summary>
        public static string SaveFilePanelInProject(string title, string defaultName, string extension, string message, string path) =>
            CancelledPanel(title + " " + message);
    }
}
