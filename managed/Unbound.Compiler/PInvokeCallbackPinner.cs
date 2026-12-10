using System;
using System.Collections.Generic;
using System.Linq;
using System.Text;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.Operations;

namespace Unbound.Compiler;

/// <summary>
/// Pins managed delegate arguments passed to `[DllImport]` / `Marshal.GetFunctionPointerForDelegate`
/// calls in assemblies compiled for iOS NativeAOT.
///
/// Under Unity's IL2CPP, `[MonoPInvokeCallback]` static methods compile to permanent C function
/// pointers, so Unity plugins routinely pass method groups (including inside static constructors,
/// where C# 11 does not emit `<>O` static delegate caching) without retaining a managed reference.
/// Under .NET NativeAOT, collecting the temporary delegate frees its reverse-P/Invoke thunk and
/// causes `EXC_BAD_ACCESS` when native iOS SDKs invoke the callback later.
/// </summary>
internal static class PInvokeCallbackPinner
{
    const string HelperSource = """
        namespace __UnboundIos
        {
            internal static class __Pin
            {
                private static readonly global::System.Collections.Generic.HashSet<global::System.Delegate> s_Pinned =
                    new global::System.Collections.Generic.HashSet<global::System.Delegate>();

                internal static T Keep<T>(T callback) where T : global::System.Delegate
                {
                    if (callback != null)
                    {
                        lock (s_Pinned)
                        {
                            s_Pinned.Add(callback);
                        }
                    }
                    return callback;
                }
            }
        }
        """;

    internal static CSharpCompilation Apply(CSharpCompilation compilation, CSharpParseOptions parseOptions)
    {
        List<(SyntaxTree OldTree, SyntaxTree NewTree)>? replacements = null;

        foreach (var tree in compilation.SyntaxTrees)
        {
            var root = tree.GetRoot();
            if (!root.DescendantNodes().OfType<InvocationExpressionSyntax>().Any())
                continue;

            var model = compilation.GetSemanticModel(tree, ignoreAccessibility: false);
            var rewriter = new Rewriter(model);
            var rewritten = rewriter.Visit(root);
            if (rewriter.Changed && !ReferenceEquals(rewritten, root))
            {
                replacements ??= new List<(SyntaxTree, SyntaxTree)>();
                replacements.Add((tree, tree.WithRootAndOptions(rewritten, tree.Options)));
            }
        }

        if (replacements == null || replacements.Count == 0)
            return compilation;

        var updated = compilation;
        foreach (var (oldTree, newTree) in replacements)
            updated = updated.ReplaceSyntaxTree(oldTree, newTree);

        var helperTree = CSharpSyntaxTree.ParseText(HelperSource, parseOptions, path: "__UnboundIosPin.g.cs", encoding: Encoding.UTF8);
        updated = updated.AddSyntaxTrees(helperTree);

        // Safety fallback: validate only the helper tree and modified trees so we avoid full-compilation
        // diagnostic scans while guaranteeing the rewrite never introduces compile errors.
        bool hasNewErrors = updated.GetSemanticModel(helperTree).GetDiagnostics().Any(d => d.Severity == DiagnosticSeverity.Error);
        if (!hasNewErrors)
        {
            foreach (var (oldTree, newTree) in replacements)
            {
                bool newTreeErrors = updated.GetSemanticModel(newTree).GetDiagnostics().Any(d => d.Severity == DiagnosticSeverity.Error);
                if (newTreeErrors && !compilation.GetSemanticModel(oldTree).GetDiagnostics().Any(d => d.Severity == DiagnosticSeverity.Error))
                {
                    hasNewErrors = true;
                    break;
                }
            }
        }
        return hasNewErrors ? compilation : updated;
    }

    sealed class Rewriter : CSharpSyntaxRewriter
    {
        readonly SemanticModel _model;
        internal bool Changed { get; private set; }

        internal Rewriter(SemanticModel model) => _model = model;

