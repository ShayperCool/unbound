using System;
using System.Collections.Generic;
using System.Reflection.Metadata;

namespace Unbound.Host;

public static partial class BuildCallbacksHost
{
    static bool TryFormatClosedClrType(
        OdinTypeExpr? expr,
        out string definingAsm,
        out string clrTypeName)
    {
        definingAsm = "";
        clrTypeName = "";
        if (expr == null)
            return false;
        if (expr.Concrete != null)
        {
            if (string.IsNullOrEmpty(expr.Concrete.Assembly) || string.IsNullOrEmpty(expr.Concrete.FullName))
                return false;
            definingAsm = expr.Concrete.Assembly;
            clrTypeName = expr.Concrete.FullName.Replace('/', '+');
            return true;
        }
        if (expr.ArrayElement != null)
        {
            if (!TryFormatClosedClrType(expr.ArrayElement, out definingAsm, out string elemName))
                return false;
            clrTypeName = elemName + "[]";
            return true;
        }
        if (expr.GenericDef?.Concrete != null && expr.GenericArgs is { Length: > 0 })
        {
            string defAsm = expr.GenericDef.Concrete.Assembly;
            string defName = expr.GenericDef.Concrete.FullName.Replace('/', '+');
            if (string.IsNullOrEmpty(defAsm) || string.IsNullOrEmpty(defName))
                return false;
            var formattedArgs = new string[expr.GenericArgs.Length];
            for (int i = 0; i < expr.GenericArgs.Length; i++)
            {
                if (!TryFormatClosedClrType(expr.GenericArgs[i], out string argAsm, out string argName))
                    return false;
                formattedArgs[i] = $"{argName}, {argAsm}";
            }
            definingAsm = defAsm;
            clrTypeName = $"{defName}[[{string.Join("],[", formattedArgs)}]]";
            return true;
        }
        return false;
    }

    static OdinTypeExpr? SubstituteGenericParams(OdinTypeExpr? expr, OdinTypeExpr?[] typeArgs)
    {
        if (expr == null)
            return null;
        if (expr.GenericParamIndex >= 0)
            return expr.GenericParamIndex < typeArgs.Length ? typeArgs[expr.GenericParamIndex] : null;
        if (expr.Concrete != null)
            return expr;
        if (expr.ArrayElement != null)
        {
            var elem = SubstituteGenericParams(expr.ArrayElement, typeArgs);
            return elem == null ? null : new OdinTypeExpr { ArrayElement = elem };
        }
        if (expr.GenericDef != null && expr.GenericArgs is { Length: > 0 })
        {
            var args = new OdinTypeExpr?[expr.GenericArgs.Length];
            for (int i = 0; i < args.Length; i++)
            {
                args[i] = SubstituteGenericParams(expr.GenericArgs[i], typeArgs);
                if (args[i] == null)
                    return null;
            }
            return new OdinTypeExpr { GenericDef = expr.GenericDef, GenericArgs = args };
        }
        return null;
    }

    sealed class OdinDecodedType
    {
        public required string RdSpec;
        public required string Assembly;
        public required string FullName;
        public bool IsEnum;
        public bool IsUserStruct;
        public bool IsPrimitive;
    }

    sealed class OdinTypeExpr
    {
        public OdinDecodedType? Concrete;
        public int GenericParamIndex = -1;
        public OdinTypeExpr? GenericDef;
        public OdinTypeExpr?[]? GenericArgs;
        public OdinTypeExpr? ArrayElement;

        public bool ReferencesGenericParam()
        {
            if (GenericParamIndex >= 0) return true;
            if (ArrayElement != null) return ArrayElement.ReferencesGenericParam();
            if (GenericArgs != null)
            {
                for (int i = 0; i < GenericArgs.Length; i++)
                {
                    if (GenericArgs[i] != null && GenericArgs[i]!.ReferencesGenericParam())
                        return true;
                }
            }
            return GenericDef != null && GenericDef.ReferencesGenericParam();
        }
    }

