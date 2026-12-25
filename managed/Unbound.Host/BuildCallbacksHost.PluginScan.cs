using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using UnityEngine;

namespace Unbound.Host;

public static partial class BuildCallbacksHost
{
    /// <summary>
    /// Inspects precompiled managed plugin DLLs via <see cref="MetadataReader"/> (without loading
    /// them) to discover concrete <see cref="MonoBehaviour"/> / <see cref="ScriptableObject"/> /
    /// <see cref="Component"/> subclasses so NativeAOT preserves their constructors and lifecycle
    /// methods for runtime <c>AddComponent&lt;T&gt;()</c> and <c>CreateInstance&lt;T&gt;()</c>.
    /// </summary>
    internal static ScanPluginTypesResponse ScanPluginTypes(ScanPluginTypesRequest request)
    {
        var response = new ScanPluginTypesResponse();
        var entries = new List<(string Assembly, string FullName, string SimpleName, bool Concrete, bool FromPluginDll, string? BaseFull, string? BaseSimple)>();
        var knownBases = new HashSet<string>(StringComparer.Ordinal)
        {
            "UnityEngine.MonoBehaviour",
            "UnityEngine.ScriptableObject",
            "UnityEngine.StateMachineBehaviour",
            "UnityEngine.Component",
            "UnityEngine.EventSystems.UIBehaviour",
            "UnityEngine.UI.Graphic",
            "UnityEngine.UI.MaskableGraphic",
            "UnityEngine.UI.Selectable",
            "TMPro.TMP_Text",
            "MonoBehaviour",
            "ScriptableObject",
            "StateMachineBehaviour",
            "UIBehaviour",
        };

        var pluginPathSet = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (string p in request.DllPaths)
        {
            if (!string.IsNullOrWhiteSpace(p))
                pluginPathSet.Add(Path.GetFullPath(p));
        }

        // Scan the union of precompiled plugin DLLs and all staged player DLLs for Unity Object
        // inheritance hierarchies (including generic TypeSpecification bases such as
        // `SingletonMonoBehaviour<T>`) so NativeAOT preserves inherited Unity lifecycle methods
        // (`Awake`, `Start`, `Update`, `OnDestroy`, `OnBeforeSerialize`, etc.) and serialized
        // fields declared on abstract or generic base classes in non-root assemblies.
        var hierarchyScanPaths = new List<string>();
        var seenScanPaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (string dllPath in request.DllPaths)
        {
            if (string.IsNullOrWhiteSpace(dllPath) || !File.Exists(dllPath))
                continue;
            string full = Path.GetFullPath(dllPath);
            if (seenScanPaths.Add(full))
                hierarchyScanPaths.Add(dllPath);
        }
        foreach (string dllPath in request.PreserveScanDllPaths)
        {
            if (string.IsNullOrWhiteSpace(dllPath) || !File.Exists(dllPath))
                continue;
            string full = Path.GetFullPath(dllPath);
            if (seenScanPaths.Add(full))
                hierarchyScanPaths.Add(dllPath);
        }

        var definedTypesByAsm = new Dictionary<string, (string CanonicalAsm, HashSet<string> Types)>(StringComparer.OrdinalIgnoreCase);
        var allSerializableTypes = new HashSet<(string Assembly, string FullName)>();
        var enumTypes = new HashSet<(string Assembly, string FullName)>();
        var structTypes = new HashSet<(string Assembly, string FullName)>();
        var bfCandidateDlls = new List<string>();
        bool hasSirenixSerialization = false;

        foreach (string dllPath in hierarchyScanPaths)
        {
            bool fromPluginDll = pluginPathSet.Contains(Path.GetFullPath(dllPath));
            try
            {
                using var fs = File.OpenRead(dllPath);
                using var pe = new PEReader(fs);
                if (!pe.HasMetadata) continue;
                var reader = pe.GetMetadataReader();
                string asmName = reader.IsAssembly
                    ? reader.GetString(reader.GetAssemblyDefinition().Name)
                    : Path.GetFileNameWithoutExtension(dllPath);

                if (!definedTypesByAsm.TryGetValue(asmName, out var asmTypes))
                {
                    asmTypes = (asmName, new HashSet<string>(StringComparer.Ordinal));
                    definedTypesByAsm[asmName] = asmTypes;
                }
                if (asmName.Equals("Sirenix.Serialization", StringComparison.OrdinalIgnoreCase))
                    hasSirenixSerialization = true;

                foreach (var handle in reader.TypeDefinitions)
                {
                    var td = reader.GetTypeDefinition(handle);
                    string rawName = reader.GetString(td.Name);
                    if (rawName == "<Module>" || rawName.Contains('<'))
                        continue;
                    string fullName = GetFullTypeName(reader, handle);
                    if (string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                        continue;
                    asmTypes.Types.Add(fullName);
#pragma warning disable SYSLIB0050 // Detecting [Serializable] metadata for Unity/BinaryFormatter parity.
                    if (!IsSystemOrUnityEngineAssembly(asmName)
                        && (td.Attributes & TypeAttributes.Interface) == 0
                        && (td.Attributes & TypeAttributes.Serializable) != 0
                        && !fullName.Contains('`'))
                    {
                        allSerializableTypes.Add((asmName, fullName));
                    }
#pragma warning restore SYSLIB0050
                    if (td.BaseType.IsNil) continue;
                    string simpleName = rawName;
                    bool isAbstract = (td.Attributes & TypeAttributes.Abstract) != 0
                        || (td.Attributes & TypeAttributes.Interface) != 0;
                    if (ResolveBaseTypeName(reader, td.BaseType, out string? baseFull, out string? baseSimple)
                        && !string.IsNullOrEmpty(baseFull))
                    {
                        if (baseFull == "System.Enum")
                            enumTypes.Add((asmName, fullName));
                        else if (baseFull == "System.ValueType")
                            structTypes.Add((asmName, fullName));
                        entries.Add((asmName, fullName, simpleName, !isAbstract, fromPluginDll, baseFull, baseSimple));
                    }
                }
            }
            catch
            {
                // Skip native or non-CLI DLLs cleanly.
            }
        }

        var matched = new HashSet<(string Assembly, string FullName)>();
        var unityEntries = new List<(string Assembly, string FullName, string SimpleName, bool Concrete, bool FromPluginDll, string? BaseFull, string? BaseSimple)>();
        var unityEntrySeen = new HashSet<(string Assembly, string FullName)>();
        bool changed = true;
        while (changed)
        {
            changed = false;
            foreach (var e in entries)
            {
                bool inherits = (e.BaseFull != null && knownBases.Contains(e.BaseFull))
                    || (e.BaseSimple != null && knownBases.Contains(e.BaseSimple));
                if (!inherits) continue;
                if (knownBases.Add(e.FullName)) changed = true;
                if (unityEntrySeen.Add((e.Assembly, e.FullName)))
                    unityEntries.Add(e);
                if (e.FromPluginDll && e.Concrete && matched.Add((e.Assembly, e.FullName)))
                {
                    response.Types.Add(new ScannedPluginType
                    {
                        Assembly = e.Assembly,
                        FullName = e.FullName,
                    });
                }
            }
        }

        // Preserve any Unity Object base class (including abstract and open generic definitions
        // such as `SingletonMonoBehaviour`1` or `SerializedMonoBehaviour`) that is inherited by at
        // least one Unity subclass across the staged player/plugin assemblies, because preserving
        // only the derived concrete type in ILC XML does not retain un-overridden lifecycle
        // methods (`Awake`, `OnDestroy`, `OnEnable`, etc.) declared on the base class.
        var inheritedBaseFullNames = new HashSet<string>(StringComparer.Ordinal);
        foreach (var e in unityEntries)
        {
            if (!string.IsNullOrEmpty(e.BaseFull)) inheritedBaseFullNames.Add(e.BaseFull);
        }
        foreach (var e in unityEntries)
        {
            if (inheritedBaseFullNames.Contains(e.FullName)
                && matched.Add((e.Assembly, e.FullName)))
            {
                response.Types.Add(new ScannedPluginType
                {
                    Assembly = e.Assembly,
                    FullName = e.FullName,
                });
            }
        }

        // Also scan player/plugin assemblies for Unity linker preservation attributes
        // (`[Preserve]`, `[RuntimeInitializeOnLoadMethod]`, `[assembly: AlwaysLinkAssembly]`,
        // `[assembly: Preserve]`), `[System.Runtime.InteropServices.Guid]`-indexed reflection types,
        // and static ECMA-335 assembly references (for `Assembly.GetReferencedAssemblies()` on
        // NativeAOT).
        var preservePaths = request.PreserveScanDllPaths.Count > 0
            ? request.PreserveScanDllPaths
            : request.DllPaths;
        var rootAsmSet = new HashSet<string>(StringComparer.Ordinal);
        var initAsmSet = new HashSet<string>(StringComparer.Ordinal);
        var serializableMatched = new HashSet<(string, string)>();
        var serializableBaseCandidatesByFullName = new Dictionary<string, List<(string Assembly, string FullName, string? BaseFull)>>(StringComparer.Ordinal);
        var pendingSerializableBases = new Queue<string>();
        var preservedAbstractBases = new HashSet<string>(StringComparer.Ordinal);
        var abstractBaseNames = new HashSet<string>(StringComparer.Ordinal);
        foreach (var e in entries)
        {
            if (!e.Concrete && !string.IsNullOrEmpty(e.FullName)
                && !e.FullName.Contains('`')
                && !e.FullName.StartsWith("System.", StringComparison.Ordinal)
                && !e.FullName.StartsWith("UnityEngine.", StringComparison.Ordinal)
                && !e.FullName.StartsWith("UnityEditor.", StringComparison.Ordinal))
            {
                abstractBaseNames.Add(e.FullName);
            }
        }
        var typeBaseByKey = new Dictionary<(string Assembly, string FullName), string>(entries.Count);
        foreach (var e in entries)
        {
            if (!string.IsNullOrEmpty(e.BaseFull))
                typeBaseByKey[(e.Assembly, e.FullName)] = e.BaseFull;
        }
        var playerNonSystemDlls = new List<string>();
        foreach (string dllPath in preservePaths)
        {
            if (string.IsNullOrWhiteSpace(dllPath) || !File.Exists(dllPath))
                continue;
            try
            {
                using var fs = File.OpenRead(dllPath);
                using var pe = new PEReader(fs);
                if (!pe.HasMetadata) continue;
                var reader = pe.GetMetadataReader();
                string asmName = reader.IsAssembly
                    ? reader.GetString(reader.GetAssemblyDefinition().Name)
                    : Path.GetFileNameWithoutExtension(dllPath);

                if (reader.IsAssembly && !response.AssemblyReferences.ContainsKey(asmName))
                {
                    var refs = new List<string>();
                    var seenRefs = new HashSet<string>(StringComparer.Ordinal);
                    foreach (var refHandle in reader.AssemblyReferences)
                    {
                        string refFull = reader.GetAssemblyReference(refHandle).GetAssemblyName().FullName;
                        if (!string.IsNullOrEmpty(refFull) && seenRefs.Add(refFull))
                            refs.Add(refFull);
                    }
                    response.AssemblyReferences[asmName] = refs;
                }

                bool asmAlwaysLink = false;
                bool asmPreserve = false;
                if (reader.IsAssembly)
                {
                    foreach (var attrHandle in reader.GetAssemblyDefinition().GetCustomAttributes())
                    {
                        string? attrName = GetCustomAttributeSimpleName(reader, attrHandle);
                        if (attrName == "AlwaysLinkAssemblyAttribute")
                            asmAlwaysLink = true;
                        else if (attrName == "PreserveAttribute")
                            asmPreserve = true;
                    }
                }

                int preservedInAsm = 0;
                bool fromPluginDll = pluginPathSet.Contains(Path.GetFullPath(dllPath));
                bool scanSerializableInAsm = !IsSystemOrUnityEngineAssembly(asmName);
                foreach (var handle in reader.TypeDefinitions)
                {
                    var td = reader.GetTypeDefinition(handle);
                    string rawName = reader.GetString(td.Name);
                    if (rawName == "<Module>" || rawName.Contains('<'))
                        continue;
                    string fullName = GetFullTypeName(reader, handle);
                    if (string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                        continue;

                    bool isInterface = (td.Attributes & TypeAttributes.Interface) != 0;
                    bool isConcreteType = (td.Attributes & (TypeAttributes.Abstract | TypeAttributes.Interface)) == 0;
                    bool preserveType = HasUnityPreserveAttribute(reader, td.GetCustomAttributes(), out bool hasInit);
                    bool hasExplicitPreserve = preserveType;
                    if (!preserveType && isConcreteType && HasInteropGuidAttribute(reader, td.GetCustomAttributes()))
                        preserveType = true;
                    if (!preserveType || !hasInit)
                    {
                        foreach (var m in td.GetMethods())
                        {
                            if (HasUnityPreserveAttribute(reader, reader.GetMethodDefinition(m).GetCustomAttributes(), out bool mInit))
                                preserveType = true;
                            if (mInit) hasInit = true;
                            if (preserveType && hasInit) break;
                        }
                    }
                    if (!preserveType)
                    {
                        foreach (var f in td.GetFields())
                        {
                            if (HasUnityPreserveAttribute(reader, reader.GetFieldDefinition(f).GetCustomAttributes(), out _))
                            {
                                preserveType = true;
                                break;
                            }
                        }
                    }
                    if (!preserveType)
                    {
                        foreach (var p in td.GetProperties())
                        {
                            if (HasUnityPreserveAttribute(reader, reader.GetPropertyDefinition(p).GetCustomAttributes(), out _))
                            {
                                preserveType = true;
                                break;
                            }
                        }
                    }
                    if (!preserveType)
                    {
                        foreach (var ev in td.GetEvents())
                        {
                            if (HasUnityPreserveAttribute(reader, reader.GetEventDefinition(ev).GetCustomAttributes(), out _))
                            {
                                preserveType = true;
                                break;
                            }
                        }
                    }

                    if (hasInit && initAsmSet.Add(asmName))
                        response.InitializerAssemblies.Add(asmName);

                    typeBaseByKey.TryGetValue((asmName, fullName), out string? directBase);

                    if (hasExplicitPreserve && isConcreteType
                        && directBase != null
                        && abstractBaseNames.Contains(directBase))
                    {
                        preservedAbstractBases.Add(directBase);
                    }

                    if (preserveType)
                    {
                        preservedInAsm++;
                        if (matched.Add((asmName, fullName)))
                        {
                            response.Types.Add(new ScannedPluginType
                            {
                                Assembly = asmName,
                                FullName = fullName,
                            });
                        }
                    }
#pragma warning disable SYSLIB0050 // Detecting [Serializable] metadata for Unity/BinaryFormatter parity.
                    if (scanSerializableInAsm
                        && !isInterface
                        && !IsExcludedSerializableBase(directBase))
                    {
                        // Unity's serializer walks every ancestor class of a [Serializable] type
                        // (including non-[Serializable], abstract, and generic base classes such as
                        // `ObiNativeList<T>` or `SerializableDictionary<K,V>` in helper asmdefs or
                        // plugin DLLs), so index all candidate base classes and preserve only the
                        // ancestor chains actually inherited by compiled player [Serializable] types.
                        if (!serializableBaseCandidatesByFullName.TryGetValue(fullName, out var baseCandidates))
                        {
                            baseCandidates = new List<(string Assembly, string FullName, string? BaseFull)>();
                            serializableBaseCandidatesByFullName[fullName] = baseCandidates;
                        }
                        baseCandidates.Add((asmName, fullName, directBase));

                        if (!fromPluginDll
                            && (td.Attributes & TypeAttributes.Serializable) != 0
                            && !string.IsNullOrEmpty(directBase))
                        {
                            pendingSerializableBases.Enqueue(directBase);
                        }
                    }
#pragma warning restore SYSLIB0050
                }

                if ((asmPreserve || (asmAlwaysLink && preservedInAsm == 0)) && rootAsmSet.Add(asmName))
                    response.RootAssemblies.Add(asmName);

                if (!fromPluginDll && !IsSystemOrUnityEngineAssembly(asmName))
                {
                    playerNonSystemDlls.Add(dllPath);
                    if (ReferencesBinaryFormatter(reader))
                        bfCandidateDlls.Add(dllPath);
                }

                // Scan IL user string literals (`#US` heap) for assembly-qualified type names
                // (`"Namespace.Type, TargetAssembly"`) that match an actual TypeDefinition in a
                // staged player/plugin assembly (e.g. SDK module discovery via `Type.GetType(...)`),
                // so NativeAOT retains reflection metadata for static-only or dynamically probed types.
                int usHeapSize = reader.GetHeapSize(HeapIndex.UserString);
                if (usHeapSize > 1)
                {
                    for (var usHandle = MetadataTokens.UserStringHandle(1);
                         !usHandle.IsNil;
                         usHandle = reader.GetNextHandle(usHandle))
                    {
                        string literal = reader.GetUserString(usHandle);
                        if (TryMatchAssemblyQualifiedTypeLiteral(literal, definedTypesByAsm, out string targetAsm, out string targetType)
                            && matched.Add((targetAsm, targetType)))
                        {
                            response.Types.Add(new ScannedPluginType
                            {
                                Assembly = targetAsm,
                                FullName = targetType,
                            });
                        }
                    }
                }
            }
            catch
            {
                // Skip native or non-CLI DLLs cleanly.
            }
        }

        // Preserve ancestor base classes (including non-[Serializable], abstract, and generic
        // bases in helper asmdefs or precompiled plugin DLLs) inherited by compiled player
        // [Serializable] types so inherited serialized fields retain metadata under NativeAOT,
        // without rooting unrelated third-party SDK plugin types.
        var visitedSerializableBases = new HashSet<string>(StringComparer.Ordinal);
        while (pendingSerializableBases.Count > 0)
        {
            string baseName = pendingSerializableBases.Dequeue();
            if (!visitedSerializableBases.Add(baseName))
                continue;
            if (serializableBaseCandidatesByFullName.TryGetValue(baseName, out var baseCandidates))
            {
                foreach (var baseInfo in baseCandidates)
                {
                    if (!matched.Contains((baseInfo.Assembly, baseInfo.FullName))
                        && serializableMatched.Add((baseInfo.Assembly, baseInfo.FullName)))
                    {
                        response.SerializableTypes.Add(new ScannedPluginType
                        {
                            Assembly = baseInfo.Assembly,
                            FullName = baseInfo.FullName,
                        });
                    }
                    if (!string.IsNullOrEmpty(baseInfo.BaseFull)
                        && !IsExcludedSerializableBase(baseInfo.BaseFull))
                    {
                        pendingSerializableBases.Enqueue(baseInfo.BaseFull);
                    }
                }
            }
        }

        // Preserve fields of Unity Job structs (`IJob`, `IJobParallelFor`, `IJobFor`,
        // `IJobParallelForTransform`, and any `[JobProducerType]` interface), `[NativeContainer]`
        // structs (e.g. `NativeQueue<T>.ParallelWriter`), structs with Job/NativeContainer field
        // attributes (`[NativeSetThreadIndex]`, `[DeallocateOnJobCompletion]`, etc.), and all
        // transitively embedded plain value-type structs across staged assemblies (including
        // `Unity.Collections`, `Unity.Mathematics`, and `Unity.Jobs`). Under NativeAOT, both
        // `JobLayout.Scan` (thread-index patching, min/max range restriction, deferred buffers,
        // deallocation on completion) and `UnsafeUtility.ComputeSizeOfNoDynamicCode` require
        // complete instance-field reflection metadata on these structs.
        CollectJobAndNativeContainerStructs(
            preservePaths,
            definedTypesByAsm,
            structTypes,
            matched,
            serializableMatched,
            response.SerializableTypes);

        // When any compiled player assembly references BinaryFormatter, extract closed
        // `System.Collections.Generic.List<T>` roots where `T` is a `[Serializable]`
        // non-UnityEngine.Object type (TypeSpecs from assemblies referencing BinaryFormatter,
        // plus [Serializable] field signatures across all compiled player assemblies so
        // asmdef-split model assemblies are covered too).
        if (bfCandidateDlls.Count > 0)
        {
            var unityObjKeySet = new HashSet<(string, string)>();
            foreach (var ue in unityEntries)
                unityObjKeySet.Add((ue.Assembly, ue.FullName));
            var bfRdSet = new HashSet<string>(StringComparer.Ordinal);
            var bfCandidateSet = new HashSet<string>(bfCandidateDlls, StringComparer.Ordinal);
            foreach (string playerDllPath in playerNonSystemDlls)
            {
                try
                {
                    using var fs = File.OpenRead(playerDllPath);
                    using var pe = new PEReader(fs);
                    if (!pe.HasMetadata) continue;
                    var reader = pe.GetMetadataReader();
                    string asmName = reader.IsAssembly
                        ? reader.GetString(reader.GetAssemblyDefinition().Name)
                        : Path.GetFileNameWithoutExtension(playerDllPath);
                    bool scanTypeSpecs = bfCandidateSet.Contains(playerDllPath);
                    CollectBinaryFormatterListRdTypes(reader, asmName, scanTypeSpecs, allSerializableTypes, unityObjKeySet, bfRdSet, response.BinaryFormatterRdTypes);
                }
                catch
                {
                    // Skip unreadable DLLs cleanly.
                }
            }
        }

        // When `Sirenix.Serialization` (Odin Serializer) is staged in the project, scan compiled
        // player assemblies for closed generic collections and Odin-serialized enum/struct types so
        // NativeAOT generates metadata & code for `DictionaryFormatter<K,V>`, `EnumSerializer<E>`,
        // `ListFormatter<T>`, etc. that Odin instantiates via `MakeGenericType` at runtime.
        if (hasSirenixSerialization
            && definedTypesByAsm.TryGetValue("Sirenix.Serialization", out var sirenixAsmInfo))
        {
            var odinBaseSet = new HashSet<string>(StringComparer.Ordinal)
            {
                "Sirenix.OdinInspector.SerializedMonoBehaviour",
                "Sirenix.OdinInspector.SerializedScriptableObject",
                "Sirenix.OdinInspector.SerializedBehaviour",
                "Sirenix.OdinInspector.SerializedComponent",
            };
            bool odinChanged = true;
            while (odinChanged)
            {
                odinChanged = false;
                foreach (var e in entries)
                {
                    if (e.BaseFull != null && odinBaseSet.Contains(e.BaseFull) && odinBaseSet.Add(e.FullName))
                        odinChanged = true;
                }
            }

            // First pass: collect field & generic-base templates for user-defined generic types
            // across all staged non-System/non-Unity assemblies so closed instantiations (e.g.
            // `SerializableDictionary<MyEnum, MyRef>` with field `List<TKey> keysList`) expand
            // their parameterized collection fields for Odin NativeAOT rooting.
            var genericTemplates = new Dictionary<(string Assembly, string FullName), List<OdinTypeExpr>>();
            foreach (string dllPath in preservePaths)
            {
                if (string.IsNullOrWhiteSpace(dllPath) || !File.Exists(dllPath))
                    continue;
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
                        || asmName.StartsWith("Sirenix.", StringComparison.OrdinalIgnoreCase))
                    {
                        continue;
                    }
                    CollectOdinGenericTypeTemplates(
                        reader,
                        asmName,
                        definedTypesByAsm,
                        enumTypes,
                        structTypes,
                        genericTemplates);
                }
                catch
                {
                    // Skip unreadable DLLs cleanly.
                }
            }

            var odinRdSet = new HashSet<string>(StringComparer.Ordinal);
            var expandedGenericInsts = new HashSet<string>(StringComparer.Ordinal);
            foreach (string playerDllPath in playerNonSystemDlls)
            {
                try
                {
                    using var fs = File.OpenRead(playerDllPath);
                    using var pe = new PEReader(fs);
                    if (!pe.HasMetadata) continue;
                    var reader = pe.GetMetadataReader();
                    string asmName = reader.IsAssembly
                        ? reader.GetString(reader.GetAssemblyDefinition().Name)
                        : Path.GetFileNameWithoutExtension(playerDllPath);
                    if (asmName.StartsWith("Sirenix.", StringComparison.OrdinalIgnoreCase))
                        continue;
                    CollectOdinSerializerRdTypes(
                        reader,
                        asmName,
                        sirenixAsmInfo.Types,
                        definedTypesByAsm,
                        enumTypes,
                        structTypes,
                        odinBaseSet,
                        genericTemplates,
                        expandedGenericInsts,
                        odinRdSet,
                        response.OdinSerializerRdTypes);
                }
                catch
                {
                    // Skip unreadable DLLs cleanly.
                }
            }
        }

        // Expand Unity link.xml wildcard type patterns (`Namespace.*`, `Prefix*`) against the
        // assembly's defined types because .NET NativeAOT `TrimmerRootDescriptor` only treats bare
        // `*` as a wildcard and ignores partial glob patterns (e.g. `Facebook.Unity.IOS.*`).
        if (request.LinkXmlWildcards is { Count: > 0 })
        {
            foreach (var kv in request.LinkXmlWildcards)
            {
                if (!definedTypesByAsm.TryGetValue(kv.Key, out var asmInfo) || kv.Value is not { Count: > 0 })
                    continue;
                var patMap = new Dictionary<string, List<string>>(StringComparer.Ordinal);
                foreach (string rawPat in kv.Value)
                {
                    if (string.IsNullOrEmpty(rawPat) || rawPat == "*")
                        continue;
                    string normPat = rawPat.Replace('/', '+');
                    var hits = new List<string>();
                    foreach (string ty in asmInfo.Types)
                    {
                        if (string.IsNullOrEmpty(ty) || ty.Contains('<'))
                            continue;
                        string normTy = ty.Replace('/', '+');
                        if (MatchesSimpleWildcard(normTy, normPat))
                            hits.Add(normTy);
                    }
                    hits.Sort(StringComparer.Ordinal);
                    patMap[rawPat] = hits;
                }
                if (patMap.Count > 0)
                    response.ExpandedLinkXmlTypes[kv.Key] = patMap;
            }
        }

        // Preserve sibling concrete subclasses of non-system, non-Unity, non-generic abstract base
        // classes where at least one concrete subclass is explicitly marked `[Preserve]` (e.g.
        // reflection-discovered AOT registration or serializer converter hierarchies).
        if (preservedAbstractBases.Count > 0)
        {
            foreach (var e in entries)
            {
                if (e.Concrete && !string.IsNullOrEmpty(e.BaseFull)
                    && preservedAbstractBases.Contains(e.BaseFull)
                    && matched.Add((e.Assembly, e.FullName)))
                {
                    response.Types.Add(new ScannedPluginType
                    {
                        Assembly = e.Assembly,
                        FullName = e.FullName,
                    });
                }
            }
        }

        // Preserve closed-generic ECS systems (e.g. `RemoveOneFrame<T>`), closed generic filters
        // (`EcsFilter<T1, ...>`, `EcsFilter<...>.Exclude<...>`), and `IEcsAutoReset<T>` component
        // structs whenever a reflection-injected ECS framework (`Leopotam.Ecs`) is staged in
        // either compiled player assemblies or precompiled plugin DLLs. Under NativeAOT
        // `TrimMode=full`, `<TrimmerRootAssembly>` alone strips non-public field accessors and
        // reflection constructors on closed generic instantiations over value types; emitting
        // `[DynamicDependency(DynamicallyAccessedMemberTypes.All, ...)]` keeps both
        // `GetFields`/`SetValue` and `Activator.CreateInstance` intact.
        CollectEcsDynamicDependencies(
            preservePaths,
            definedTypesByAsm,
            enumTypes,
            structTypes,
            matched,
            response.Types,
            response.DynamicDependencyTypes);

        // Preserve non-generic runtime model classes within the same compiled player assembly
        // when exposed via instance fields, public instance properties, or same-assembly base
        // classes of a rooted Unity `MonoBehaviour`/`ScriptableObject`, `[Preserve]`, or
        // `[Serializable]` type (e.g. a spline component exposing a runtime polyline data class).
        // Skips `Assembly-CSharp*` (already full-rooted as `<TrimmerRootAssembly>`), `Unity.*`
        // packages, and precompiled plugin DLLs so trim size stays tightly bounded.
        CollectSameAssemblyReachableFieldAndPropertyTypes(
            playerNonSystemDlls,
            definedTypesByAsm,
            enumTypes,
            structTypes,
            unityEntries,
            matched,
            serializableMatched,
            response.Types);

        return response;
    }

