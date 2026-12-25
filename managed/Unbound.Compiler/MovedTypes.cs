using System;
using System.Collections.Generic;
using System.Linq;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace Unbound.Compiler;

/// <summary>
/// The Editor's script updater for immutable packages in the package cache:
/// 1. Types that moved (<c>[MovedFrom]</c>): when a package fails to compile with CS0234, CS0246
///    or CS0103 and a referenced "Unity*" assembly declares a type <c>[MovedFrom]</c> that place,
///    the updater rewrites the scripts to name the type where it is now (Unity 6000.0.71f1,
///    tests/projects/compilesetup <c>call.converter</c>).
/// 2. Obsolete API renames (<c>[Obsolete("... (UnityUpgradable) -> Target", true)]</c>): when a
///    package fails to compile with CS0619 on a "Unity*" member whose obsolete message carries a
///    <c>(UnityUpgradable) -> Target</c> rename and the target member exists on the active
///    compilation's API surface, the updater rewrites the reference to the replacement member.
/// Unbound rewrites the syntax trees in memory: the files stay as they are, and the compiled code
/// is the same.
/// </summary>
static class MovedTypes
{
    const string MovedFromAttribute = "UnityEngine.Scripting.APIUpdating.MovedFromAttribute";
    const string ObsoleteAttribute = "System.ObsoleteAttribute";
    const string UnityUpgradableMarker = "(UnityUpgradable) -> ";

    static bool IsMovedTypeError(Diagnostic d) =>
        d.Severity == DiagnosticSeverity.Error && d.Id is "CS0234" or "CS0246" or "CS0103" && d.Location.IsInSource;

    static bool IsObsoleteError(Diagnostic d) =>
        d.Severity == DiagnosticSeverity.Error && d.Id == "CS0619" && d.Location.IsInSource;

    static bool Updatable(Diagnostic d) => IsMovedTypeError(d) || IsObsoleteError(d);

    /// <summary>The compilation with moved types and <c>(UnityUpgradable)</c> obsolete errors
    /// rewritten to their active targets, or null when no error can be auto-updated.</summary>
    public static CSharpCompilation? Update(CSharpCompilation compilation, IEnumerable<Diagnostic> diagnostics)
    {
        var errors = diagnostics.Where(Updatable).ToList();
        if (errors.Count == 0) return null;
        Dictionary<string, INamedTypeSymbol>? moved = null;
        if (errors.Any(IsMovedTypeError))
            moved = MovedFrom(compilation);
        var updated = compilation;
        foreach (var file in errors.GroupBy(e => e.Location.SourceTree!))
        {
            var tree = file.Key;
            var model = compilation.GetSemanticModel(tree);
            var root = tree.GetRoot();
            var replacements = new Dictionary<SyntaxNode, SyntaxNode>();
            foreach (var error in file)
            {
                if (IsObsoleteError(error))
                {
                    if (UpgradableObsolete(error, root, model, compilation) is { } upgrade)
                        TryAddReplacement(replacements, upgrade.Node, upgrade.Replacement);
                }
                else if (moved is { Count: > 0 }
                    && root.FindNode(error.Location.SourceSpan, getInnermostNodeForTie: true) is ExpressionSyntax at
                    && Moved(Chain(at), model, moved) is { } found)
                {
                    TryAddReplacement(replacements, found.Node, NameOf(found.Type, found.Name).WithTriviaFrom(found.Node));
                }
            }
            if (replacements.Count == 0) continue;
            var rewritten = root.ReplaceNodes(replacements.Keys, (original, _) => replacements[original]);
            updated = updated.ReplaceSyntaxTree(tree, tree.WithRootAndOptions(rewritten, tree.Options));
        }
        return ReferenceEquals(updated, compilation) ? null : updated;
    }

    static void TryAddReplacement(Dictionary<SyntaxNode, SyntaxNode> replacements, SyntaxNode node, SyntaxNode replacement)
    {
        if (replacements.ContainsKey(node)) return;
        foreach (var existing in replacements.Keys)
            if (existing.Span.OverlapsWith(node.Span)) return;
        replacements[node] = replacement;
    }

