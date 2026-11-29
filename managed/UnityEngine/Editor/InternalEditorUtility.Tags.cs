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
                tags.Items.Add(YText.Scalar(SerializeTag(tag)));
                Unbound.Runtime.TagManager.SetProjectTags(new[] { tag });
            }
            file.Dirty = true;
            EditorUtility.SetDirty(file.Object);
        }

        static string SerializeTag(string tag)
        {
            const int sequenceColumn = 5;
            const int continuationIndent = 4;
            string value = YamlScalars.Text(tag, sequenceColumn, continuationIndent, true);
            if (value[0] == '"')
                value = "\"" + UnityYamlText.WrapPlain(value[1..^1], sequenceColumn + 1, continuationIndent) + "\"";
            return value;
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