    static bool TryMatchAssemblyQualifiedTypeLiteral(
        string literal,
        Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> definedTypesByAsm,
        out string targetAsm,
        out string targetType)
    {
        targetAsm = "";
        targetType = "";
        if (string.IsNullOrEmpty(literal) || literal.Length < 5 || literal.Length > 256)
            return false;
        int comma = literal.IndexOf(',');
        if (comma <= 0 || comma >= literal.Length - 1)
            return false;
        if (literal.IndexOf('\n') >= 0 || literal.IndexOf('\r') >= 0)
            return false;

        string typePart = literal.AsSpan(0, comma).Trim().ToString();
        if (typePart.Length == 0 || typePart.IndexOf(' ') >= 0)
            return false;

        ReadOnlySpan<char> asmSpan = literal.AsSpan(comma + 1).Trim();
        int nextComma = asmSpan.IndexOf(',');
        if (nextComma >= 0)
            asmSpan = asmSpan.Slice(0, nextComma).Trim();
        if (asmSpan.Length == 0 || asmSpan.IndexOf(' ') >= 0)
            return false;

        string asmPart = asmSpan.ToString();
        string normalizedType = typePart.IndexOf('+') >= 0 ? typePart.Replace('+', '/') : typePart;
        if (definedTypesByAsm.TryGetValue(asmPart, out var entry) && entry.Types.Contains(normalizedType))
        {
            targetAsm = entry.CanonicalAsm;
            targetType = normalizedType;
            return true;
        }
        return false;
    }

    static bool MatchesSimpleWildcard(string text, string pattern)
    {
        int ti = 0, pi = 0, starPi = -1, starTi = 0;
        while (ti < text.Length)
        {
            if (pi < pattern.Length && pattern[pi] == text[ti])
            {
                pi++;
                ti++;
            }
            else if (pi < pattern.Length && pattern[pi] == '*')
            {
                starPi = pi++;
                starTi = ti;
            }
            else if (starPi >= 0)
            {
                pi = starPi + 1;
                ti = ++starTi;
            }
            else
            {
                return false;
            }
        }
        while (pi < pattern.Length && pattern[pi] == '*')
            pi++;
        return pi == pattern.Length;
    }
}
