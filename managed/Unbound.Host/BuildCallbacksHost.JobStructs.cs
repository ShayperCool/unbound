using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;

namespace Unbound.Host;

public static partial class BuildCallbacksHost
{
    static bool IsSystemOrUnityCoreAssembly(string asmName)
    {
        return asmName.Equals("mscorlib", StringComparison.OrdinalIgnoreCase)
            || asmName.Equals("netstandard", StringComparison.OrdinalIgnoreCase)
            || asmName.Equals("System", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("System.", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("Microsoft.", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("Mono.", StringComparison.OrdinalIgnoreCase)
            || asmName.Equals("UnityEngine", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("UnityEngine.", StringComparison.OrdinalIgnoreCase);
    }

    static bool IsJobOrNativeContainerFieldAttribute(string? attrName)
    {
        return attrName is "NativeSetThreadIndexAttribute"
            or "DeallocateOnJobCompletionAttribute"
            or "NativeSetClassTypeToNullOnScheduleAttribute"
            or "NativeDisableUnsafePtrRestrictionAttribute"
            or "NativeDisableParallelForRestrictionAttribute"
            or "NativeDisableContainerSafetyRestrictionAttribute"
            or "ReadOnlyAttribute"
            or "WriteOnlyAttribute";
    }

    static void CollectJobAndNativeContainerStructs(
        IEnumerable<string> dllPaths,
        Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> definedTypesByAsm,
        HashSet<(string Assembly, string FullName)> structTypes,
        HashSet<(string Assembly, string FullName)> matched,
        HashSet<(string Assembly, string FullName)> serializableMatched,
        List<ScannedPluginType> output)
    {
        var jobInterfaces = new HashSet<string>(StringComparer.Ordinal)
        {
            "Unity.Jobs.IJob",
            "Unity.Jobs.IJobFor",
            "Unity.Jobs.IJobParallelFor",
            "UnityEngine.Jobs.IJobParallelForTransform",
        };
        var interfaceParents = new List<(string InterfaceFull, List<string> ParentInterfaces)>();
        var candidateDlls = new List<string>();

        // Pass 1: discover all custom [JobProducerType] interfaces (e.g. IJobParallelForDefer,
        // IJobParallelForBatch, IJobChunk) and interface inheritance edges across staged assemblies.
        foreach (string dllPath in dllPaths)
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
                if (IsSystemOrUnityCoreAssembly(asmName))
                    continue;
                candidateDlls.Add(dllPath);

                foreach (var handle in reader.TypeDefinitions)
                {
                    var td = reader.GetTypeDefinition(handle);
                    if ((td.Attributes & TypeAttributes.Interface) == 0)
                        continue;
                    string fullName = GetFullTypeName(reader, handle);
                    if (string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                        continue;
                    foreach (var attrHandle in td.GetCustomAttributes())
                    {
                        GetCustomAttributeNameAndNamespace(reader, attrHandle, out _, out string? attrName);
                        if (attrName == "JobProducerTypeAttribute")
                        {
                            jobInterfaces.Add(fullName);
                            break;
                        }
                    }
                    List<string>? parents = null;
                    foreach (var implHandle in td.GetInterfaceImplementations())
                    {
                        var impl = reader.GetInterfaceImplementation(implHandle);
                        if (ResolveBaseTypeName(reader, impl.Interface, out string? parentFull, out _)
                            && !string.IsNullOrEmpty(parentFull))
                        {
                            parents ??= new List<string>();
                            parents.Add(parentFull);
                        }
                    }
                    if (parents != null)
                        interfaceParents.Add((fullName, parents));
                }
            }
            catch
            {
                // Skip unreadable or non-CLI DLLs cleanly.
            }
        }

        // Transitive closure of interfaces extending a job interface.
        bool ifaceChanged = true;
        while (ifaceChanged)
        {
            ifaceChanged = false;
            foreach (var (ifaceFull, parents) in interfaceParents)
            {
                if (jobInterfaces.Contains(ifaceFull))
                    continue;
                foreach (string parent in parents)
                {
                    if (jobInterfaces.Contains(parent))
                    {
                        jobInterfaces.Add(ifaceFull);
                        ifaceChanged = true;
                        break;
                    }
                }
            }
        }

        // Pass 2: collect struct field dependency graph and seed Job / NativeContainer structs.
        var structFieldRefs = new Dictionary<(string Assembly, string FullName), List<(string Assembly, string FullName)>>();
        var pending = new Queue<(string Assembly, string FullName)>();
        var visited = new HashSet<(string Assembly, string FullName)>();

        foreach (string dllPath in candidateDlls)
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
                string canonicalAsm = definedTypesByAsm.TryGetValue(asmName, out var asmInfo)
                    ? asmInfo.CanonicalAsm
                    : asmName;
                var fieldRefs = new List<(string Assembly, string FullName)>();
                var fieldProvider = new StructFieldRefProvider(canonicalAsm, definedTypesByAsm, fieldRefs);

                foreach (var handle in reader.TypeDefinitions)
                {
                    var td = reader.GetTypeDefinition(handle);
                    if ((td.Attributes & TypeAttributes.Interface) != 0)
                        continue;
                    string fullName = GetFullTypeName(reader, handle);
                    if (string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                        continue;
                    var key = (canonicalAsm, fullName);
                    if (!structTypes.Contains(key))
                        continue;

                    bool isSeed = false;
                    foreach (var attrHandle in td.GetCustomAttributes())
                    {
                        GetCustomAttributeNameAndNamespace(reader, attrHandle, out _, out string? attrName);
                        if (attrName == "NativeContainerAttribute")
                        {
                            isSeed = true;
                            break;
                        }
                    }
                    if (!isSeed)
                    {
                        foreach (var implHandle in td.GetInterfaceImplementations())
                        {
                            var impl = reader.GetInterfaceImplementation(implHandle);
                            if (ResolveBaseTypeName(reader, impl.Interface, out string? ifaceFull, out _)
                                && !string.IsNullOrEmpty(ifaceFull)
                                && jobInterfaces.Contains(ifaceFull))
                            {
                                isSeed = true;
                                break;
                            }
                        }
                    }

                    List<(string Assembly, string FullName)>? refs = null;
                    foreach (var fieldHandle in td.GetFields())
                    {
                        try
                        {
                            var fd = reader.GetFieldDefinition(fieldHandle);
                            if ((fd.Attributes & FieldAttributes.Static) != 0)
                                continue;
                            if (!isSeed)
                            {
                                foreach (var attrHandle in fd.GetCustomAttributes())
                                {
                                    GetCustomAttributeNameAndNamespace(reader, attrHandle, out _, out string? attrName);
                                    if (IsJobOrNativeContainerFieldAttribute(attrName))
                                    {
                                        isSeed = true;
                                        break;
                                    }
                                }
                            }
                            fieldRefs.Clear();
                            fd.DecodeSignature(fieldProvider, null);
                            for (int i = 0; i < fieldRefs.Count; i++)
                            {
                                var fieldRef = fieldRefs[i];
                                if (structTypes.Contains(fieldRef))
                                {
                                    refs ??= new List<(string Assembly, string FullName)>();
                                    refs.Add(fieldRef);
                                }
                            }
                        }
                        catch
                        {
                            // Ignore malformed field signatures.
                        }
                    }

                    if (refs != null)
                        structFieldRefs[key] = refs;
                    if (isSeed && visited.Add(key))
                        pending.Enqueue(key);
                }
            }
            catch
            {
                // Skip unreadable or non-CLI DLLs cleanly.
            }
        }

        // Pass 3: BFS from all Job / NativeContainer seeds through embedded struct fields.
        while (pending.Count > 0)
        {
            var cur = pending.Dequeue();
            if (!matched.Contains(cur) && serializableMatched.Add(cur))
            {
                output.Add(new ScannedPluginType
                {
                    Assembly = cur.Assembly,
                    FullName = cur.FullName,
                });
            }
            if (structFieldRefs.TryGetValue(cur, out var refs))
            {
                foreach (var next in refs)
                {
                    if (!IsSystemOrUnityCoreAssembly(next.Assembly) && visited.Add(next))
                        pending.Enqueue(next);
                }
            }
        }
    }

    sealed class StructFieldRefProvider : ISignatureTypeProvider<(string Assembly, string FullName)?, object?>
    {
        const int MaxRecursionDepth = 32;
        readonly string _currentAsm;
        readonly Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> _definedTypesByAsm;
        readonly List<(string Assembly, string FullName)> _collected;
        int _depth;

        public StructFieldRefProvider(
            string currentAsm,
            Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> definedTypesByAsm,
            List<(string Assembly, string FullName)> collected)
        {
            _currentAsm = currentAsm;
            _definedTypesByAsm = definedTypesByAsm;
            _collected = collected;
        }

        (string Assembly, string FullName)? Resolve(string? rawAsm, string fullName)
        {
            if (string.IsNullOrEmpty(rawAsm) || string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                return null;
            if (_definedTypesByAsm.TryGetValue(rawAsm, out var asmEntry) && asmEntry.Types.Contains(fullName))
            {
                var resolved = (asmEntry.CanonicalAsm, fullName);
                _collected.Add(resolved);
                return resolved;
            }
            return null;
        }

        public (string Assembly, string FullName)? GetTypeFromDefinition(MetadataReader reader, TypeDefinitionHandle handle, byte rawTypeKind)
        {
            return Resolve(_currentAsm, GetFullTypeName(reader, handle));
        }

        public (string Assembly, string FullName)? GetTypeFromReference(MetadataReader reader, TypeReferenceHandle handle, byte rawTypeKind)
        {
            if (_depth >= MaxRecursionDepth)
                return null;
            _depth++;
            try
            {
                var tr = reader.GetTypeReference(handle);
                string name = reader.GetString(tr.Name);
                string ns = reader.GetString(tr.Namespace);
                string full;
                string? asm = null;
                if (tr.ResolutionScope.Kind == HandleKind.TypeReference)
                {
                    // Avoid emitting enclosing class/struct as a standalone ref while resolving nested type.
                    int savedCount = _collected.Count;
                    var parent = GetTypeFromReference(reader, (TypeReferenceHandle)tr.ResolutionScope, 0);
                    if (_collected.Count > savedCount)
                        _collected.RemoveRange(savedCount, _collected.Count - savedCount);
                    if (!parent.HasValue) return null;
                    full = parent.Value.FullName + "/" + name;
                    asm = parent.Value.Assembly;
                }
                else
                {
                    full = string.IsNullOrEmpty(ns) ? name : ns + "." + name;
                    if (tr.ResolutionScope.Kind == HandleKind.AssemblyReference)
                        asm = reader.GetString(reader.GetAssemblyReference((AssemblyReferenceHandle)tr.ResolutionScope).Name);
                    else if (tr.ResolutionScope.Kind == HandleKind.ModuleDefinition)
                        asm = _currentAsm;
                }
                return Resolve(asm, full);
            }
            finally
            {
                _depth--;
            }
        }

        public (string Assembly, string FullName)? GetGenericInstantiation(
            (string Assembly, string FullName)? genericType,
            System.Collections.Immutable.ImmutableArray<(string Assembly, string FullName)?> typeArguments)
        {
            // Both the open generic struct definition (e.g. `UnsafeQueue`1/ParallelWriter`) and
            // any struct type arguments have already been recorded in `_collected`.
            return genericType;
        }

        public (string Assembly, string FullName)? GetTypeFromSpecification(MetadataReader reader, object? genericContext, TypeSpecificationHandle handle, byte rawTypeKind)
        {
            if (_depth >= MaxRecursionDepth)
                return null;
            _depth++;
            try
            {
                return reader.GetTypeSpecification(handle).DecodeSignature(this, genericContext);
            }
            finally
            {
                _depth--;
            }
        }

        public (string Assembly, string FullName)? GetPointerType((string Assembly, string FullName)? elementType)
        {
            // Pointer element type was decoded before GetPointerType is invoked; pop if it was pushed.
            if (elementType.HasValue && _collected.Count > 0 && _collected[_collected.Count - 1] == elementType.Value)
                _collected.RemoveAt(_collected.Count - 1);
            return null;
        }

        public (string Assembly, string FullName)? GetPrimitiveType(PrimitiveTypeCode typeCode) => null;
        public (string Assembly, string FullName)? GetSZArrayType((string Assembly, string FullName)? elementType) => null;
        public (string Assembly, string FullName)? GetArrayType((string Assembly, string FullName)? elementType, ArrayShape shape) => null;
        public (string Assembly, string FullName)? GetByReferenceType((string Assembly, string FullName)? elementType) => null;
        public (string Assembly, string FullName)? GetPinnedType((string Assembly, string FullName)? elementType) => null;
        public (string Assembly, string FullName)? GetModifiedType((string Assembly, string FullName)? modifier, (string Assembly, string FullName)? unmodifiedType, bool isRequired) => unmodifiedType;
        public (string Assembly, string FullName)? GetFunctionPointerType(MethodSignature<(string Assembly, string FullName)?> signature) => null;
        public (string Assembly, string FullName)? GetGenericMethodParameter(object? genericContext, int index) => null;
        public (string Assembly, string FullName)? GetGenericTypeParameter(object? genericContext, int index) => null;
    }
}
