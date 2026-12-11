using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using System.Xml.Linq;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace Unbound.ApiTools;

/// <summary>
/// Computes a deterministic SHA-256 fingerprint of the declaration surface of a C# source file
/// that can affect compatibility stub generation, stripping method/accessor/constructor/operator
/// bodies, non-const initializers, comments, and whitespace.
/// </summary>
internal static class ApiSurfaceHasher
{
    static readonly string[] DefaultPreprocessorDefines =
    {
        "DEBUG",
        "TRACE",
        "NET",
        "NET10_0",
        "NETCOREAPP",
        "NET5_0_OR_GREATER",
        "NET6_0_OR_GREATER",
        "NET7_0_OR_GREATER",
        "NET8_0_OR_GREATER",
        "NET9_0_OR_GREATER",
        "NET10_0_OR_GREATER",
    };

    /// <summary>Builds <see cref="CSharpParseOptions"/> matching the no-stubs compilation's
    /// preprocessor defines (standard .NET 10 Debug defines plus any <c>&lt;DefineConstants&gt;</c>
    /// declared in <paramref name="projectFiles"/>).</summary>
    public static CSharpParseOptions CreateParseOptions(IEnumerable<string> projectFiles)
    {
        var defines = new HashSet<string>(DefaultPreprocessorDefines, StringComparer.Ordinal);
        foreach (var path in projectFiles)
        {
            if (string.IsNullOrEmpty(path) || !File.Exists(path))
                continue;
            try
            {
                var doc = XDocument.Load(path);
                foreach (var elem in doc.Descendants().Where(e => e.Name.LocalName == "DefineConstants"))
                {
                    // No-stubs builds run with `-c Debug`; skip Release-only conditional defines.
                    var condition = (string?)elem.Attribute("Condition")
                        ?? (string?)elem.Parent?.Attribute("Condition");
                    if (!string.IsNullOrEmpty(condition)
                        && condition.Contains("Release", StringComparison.OrdinalIgnoreCase))
                    {
                        continue;
                    }
                    foreach (var raw in elem.Value.Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
                    {
                        if (raw.Length == 0 || raw.StartsWith("$(", StringComparison.Ordinal))
                            continue;
                        defines.Add(raw);
                    }
                }
            }
            catch (Exception)
            {
                // Malformed project/props files are still hashed raw by StubGenerationCache and
                // will fail the real MSBuild invocation.
            }
        }
        return CSharpParseOptions.Default
            .WithLanguageVersion(LanguageVersion.Preview)
            .WithPreprocessorSymbols(defines);
    }

    /// <summary>Hashes the stub-relevant API surface of <paramref name="filePath"/>.</summary>
    public static byte[] HashFile(string filePath, CSharpParseOptions parseOptions)
    {
        var rawBytes = File.ReadAllBytes(filePath);
        string text;
        using (var reader = new StreamReader(new MemoryStream(rawBytes, writable: false), Encoding.UTF8, detectEncodingFromByteOrderMarks: true))
            text = reader.ReadToEnd();
        return HashText(text, rawBytes, parseOptions, filePath);
    }

    /// <summary>Hashes the stub-relevant API surface of <paramref name="text"/>, falling back to
    /// <paramref name="rawBytes"/> if parsing reports any syntax error.</summary>
    internal static byte[] HashText(string text, byte[] rawBytes, CSharpParseOptions parseOptions, string path = "")
    {
        var tree = CSharpSyntaxTree.ParseText(text, parseOptions, path: path);
        foreach (var diag in tree.GetDiagnostics())
        {
            if (diag.Severity == DiagnosticSeverity.Error)
            {
                using var rawHash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                FeedTag(rawHash, "raw");
                rawHash.AppendData(rawBytes);
                return rawHash.GetHashAndReset();
            }
        }

        using var hasher = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        FeedTag(hasher, "api");
        var root = tree.GetCompilationUnitRoot();
        WriteCompilationUnit(hasher, root);
        return hasher.GetHashAndReset();
    }

    static void WriteCompilationUnit(IncrementalHash hasher, CompilationUnitSyntax unit)
    {
        FeedTag(hasher, "cu");
        FeedCount(hasher, unit.Externs.Count);
        foreach (var ext in unit.Externs)
            WriteTokens(hasher, ext);
        FeedCount(hasher, unit.Usings.Count);
        foreach (var u in unit.Usings)
            WriteTokens(hasher, u);
        WriteAttributeLists(hasher, unit.AttributeLists);
        WriteMembers(hasher, unit.Members);
    }

    static void WriteMembers(IncrementalHash hasher, SyntaxList<MemberDeclarationSyntax> members)
    {
        FeedCount(hasher, members.Count);
        foreach (var member in members)
            WriteMember(hasher, member);
    }

    static void WriteMember(IncrementalHash hasher, MemberDeclarationSyntax member)
    {
        switch (member)
        {
            case BaseNamespaceDeclarationSyntax ns:
                FeedTag(hasher, "ns");
                WriteAttributeLists(hasher, ns.AttributeLists);
                WriteTokenList(hasher, ns.Modifiers);
                WriteTokens(hasher, ns.Name);
                FeedCount(hasher, ns.Externs.Count);
                foreach (var ext in ns.Externs)
                    WriteTokens(hasher, ext);
                FeedCount(hasher, ns.Usings.Count);
                foreach (var u in ns.Usings)
                    WriteTokens(hasher, u);
                WriteMembers(hasher, ns.Members);
                break;

            case TypeDeclarationSyntax type:
                FeedTag(hasher, "type");
                WriteAttributeLists(hasher, type.AttributeLists);
                WriteTokenList(hasher, type.Modifiers);
                FeedToken(hasher, type.Keyword);
                if (type is RecordDeclarationSyntax rec)
                    FeedToken(hasher, rec.ClassOrStructKeyword);
                FeedToken(hasher, type.Identifier);
                WriteOptionalTokens(hasher, type.TypeParameterList);
                WriteOptionalTokens(hasher, type.ParameterList);
                WriteOptionalTokens(hasher, type.BaseList);
                WriteConstraintClauses(hasher, type.ConstraintClauses);
                WriteMembers(hasher, type.Members);
                break;

            case EnumDeclarationSyntax en:
                FeedTag(hasher, "enum");
                WriteAttributeLists(hasher, en.AttributeLists);
                WriteTokenList(hasher, en.Modifiers);
                FeedToken(hasher, en.Identifier);
                WriteOptionalTokens(hasher, en.BaseList);
                FeedCount(hasher, en.Members.Count);
                foreach (var item in en.Members)
                {
                    FeedTag(hasher, "enum-member");
                    WriteAttributeLists(hasher, item.AttributeLists);
                    FeedToken(hasher, item.Identifier);
                    WriteOptionalTokens(hasher, item.EqualsValue);
                }
                break;

            case DelegateDeclarationSyntax del:
                FeedTag(hasher, "delegate");
                WriteAttributeLists(hasher, del.AttributeLists);
                WriteTokenList(hasher, del.Modifiers);
                WriteTokens(hasher, del.ReturnType);
                FeedToken(hasher, del.Identifier);
                WriteOptionalTokens(hasher, del.TypeParameterList);
                WriteTokens(hasher, del.ParameterList);
                WriteConstraintClauses(hasher, del.ConstraintClauses);
                break;

            case BaseFieldDeclarationSyntax field:
            {
                bool isConst = field.Modifiers.Any(SyntaxKind.ConstKeyword);
                FeedTag(hasher, field is EventFieldDeclarationSyntax ? "event-field" : "field");
                WriteAttributeLists(hasher, field.AttributeLists);
                WriteTokenList(hasher, field.Modifiers);
                WriteTokens(hasher, field.Declaration.Type);
                FeedCount(hasher, field.Declaration.Variables.Count);
                foreach (var variable in field.Declaration.Variables)
                {
                    FeedToken(hasher, variable.Identifier);
                    // Preserve fixed-size buffer length expressions (`fixed byte data[16]`).
                    WriteOptionalTokens(hasher, variable.ArgumentList);
                    // Preserve const field initializers; strip non-const initializers (compiled into .ctor/.cctor IL).
                    WriteOptionalTokens(hasher, isConst ? variable.Initializer : null);
                }
                break;
            }

            case MethodDeclarationSyntax method:
                FeedTag(hasher, "method");
                WriteAttributeLists(hasher, method.AttributeLists);
                WriteTokenList(hasher, method.Modifiers);
                WriteTokens(hasher, method.ReturnType);
                WriteOptionalTokens(hasher, method.ExplicitInterfaceSpecifier);
                FeedToken(hasher, method.Identifier);
                WriteOptionalTokens(hasher, method.TypeParameterList);
                WriteTokens(hasher, method.ParameterList);
                WriteConstraintClauses(hasher, method.ConstraintClauses);
                if (method.Modifiers.Any(SyntaxKind.PartialKeyword))
                    FeedInt(hasher, method.Body != null || method.ExpressionBody != null ? 1 : 0);
                break;

            case ConstructorDeclarationSyntax ctor:
                FeedTag(hasher, "ctor");
                WriteAttributeLists(hasher, ctor.AttributeLists);
                WriteTokenList(hasher, ctor.Modifiers);
                FeedToken(hasher, ctor.Identifier);
                WriteTokens(hasher, ctor.ParameterList);
                break;

            case DestructorDeclarationSyntax dtor:
                FeedTag(hasher, "dtor");
                WriteAttributeLists(hasher, dtor.AttributeLists);
                WriteTokenList(hasher, dtor.Modifiers);
                FeedToken(hasher, dtor.Identifier);
                break;

            case OperatorDeclarationSyntax op:
                FeedTag(hasher, "op");
                WriteAttributeLists(hasher, op.AttributeLists);
                WriteTokenList(hasher, op.Modifiers);
                WriteTokens(hasher, op.ReturnType);
                WriteOptionalTokens(hasher, op.ExplicitInterfaceSpecifier);
                FeedToken(hasher, op.CheckedKeyword);
                FeedToken(hasher, op.OperatorToken);
                WriteTokens(hasher, op.ParameterList);
                break;

            case ConversionOperatorDeclarationSyntax conv:
                FeedTag(hasher, "conv");
                WriteAttributeLists(hasher, conv.AttributeLists);
                WriteTokenList(hasher, conv.Modifiers);
                FeedToken(hasher, conv.ImplicitOrExplicitKeyword);
                FeedToken(hasher, conv.CheckedKeyword);
                WriteOptionalTokens(hasher, conv.ExplicitInterfaceSpecifier);
                WriteTokens(hasher, conv.Type);
                WriteTokens(hasher, conv.ParameterList);
                break;

            case PropertyDeclarationSyntax prop:
                FeedTag(hasher, "prop");
                WriteAttributeLists(hasher, prop.AttributeLists);
                WriteTokenList(hasher, prop.Modifiers);
                WriteTokens(hasher, prop.Type);
                WriteOptionalTokens(hasher, prop.ExplicitInterfaceSpecifier);
                FeedToken(hasher, prop.Identifier);
                WritePropertyAccessors(hasher, prop.AccessorList, prop.ExpressionBody != null);
                break;

            case IndexerDeclarationSyntax indexer:
                FeedTag(hasher, "indexer");
                WriteAttributeLists(hasher, indexer.AttributeLists);
                WriteTokenList(hasher, indexer.Modifiers);
                WriteTokens(hasher, indexer.Type);
                WriteOptionalTokens(hasher, indexer.ExplicitInterfaceSpecifier);
                WriteTokens(hasher, indexer.ParameterList);
                WritePropertyAccessors(hasher, indexer.AccessorList, indexer.ExpressionBody != null);
                break;

            case EventDeclarationSyntax ev:
                FeedTag(hasher, "event");
                WriteAttributeLists(hasher, ev.AttributeLists);
                WriteTokenList(hasher, ev.Modifiers);
                WriteTokens(hasher, ev.Type);
                WriteOptionalTokens(hasher, ev.ExplicitInterfaceSpecifier);
                FeedToken(hasher, ev.Identifier);
                WritePropertyAccessors(hasher, ev.AccessorList, hasExpressionBody: false);
                break;

            default:
                // Fail-safe for any other member construct (e.g. C# 14 extension declarations or
                // top-level statements): hash its normalized tokens in full.
                FeedTag(hasher, "other");
                FeedInt(hasher, (int)member.Kind());
                WriteTokens(hasher, member);
                break;
        }
    }

    static void WritePropertyAccessors(IncrementalHash hasher, AccessorListSyntax? accessorList, bool hasExpressionBody)
    {
        if (hasExpressionBody)
        {
            // An expression-bodied property/indexer (`public int X => expr;`) declares a get accessor
            // with the same accessibility as the property, identical in metadata to `{ get { ... } }`.
            FeedCount(hasher, 1);
            FeedTag(hasher, "acc");
            WriteAttributeLists(hasher, default);
            WriteTokenList(hasher, default);
            FeedInt(hasher, (int)SyntaxKind.GetKeyword);
            FeedString(hasher, "get");
            return;
        }
        if (accessorList == null)
        {
            FeedCount(hasher, 0);
            return;
        }
        FeedCount(hasher, accessorList.Accessors.Count);
        foreach (var acc in accessorList.Accessors)
        {
            FeedTag(hasher, "acc");
            WriteAttributeLists(hasher, acc.AttributeLists);
            WriteTokenList(hasher, acc.Modifiers);
            FeedToken(hasher, acc.Keyword);
        }
    }

    static void WriteAttributeLists(IncrementalHash hasher, SyntaxList<AttributeListSyntax> lists)
    {
        FeedCount(hasher, lists.Count);
        foreach (var list in lists)
            WriteTokens(hasher, list);
    }

    static void WriteConstraintClauses(IncrementalHash hasher, SyntaxList<TypeParameterConstraintClauseSyntax> clauses)
    {
        FeedCount(hasher, clauses.Count);
        foreach (var clause in clauses)
            WriteTokens(hasher, clause);
    }

    static void WriteTokenList(IncrementalHash hasher, SyntaxTokenList tokens)
    {
        FeedCount(hasher, tokens.Count);
        foreach (var token in tokens)
            FeedToken(hasher, token);
    }

    static void WriteOptionalTokens(IncrementalHash hasher, SyntaxNode? node)
    {
        if (node == null)
        {
            FeedInt(hasher, 0);
            return;
        }
        FeedInt(hasher, 1);
        WriteTokens(hasher, node);
    }

    static void WriteTokens(IncrementalHash hasher, SyntaxNode node)
    {
        int count = 0;
        foreach (var token in node.DescendantTokens())
        {
            FeedToken(hasher, token);
            count++;
        }
        FeedInt(hasher, count);
    }

    static void FeedToken(IncrementalHash hasher, SyntaxToken token)
    {
        FeedInt(hasher, (int)token.Kind());
        FeedString(hasher, token.Text);
    }

    static void FeedTag(IncrementalHash hasher, string tag)
    {
        FeedString(hasher, tag);
    }

    static void FeedCount(IncrementalHash hasher, int count) => FeedInt(hasher, count);

    static void FeedInt(IncrementalHash hasher, int value)
    {
        Span<byte> buf = stackalloc byte[4];
        BinaryPrimitives.WriteInt32LittleEndian(buf, value);
        hasher.AppendData(buf);
    }

    static void FeedString(IncrementalHash hasher, string value)
    {
        var bytes = Encoding.UTF8.GetBytes(value);
        FeedInt(hasher, bytes.Length);
        hasher.AppendData(bytes);
    }
}