    /// <summary>Rewrites a CS0619 error on a "Unity*" assembly member decorated with
    /// <c>[Obsolete("... (UnityUpgradable) -> Target", true)]</c> when <c>Target</c> resolves to
    /// an accessible non-error-obsolete replacement member of compatible kind.</summary>
    static (SyntaxNode Node, SyntaxNode Replacement)? UpgradableObsolete(
        Diagnostic error, SyntaxNode root, SemanticModel model, CSharpCompilation compilation)
    {
        var raw = root.FindNode(error.Location.SourceSpan, getInnermostNodeForTie: true);
        InvocationExpressionSyntax? invocation = null;
        SyntaxNode exprNode = raw;
        if (raw is InvocationExpressionSyntax directInv)
        {
            invocation = directInv;
            exprNode = directInv.Expression;
        }
        else if (raw.Parent is InvocationExpressionSyntax parentInv && parentInv.Expression == raw)
        {
            invocation = parentInv;
            exprNode = raw;
        }
        else if (raw is SimpleNameSyntax && raw.Parent is MemberAccessExpressionSyntax parentMember && parentMember.Name == raw)
        {
            exprNode = parentMember;
            if (parentMember.Parent is InvocationExpressionSyntax memberInv && memberInv.Expression == parentMember)
                invocation = memberInv;
        }
        else if (raw is SimpleNameSyntax && raw.Parent is MemberBindingExpressionSyntax parentBinding && parentBinding.Name == raw)
        {
            exprNode = parentBinding;
            if (parentBinding.Parent is InvocationExpressionSyntax bindingInv && bindingInv.Expression == parentBinding)
                invocation = bindingInv;
        }

        var symbol = (invocation != null ? ResolvedSymbol(model, invocation) : null)
            ?? ResolvedSymbol(model, exprNode)
            ?? (ReferenceEquals(raw, exprNode) ? null : ResolvedSymbol(model, raw));
        if (symbol == null || symbol.ContainingType == null) return null;
        if (symbol.ContainingAssembly?.Name.StartsWith("Unity", StringComparison.Ordinal) != true)
            return null;

        if (!TryGetUpgradableTarget(symbol, out var spec, out var hasWildcardArgs, out var hasEmptyArgs))
            return null;

        var position = exprNode.SpanStart;

        // Simple same-type member rename (e.g. `Fixed`, `WSAPlayer`, `GetAvailableImporters(*)`).
        if (!spec.Contains('.') && !spec.Contains('/'))
        {
            if (!SyntaxFacts.IsValidIdentifier(spec)) return null;
            if (!HasCompatibleReplacement(model, position, symbol.ContainingType, symbol, spec, invocation, hasWildcardArgs, hasEmptyArgs, requireStatic: false))
                return null;

            var nameNode = exprNode switch
            {
                MemberAccessExpressionSyntax m => m.Name,
                MemberBindingExpressionSyntax mb => mb.Name,
                SimpleNameSyntax s => s,
                _ => null,
            };
            if (nameNode == null) return null;
            SyntaxNode replacement = nameNode is GenericNameSyntax generic
                ? SyntaxFactory.GenericName(SyntaxFactory.Identifier(spec), generic.TypeArgumentList).WithTriviaFrom(nameNode)
                : SyntaxFactory.IdentifierName(spec).WithTriviaFrom(nameNode);
            return (nameNode, replacement);
        }

        // Qualified static/enum member rename (e.g. `ShaderType.RayTracing` or
        // `UnityEditor.LightmapEditorSettings/Lightmapper.ProgressiveCPU`).
        // Never rewrite an instance member to a static qualified target, which would drop the receiver expression.
        if (!symbol.IsStatic) return null;
        var lastDot = spec.LastIndexOf('.');
        if (lastDot <= 0 || lastDot == spec.Length - 1) return null;
        var typePath = spec[..lastDot];
        var memberName = spec[(lastDot + 1)..];
        if (!SyntaxFacts.IsValidIdentifier(memberName)) return null;
        var targetType = ResolveTargetType(compilation, symbol.ContainingType, typePath);
        if (targetType == null) return null;
        if (!HasCompatibleReplacement(model, position, targetType, symbol, memberName, invocation, hasWildcardArgs, hasEmptyArgs, requireStatic: true))
            return null;
        if (exprNode is not (MemberAccessExpressionSyntax or SimpleNameSyntax)) return null;

        var typeExpr = SyntaxFactory.ParseTypeName(targetType.ToDisplayString(SymbolDisplayFormat.FullyQualifiedFormat));
        SimpleNameSyntax memberSyntax = exprNode switch
        {
            MemberAccessExpressionSyntax { Name: GenericNameSyntax g } =>
                SyntaxFactory.GenericName(SyntaxFactory.Identifier(memberName), g.TypeArgumentList),
            GenericNameSyntax g =>
                SyntaxFactory.GenericName(SyntaxFactory.Identifier(memberName), g.TypeArgumentList),
            _ => SyntaxFactory.IdentifierName(memberName),
        };
        var qualified = SyntaxFactory.MemberAccessExpression(SyntaxKind.SimpleMemberAccessExpression, typeExpr, memberSyntax)
            .WithTriviaFrom(exprNode);
        return (exprNode, qualified);
    }

