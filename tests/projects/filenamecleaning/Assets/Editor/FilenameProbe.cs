using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;

public static class FilenameProbe
{
    [Serializable]
    struct Row { public string k; public string v; }

    sealed class LogCapture : ILogHandler
    {
        public readonly List<string> Messages = new List<string>();
        public readonly List<string> Formats = new List<string>();

        public void LogFormat(LogType type, UnityEngine.Object context, string format, params object[] args)
        {
            Messages.Add(type + ":" + string.Format(CultureInfo.InvariantCulture, format, args));
            Formats.Add(Units(format) + "|" + string.Join("|", args.Select(arg => Units(arg as string))));
        }

        public void LogException(Exception exception, UnityEngine.Object context)
            => Messages.Add(exception.GetType().Name + ":" + exception.Message);
    }

    [InitializeOnLoadMethod]
    static void RecordInEngine()
    {
        if (Environment.GetEnvironmentVariable("FILENAME_CLEANING_ENGINE") == "1") Record();
    }

    public static void Record()
    {
        string output = Environment.GetEnvironmentVariable("FILENAME_CLEANING_OUT");
        if (!string.IsNullOrEmpty(output)) EditorApplication.delayCall += () => Sample(output);
    }

    static string Units(string text) => text == null ? "null" :
        string.Join(" ", text.Select(c => ((int)c).ToString("x4", CultureInfo.InvariantCulture)));

    static void Sample(string output)
    {
        var rows = new List<string>();
        void Put(string key, string value) => rows.Add(JsonUtility.ToJson(new Row { k = key, v = value }));

        var logs = new LogCapture();
        void SampleName(string key, string value, bool warn = true)
        {
            logs.Messages.Clear();
            logs.Formats.Clear();
            Put(key + ".cleaned", Units(InternalEditorUtility.RemoveInvalidCharsFromFileName(value, warn)));
            Put(key + ".logs", string.Join("|", logs.Messages.Select(Units)));
            Put(key + ".logFormats", string.Join(",", logs.Formats));
            logs.Messages.Clear();
            Put(key + ".valid", InternalEditorUtility.IsValidFileName(value).ToString());
            Put(key + ".invalidChars", Units(InternalEditorUtility.GetDisplayStringOfInvalidCharsOfFileName(value)));
            Put(key + ".queryLogs", string.Join("|", logs.Messages.Select(Units)));
        }

        var previous = Debug.unityLogger.logHandler;
        try
        {
            Debug.unityLogger.logHandler = logs;
            SampleName("null", null);
            SampleName("empty", "");
            SampleName("spaces", "\t \u00a0");
            SampleName("trim", "\tLabel X\u2003");
            SampleName("trimFormatCharacters", "\u180e\u200bName\ufeff");
            SampleName("trimUnicodeWhitespace", "\u0085Name\u202f");
            SampleName("ordinary", "Part 4.txt");
            SampleName("dot", ".");
            SampleName("trailingDot", "File.");
            SampleName("reserved", "COM1.txt");
            SampleName("separators", "../Assets\\Res:File*?.txt|<>");
            SampleName("oneRepeated", "a/b/c");
            SampleName("nulFirst", "\0a/\0b//");
            SampleName("slashFirst", "/\0a/b");
            SampleName("allInvalid", "/\0/");
            SampleName("quiet", "x/\0y", false);
            SampleName("controls", "x\u0001\u001f\u007f\u200b\ufeff\u180e\u0085y");
            SampleName("unicode", " C\u00e9\u0301\ud800/\udfff\ufffe ");
        }
        finally
        {
            Debug.unityLogger.logHandler = previous;
        }

        rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(output);
        File.WriteAllLines(Path.Combine(output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }
}