    sealed class OdinSignatureTypeProvider : ISignatureTypeProvider<OdinTypeExpr?, object?>
    {
        const int MaxRecursionDepth = 32;
        readonly string _currentAsm;
        readonly Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> _definedTypesByAsm;
        readonly HashSet<(string Assembly, string FullName)> _enumTypes;
        readonly HashSet<(string Assembly, string FullName)> _structTypes;
        int _depth;

        public OdinSignatureTypeProvider(
            string currentAsm,
            Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> definedTypesByAsm,
            HashSet<(string Assembly, string FullName)> enumTypes,
            HashSet<(string Assembly, string FullName)> structTypes)
        {
            _currentAsm = currentAsm;
            _definedTypesByAsm = definedTypesByAsm;
            _enumTypes = enumTypes;
            _structTypes = structTypes;
        }

        OdinTypeExpr? MakeType(string? rawAsm, string fullName)
        {
            if (string.IsNullOrEmpty(rawAsm) || string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                return null;

            string? resolvedAsm = ResolveNativeAotAssemblyName(rawAsm, fullName);
            if (resolvedAsm == null)
                return null;

            string clrName = fullName.Replace('/', '+');
            bool isEnum = _enumTypes.Contains((resolvedAsm, fullName));
            bool isUserStruct = !IsSystemOrUnityEngineAssembly(resolvedAsm)
                && _structTypes.Contains((resolvedAsm, fullName));
            return new OdinTypeExpr
            {
                Concrete = new OdinDecodedType
                {
                    RdSpec = $"{clrName}, {resolvedAsm}",
                    Assembly = resolvedAsm,
                    FullName = fullName,
                    IsEnum = isEnum,
                    IsUserStruct = isUserStruct,
                },
            };
        }

        string? ResolveNativeAotAssemblyName(string rawAsm, string fullName)
        {
            if (_definedTypesByAsm.TryGetValue(rawAsm, out var asmEntry))
            {
                if (asmEntry.Types.Contains(fullName))
                    return asmEntry.CanonicalAsm;
                // Unity facade modules forward to UnityEngine.CoreModule in NativeAOT.
                if (rawAsm.Equals("UnityEngine", StringComparison.OrdinalIgnoreCase)
                    || (rawAsm.StartsWith("UnityEngine.", StringComparison.OrdinalIgnoreCase)
                        && rawAsm.EndsWith("Module", StringComparison.OrdinalIgnoreCase)))
                {
                    return "UnityEngine.CoreModule";
                }
                return null;
            }
            if (rawAsm.Equals("mscorlib", StringComparison.OrdinalIgnoreCase)
                || rawAsm.Equals("netstandard", StringComparison.OrdinalIgnoreCase)
                || rawAsm.Equals("System.Runtime", StringComparison.OrdinalIgnoreCase)
                || rawAsm.Equals("System.Private.CoreLib", StringComparison.OrdinalIgnoreCase))
            {
                if (fullName is "System.Collections.Generic.HashSet`1"
                    or "System.Collections.Generic.Queue`1"
                    or "System.Collections.Generic.Stack`1")
                {
                    return "System.Collections";
                }
                // Only accept well-known corelib types to avoid emitting unresolvable BCL names.
                if (fullName is "System.Boolean" or "System.Byte" or "System.SByte"
                    or "System.Int16" or "System.UInt16" or "System.Int32" or "System.UInt32"
                    or "System.Int64" or "System.UInt64" or "System.Single" or "System.Double"
                    or "System.Decimal" or "System.Char" or "System.String" or "System.Object"
                    or "System.Guid" or "System.DateTime" or "System.TimeSpan" or "System.Type"
                    or "System.Collections.Generic.Dictionary`2"
                    or "System.Collections.Generic.List`1"
                    or "System.Collections.Generic.KeyValuePair`2"
                    or "System.Nullable`1")
                {
                    return "System.Private.CoreLib";
                }
                return null;
            }
            if ((rawAsm.Equals("System.Collections", StringComparison.OrdinalIgnoreCase)
                    || rawAsm.Equals("System.Core", StringComparison.OrdinalIgnoreCase)
                    || rawAsm.Equals("System", StringComparison.OrdinalIgnoreCase))
                && fullName is "System.Collections.Generic.HashSet`1"
                    or "System.Collections.Generic.Queue`1"
                    or "System.Collections.Generic.Stack`1")
            {
                return "System.Collections";
            }
            if (rawAsm.Equals("UnityEngine", StringComparison.OrdinalIgnoreCase)
                || (rawAsm.StartsWith("UnityEngine.", StringComparison.OrdinalIgnoreCase)
                    && rawAsm.EndsWith("Module", StringComparison.OrdinalIgnoreCase)))
            {
                return "UnityEngine.CoreModule";
            }
            return null;
        }

        public OdinTypeExpr? GetPrimitiveType(PrimitiveTypeCode typeCode)
        {
            string? full = typeCode switch
            {
                PrimitiveTypeCode.Boolean => "System.Boolean",
                PrimitiveTypeCode.Char => "System.Char",
                PrimitiveTypeCode.SByte => "System.SByte",
                PrimitiveTypeCode.Byte => "System.Byte",
                PrimitiveTypeCode.Int16 => "System.Int16",
                PrimitiveTypeCode.UInt16 => "System.UInt16",
                PrimitiveTypeCode.Int32 => "System.Int32",
                PrimitiveTypeCode.UInt32 => "System.UInt32",
                PrimitiveTypeCode.Int64 => "System.Int64",
                PrimitiveTypeCode.UInt64 => "System.UInt64",
                PrimitiveTypeCode.Single => "System.Single",
                PrimitiveTypeCode.Double => "System.Double",
                PrimitiveTypeCode.String => "System.String",
                PrimitiveTypeCode.Object => "System.Object",
                _ => null,
            };
            if (full == null) return null;
            bool isClrPrimitive = typeCode is not (PrimitiveTypeCode.String or PrimitiveTypeCode.Object);
            return new OdinTypeExpr
            {
                Concrete = new OdinDecodedType
                {
                    RdSpec = $"{full}, System.Private.CoreLib",
                    Assembly = "System.Private.CoreLib",
                    FullName = full,
                    IsPrimitive = isClrPrimitive,
                },
            };
        }

        public OdinTypeExpr? GetTypeFromDefinition(MetadataReader reader, TypeDefinitionHandle handle, byte rawTypeKind)
        {
            string full = GetFullTypeName(reader, handle);
            return MakeType(_currentAsm, full);
        }

        public OdinTypeExpr? GetTypeFromReference(MetadataReader reader, TypeReferenceHandle handle, byte rawTypeKind)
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
                    var parent = GetTypeFromReference(reader, (TypeReferenceHandle)tr.ResolutionScope, 0);
                    if (parent?.Concrete == null || string.IsNullOrEmpty(parent.Concrete.FullName)) return null;
                    full = parent.Concrete.FullName + "/" + name;
                    asm = parent.Concrete.Assembly;
                }
                else
                {
                    full = string.IsNullOrEmpty(ns) ? name : ns + "." + name;
                    if (tr.ResolutionScope.Kind == HandleKind.AssemblyReference)
                        asm = reader.GetString(reader.GetAssemblyReference((AssemblyReferenceHandle)tr.ResolutionScope).Name);
                    else if (tr.ResolutionScope.Kind == HandleKind.ModuleDefinition)
                        asm = _currentAsm;
                }
                return MakeType(asm, full);
            }
            finally
            {
                _depth--;
            }
        }

        public OdinTypeExpr? GetGenericInstantiation(OdinTypeExpr? genericType, System.Collections.Immutable.ImmutableArray<OdinTypeExpr?> typeArguments)
        {
            if (genericType == null)
                return null;
            var args = new OdinTypeExpr?[typeArguments.Length];
            for (int i = 0; i < typeArguments.Length; i++)
                args[i] = typeArguments[i];
            return new OdinTypeExpr
            {
                GenericDef = genericType,
                GenericArgs = args,
            };
        }

        public OdinTypeExpr? GetSZArrayType(OdinTypeExpr? elementType)
        {
            if (elementType == null) return null;
            return new OdinTypeExpr { ArrayElement = elementType };
        }

        public OdinTypeExpr? GetTypeFromSpecification(MetadataReader reader, object? genericContext, TypeSpecificationHandle handle, byte rawTypeKind)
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
        public OdinTypeExpr? GetArrayType(OdinTypeExpr? elementType, ArrayShape shape) => null;
        public OdinTypeExpr? GetByReferenceType(OdinTypeExpr? elementType) => null;
        public OdinTypeExpr? GetPointerType(OdinTypeExpr? elementType) => null;
        public OdinTypeExpr? GetPinnedType(OdinTypeExpr? elementType) => null;
        public OdinTypeExpr? GetModifiedType(OdinTypeExpr? modifier, OdinTypeExpr? unmodifiedType, bool isRequired) => unmodifiedType;
        public OdinTypeExpr? GetFunctionPointerType(MethodSignature<OdinTypeExpr?> signature) => null;
        public OdinTypeExpr? GetGenericMethodParameter(object? genericContext, int index) => null;
        public OdinTypeExpr? GetGenericTypeParameter(object? genericContext, int index) =>
            index >= 0 ? new OdinTypeExpr { GenericParamIndex = index } : null;
    }

    static bool IsSystemOrUnityEngineAssembly(string asmName)
    {
        return asmName.Equals("mscorlib", StringComparison.OrdinalIgnoreCase)
            || asmName.Equals("netstandard", StringComparison.OrdinalIgnoreCase)
            || asmName.Equals("System", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("System.", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("Microsoft.", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("Mono.", StringComparison.OrdinalIgnoreCase)
            || asmName.Equals("UnityEngine", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("UnityEngine.", StringComparison.OrdinalIgnoreCase)
            || asmName.StartsWith("Unity.", StringComparison.OrdinalIgnoreCase);
    }

    static bool IsExcludedSerializableBase(string? baseFull)
    {
        return baseFull == "System.MulticastDelegate"
            || baseFull == "System.Delegate"
            || baseFull == "System.Enum"
            || baseFull == "System.Attribute"
            || baseFull == "System.Exception";
    }

    static bool HasInteropGuidAttribute(MetadataReader reader, CustomAttributeHandleCollection attrs)
    {
        foreach (var h in attrs)
        {
            GetCustomAttributeNameAndNamespace(reader, h, out string? ns, out string? name);
            if (name == "GuidAttribute" && ns == "System.Runtime.InteropServices")
                return true;
        }
        return false;
    }

    static bool HasUnityPreserveAttribute(MetadataReader reader, CustomAttributeHandleCollection attrs, out bool hasRuntimeInit)
    {
        hasRuntimeInit = false;
        bool preserved = false;
        foreach (var h in attrs)
        {
            GetCustomAttributeNameAndNamespace(reader, h, out string? ns, out string? name);
            if (name == "PreserveAttribute"
                || name == "InjectAttribute"
                || name == "InjectLocalAttribute"
                || name == "InjectOptionalAttribute"
                || (ns == "UnityWeld.Binding" && (name == "BindingAttribute" || name == "AdapterAttribute" || name == "WeldContainerAttribute")))
            {
                preserved = true;
            }
            else if (name == "RuntimeInitializeOnLoadMethodAttribute")
            {
                preserved = true;
                hasRuntimeInit = true;
            }
        }
        return preserved;
    }

    static string? GetCustomAttributeSimpleName(MetadataReader reader, CustomAttributeHandle handle)
    {
        GetCustomAttributeNameAndNamespace(reader, handle, out _, out string? name);
        return name;
    }

    static void GetCustomAttributeNameAndNamespace(
        MetadataReader reader,
        CustomAttributeHandle handle,
        out string? ns,
        out string? name)
    {
        ns = null;
        name = null;
        var ctor = reader.GetCustomAttribute(handle).Constructor;
        if (ctor.Kind == HandleKind.MemberReference)
        {
            var parent = reader.GetMemberReference((MemberReferenceHandle)ctor).Parent;
            if (parent.Kind == HandleKind.TypeReference)
            {
                var tr = reader.GetTypeReference((TypeReferenceHandle)parent);
                ns = reader.GetString(tr.Namespace);
                name = reader.GetString(tr.Name);
            }
            else if (parent.Kind == HandleKind.TypeDefinition)
            {
                var td = reader.GetTypeDefinition((TypeDefinitionHandle)parent);
                ns = reader.GetString(td.Namespace);
                name = reader.GetString(td.Name);
            }
        }
        else if (ctor.Kind == HandleKind.MethodDefinition)
        {
            var decl = reader.GetMethodDefinition((MethodDefinitionHandle)ctor).GetDeclaringType();
            if (!decl.IsNil)
            {
                var td = reader.GetTypeDefinition(decl);
                ns = reader.GetString(td.Namespace);
                name = reader.GetString(td.Name);
            }
        }
    }

    static bool ResolveBaseTypeName(MetadataReader reader, EntityHandle baseType, out string? baseFull, out string? baseSimple)
    {
        baseFull = null;
        baseSimple = null;
        if (baseType.Kind == HandleKind.TypeReference)
        {
            var trHandle = (TypeReferenceHandle)baseType;
            baseSimple = reader.GetString(reader.GetTypeReference(trHandle).Name);
            baseFull = GetFullTypeRefName(reader, trHandle);
            return !string.IsNullOrEmpty(baseFull);
        }
        if (baseType.Kind == HandleKind.TypeDefinition)
        {
            var tdHandle = (TypeDefinitionHandle)baseType;
            baseFull = GetFullTypeName(reader, tdHandle);
            baseSimple = reader.GetString(reader.GetTypeDefinition(tdHandle).Name);
            return !string.IsNullOrEmpty(baseFull);
        }
        if (baseType.Kind == HandleKind.TypeSpecification)
        {
            try
            {
                var ts = reader.GetTypeSpecification((TypeSpecificationHandle)baseType);
                var blob = reader.GetBlobReader(ts.Signature);
                if (blob.RemainingBytes < 3) return false;
                if (blob.ReadSignatureTypeCode() != SignatureTypeCode.GenericTypeInstance)
                    return false;
                byte kind = blob.ReadByte(); // ELEMENT_TYPE_CLASS (0x12) or ELEMENT_TYPE_VALUETYPE (0x11)
                if (kind != 0x12 && kind != 0x11)
                    return false;
                var genericDef = blob.ReadTypeHandle();
                if (genericDef.Kind == HandleKind.TypeReference || genericDef.Kind == HandleKind.TypeDefinition)
                    return ResolveBaseTypeName(reader, genericDef, out baseFull, out baseSimple);
            }
            catch
            {
                return false;
            }
        }
        return false;
    }

    static string GetFullTypeRefName(MetadataReader reader, TypeReferenceHandle handle)
    {
        var tr = reader.GetTypeReference(handle);
        string name = reader.GetString(tr.Name);
        if (tr.ResolutionScope.Kind == HandleKind.TypeReference)
            return $"{GetFullTypeRefName(reader, (TypeReferenceHandle)tr.ResolutionScope)}/{name}";
        string ns = reader.GetString(tr.Namespace);
        return string.IsNullOrEmpty(ns) ? name : $"{ns}.{name}";
    }

    static string GetFullTypeName(MetadataReader reader, TypeDefinitionHandle handle)
    {
        var td = reader.GetTypeDefinition(handle);
        string name = reader.GetString(td.Name);
        var declaring = td.GetDeclaringType();
        if (!declaring.IsNil)
            return $"{GetFullTypeName(reader, declaring)}/{name}";
        string ns = reader.GetString(td.Namespace);
        return string.IsNullOrEmpty(ns) ? name : $"{ns}.{name}";
    }
}
