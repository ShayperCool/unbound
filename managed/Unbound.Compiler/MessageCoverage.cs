using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Threading.Tasks;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace Unbound.Compiler;

public sealed class UnsupportedMessage
{
    public string File { get; set; } = "";
    public int Line { get; set; }
    public string Type { get; set; } = "";
    public string Message { get; set; } = "";
}

public sealed class MessageCoverageReport
{
    public List<UnsupportedMessage> Messages { get; set; } = new();
    public List<string> FailedAssemblies { get; set; } = new();
}

public sealed partial class CompilerService
{
    /// <summary>Analyze declarations with the project's defines, references and script inheritance.
    /// Rules come from the runtime's message coverage table. No game code is loaded or executed.</summary>
    public MessageCoverageReport FindUnsupportedMessages(CompileRequest request, IEnumerable<(string Host, string Name)> rules)
    {
        lock (_lock)
        {
            var compiled = Compile(request);
            var report = new MessageCoverageReport
            {
                FailedAssemblies = compiled.Assemblies.Where(a => a.Dll == null).Select(a => a.Name).ToList(),
            };
            var byName = rules.ToLookup(r => r.Name, StringComparer.Ordinal);
            if (byName.Count == 0) return report;

            var ruleNames = new HashSet<string>(byName.Select(g => g.Key), StringComparer.Ordinal);
            var dllByName = new Dictionary<string, string>(StringComparer.Ordinal);
            foreach (var assembly in compiled.Assemblies)
                if (assembly.Dll != null) dllByName[assembly.Name] = assembly.Dll;

            // Pre-screen compiled assemblies via PE metadata in parallel: an assembly that compiled
            // without any non-static method matching a rule name cannot declare an unsupported
            // message (including source-generated and unicode-escaped declarations), so we avoid
            // rebuilding full Roslyn compilations for unaffected assemblies on warm caches.
            var specs = request.Assemblies;
            var candidates = new bool[specs.Count];
            Parallel.For(0, specs.Count, i =>
            {
                if (!dllByName.TryGetValue(specs[i].Name, out var dll)) return;
                candidates[i] = AssemblyHasCandidateMethod(dll, ruleNames);
            });

            var seen = new HashSet<(string, string, string)>();
            try
            {
                for (int i = 0; i < specs.Count; i++)
                {
                    if (!candidates[i]) continue;
                    var spec = specs[i];
                    var (compilation, _) = CurrentCompilation(spec, request);
                    if (compilation == null) continue;
                    foreach (var tree in compilation.SyntaxTrees)
                    {
                        SemanticModel? model = null;
                        foreach (var method in tree.GetRoot().DescendantNodes().OfType<MethodDeclarationSyntax>())
                        {
                            if (!byName.Contains(method.Identifier.ValueText)) continue;
                            model ??= compilation.GetSemanticModel(tree);
                            if (model.GetDeclaredSymbol(method) is not IMethodSymbol { IsStatic: false } declared) continue;
                            foreach (var rule in byName[declared.Name])
                            {
                                var owner = declared.ContainingType;
                                // Only script declarations below the engine host, matching runtime warnings.
                                var host = owner.BaseType;
                                while (host != null && host.ToDisplayString() != rule.Host) host = host.BaseType;
                                if (host == null) continue;
                                var name = owner.ToDisplayString();
                                if (!seen.Add((tree.FilePath, name, declared.Name))) continue;
                                report.Messages.Add(new UnsupportedMessage
                                {
                                    File = tree.FilePath,
                                    Line = method.GetLocation().GetLineSpan().StartLinePosition.Line + 1,
                                    Type = name,
                                    Message = declared.Name,
                                });
                            }
                        }
                    }
                    if (_states.TryGetValue(spec.Name, out var st)) st.ReleaseTransient(releaseInterface: false);
                }
            }
            finally
            {
                ReleaseTransientStateLocked();
            }
            report.Messages = report.Messages.OrderBy(m => m.File, StringComparer.Ordinal)
                .ThenBy(m => m.Type, StringComparer.Ordinal).ThenBy(m => m.Message, StringComparer.Ordinal).ToList();
            return report;
        }
    }

    static bool AssemblyHasCandidateMethod(string dllPath, HashSet<string> ruleNames)
    {
        try
        {
            using var stream = new FileStream(dllPath, FileMode.Open, FileAccess.Read, FileShare.Read);
            using var pe = new PEReader(stream);
            if (!pe.HasMetadata) return true;
            var md = pe.GetMetadataReader();
            foreach (var handle in md.MethodDefinitions)
            {
                var method = md.GetMethodDefinition(handle);
                if ((method.Attributes & MethodAttributes.Static) != 0) continue;
                if (ruleNames.Contains(md.GetString(method.Name))) return true;
            }
            return false;
        }
        catch
        {
            // Fall back conservatively to full Roslyn inspection if the PE image cannot be read.
            return true;
        }
    }
}
