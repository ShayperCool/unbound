using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;

namespace Unbound.Compiler;

public sealed partial class CompilerService
{
    /// <summary>Capture file inputs while parsing a shared command line. Both the full key and
    /// the target-switch key must distinguish edits even when the option text is unchanged.</summary>
    sealed class CommandLineInputs(string baseDirectory)
    {
        readonly StringBuilder _files = new();
        readonly HashSet<string> _active = new(OperatingSystem.IsWindows() ? StringComparer.OrdinalIgnoreCase : StringComparer.Ordinal);
        public readonly List<string> Arguments = new();
        public readonly List<Diagnostic> Errors = new();

        void Record(string kind, string path, byte[]? bytes) =>
            _files.Append(kind).Append(' ').Append(path.Length).Append(':').Append(path).Append('=')
                .Append(bytes == null ? "missing" : Hash(bytes)).Append('\n');

        public void Add(string argument)
        {
            if (!argument.StartsWith('@'))
            {
                Arguments.Add(argument);
                return;
            }

            // Roslyn resolves every @ path against the invocation directory, even in a nested
            // file. Before a quote, pairs of backslashes escape each other and an odd one
            // escapes the quote. Other backslashes are literal.
            var name = Regex.Replace(argument[1..], @"(\\*)""", m =>
                new string('\\', m.Groups[1].Length / 2) + (m.Groups[1].Length % 2 == 1 ? "\"" : ""),
                RegexOptions.NonBacktracking);
            var path = name.TrimEnd();
            // Path.GetFullPath would resolve an empty or drive-relative name against a
            // directory. Leave these invalid arguments to Roslyn for its CS2021 diagnostic.
            if (path.Length == 0 || (OperatingSystem.IsWindows() && path.Length >= 2
                && path[1] == ':' && !Path.IsPathFullyQualified(path)))
            {
                Arguments.Add(argument);
                return;
            }
            try { path = Path.GetFullPath(path, baseDirectory); }
            catch (ArgumentException)
            {
                CannotOpen(path);
                return;
            }
            if (!_active.Add(path))
            {
                Errors.Add(Diagnostic.Create(new DiagnosticDescriptor("UNBOUND0004", "Response file cycle",
                    "Response file cycle at '{0}'", "Compiler", DiagnosticSeverity.Error, true), Location.None, path));
                return;
            }
            try
            {
                // Feed the parser exactly the bytes that went into the key. Roslyn's own
                // recursive expansion does not expose the inputs or guard against cycles.
                var bytes = File.ReadAllBytes(path);
                Record("response", path, bytes);
                using var reader = new StreamReader(new MemoryStream(bytes));
                while (reader.ReadLine() is { } line)
                    foreach (var item in CommandLineParser.SplitCommandLineIntoArguments(line, removeHashComments: true))
                        if (!item.Equals("/noconfig", StringComparison.OrdinalIgnoreCase)
                            && !item.Equals("-noconfig", StringComparison.OrdinalIgnoreCase))
                            Add(item);
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException)
            {
                CannotOpen(path);
            }
            finally { _active.Remove(path); }
        }

        void CannotOpen(string path) =>
            Errors.Add(Diagnostic.Create(new DiagnosticDescriptor("CS2011", "Invalid response file",
                "Error opening response file '{0}'", "Compiler", DiagnosticSeverity.Error, true), Location.None, path));

        public string KeyBlock(CSharpCommandLineArguments parsed)
        {
            if (Errors.Count != 0) return "";
            if (parsed.RuleSetPath is { } root)
            {
                // Let Roslyn resolve includes relative to their parents, including environment
                // variables and legacy directory separators. A missing include is optional.
                var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                void Visit(RuleSetInclude include, RuleSet? parent)
                {
                    if (include.Action == ReportDiagnostic.Suppress) return;
                    var ruleSet = include.LoadRuleSet(parent!);
                    if (ruleSet == null)
                    {
                        Record("ruleset", include.IncludePath, null);
                        return;
                    }
                    if (!seen.Add(ruleSet.FilePath)) return;
                    Record("ruleset", ruleSet.FilePath, File.ReadAllBytes(ruleSet.FilePath));
                    foreach (var child in ruleSet.Includes) Visit(child, ruleSet);
                }
                Visit(new RuleSetInclude(root, ReportDiagnostic.Default), null);
                // A ruleset can change between Roslyn's parse and the dependency walk. Bind the
                // key to the actual diagnostic policy used for this compilation as well.
                var options = parsed.CompilationOptions;
                _files.Append("general ").Append(options.GeneralDiagnosticOption).Append('\n');
                foreach (var pair in options.SpecificDiagnosticOptions.OrderBy(p => p.Key, StringComparer.Ordinal))
                    _files.Append("rule ").Append(pair.Key).Append('=').Append(pair.Value).Append('\n');
            }
            foreach (var path in parsed.AnalyzerConfigPaths)
                Record("analyzerconfig", path, File.Exists(path) ? File.ReadAllBytes(path) : null);
            return _files.ToString();
        }
    }
}