    static ISymbol? ResolvedSymbol(SemanticModel model, SyntaxNode node)
    {
        var info = model.GetSymbolInfo(node);
        if (info.Symbol != null) return info.Symbol;
        return info.CandidateSymbols.Length == 1 ? info.CandidateSymbols[0] : null;
    }

    static bool TryGetUpgradableTarget(
        ISymbol symbol, out string spec, out bool hasWildcardArgs, out bool hasEmptyArgs)
    {
        spec = "";
        hasWildcardArgs = false;
        hasEmptyArgs = false;
        foreach (var attr in symbol.GetAttributes())
        {
            if (attr.AttributeClass?.ToDisplayString() != ObsoleteAttribute) continue;
            if (attr.ConstructorArguments.Length < 2
                || attr.ConstructorArguments[0].Value is not string message
                || attr.ConstructorArguments[1].Value is not true)
                continue;
            var markerIdx = message.IndexOf(UnityUpgradableMarker, StringComparison.Ordinal);
            if (markerIdx < 0) continue;
            var candidate = message[(markerIdx + UnityUpgradableMarker.Length)..].Trim().TrimEnd('.');
            if (candidate.StartsWith('['))
            {
                var close = candidate.IndexOf(']');
                if (close < 0) continue;
                candidate = candidate[(close + 1)..].TrimStart();
            }
            if (candidate.EndsWith("(*)", StringComparison.Ordinal))
            {
                hasWildcardArgs = true;
                candidate = candidate[..^3];
            }
            else if (candidate.EndsWith("()", StringComparison.Ordinal))
            {
                hasEmptyArgs = true;
                candidate = candidate[..^2];
            }
            if (candidate.Length == 0) continue;
            if (!candidate.All(c => char.IsLetterOrDigit(c) || c is '_' or '.' or '/')) continue;
            spec = candidate;
            return true;
        }
        return false;
    }

    static string MetadataFullName(INamedTypeSymbol type)
    {
        if (type.ContainingType != null)
            return MetadataFullName(type.ContainingType) + "+" + type.MetadataName;
        var ns = type.ContainingNamespace;
        return ns == null || ns.IsGlobalNamespace ? type.MetadataName : ns.ToDisplayString() + "." + type.MetadataName;
    }

    static INamedTypeSymbol? ResolveTargetType(CSharpCompilation compilation, INamedTypeSymbol originType, string typePath)
    {
        var metadata = typePath.Replace('/', '+');
        if (compilation.GetTypeByMetadataName(metadata) is { } exact)
            return exact;
        if (!metadata.Contains('.'))
        {
            var ns = originType.ContainingNamespace;
            if (ns != null && !ns.IsGlobalNamespace
                && compilation.GetTypeByMetadataName(ns.ToDisplayString() + "." + metadata) is { } inSameNamespace)
                return inSameNamespace;
            if (originType.ContainingType != null
                && compilation.GetTypeByMetadataName(MetadataFullName(originType.ContainingType) + "+" + metadata) is { } inEnclosing)
                return inEnclosing;
        }
        return null;
    }

    static bool HasCompatibleReplacement(
        SemanticModel model,
        int position,
        INamedTypeSymbol targetType,
        ISymbol original,
        string memberName,
        InvocationExpressionSyntax? invocation,
        bool hasWildcardArgs,
        bool hasEmptyArgs,
        bool requireStatic)
    {
        for (var current = targetType; current != null; current = current.BaseType)
        {
            foreach (var candidate in current.GetMembers(memberName))
            {
                if (!model.IsAccessible(position, candidate)) continue;
                if (requireStatic ? !candidate.IsStatic : candidate.IsStatic != original.IsStatic)
                    continue;
                if (IsErrorObsolete(candidate)) continue;
                switch (original)
                {
                    case IEventSymbol:
                        if (!hasWildcardArgs && !hasEmptyArgs && candidate is IEventSymbol)
                            return true;
                        break;
                    case IFieldSymbol or IPropertySymbol:
                        if (!hasWildcardArgs && !hasEmptyArgs
                            && candidate is IFieldSymbol or IPropertySymbol)
                            return true;
                        break;
                    case IMethodSymbol originalMethod:
                        if (candidate is IMethodSymbol method && method.Arity == originalMethod.Arity)
                        {
                            if (hasEmptyArgs && (method.Parameters.Length != 0
                                || (invocation != null && invocation.ArgumentList.Arguments.Count != 0)))
                                continue;
                            return true;
                        }
                        break;
                }
            }
        }
        return false;
    }

