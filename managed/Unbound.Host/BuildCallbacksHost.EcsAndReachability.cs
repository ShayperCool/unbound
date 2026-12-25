using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;

namespace Unbound.Host;

public static partial class BuildCallbacksHost
{
    static void CollectEcsDynamicDependencies(
        List<string> candidateDllPaths,
        Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> definedTypesByAsm,
        HashSet<(string Assembly, string FullName)> enumTypes,
        HashSet<(string Assembly, string FullName)> structTypes,
        HashSet<(string Assembly, string FullName)> matched,
        List<ScannedPluginType> preservedTypes,
        List<ScannedPluginType> dynamicDeps)
    {
        string? ecsCanonicalAsm = null;
        HashSet<string>? ecsDefinedTypes = null;
        foreach (var kv in definedTypesByAsm)
        {
            if (kv.Value.Types.Contains("Leopotam.Ecs.IEcsSystem")
                && kv.Value.Types.Contains("Leopotam.Ecs.EcsFilter"))
            {
                ecsCanonicalAsm = kv.Value.CanonicalAsm;
                ecsDefinedTypes = kv.Value.Types;
                break;
            }
        }
        if (ecsCanonicalAsm == null || ecsDefinedTypes == null)
            return;

        // Deduplicate non-system/non-Unity candidate DLLs (including precompiled plugin DLLs such
        // as `Leopotam.Ecs.dll` or plugin base system libraries).
        var scanDlls = new List<string>(candidateDllPaths.Count);
        var seenDlls = new HashSet<string>(StringComparer.Ordinal);
        foreach (string dllPath in candidateDllPaths)
        {
            if (string.IsNullOrWhiteSpace(dllPath) || !File.Exists(dllPath))
                continue;
            string fullPath = Path.GetFullPath(dllPath);
            if (!seenDlls.Add(fullPath))
                continue;
            string stem = Path.GetFileNameWithoutExtension(fullPath);
            if (IsSystemOrUnityEngineAssembly(stem))
                continue;
            scanDlls.Add(fullPath);
        }

        // First pass: discover all interfaces/classes implementing `Leopotam.Ecs.IEcsSystem`,
        // all `IEcsAutoReset<T>` component structs, and `EcsFilter` field templates across all
        // staged non-system assemblies.
        var typeEntries = new List<(string Asm, string FullName, bool IsInterface, bool IsGeneric, string? BaseFull, List<string> Interfaces, List<OdinTypeExpr> FilterFieldExprs)>();
        var ecsInterfaces = new HashSet<string>(StringComparer.Ordinal) { "Leopotam.Ecs.IEcsSystem" };

        static string? ResolveEntityFullName(MetadataReader r, EntityHandle handle)
        {
            if (handle.IsNil) return null;
            if (handle.Kind == HandleKind.TypeDefinition)
                return GetFullTypeName(r, (TypeDefinitionHandle)handle);
            if (handle.Kind == HandleKind.TypeReference)
                return GetFullTypeRefName(r, (TypeReferenceHandle)handle);
            return null;
        }

        foreach (string dllPath in scanDlls)
        {
            try
            {
                using var fs = File.OpenRead(dllPath);
                using var pe = new PEReader(fs);
                if (!pe.HasMetadata) continue;
                var reader = pe.GetMetadataReader();
                string asmName = reader.IsAssembly
                    ? reader.GetString(reader.GetAssemblyDefinition().Name)
                    : Path.GetFileNameWithoutExtension(dllPath);
                var provider = new OdinSignatureTypeProvider(asmName, definedTypesByAsm, enumTypes, structTypes);

                foreach (var tdHandle in reader.TypeDefinitions)
                {
                    var td = reader.GetTypeDefinition(tdHandle);
                    string fullName = GetFullTypeName(reader, tdHandle);
                    if (string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                        continue;

                    bool isInterface = (td.Attributes & TypeAttributes.Interface) != 0;
                    bool isGeneric = td.GetGenericParameters().Count > 0;
                    string? baseFull = ResolveEntityFullName(reader, td.BaseType);
                    if (baseFull == null && !td.BaseType.IsNil && td.BaseType.Kind == HandleKind.TypeSpecification)
                    {
                        try
                        {
                            var baseExpr = reader.GetTypeSpecification((TypeSpecificationHandle)td.BaseType)
                                .DecodeSignature(provider, null);
                            baseFull = baseExpr?.GenericDef?.Concrete?.FullName;
                        }
                        catch { }
                    }
                    var ifaces = new List<string>();
                    bool isAutoReset = false;
                    foreach (var implHandle in td.GetInterfaceImplementations())
                    {
                        var impl = reader.GetInterfaceImplementation(implHandle);
                        if (impl.Interface.Kind == HandleKind.TypeSpecification)
                        {
                            try
                            {
                                var specExpr = reader.GetTypeSpecification((TypeSpecificationHandle)impl.Interface)
                                    .DecodeSignature(provider, null);
                                string? defFull = specExpr?.GenericDef?.Concrete?.FullName;
                                if (!string.IsNullOrEmpty(defFull))
                                {
                                    ifaces.Add(defFull);
                                    if (defFull == "Leopotam.Ecs.IEcsAutoReset`1")
                                        isAutoReset = true;
                                }
                            }
                            catch { }
                        }
                        else
                        {
                            string? ifaceFull = ResolveEntityFullName(reader, impl.Interface);
                            if (!string.IsNullOrEmpty(ifaceFull))
                                ifaces.Add(ifaceFull);
                        }
                    }

                    if (isAutoReset && !isGeneric && matched.Add((asmName, fullName)))
                    {
                        preservedTypes.Add(new ScannedPluginType { Assembly = asmName, FullName = fullName });
                    }

                    var filterFields = new List<OdinTypeExpr>();
                    if (!isInterface)
                    {
                        foreach (var fHandle in td.GetFields())
                        {
                            try
                            {
                                var fd = reader.GetFieldDefinition(fHandle);
                                if ((fd.Attributes & FieldAttributes.Static) != 0)
                                    continue;
                                var fExpr = fd.DecodeSignature(provider, null);
                                string? fDef = fExpr?.GenericDef?.Concrete?.FullName;
                                if (!string.IsNullOrEmpty(fDef) && fDef.StartsWith("Leopotam.Ecs.EcsFilter", StringComparison.Ordinal))
                                    filterFields.Add(fExpr!);
                            }
                            catch { }
                        }
                    }

                    typeEntries.Add((asmName, fullName, isInterface, isGeneric, baseFull, ifaces, filterFields));
                }
            }
            catch
            {
                // Skip unreadable DLLs cleanly.
            }
        }

        bool ifaceChanged = true;
        while (ifaceChanged)
        {
            ifaceChanged = false;
            foreach (var e in typeEntries)
            {
                if (!e.IsInterface) continue;
                foreach (string iface in e.Interfaces)
                {
                    if (ecsInterfaces.Contains(iface) && ecsInterfaces.Add(e.FullName))
                    {
                        ifaceChanged = true;
                        break;
                    }
                }
            }
        }

        var ecsSystemFullNames = new HashSet<string>(StringComparer.Ordinal);
        var ecsSystemKeys = new HashSet<(string Asm, string FullName)>();
        var genericSystemFilterTemplates = new Dictionary<(string Asm, string FullName), List<OdinTypeExpr>>();

        bool sysChanged = true;
        while (sysChanged)
        {
            sysChanged = false;
            foreach (var e in typeEntries)
            {
                if (e.IsInterface) continue;
                bool implements = false;
                if (!string.IsNullOrEmpty(e.BaseFull) && ecsSystemFullNames.Contains(e.BaseFull))
                    implements = true;
                else
                {
                    foreach (string iface in e.Interfaces)
                    {
                        if (ecsInterfaces.Contains(iface))
                        {
                            implements = true;
                            break;
                        }
                    }
                }
                if (implements && ecsSystemKeys.Add((e.Asm, e.FullName)))
                {
                    ecsSystemFullNames.Add(e.FullName);
                    sysChanged = true;
                    if (e.IsGeneric && e.FilterFieldExprs.Count > 0)
                        genericSystemFilterTemplates[(e.Asm, e.FullName)] = e.FilterFieldExprs;
                    if (!e.IsGeneric && matched.Add((e.Asm, e.FullName)))
                        preservedTypes.Add(new ScannedPluginType { Assembly = e.Asm, FullName = e.FullName });
                }
            }
        }

        var emittedDyn = new HashSet<(string Asm, string TypeName)>();
        void EmitDynamic(string asm, string clrTypeName)
        {
            if (!string.IsNullOrEmpty(asm) && !string.IsNullOrEmpty(clrTypeName) && emittedDyn.Add((asm, clrTypeName)))
            {
                dynamicDeps.Add(new ScannedPluginType { Assembly = asm, FullName = clrTypeName });
            }
        }

        // Emit closed EcsFilter<...> fields directly declared on concrete non-generic IEcsSystem
        // types (a field whose only accessed methods live on non-generic `EcsFilter`, such as
        // `IsEmpty()` or `GetEntitiesCount()`, never produces a `TypeSpecification` row).
        foreach (var e in typeEntries)
        {
            if (e.IsGeneric || e.FilterFieldExprs.Count == 0 || !ecsSystemKeys.Contains((e.Asm, e.FullName)))
                continue;
            foreach (var fExpr in e.FilterFieldExprs)
            {
                if (TryFormatClosedClrType(fExpr, out string fAsm, out string fClr))
                    EmitDynamic(fAsm, fClr);
            }
        }

        // Second pass: scan closed generic `TypeSpecification`s (all `EcsFilter<...>`,
        // `EcsFilter<...>.Exclude<...>`, `RemoveOneFrame<T>`, and closed generic `IEcsSystem`s)
        // and `MethodSpecification`s (`EcsSystems.OneFrame<T>()`).
        foreach (string dllPath in scanDlls)
        {
            try
            {
                using var fs = File.OpenRead(dllPath);
                using var pe = new PEReader(fs);
                if (!pe.HasMetadata) continue;
                var reader = pe.GetMetadataReader();
                string asmName = reader.IsAssembly
                    ? reader.GetString(reader.GetAssemblyDefinition().Name)
                    : Path.GetFileNameWithoutExtension(dllPath);
                var provider = new OdinSignatureTypeProvider(asmName, definedTypesByAsm, enumTypes, structTypes);

                for (int row = 1, count = reader.GetTableRowCount(TableIndex.TypeSpec); row <= count; row++)
                {
                    try
                    {
                        var ts = reader.GetTypeSpecification(MetadataTokens.TypeSpecificationHandle(row));
                        var expr = ts.DecodeSignature(provider, null);
                        if (expr?.GenericDef?.Concrete is not { } gdef || expr.GenericArgs is not { Length: > 0 })
                            continue;
                        if (!TryFormatClosedClrType(expr, out string defAsm, out string closedClr))
                            continue;

                        bool isEcsFilterOrOneFrame = defAsm.Equals(ecsCanonicalAsm, StringComparison.OrdinalIgnoreCase)
                            && (gdef.FullName.StartsWith("Leopotam.Ecs.EcsFilter", StringComparison.Ordinal)
                                || gdef.FullName == "Leopotam.Ecs.RemoveOneFrame`1");
                        if (isEcsFilterOrOneFrame)
                        {
                            EmitDynamic(defAsm, closedClr);
                        }
                        else if (ecsSystemKeys.Contains((defAsm, gdef.FullName)))
                        {
                            EmitDynamic(defAsm, closedClr);
                            if (genericSystemFilterTemplates.TryGetValue((defAsm, gdef.FullName), out var filterTemplates))
                            {
                                foreach (var tmpl in filterTemplates)
                                {
                                    var closedFilter = SubstituteGenericParams(tmpl, expr.GenericArgs);
                                    if (TryFormatClosedClrType(closedFilter, out string fAsm, out string fClr))
                                        EmitDynamic(fAsm, fClr);
                                }
                            }
                        }
                    }
                    catch { }
                }

                for (int row = 1, count = reader.GetTableRowCount(TableIndex.MethodSpec); row <= count; row++)
                {
                    try
                    {
                        var ms = reader.GetMethodSpecification(MetadataTokens.MethodSpecificationHandle(row));
                        string? methodName = null;
                        string? parentType = null;
                        if (ms.Method.Kind == HandleKind.MemberReference)
                        {
                            var mr = reader.GetMemberReference((MemberReferenceHandle)ms.Method);
                            methodName = reader.GetString(mr.Name);
                            parentType = ResolveEntityFullName(reader, mr.Parent);
                        }
                        else if (ms.Method.Kind == HandleKind.MethodDefinition)
                        {
                            var md = reader.GetMethodDefinition((MethodDefinitionHandle)ms.Method);
                            methodName = reader.GetString(md.Name);
                            parentType = GetFullTypeName(reader, md.GetDeclaringType());
                        }
                        if (methodName != "OneFrame" || parentType != "Leopotam.Ecs.EcsSystems")
                            continue;

                        var typeArgs = ms.DecodeSignature(provider, null);
                        if (typeArgs.Length == 1 && TryFormatClosedClrType(typeArgs[0], out string argAsm, out string argClr))
                        {
                            string argSpec = $"{argClr}, {argAsm}";
                            if (ecsDefinedTypes.Contains("Leopotam.Ecs.RemoveOneFrame`1"))
                                EmitDynamic(ecsCanonicalAsm, $"Leopotam.Ecs.RemoveOneFrame`1[[{argSpec}]]");
                            if (ecsDefinedTypes.Contains("Leopotam.Ecs.EcsFilter`1"))
                                EmitDynamic(ecsCanonicalAsm, $"Leopotam.Ecs.EcsFilter`1[[{argSpec}]]");
                        }
                    }
                    catch { }
                }
            }
            catch
            {
                // Skip unreadable DLLs cleanly.
            }
        }
    }

    static void CollectSameAssemblyReachableFieldAndPropertyTypes(
        List<string> playerNonSystemDlls,
        Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> definedTypesByAsm,
        HashSet<(string Assembly, string FullName)> enumTypes,
        HashSet<(string Assembly, string FullName)> structTypes,
        List<(string Assembly, string FullName, string SimpleName, bool Concrete, bool FromPluginDll, string? BaseFull, string? BaseSimple)> unityEntries,
        HashSet<(string Assembly, string FullName)> matched,
        HashSet<(string Assembly, string FullName)> serializableMatched,
        List<ScannedPluginType> preservedTypes)
    {
        var unityByAsm = new Dictionary<string, HashSet<string>>(StringComparer.OrdinalIgnoreCase);
        foreach (var ue in unityEntries)
        {
            if (!unityByAsm.TryGetValue(ue.Assembly, out var set))
            {
                set = new HashSet<string>(StringComparer.Ordinal);
                unityByAsm[ue.Assembly] = set;
            }
            set.Add(ue.FullName);
        }

        static void CollectExprConcreteTypes(OdinTypeExpr? expr, List<OdinDecodedType> results, int depth = 0)
        {
            if (expr == null || depth > 8) return;
            if (expr.Concrete != null)
            {
                results.Add(expr.Concrete);
                return;
            }
            if (expr.ArrayElement != null)
            {
                CollectExprConcreteTypes(expr.ArrayElement, results, depth + 1);
                return;
            }
            if (expr.GenericArgs != null)
            {
                foreach (var arg in expr.GenericArgs)
                    CollectExprConcreteTypes(arg, results, depth + 1);
            }
        }

        foreach (string dllPath in playerNonSystemDlls)
        {
            try
            {
                using var fs = File.OpenRead(dllPath);
                using var pe = new PEReader(fs);
                if (!pe.HasMetadata) continue;
                var reader = pe.GetMetadataReader();
                string asmName = reader.IsAssembly
                    ? reader.GetString(reader.GetAssemblyDefinition().Name)
                    : Path.GetFileNameWithoutExtension(dllPath);
                if (IsSystemOrUnityEngineAssembly(asmName)
                    || asmName.StartsWith("Unity.", StringComparison.OrdinalIgnoreCase)
                    || asmName.Equals("Assembly-CSharp", StringComparison.OrdinalIgnoreCase)
                    || asmName.Equals("Assembly-CSharp-firstpass", StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }

                var eligibleDefs = new Dictionary<string, TypeDefinitionHandle>(StringComparer.Ordinal);
                var queue = new Queue<string>();
                var visited = new HashSet<string>(StringComparer.Ordinal);
                unityByAsm.TryGetValue(asmName, out var asmUnityTypes);

                foreach (var tdHandle in reader.TypeDefinitions)
                {
                    var td = reader.GetTypeDefinition(tdHandle);
                    string fullName = GetFullTypeName(reader, tdHandle);
                    if (string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                        continue;
                    bool isInterface = (td.Attributes & TypeAttributes.Interface) != 0;
                    bool isGeneric = td.GetGenericParameters().Count > 0;
                    string? baseFull = td.BaseType.IsNil ? null
                        : td.BaseType.Kind == HandleKind.TypeDefinition ? GetFullTypeName(reader, (TypeDefinitionHandle)td.BaseType)
                        : td.BaseType.Kind == HandleKind.TypeReference ? GetFullTypeRefName(reader, (TypeReferenceHandle)td.BaseType)
                        : null;
                    bool isDelegate = baseFull is "System.MulticastDelegate" or "System.Delegate";
                    bool isEnum = enumTypes.Contains((asmName, fullName));
                    if (!isInterface && !isGeneric && !isDelegate && !isEnum)
                        eligibleDefs[fullName] = tdHandle;

                    bool isSeed = (asmUnityTypes != null && asmUnityTypes.Contains(fullName))
                        || matched.Contains((asmName, fullName))
                        || serializableMatched.Contains((asmName, fullName));
                    if (isSeed && eligibleDefs.ContainsKey(fullName) && visited.Add(fullName))
                        queue.Enqueue(fullName);
                }

                if (queue.Count == 0)
                    continue;

                var provider = new OdinSignatureTypeProvider(asmName, definedTypesByAsm, enumTypes, structTypes);
                var found = new List<OdinDecodedType>();

                while (queue.Count > 0)
                {
                    string curName = queue.Dequeue();
                    if (!eligibleDefs.TryGetValue(curName, out var tdHandle))
                        continue;
                    var td = reader.GetTypeDefinition(tdHandle);
                    found.Clear();

                    if (!td.BaseType.IsNil && td.BaseType.Kind == HandleKind.TypeDefinition)
                    {
                        string baseName = GetFullTypeName(reader, (TypeDefinitionHandle)td.BaseType);
                        if (eligibleDefs.ContainsKey(baseName) && visited.Add(baseName))
                        {
                            queue.Enqueue(baseName);
                            if (matched.Add((asmName, baseName)))
                            {
                                preservedTypes.Add(new ScannedPluginType
                                {
                                    Assembly = asmName,
                                    FullName = baseName,
                                });
                            }
                        }
                    }

                    foreach (var fHandle in td.GetFields())
                    {
                        try
                        {
                            var fd = reader.GetFieldDefinition(fHandle);
                            if ((fd.Attributes & FieldAttributes.Static) != 0)
                                continue;
                            CollectExprConcreteTypes(fd.DecodeSignature(provider, null), found);
                        }
                        catch { }
                    }

                    foreach (var pHandle in td.GetProperties())
                    {
                        try
                        {
                            var pd = reader.GetPropertyDefinition(pHandle);
                            var getterHandle = pd.GetAccessors().Getter;
                            if (getterHandle.IsNil) continue;
                            var getter = reader.GetMethodDefinition(getterHandle);
                            if ((getter.Attributes & MethodAttributes.Static) != 0)
                                continue;
                            if ((getter.Attributes & MethodAttributes.MemberAccessMask) != MethodAttributes.Public)
                                continue;
                            var sig = getter.DecodeSignature(provider, null);
                            CollectExprConcreteTypes(sig.ReturnType, found);
                        }
                        catch { }
                    }

                    foreach (var target in found)
                    {
                        if (!target.Assembly.Equals(asmName, StringComparison.OrdinalIgnoreCase))
                            continue;
                        if (!eligibleDefs.ContainsKey(target.FullName))
                            continue;
                        if (visited.Add(target.FullName))
                        {
                            queue.Enqueue(target.FullName);
                            if (matched.Add((asmName, target.FullName)))
                            {
                                preservedTypes.Add(new ScannedPluginType
                                {
                                    Assembly = asmName,
                                    FullName = target.FullName,
                                });
                            }
                        }
                    }
                }
            }
            catch
            {
                // Skip unreadable DLLs cleanly.
            }
        }
    }
}