        public override SyntaxNode? VisitInvocationExpression(InvocationExpressionSyntax node)
        {
            var targetMethod = (_model.GetOperation(node) as IInvocationOperation)?.TargetMethod;
            bool isPInvoke = targetMethod != null && (IsDllImport(targetMethod) || IsGetFunctionPointerForDelegate(targetMethod));
            if (!isPInvoke || targetMethod == null || node.ArgumentList.Arguments.Count == 0)
                return base.VisitInvocationExpression(node);

            var args = node.ArgumentList.Arguments;
            List<ArgumentSyntax>? newArgs = null;

            for (int i = 0; i < args.Count; i++)
            {
                var arg = args[i];
                var visitedExpr = (ExpressionSyntax)Visit(arg.Expression)!;
                var visitedArg = arg.WithExpression(visitedExpr);

                if (ShouldPinArgument(targetMethod, arg, i, out var delegateType))
                {
                    var typeName = delegateType!.ToMinimalDisplayString(_model, arg.Expression.SpanStart);
                    var wrapped = SyntaxFactory.ParseExpression(
                            $"global::__UnboundIos.__Pin.Keep<{typeName}>({visitedExpr.WithoutTrivia().ToFullString()})")
                        .WithTriviaFrom(visitedExpr);
                    visitedArg = visitedArg.WithExpression(wrapped);
                    Changed = true;
                    newArgs ??= args.Take(i).ToList();
                    newArgs.Add(visitedArg);
                }
                else if (newArgs != null)
                {
                    newArgs.Add(visitedArg);
                }
                else if (!ReferenceEquals(visitedArg, arg))
                {
                    newArgs = args.Take(i).ToList();
                    newArgs.Add(visitedArg);
                }
            }

            var visitedTarget = (ExpressionSyntax)Visit(node.Expression)!;
            if (newArgs != null)
            {
                var updatedList = node.ArgumentList.WithArguments(SyntaxFactory.SeparatedList(newArgs));
                return node.WithExpression(visitedTarget).WithArgumentList(updatedList);
            }
            return ReferenceEquals(visitedTarget, node.Expression) ? node : node.WithExpression(visitedTarget);
        }

        bool ShouldPinArgument(IMethodSymbol method, ArgumentSyntax arg, int index, out ITypeSymbol? delegateType)
        {
            delegateType = null;
            if (arg.RefKindKeyword.RawKind != 0)
                return false;
            if (arg.Expression is LiteralExpressionSyntax)
                return false;

            IParameterSymbol? param = null;
            if (arg.NameColon != null)
            {
                string name = arg.NameColon.Name.Identifier.ValueText;
                param = method.Parameters.FirstOrDefault(p => p.Name == name);
            }
            else if (index < method.Parameters.Length)
            {
                param = method.Parameters[index];
            }

            if (param == null || param.RefKind != RefKind.None || param.IsParams)
                return false;

            ITypeSymbol candidate = param.Type;
            if (candidate.TypeKind != TypeKind.Delegate)
            {
                // Marshal.GetFunctionPointerForDelegate(Delegate) or generic <TDelegate>(TDelegate)
                var typeInfo = _model.GetTypeInfo(arg.Expression);
                if (typeInfo.Type is { TypeKind: TypeKind.Delegate })
                    candidate = typeInfo.Type;
                else if (typeInfo.ConvertedType is { TypeKind: TypeKind.Delegate })
                    candidate = typeInfo.ConvertedType;
                else if (!IsSystemDelegate(candidate))
                    return false;
            }

            if (candidate is IErrorTypeSymbol)
                return false;
            if (ContainsTypeParameter(candidate))
                return false;

            delegateType = candidate;
            return true;
        }

        static bool IsDllImport(IMethodSymbol method)
        {
            if (!method.IsExtern) return false;
            foreach (var attr in method.GetAttributes())
            {
                var name = attr.AttributeClass?.Name;
                if (name is "DllImportAttribute" or "DllImport")
                    return true;
            }
            return false;
        }

        static bool IsGetFunctionPointerForDelegate(IMethodSymbol method)
            => method.Name == "GetFunctionPointerForDelegate"
                && method.ContainingType?.Name == "Marshal"
                && method.ContainingNamespace?.ToDisplayString() == "System.Runtime.InteropServices";

        static bool IsSystemDelegate(ITypeSymbol type)
            => type.Name == "Delegate"
                && type.ContainingNamespace?.ToDisplayString() == "System";

        static bool ContainsTypeParameter(ITypeSymbol type)
        {
            if (type.TypeKind == TypeKind.TypeParameter) return true;
            if (type is INamedTypeSymbol named)
            {
                foreach (var ta in named.TypeArguments)
                    if (ContainsTypeParameter(ta)) return true;
                if (named.ContainingType != null && ContainsTypeParameter(named.ContainingType))
                    return true;
            }
            return false;
        }
    }
}