    static bool IsErrorObsolete(ISymbol symbol) =>
        symbol.GetAttributes().Any(a =>
            a.AttributeClass?.ToDisplayString() == ObsoleteAttribute
            && a.ConstructorArguments.Length >= 2
            && a.ConstructorArguments[1].Value is true);

    /// <summary>The dotted name the error lies in (<c>A.B.C</c>, as a type or in an expression), as
    /// its parts, each with the node that ends with it.</summary>
    static List<(SimpleNameSyntax Part, ExpressionSyntax Node)> Chain(ExpressionSyntax at)
    {
        var top = at;
        while (top.Parent is QualifiedNameSyntax or AliasQualifiedNameSyntax
               || top.Parent is MemberAccessExpressionSyntax { RawKind: (int)SyntaxKind.SimpleMemberAccessExpression })
            top = (ExpressionSyntax)top.Parent;
        var parts = new List<(SimpleNameSyntax, ExpressionSyntax)>();
        bool Flatten(ExpressionSyntax e)
        {
            switch (e)
            {
                case QualifiedNameSyntax q:
                    if (!Flatten(q.Left)) return false;
                    parts.Add((q.Right, q));
                    return true;
                case MemberAccessExpressionSyntax { RawKind: (int)SyntaxKind.SimpleMemberAccessExpression } m:
                    if (!Flatten(m.Expression)) return false;
                    parts.Add((m.Name, m));
                    return true;
                // `global::A`: A from the global namespace.
                case AliasQualifiedNameSyntax { Alias.Identifier.ValueText: "global" } g:
                    parts.Add((g.Name, g));
                    return true;
                case SimpleNameSyntax simple:
                    parts.Add((simple, simple));
                    return true;
                default:
                    return false;
            }
        }
        return Flatten(top) ? parts : new List<(SimpleNameSyntax, ExpressionSyntax)>();
    }

    /// <summary>The first part of <paramref name="chain"/> that names a moved type from where it
    /// was: the parts before it are the namespace it was in, named through an alias, else as
    /// written from the global namespace or relative to an enclosing one; a first part is the type
    /// itself in a namespace the usings or the enclosing namespaces bring into scope.</summary>
    static (ExpressionSyntax Node, SimpleNameSyntax Name, INamedTypeSymbol Type)? Moved(
        List<(SimpleNameSyntax Part, ExpressionSyntax Node)> chain, SemanticModel model, Dictionary<string, INamedTypeSymbol> moved)
    {
        if (chain.Count == 0) return null;
        var first = chain[0].Part;
        var enclosing = EnclosingNamespaces(first);
        for (int j = 0; j < chain.Count; j++)
        {
            var (part, node) = chain[j];
            IEnumerable<string> places;
            if (j == 0)
            {
                // `global::X` names a type of the global namespace, which nothing moves from.
                if (chain[0].Node is AliasQualifiedNameSyntax) continue;
                places = Usings(first).Concat(enclosing);
            }
            else
            {
                var written = string.Join(".", chain.Take(j).Select(c => c.Part.Identifier.ValueText));
                var rooted = chain[0].Node is AliasQualifiedNameSyntax;
                if (!rooted && first is IdentifierNameSyntax id
                    && model.GetSpeculativeAliasInfo(first.SpanStart, id, SpeculativeBindingOption.BindAsTypeOrNamespace) is { Target: INamespaceSymbol alias })
                    places = new[] { string.Join(".", new[] { alias.ToDisplayString() }.Concat(chain.Skip(1).Take(j - 1).Select(c => c.Part.Identifier.ValueText))) };
                else if (rooted)
                    places = new[] { written };
                else
                    places = enclosing.Select(n => n + "." + written).Append(written);
            }
            foreach (var place in places)
                if (moved.TryGetValue(place + "." + MetadataName(part), out var type))
                    return (node, part, type);
        }
        return null;
    }

