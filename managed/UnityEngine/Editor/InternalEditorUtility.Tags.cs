using System;
using System.Buffers;
using System.IO;
using System.Text;
using Unbound.Runtime;
using UnityEditor;

namespace UnityEditorInternal
{
    public partial class InternalEditorUtility
    {
        [Unbound.ImplementedIn(Compat.AddTagFamily)]
        public static void AddTag(string tag)
        {
            const string api = "UnityEditorInternal.InternalEditorUtility.AddTag";
            if (!Compat.AddTagMeasured)
            {
                Stubs.NotImplemented(api + ": unmeasured Unity release family");
                return;
            }
            MainThreadCheck.Check("AddTag");
            if (!ValidTagText(tag.AsSpan()))
            {
                Stubs.NotImplemented(api + ": embedded NUL or invalid UTF-16 in a tag name");
                return;
            }
            SettingsFile file;
            try { file = SettingsAssets.AtPath("ProjectSettings/TagManager.asset"); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                Stubs.NotImplemented(api + ": cannot read TagManager settings");
                return;
            }
            var tags = file?.Body?.Get("tags");
            if (tags == null || tags.Kind != YKind.Seq)
            {
                Stubs.NotImplemented(api + ": TagManager settings without a tag list");
                return;
            }
            SettingsAssets.RecordPlayTagManagerEdit(file);
            if (!string.IsNullOrEmpty(tag) && !Unbound.Runtime.TagManager.IsDefined(tag))
            {
                tags.Flow = false;
                tags.Items.RemoveAll(item => item.Text.Length == 0);
                tags.Items.Add(YText.Scalar(SettingsAssets.SerializeTagManagerName(tag, 5, 4)));
                Unbound.Runtime.TagManager.SetProjectTags(new[] { tag });
            }
            file.Dirty = true;
            EditorUtility.SetDirty(file.Object);
        }

        static bool ValidTagText(ReadOnlySpan<char> text)
        {
            while (!text.IsEmpty)
            {
                if (Rune.DecodeFromUtf16(text, out var rune, out int consumed) != OperationStatus.Done || rune.Value == 0)
                    return false;
                text = text[consumed..];
            }
            return true;
        }
    }
}
