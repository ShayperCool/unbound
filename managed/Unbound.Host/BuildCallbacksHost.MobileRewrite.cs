using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using Unbound.Runtime;
using UnityEngine;

namespace Unbound.Host;

public static partial class BuildCallbacksHost
{
    /// <summary>Applies all 11 desktop/mobile Cecil IL compatibility passes (<see cref="ModuleNestedTypes.Repair"/>,
    /// <see cref="GenericConstraints.Relax"/>,
    /// <see cref="AccessChecks.Relax"/>, <see cref="NativeCallbacks.KeepAlive"/>,
    /// <see cref="FrameworkShims.RedirectForPlayer"/>, <see cref="NumberFormatShims.TryRedirectForPlayer"/>,
    /// <see cref="WideFloats.TryWiden"/>, <see cref="LifetimeChecks.TryInstrument"/>,
    /// <see cref="MissingImplementations.Repair"/>, <see cref="GenericInterfaceDelegates.Repair"/>, and
    /// <see cref="GenericRecursionCycleBreaker.Repair"/>) to staged Android and iOS game/plugin assemblies
    /// at build time so standalone mobile builds match desktop IL semantics without shipping Cecil
    /// on device.</summary>
    internal static RewriteMobileAssembliesResponse RewriteMobileAssemblies(RewriteMobileAssembliesRequest request)
    {
        var response = new RewriteMobileAssembliesResponse();
        if (request == null || string.IsNullOrEmpty(request.Directory) || !Directory.Exists(request.Directory))
            return response;

        string prevUnityVersion = ProjectInfo.UnityVersion;
        int rewritten = 0;
        try
        {
            if (!string.IsNullOrEmpty(request.UnityRelease))
                ProjectInfo.UnityVersion = request.UnityRelease;

            string facadeDir = request.FacadeDir ?? "";
            if (!string.IsNullOrEmpty(facadeDir))
                LifetimeChecks.Load(facadeDir);
            else
                LifetimeChecks.Load("");

            bool widenFloats = Unbound.Runtime.Compat.ScriptFloatsWide;
            response.PassesExecuted.AddRange(new[]
            {
                "ModuleNestedTypes",
                "GenericConstraints",
                "AccessChecks",
                "NativeCallbacks",
                "FrameworkShims",
                "NumberFormatShims",
                "WideFloats",
                "LifetimeChecks",
                "MissingImplementations",
                "GenericInterfaceDelegates",
                "GenericRecursionCycleBreaker",
            });

            var pluginSet = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            if (request.PluginDllNames != null)
            {
                foreach (var p in request.PluginDllNames)
                    if (!string.IsNullOrEmpty(p)) pluginSet.Add(p);
            }

            var dirs = new List<string> { request.Directory };
            if (!string.IsNullOrEmpty(facadeDir) && Directory.Exists(facadeDir))
                dirs.Add(facadeDir);
            // Resolve Unbound's own UnityEngine.CoreModule before Unity's reference Managed/Engine
            // directory so module facade type forwarders (e.g. UnityEngine.TextAnchor) resolve to
            // Unbound's definitions rather than Unity's split reference CoreModule.
            string? engineDir = Path.GetDirectoryName(typeof(UnityEngine.Object).Assembly.Location);
            if (!string.IsNullOrEmpty(engineDir) && Directory.Exists(engineDir))
                dirs.Add(engineDir);
            if (request.SearchDirectories != null)
            {
                foreach (var d in request.SearchDirectories)
                    if (!string.IsNullOrEmpty(d) && Directory.Exists(d)) dirs.Add(d);
            }
            string runtimeDir = System.Runtime.InteropServices.RuntimeEnvironment.GetRuntimeDirectory();
            if (!string.IsNullOrEmpty(runtimeDir) && Directory.Exists(runtimeDir))
                dirs.Add(runtimeDir);

            string engineMathFileName = WideFloats.EngineMathAssembly + ".dll";
            bool needsEngineMath = false;

            AccessChecks.SetSearchDirectories(dirs.Distinct(), new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase));
            foreach (string dllPath in Directory.EnumerateFiles(request.Directory, "*.dll", SearchOption.TopDirectoryOnly)
                .OrderBy(p => p, StringComparer.OrdinalIgnoreCase))
            {
                string fileName = Path.GetFileName(dllPath);
                if (string.Equals(fileName, engineMathFileName, StringComparison.OrdinalIgnoreCase))
                    continue;
                try
                {
                    byte[] original = File.ReadAllBytes(dllPath);
                    byte[] updated = ModuleNestedTypes.Repair(original);
                    updated = GenericConstraints.Relax(updated);
                    updated = AccessChecks.Relax(updated);
                    updated = NativeCallbacks.KeepAlive(updated);
                    updated = FrameworkShims.RedirectForPlayer(updated);
                    updated = NumberFormatShims.TryRedirectForPlayer(updated);
                    if (widenFloats)
                        updated = WideFloats.TryWiden(updated);
                    updated = LifetimeChecks.TryInstrument(updated);
                    if (pluginSet.Contains(fileName))
                        updated = MissingImplementations.Repair(updated);
                    updated = GenericInterfaceDelegates.Repair(updated);
                    updated = GenericRecursionCycleBreaker.Repair(updated);

                    if (!ReferenceEquals(updated, original))
                    {
                        File.WriteAllBytes(dllPath, updated);
                        rewritten++;
                    }
                    if (widenFloats && !needsEngineMath && ReferencesAssembly(updated, WideFloats.EngineMathAssembly))
                        needsEngineMath = true;
                }
                catch (Exception e)
                {
                    string platformLabel = string.IsNullOrEmpty(request.Platform) ? "Mobile" : request.Platform;
                    UnityEngine.Debug.LogWarning($"Unbound: {platformLabel} IL compat rewrite skipped for {fileName}: {e.Message}");
                }
            }

            if (needsEngineMath)
            {
                string engineMathPath = Path.Combine(request.Directory, engineMathFileName);
                File.WriteAllBytes(engineMathPath, WideFloats.EngineMathImage());
                response.EngineMathDll = engineMathFileName;
            }

            ScanMobileBootMetadata(request.Directory, pluginSet, response);
        }
        finally
        {
            AccessChecks.ReleaseResolved();
            ProjectInfo.UnityVersion = prevUnityVersion;
        }