    /// <summary>The namespaces enclosing <paramref name="node"/> and their parents, innermost
    /// first (<c>A.B.C</c>, <c>A.B</c>, <c>A</c>), across nested declarations.</summary>
    static List<string> EnclosingNamespaces(SyntaxNode node)
    {
        var parts = node.Ancestors().OfType<BaseNamespaceDeclarationSyntax>().Reverse()
            .SelectMany(n => n.Name.ToString().Split('.')).ToList();
        var names = new List<string>();
        for (int k = parts.Count; k > 0; k--) names.Add(string.Join(".", parts.Take(k)));
        return names;
    }

    /// <summary>The namespaces the using directives in scope of <paramref name="node"/> import.</summary>
    static IEnumerable<string> Usings(SyntaxNode node) =>
        node.Ancestors()
            .SelectMany(n => n switch
            {
                CompilationUnitSyntax unit => unit.Usings,
                BaseNamespaceDeclarationSyntax ns => ns.Usings,
                _ => default,
            })
            .Where(u => u.Alias == null && u.StaticKeyword.IsKind(SyntaxKind.None))
            .Select(u => u.Name!.ToString().Replace("global::", ""));

    static string MetadataName(SimpleNameSyntax name) =>
        name is GenericNameSyntax generic ? $"{name.Identifier.ValueText}`{generic.Arity}" : name.Identifier.ValueText;

    /// <summary>The type's fully qualified name, with the original type arguments.</summary>
    static NameSyntax NameOf(INamedTypeSymbol type, SimpleNameSyntax original)
    {
        var qualified = SyntaxFactory.ParseName("global::" + type.ContainingNamespace.ToDisplayString());
        SimpleNameSyntax last = original is GenericNameSyntax generic
            ? SyntaxFactory.GenericName(SyntaxFactory.Identifier(type.Name), generic.TypeArgumentList)
            : SyntaxFactory.IdentifierName(type.Name);
        return SyntaxFactory.QualifiedName(qualified, last);
    }

    /// <summary>Where each moved top-level type of the referenced "Unity*" assemblies was, as
    /// <c>Namespace.MetadataName</c>, to the type.</summary>
    static Dictionary<string, INamedTypeSymbol> MovedFrom(CSharpCompilation compilation)
    {
        var moved = new Dictionary<string, INamedTypeSymbol>(StringComparer.Ordinal);
        foreach (var reference in compilation.References)
        {
            if (compilation.GetAssemblyOrModuleSymbol(reference) is not IAssemblySymbol assembly
                || !assembly.Name.StartsWith("Unity", StringComparison.Ordinal)) continue;
            foreach (var type in Types(assembly.GlobalNamespace))
            {
                var attribute = type.GetAttributes().FirstOrDefault(a => a.AttributeClass?.ToDisplayString() == MovedFromAttribute);
                if (attribute == null || !AutoUpdates(attribute, out var sourceNamespace, out var sourceClass)) continue;
                var place = sourceNamespace ?? type.ContainingNamespace.ToDisplayString();
                moved.TryAdd(place + "." + (sourceClass ?? type.MetadataName), type);
            }
        }
        return moved;
    }

    /// <summary>The attribute's arguments: <c>MovedFrom(bool autoUpdateAPI, string
    /// sourceNamespace = null, string sourceAssembly = null, string sourceClassName = null)</c>
    /// or <c>MovedFrom(string sourceNamespace)</c>, which the release declares as updating
    /// automatically (<c>autoUpdateAPI: true</c>).</summary>
    static bool AutoUpdates(AttributeData attribute, out string? sourceNamespace, out string? sourceClass)
    {
        sourceNamespace = sourceClass = null;
        var args = attribute.ConstructorArguments;
        if (args.Length == 1 && args[0].Value is string onlyNamespace)
        {
            sourceNamespace = onlyNamespace;
            return true;
        }
        if (args.Length == 0 || args[0].Value is not true) return false;
        sourceNamespace = args.Length > 1 ? args[1].Value as string : null;
        sourceClass = args.Length > 3 ? args[3].Value as string : null;
        // A nested type's old place is named with '/': not a top-level name.
        return sourceClass == null || !sourceClass.Contains('/');
    }

    static IEnumerable<INamedTypeSymbol> Types(INamespaceSymbol ns)
    {
        foreach (var member in ns.GetMembers())
        {
            if (member is INamespaceSymbol child)
                foreach (var type in Types(child)) yield return type;
            else if (member is INamedTypeSymbol type)
                yield return type;
        }
    }
}