        response.Rewritten = rewritten;
        return response;
    }

    static void ScanMobileBootMetadata(
        string directory,
        HashSet<string> pluginSet,
        RewriteMobileAssembliesResponse response)
    {
        var unityObjectTypes = new HashSet<string>(StringComparer.Ordinal)
        {
            "UnityEngine.Object",
            "UnityEngine.Component",
            "UnityEngine.Behaviour",
            "UnityEngine.MonoBehaviour",
            "UnityEngine.ScriptableObject",
            "UnityEngine.StateMachineBehaviour",
        };
        var pluginAssetTypes = new HashSet<string>(StringComparer.Ordinal)
        {
            "UnityEngine.MonoBehaviour",
            "UnityEngine.ScriptableObject",
            "UnityEngine.StateMachineBehaviour",
        };
        var runtimeInitAttrTypes = new HashSet<string>(StringComparer.Ordinal)
        {
            "UnityEngine.RuntimeInitializeOnLoadMethodAttribute",
        };

        // Seed all engine-defined UnityEngine.Object / MonoBehaviour / ScriptableObject /
        // RuntimeInitializeOnLoadMethodAttribute subclasses directly from our UnityEngine assembly
        // so cross-assembly inheritance (e.g. RenderPipelineAsset, TileBase, VolumeComponent) is
        // resolved completely without hardcoding class names.
        foreach (var t in GameDomain.SafeTypes(typeof(UnityEngine.Object).Assembly))
        {
            if (t == null || string.IsNullOrEmpty(t.FullName)) continue;
            if (typeof(UnityEngine.Object).IsAssignableFrom(t))
                unityObjectTypes.Add(t.FullName);
            if (typeof(UnityEngine.MonoBehaviour).IsAssignableFrom(t)
                || typeof(UnityEngine.ScriptableObject).IsAssignableFrom(t))
                pluginAssetTypes.Add(t.FullName);
            if (typeof(UnityEngine.RuntimeInitializeOnLoadMethodAttribute).IsAssignableFrom(t))
                runtimeInitAttrTypes.Add(t.FullName);
        }

        var dllFiles = Directory.EnumerateFiles(directory, "*.dll", SearchOption.TopDirectoryOnly)
            .OrderBy(p => p, StringComparer.OrdinalIgnoreCase)
            .ToList();

        var parsedTypes = new List<(
            string FileName,
            string ClrFullName,
            string Namespace,
            string SimpleName,
            string? BaseClrFullName,
            bool IsAbstract,
            bool IsInterface,
            bool IsNested,
            bool IsGenericDef,
            bool FromPlugin)>();

        foreach (string dllPath in dllFiles)
        {
            string fileName = Path.GetFileName(dllPath);
            bool fromPlugin = pluginSet.Contains(fileName);
            try
            {
                using var fs = File.OpenRead(dllPath);
                using var pe = new PEReader(fs);
                if (!pe.HasMetadata) continue;
                var reader = pe.GetMetadataReader();
                var meta = new MobileAssemblyBootMetadata();
                if (reader.IsAssembly)
                {
                    var asmDef = reader.GetAssemblyDefinition();
                    meta.IdentityName = reader.GetString(asmDef.Name);
                    meta.IdentityVersion = asmDef.Version?.ToString() ?? "";
                    foreach (var attrHandle in asmDef.GetCustomAttributes())
                    {
                        GetCustomAttributeNameAndNamespace(reader, attrHandle, out string? ans, out string? aname);
                        if (ans == "System.Runtime.CompilerServices" && aname == "ReferenceAssemblyAttribute")
                        {
                            meta.IsReferenceAssembly = true;
                            break;
                        }
                    }
                }
                else
                {
                    meta.IdentityName = Path.GetFileNameWithoutExtension(fileName);
                }

                var dllTypes = new List<(string FileName, string ClrFullName, string Namespace, string SimpleName, string? BaseClrFullName, bool IsAbstract, bool IsInterface, bool IsNested, bool IsGenericDef, bool FromPlugin)>();
                foreach (var handle in reader.TypeDefinitions)
                {
                    var td = reader.GetTypeDefinition(handle);
                    string simpleName = reader.GetString(td.Name);
                    if (simpleName == "<Module>") continue;
                    string clrFullName = GetClrFullTypeName(reader, handle);
                    if (string.IsNullOrEmpty(clrFullName)) continue;
                    string? baseClr = td.BaseType.IsNil ? null : ResolveClrBaseTypeName(reader, td.BaseType);
                    bool isAbstract = (td.Attributes & TypeAttributes.Abstract) != 0;
                    bool isInterface = (td.Attributes & TypeAttributes.Interface) != 0;
                    bool isNested = !td.GetDeclaringType().IsNil;
                    bool isGenericDef = HasAnyGenericParameters(reader, handle);
                    string ns = reader.GetString(td.Namespace);
                    dllTypes.Add((fileName, clrFullName, ns, simpleName, baseClr, isAbstract, isInterface, isNested, isGenericDef, fromPlugin));
                }
                // Commit assembly metadata & parsed types only after the entire DLL scanned cleanly
                // so any partial read error leaves the assembly absent and triggers runtime fallback.
                parsedTypes.AddRange(dllTypes);
                response.AssemblyMetadata[fileName] = meta;
            }
            catch
            {
                // Skip non-CLI or unreadable DLLs; runtime falls back dynamically if needed.
            }
        }

        // Fixed-point inheritance closure across all staged assemblies.
        bool changed = true;
        while (changed)
        {
            changed = false;
            for (int i = 0; i < parsedTypes.Count; i++)
            {
                var item = parsedTypes[i];
                if (string.IsNullOrEmpty(item.BaseClrFullName)) continue;
                if (unityObjectTypes.Contains(item.BaseClrFullName) && unityObjectTypes.Add(item.ClrFullName))
                    changed = true;
                if (pluginAssetTypes.Contains(item.BaseClrFullName) && pluginAssetTypes.Add(item.ClrFullName))
                    changed = true;
                if (runtimeInitAttrTypes.Contains(item.BaseClrFullName) && runtimeInitAttrTypes.Add(item.ClrFullName))
                    changed = true;
            }
        }

        // Populate pre-baked plugin script entries.
        for (int i = 0; i < parsedTypes.Count; i++)
        {
            var item = parsedTypes[i];
            if (!item.FromPlugin) continue;
            bool isAsset = pluginAssetTypes.Contains(item.ClrFullName);
            bool isScript = !item.IsAbstract && !item.IsInterface && !item.IsGenericDef
                && unityObjectTypes.Contains(item.ClrFullName);
            if (!isAsset && !isScript) continue;
            if (!response.AssemblyMetadata.TryGetValue(item.FileName, out var meta)) continue;
            long fileId = GameDomain.PluginScriptFileId(item.IsNested ? "" : item.Namespace, item.SimpleName);
            meta.PluginScripts.Add(new MobilePluginScriptMetadata
            {
                FileId = fileId,
                TypeFullName = item.ClrFullName,
                IsScriptClass = isScript,
                IsPluginAsset = isAsset,
                IsNested = item.IsNested,
            });
        }

        // Pass 2: collect all static parameterless non-generic methods carrying
        // [RuntimeInitializeOnLoadMethod] (or any subclass of it).
        bool pass2Clean = true;
        foreach (string dllPath in dllFiles)
        {
            string fileName = Path.GetFileName(dllPath);
            if (response.AssemblyMetadata.TryGetValue(fileName, out var asmMeta) && asmMeta.IsReferenceAssembly)
                continue;
            try
            {
                using var fs = File.OpenRead(dllPath);
                using var pe = new PEReader(fs);
                if (!pe.HasMetadata) continue;
                var reader = pe.GetMetadataReader();
                foreach (var th in reader.TypeDefinitions)
                {
                    var td = reader.GetTypeDefinition(th);
                    if ((td.Attributes & TypeAttributes.Interface) != 0) continue;
                    string rawName = reader.GetString(td.Name);
                    if (rawName == "<Module>") continue;
                    string? baseClr = td.BaseType.IsNil ? null : ResolveClrBaseTypeName(reader, td.BaseType);
                    if (baseClr is "System.Enum" or "System.MulticastDelegate" or "System.Delegate")
                        continue;
                    if (HasAnyGenericParameters(reader, th)) continue;

                    string? cachedTypeFullName = null;
                    foreach (var mh in td.GetMethods())
                    {
                        var md = reader.GetMethodDefinition(mh);
                        var attrs = md.Attributes;
                        if ((attrs & MethodAttributes.Static) == 0) continue;
                        if ((attrs & (MethodAttributes.Abstract | MethodAttributes.SpecialName)) != 0) continue;
                        if (md.GetGenericParameters().Count > 0) continue;
                        var customAttrs = md.GetCustomAttributes();
                        if (customAttrs.Count == 0) continue;

                        bool hasRuntimeInit = false;
                        foreach (var cah in customAttrs)
                        {
                            string? attrFull = GetCustomAttributeClrFullName(reader, cah);
                            if (attrFull != null && runtimeInitAttrTypes.Contains(attrFull))
                            {
                                hasRuntimeInit = true;
                                break;
                            }
                        }
                        if (!hasRuntimeInit) continue;
                        if (!IsParameterlessMethodSignature(reader, md.Signature)) continue;

                        cachedTypeFullName ??= GetClrFullTypeName(reader, th);
                        response.RuntimeInitMethods.Add(new MobileRuntimeInitMethodMetadata
                        {
                            AssemblyFileName = fileName,
                            TypeFullName = cachedTypeFullName,
                            MethodName = reader.GetString(md.Name),
                        });
                    }
                }
            }
            catch
            {
                // Any unreadable non-reference DLL invalidates the pre-baked runtime-init manifest
                // so the runtime falls back cleanly to a full dynamic scan.
                pass2Clean = false;
            }
        }

        if (!pass2Clean)
            response.RuntimeInitMethods.Clear();
        response.HasBootMetadata = pass2Clean;
    }

    static bool HasAnyGenericParameters(MetadataReader reader, TypeDefinitionHandle handle)
    {
        var current = handle;
        while (!current.IsNil)
        {
            var td = reader.GetTypeDefinition(current);
            if (td.GetGenericParameters().Count > 0)
                return true;
            current = td.GetDeclaringType();
        }
        return false;
    }

    static bool IsParameterlessMethodSignature(MetadataReader reader, BlobHandle sigHandle)
    {
        try
        {
            var blob = reader.GetBlobReader(sigHandle);
            if (blob.RemainingBytes < 2) return false;
            byte header = blob.ReadByte();
            // Generic method signature (0x10) prefixes a compressed generic parameter count.
            if ((header & 0x10) != 0)
                _ = blob.ReadCompressedInteger();
            int paramCount = blob.ReadCompressedInteger();
            return paramCount == 0;
        }
        catch
        {
            return false;
        }
    }

    static string GetClrFullTypeName(MetadataReader reader, TypeDefinitionHandle handle)
    {
        var td = reader.GetTypeDefinition(handle);
        string name = reader.GetString(td.Name);
        var declaring = td.GetDeclaringType();
        if (!declaring.IsNil)
            return $"{GetClrFullTypeName(reader, declaring)}+{name}";
        string ns = reader.GetString(td.Namespace);
        return string.IsNullOrEmpty(ns) ? name : $"{ns}.{name}";
    }

    static string GetClrFullTypeRefName(MetadataReader reader, TypeReferenceHandle handle)
    {
        var tr = reader.GetTypeReference(handle);
        string name = reader.GetString(tr.Name);
        if (tr.ResolutionScope.Kind == HandleKind.TypeReference)
            return $"{GetClrFullTypeRefName(reader, (TypeReferenceHandle)tr.ResolutionScope)}+{name}";
        string ns = reader.GetString(tr.Namespace);
        return string.IsNullOrEmpty(ns) ? name : $"{ns}.{name}";
    }

    static string? ResolveClrBaseTypeName(MetadataReader reader, EntityHandle baseType)
    {
        if (baseType.Kind == HandleKind.TypeReference)
            return GetClrFullTypeRefName(reader, (TypeReferenceHandle)baseType);
        if (baseType.Kind == HandleKind.TypeDefinition)
            return GetClrFullTypeName(reader, (TypeDefinitionHandle)baseType);
        if (baseType.Kind == HandleKind.TypeSpecification)
        {
            try
            {
                var ts = reader.GetTypeSpecification((TypeSpecificationHandle)baseType);
                var blob = reader.GetBlobReader(ts.Signature);
                if (blob.RemainingBytes < 3) return null;
                if (blob.ReadSignatureTypeCode() != SignatureTypeCode.GenericTypeInstance)
                    return null;
                byte kind = blob.ReadByte();
                if (kind != 0x12 && kind != 0x11)
                    return null;
                var genericDef = blob.ReadTypeHandle();
                if (genericDef.Kind == HandleKind.TypeReference || genericDef.Kind == HandleKind.TypeDefinition)
                    return ResolveClrBaseTypeName(reader, genericDef);
            }
            catch
            {
                return null;
            }
        }
        return null;
    }

    static string? GetCustomAttributeClrFullName(MetadataReader reader, CustomAttributeHandle handle)
    {
        var ctor = reader.GetCustomAttribute(handle).Constructor;
        if (ctor.Kind == HandleKind.MemberReference)
        {
            var parent = reader.GetMemberReference((MemberReferenceHandle)ctor).Parent;
            return ResolveClrBaseTypeName(reader, parent);
        }
        else if (ctor.Kind == HandleKind.MethodDefinition)
        {
            var decl = reader.GetMethodDefinition((MethodDefinitionHandle)ctor).GetDeclaringType();
            if (!decl.IsNil)
                return GetClrFullTypeName(reader, decl);
        }
        return null;
    }

    static bool ReferencesAssembly(byte[] image, string targetAssemblyName)
    {
        try
        {
            using var pe = new PEReader(new MemoryStream(image, writable: false));
            if (!pe.HasMetadata) return false;
            var reader = pe.GetMetadataReader();
            foreach (var handle in reader.AssemblyReferences)
            {
                var ar = reader.GetAssemblyReference(handle);
                if (string.Equals(reader.GetString(ar.Name), targetAssemblyName, StringComparison.Ordinal))
                    return true;
            }
        }
        catch
        {
            // Ignore malformed PE images.
        }
        return false;
    }
}
