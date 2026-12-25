using System;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;

namespace Unbound.Host;

public static partial class BuildCallbacksHost
{
    static bool ReferencesBinaryFormatter(MetadataReader reader)
    {
        foreach (var trHandle in reader.TypeReferences)
        {
            var tr = reader.GetTypeReference(trHandle);
            if (reader.GetString(tr.Name) == "BinaryFormatter"
                && reader.GetString(tr.Namespace) == "System.Runtime.Serialization.Formatters.Binary")
            {
                return true;
            }
        }
        return false;
    }

    static void CollectBinaryFormatterListRdTypes(
        MetadataReader reader,
        string currentAsmName,
        bool scanTypeSpecs,
        HashSet<(string Assembly, string FullName)> allSerializableTypes,
        HashSet<(string Assembly, string FullName)> unityObjectTypes,
        HashSet<string> emitted,
        List<string> output)
    {
        void TryRecord(string elemAsm, string elemFull)
        {
            if (allSerializableTypes.Contains((elemAsm, elemFull))
                && !unityObjectTypes.Contains((elemAsm, elemFull)))
            {
                // rd.xml uses CLR nested-type syntax (`Outer+Inner`), whereas GetFullTypeName
                // uses ILLinker syntax (`Outer/Inner`).
                string clrElemFull = elemFull.Replace('/', '+');
                string rdName = $"System.Collections.Generic.List`1[[{clrElemFull}, {elemAsm}]]";
                if (emitted.Add(rdName))
                    output.Add(rdName);
            }
        }

        var provider = new BinaryFormatterListTypeProvider(currentAsmName, TryRecord);
        if (scanTypeSpecs)
        {
            int typeSpecCount = reader.GetTableRowCount(TableIndex.TypeSpec);
            for (int row = 1; row <= typeSpecCount; row++)
            {
                var tsHandle = MetadataTokens.TypeSpecificationHandle(row);
                try
                {
                    reader.GetTypeSpecification(tsHandle).DecodeSignature(provider, null);
                }
                catch
                {
                    // Ignore unsupported or malformed TypeSpecifications.
                }
            }
        }

        // Field signatures on [Serializable] types live in the Field blob heap and do not always
        // produce a TypeSpec row unless referenced by IL instructions (e.g. castclass/newobj).
#pragma warning disable SYSLIB0050 // Detecting [Serializable] metadata for Unity/BinaryFormatter parity.
        foreach (var tdHandle in reader.TypeDefinitions)
        {
            var td = reader.GetTypeDefinition(tdHandle);
            if ((td.Attributes & TypeAttributes.Serializable) == 0)
                continue;
            foreach (var fieldHandle in td.GetFields())
            {
                try
                {
                    reader.GetFieldDefinition(fieldHandle).DecodeSignature(provider, null);
                }
                catch
                {
                    // Ignore unsupported or malformed field signatures.
                }
            }
        }
#pragma warning restore SYSLIB0050
    }

    sealed class BfDecodedType
    {
        public string? Assembly;
        public string? FullName;
    }

    sealed class BinaryFormatterListTypeProvider : ISignatureTypeProvider<BfDecodedType?, object?>
    {
        readonly string _currentAsm;
        readonly Action<string, string> _onListElement;

        public BinaryFormatterListTypeProvider(string currentAsm, Action<string, string> onListElement)
        {
            _currentAsm = currentAsm;
            _onListElement = onListElement;
        }

        public BfDecodedType? GetTypeFromDefinition(MetadataReader reader, TypeDefinitionHandle handle, byte rawTypeKind)
        {
            string full = GetFullTypeName(reader, handle);
            return string.IsNullOrEmpty(full) ? null : new BfDecodedType { Assembly = _currentAsm, FullName = full };
        }

        public BfDecodedType? GetTypeFromReference(MetadataReader reader, TypeReferenceHandle handle, byte rawTypeKind)
        {
            var tr = reader.GetTypeReference(handle);
            string name = reader.GetString(tr.Name);
            string ns = reader.GetString(tr.Namespace);
            string full;
            string? asm = null;
            if (tr.ResolutionScope.Kind == HandleKind.TypeReference)
            {
                var parent = GetTypeFromReference(reader, (TypeReferenceHandle)tr.ResolutionScope, 0);
                if (parent == null || string.IsNullOrEmpty(parent.FullName)) return null;
                full = parent.FullName + "/" + name;
                asm = parent.Assembly;
            }
            else
            {
                full = string.IsNullOrEmpty(ns) ? name : ns + "." + name;
                if (tr.ResolutionScope.Kind == HandleKind.AssemblyReference)
                    asm = reader.GetString(reader.GetAssemblyReference((AssemblyReferenceHandle)tr.ResolutionScope).Name);
                else if (tr.ResolutionScope.Kind == HandleKind.ModuleDefinition)
                    asm = _currentAsm;
            }
            return new BfDecodedType { Assembly = asm, FullName = full };
        }

        public BfDecodedType? GetGenericInstantiation(BfDecodedType? genericType, System.Collections.Immutable.ImmutableArray<BfDecodedType?> typeArguments)
        {
            if (genericType?.FullName == "System.Collections.Generic.List`1"
                && typeArguments.Length == 1
                && typeArguments[0] is { Assembly: string elemAsm, FullName: string elemFull }
                && !string.IsNullOrEmpty(elemAsm)
                && !string.IsNullOrEmpty(elemFull))
            {
                _onListElement(elemAsm, elemFull);
            }
            return null;
        }

        public BfDecodedType? GetPrimitiveType(PrimitiveTypeCode typeCode) => null;
        public BfDecodedType? GetTypeFromSpecification(MetadataReader reader, object? genericContext, TypeSpecificationHandle handle, byte rawTypeKind) => null;
        public BfDecodedType? GetSZArrayType(BfDecodedType? elementType) => null;
        public BfDecodedType? GetArrayType(BfDecodedType? elementType, ArrayShape shape) => null;
        public BfDecodedType? GetByReferenceType(BfDecodedType? elementType) => null;
        public BfDecodedType? GetPointerType(BfDecodedType? elementType) => null;
        public BfDecodedType? GetPinnedType(BfDecodedType? elementType) => null;
        public BfDecodedType? GetModifiedType(BfDecodedType? modifier, BfDecodedType? unmodifiedType, bool isRequired) => unmodifiedType;
        public BfDecodedType? GetFunctionPointerType(MethodSignature<BfDecodedType?> signature) => null;
        public BfDecodedType? GetGenericMethodParameter(object? genericContext, int index) => null;
        public BfDecodedType? GetGenericTypeParameter(object? genericContext, int index) => null;
    }

    static OdinDecodedType? CloseOdinGenericType(OdinDecodedType genericType, OdinDecodedType?[] typeArguments)
    {
        for (int i = 0; i < typeArguments.Length; i++)
        {
            if (typeArguments[i] == null) return null;
        }
        var sb = new System.Text.StringBuilder();
        sb.Append(genericType.FullName.Replace('/', '+'));
        sb.Append('[');
        for (int i = 0; i < typeArguments.Length; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append('[').Append(typeArguments[i]!.RdSpec).Append(']');
        }
        sb.Append("], ").Append(genericType.Assembly);
        return new OdinDecodedType
        {
            RdSpec = sb.ToString(),
            Assembly = genericType.Assembly,
            FullName = genericType.FullName,
        };
    }

    static OdinDecodedType? MakeOdinArrayType(OdinDecodedType? elementType)
    {
        if (elementType == null) return null;
        int comma = elementType.RdSpec.LastIndexOf(", ", StringComparison.Ordinal);
        if (comma < 0) return null;
        string typePart = elementType.RdSpec.Substring(0, comma);
        string asmPart = elementType.RdSpec.Substring(comma + 2);
        return new OdinDecodedType
        {
            RdSpec = $"{typePart}[], {asmPart}",
            Assembly = elementType.Assembly,
            FullName = elementType.FullName + "[]",
        };
    }

    static void CollectOdinGenericTypeTemplates(
        MetadataReader reader,
        string currentAsmName,
        Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> definedTypesByAsm,
        HashSet<(string Assembly, string FullName)> enumTypes,
        HashSet<(string Assembly, string FullName)> structTypes,
        Dictionary<(string Assembly, string FullName), List<OdinTypeExpr>> genericTemplates)
    {
        var provider = new OdinSignatureTypeProvider(currentAsmName, definedTypesByAsm, enumTypes, structTypes);
        foreach (var tdHandle in reader.TypeDefinitions)
        {
            var td = reader.GetTypeDefinition(tdHandle);
            if ((td.Attributes & TypeAttributes.Interface) != 0)
                continue;
            string fullName = GetFullTypeName(reader, tdHandle);
            if (string.IsNullOrEmpty(fullName) || fullName.Contains('<') || !fullName.Contains('`'))
                continue;

            List<OdinTypeExpr>? templates = null;
            if (!td.BaseType.IsNil && td.BaseType.Kind == HandleKind.TypeSpecification)
            {
                try
                {
                    var baseExpr = reader.GetTypeSpecification((TypeSpecificationHandle)td.BaseType)
                        .DecodeSignature(provider, null);
                    if (baseExpr != null && baseExpr.ReferencesGenericParam())
                    {
                        templates ??= new List<OdinTypeExpr>();
                        templates.Add(baseExpr);
                    }
                }
                catch
                {
                    // Ignore unsupported or malformed generic base signatures.
                }
            }

            foreach (var fieldHandle in td.GetFields())
            {
                try
                {
                    var fd = reader.GetFieldDefinition(fieldHandle);
                    if ((fd.Attributes & FieldAttributes.Static) != 0)
                        continue;
                    var fieldExpr = fd.DecodeSignature(provider, null);
                    if (fieldExpr != null && fieldExpr.ReferencesGenericParam())
                    {
                        templates ??= new List<OdinTypeExpr>();
                        templates.Add(fieldExpr);
                    }
                }
                catch
                {
                    // Ignore unsupported or malformed field signatures.
                }
            }

            if (templates != null)
            {
                var key = (currentAsmName, fullName);
                if (!genericTemplates.TryGetValue(key, out var existing))
                    genericTemplates[key] = templates;
                else
                    existing.AddRange(templates);
            }
        }
    }

    static void CollectOdinSerializerRdTypes(
        MetadataReader reader,
        string currentAsmName,
        HashSet<string> sirenixDefinedTypes,
        Dictionary<string, (string CanonicalAsm, HashSet<string> Types)> definedTypesByAsm,
        HashSet<(string Assembly, string FullName)> enumTypes,
        HashSet<(string Assembly, string FullName)> structTypes,
        HashSet<string> odinUnityBaseTypes,
        Dictionary<(string Assembly, string FullName), List<OdinTypeExpr>> genericTemplates,
        HashSet<string> expandedGenericInsts,
        HashSet<string> emitted,
        List<string> output)
    {
        const int MaxGenericTemplateDepth = 8;

        void EmitIfDefined(string formatterDefName, string closedRdName)
        {
            if (sirenixDefinedTypes.Contains(formatterDefName) && emitted.Add(closedRdName))
                output.Add(closedRdName);
        }

        static bool IsWellKnownOdinValueType(OdinDecodedType t)
        {
            if (t.Assembly.Equals("UnityEngine.CoreModule", StringComparison.OrdinalIgnoreCase))
            {
                return t.FullName is "UnityEngine.Color"
                    or "UnityEngine.Color32"
                    or "UnityEngine.Vector2"
                    or "UnityEngine.Vector3"
                    or "UnityEngine.Vector4"
                    or "UnityEngine.Vector2Int"
                    or "UnityEngine.Vector3Int"
                    or "UnityEngine.Quaternion"
                    or "UnityEngine.Rect"
                    or "UnityEngine.RectInt"
                    or "UnityEngine.Bounds"
                    or "UnityEngine.BoundsInt"
                    or "UnityEngine.Matrix4x4"
                    or "UnityEngine.LayerMask"
                    or "UnityEngine.Ray"
                    or "UnityEngine.Ray2D"
                    or "UnityEngine.Plane"
                    or "UnityEngine.Pose"
                    or "UnityEngine.Keyframe"
                    or "UnityEngine.GradientColorKey"
                    or "UnityEngine.GradientAlphaKey"
                    or "UnityEngine.RangeInt"
                    or "UnityEngine.Hash128"
                    or "UnityEngine.BoneWeight"
                    or "UnityEngine.BoneWeight1"
                    or "UnityEngine.Touch"
                    or "UnityEngine.RaycastHit"
                    or "UnityEngine.RaycastHit2D";
            }
            if (t.Assembly.Equals("System.Private.CoreLib", StringComparison.OrdinalIgnoreCase))
            {
                return t.FullName is "System.Guid"
                    or "System.DateTime"
                    or "System.TimeSpan"
                    or "System.Decimal";
            }
            return false;
        }

        // Preserve Odin PrimitiveArrayFormatter<T> for all CLR primitive types whenever Sirenix
        // defines it so Odin-serialized int[]/float[]/byte[] arrays never fail under NativeAOT.
        if (sirenixDefinedTypes.Contains("Sirenix.Serialization.PrimitiveArrayFormatter`1"))
        {
            foreach (string prim in new[]
            {
                "System.Boolean", "System.Byte", "System.SByte",
                "System.Int16", "System.UInt16", "System.Int32", "System.UInt32",
                "System.Int64", "System.UInt64", "System.Single", "System.Double",
                "System.Char", "System.Decimal",
            })
            {
                EmitIfDefined("Sirenix.Serialization.PrimitiveArrayFormatter`1",
                    $"Sirenix.Serialization.PrimitiveArrayFormatter`1[[{prim}, System.Private.CoreLib]]");
            }
        }
        // Preserve canonical reference-type instantiations for Odin ArrayFormatter<T> and
        // ListFormatter<T> so reference-type arrays/lists share __Canon under NativeAOT.
        EmitIfDefined("Sirenix.Serialization.ArrayFormatter`1",
            "Sirenix.Serialization.ArrayFormatter`1[[System.Object, System.Private.CoreLib]]");
        EmitIfDefined("Sirenix.Serialization.ListFormatter`1",
            "Sirenix.Serialization.ListFormatter`1[[System.Object, System.Private.CoreLib]]");

        var reachableTypes = new Queue<string>();
        var visitedTypes = new HashSet<string>(StringComparer.Ordinal);
        void EnqueueType(OdinDecodedType? t)
        {
            if (t == null || string.IsNullOrEmpty(t.FullName) || IsSystemOrUnityEngineAssembly(t.Assembly))
                return;
            if (t.Assembly.Equals(currentAsmName, StringComparison.OrdinalIgnoreCase) && visitedTypes.Add(t.FullName))
                reachableTypes.Enqueue(t.FullName);
        }

        void EmitValueTypeHelpers(OdinDecodedType t)
        {
            EnqueueType(t);
            if (t.IsEnum)
            {
                EmitIfDefined("Sirenix.Serialization.EnumSerializer`1",
                    $"Sirenix.Serialization.EnumSerializer`1[[{t.RdSpec}]]");
            }
            else if (t.IsUserStruct || IsWellKnownOdinValueType(t))
            {
                EmitIfDefined("Sirenix.Serialization.ComplexTypeSerializer`1",
                    $"Sirenix.Serialization.ComplexTypeSerializer`1[[{t.RdSpec}]]");
                EmitIfDefined("Sirenix.Serialization.ReflectionFormatter`1",
                    $"Sirenix.Serialization.ReflectionFormatter`1[[{t.RdSpec}]]");
            }
        }

        void EmitEnumComparerHelpers(OdinDecodedType t)
        {
            if (!t.IsEnum)
                return;
            string comparerType = $"System.Collections.Generic.EnumEqualityComparer`1[[{t.RdSpec}]]";
            if (emitted.Add(comparerType))
                output.Add(comparerType);
            EmitIfDefined("Sirenix.Serialization.SerializableFormatter`1",
                $"Sirenix.Serialization.SerializableFormatter`1[[{comparerType}, System.Private.CoreLib]]");
        }

        OdinDecodedType? EvaluateExpr(OdinTypeExpr? expr, OdinDecodedType?[]? typeArgs, int depth)
        {
            if (expr == null)
                return null;
            if (expr.Concrete != null)
                return expr.Concrete;
            if (expr.GenericParamIndex >= 0)
            {
                return typeArgs != null && expr.GenericParamIndex < typeArgs.Length
                    ? typeArgs[expr.GenericParamIndex]
                    : null;
            }
            if (expr.ArrayElement != null)
            {
                var elem = EvaluateExpr(expr.ArrayElement, typeArgs, depth);
                if (elem != null
                    && !elem.IsPrimitive
                    && (elem.IsEnum
                        || elem.IsUserStruct
                        || IsWellKnownOdinValueType(elem)
                        || !IsSystemOrUnityEngineAssembly(elem.Assembly)))
                {
                    EmitIfDefined("Sirenix.Serialization.ArrayFormatter`1",
                        $"Sirenix.Serialization.ArrayFormatter`1[[{elem.RdSpec}]]");
                    EmitValueTypeHelpers(elem);
                }
                return MakeOdinArrayType(elem);
            }
            if (expr.GenericDef != null && expr.GenericArgs != null)
            {
                var gDef = EvaluateExpr(expr.GenericDef, typeArgs, depth);
                var evaluatedArgs = new OdinDecodedType?[expr.GenericArgs.Length];
                for (int i = 0; i < expr.GenericArgs.Length; i++)
                    evaluatedArgs[i] = EvaluateExpr(expr.GenericArgs[i], typeArgs, depth);
                if (gDef == null || string.IsNullOrEmpty(gDef.FullName))
                    return null;
                OnGeneric(gDef, evaluatedArgs, depth);
                return CloseOdinGenericType(gDef, evaluatedArgs);
            }
            return null;
        }

        void OnGeneric(OdinDecodedType genericDef, OdinDecodedType?[] args, int depth)
        {
            switch (genericDef.FullName)
            {
                case "System.Collections.Generic.Dictionary`2" when args.Length == 2 && args[0] != null && args[1] != null:
                {
                    var k = args[0]!;
                    var v = args[1]!;
                    EmitIfDefined("Sirenix.Serialization.DictionaryFormatter`2",
                        $"Sirenix.Serialization.DictionaryFormatter`2[[{k.RdSpec}],[{v.RdSpec}]]");
                    EmitIfDefined("Sirenix.Serialization.KeyValuePairFormatter`2",
                        $"Sirenix.Serialization.KeyValuePairFormatter`2[[{k.RdSpec}],[{v.RdSpec}]]");
                    EmitValueTypeHelpers(k);
                    EmitEnumComparerHelpers(k);
                    EmitValueTypeHelpers(v);
                    break;
                }
                case "System.Collections.Generic.List`1" when args.Length == 1 && args[0] != null:
                {
                    var elem = args[0]!;
                    if (elem.IsEnum
                        || elem.IsUserStruct
                        || IsWellKnownOdinValueType(elem)
                        || !IsSystemOrUnityEngineAssembly(elem.Assembly))
                    {
                        EmitIfDefined("Sirenix.Serialization.ListFormatter`1",
                            $"Sirenix.Serialization.ListFormatter`1[[{elem.RdSpec}]]");
                        EmitValueTypeHelpers(elem);
                    }
                    break;
                }
                case "System.Collections.Generic.HashSet`1" when args.Length == 1 && args[0] != null:
                {
                    var elem = args[0]!;
                    EmitIfDefined("Sirenix.Serialization.HashSetFormatter`1",
                        $"Sirenix.Serialization.HashSetFormatter`1[[{elem.RdSpec}]]");
                    EmitValueTypeHelpers(elem);
                    EmitEnumComparerHelpers(elem);
                    break;
                }
                case "System.Collections.Generic.Queue`1" when args.Length == 1 && args[0] != null:
                {
                    var elem = args[0]!;
                    string qSpec = $"System.Collections.Generic.Queue`1[[{elem.RdSpec}]], System.Collections";
                    EmitIfDefined("Sirenix.Serialization.QueueFormatter`2",
                        $"Sirenix.Serialization.QueueFormatter`2[[{qSpec}],[{elem.RdSpec}]]");
                    EmitValueTypeHelpers(elem);
                    break;
                }
                case "System.Collections.Generic.Stack`1" when args.Length == 1 && args[0] != null:
                {
                    var elem = args[0]!;
                    string sSpec = $"System.Collections.Generic.Stack`1[[{elem.RdSpec}]], System.Collections";
                    EmitIfDefined("Sirenix.Serialization.StackFormatter`2",
                        $"Sirenix.Serialization.StackFormatter`2[[{sSpec}],[{elem.RdSpec}]]");
                    EmitValueTypeHelpers(elem);
                    break;
                }
                case "System.Collections.Generic.KeyValuePair`2" when args.Length == 2 && args[0] != null && args[1] != null:
                {
                    var k = args[0]!;
                    var v = args[1]!;
                    if (k.IsEnum || k.IsUserStruct || v.IsEnum || v.IsUserStruct)
                    {
                        EmitIfDefined("Sirenix.Serialization.KeyValuePairFormatter`2",
                            $"Sirenix.Serialization.KeyValuePairFormatter`2[[{k.RdSpec}],[{v.RdSpec}]]");
                        EmitValueTypeHelpers(k);
                        EmitValueTypeHelpers(v);
                    }
                    break;
                }
                case "System.Nullable`1" when args.Length == 1 && args[0] != null:
                {
                    var elem = args[0]!;
                    if (elem.IsEnum || elem.IsUserStruct)
                    {
                        EmitIfDefined("Sirenix.Serialization.NullableFormatter`1",
                            $"Sirenix.Serialization.NullableFormatter`1[[{elem.RdSpec}]]");
                        EmitValueTypeHelpers(elem);
                    }
                    break;
                }
                default:
                {
                    if (depth >= MaxGenericTemplateDepth || IsSystemOrUnityEngineAssembly(genericDef.Assembly))
                        break;
                    if (!genericTemplates.TryGetValue((genericDef.Assembly, genericDef.FullName), out var templates))
                        break;
                    bool hasAnyArg = false;
                    var keySb = new System.Text.StringBuilder(genericDef.RdSpec);
                    keySb.Append('<');
                    for (int i = 0; i < args.Length; i++)
                    {
                        if (i > 0) keySb.Append(',');
                        if (args[i] != null)
                        {
                            hasAnyArg = true;
                            keySb.Append(args[i]!.RdSpec);
                        }
                        else
                        {
                            keySb.Append('_');
                        }
                    }
                    keySb.Append('>');
                    if (!hasAnyArg || !expandedGenericInsts.Add(keySb.ToString()))
                        break;
                    foreach (var tmpl in templates)
                    {
                        var evaluated = EvaluateExpr(tmpl, args, depth + 1);
                        if (evaluated != null)
                            EmitValueTypeHelpers(evaluated);
                    }
                    break;
                }
            }
        }

        var provider = new OdinSignatureTypeProvider(
            currentAsmName,
            definedTypesByAsm,
            enumTypes,
            structTypes);

        int typeSpecCount = reader.GetTableRowCount(TableIndex.TypeSpec);
        for (int row = 1; row <= typeSpecCount; row++)
        {
            var tsHandle = MetadataTokens.TypeSpecificationHandle(row);
            try
            {
                var expr = reader.GetTypeSpecification(tsHandle).DecodeSignature(provider, null);
                EvaluateExpr(expr, null, 0);
            }
            catch
            {
                // Ignore unsupported or malformed TypeSpecifications.
            }
        }

        var fieldsByType = new Dictionary<string, List<OdinDecodedType>>(StringComparer.Ordinal);
        foreach (var tdHandle in reader.TypeDefinitions)
        {
            var td = reader.GetTypeDefinition(tdHandle);
            string fullName = GetFullTypeName(reader, tdHandle);
            if (string.IsNullOrEmpty(fullName) || fullName.Contains('<'))
                continue;
#pragma warning disable SYSLIB0050 // Detecting [Serializable] metadata for Odin serializer parity.
            bool isSerializable = (td.Attributes & TypeAttributes.Serializable) != 0;
#pragma warning restore SYSLIB0050
            bool isEnum = enumTypes.Contains((currentAsmName, fullName));
            bool isInterface = (td.Attributes & TypeAttributes.Interface) != 0;
            bool isSeed = odinUnityBaseTypes.Contains(fullName)
                || (isSerializable && !isEnum && !isInterface);
            if (isSeed && visitedTypes.Add(fullName))
                reachableTypes.Enqueue(fullName);
            List<OdinDecodedType>? typeFields = null;
            foreach (var fieldHandle in td.GetFields())
            {
                try
                {
                    var fd = reader.GetFieldDefinition(fieldHandle);
                    if ((fd.Attributes & FieldAttributes.Static) != 0)
                        continue;
                    var expr = fd.DecodeSignature(provider, null);
                    var decoded = EvaluateExpr(expr, null, 0);
                    if (decoded != null)
                    {
                        typeFields ??= new List<OdinDecodedType>();
                        typeFields.Add(decoded);
                    }
                }
                catch
                {
                    // Ignore unsupported or malformed field signatures.
                }
            }
            if (typeFields != null)
                fieldsByType[fullName] = typeFields;
        }

        // Transitively emit value-type formatters for nested user structs/enums referenced by
        // Odin Unity types, [Serializable] types, and generic collection arguments.
        while (reachableTypes.Count > 0)
        {
            string typeName = reachableTypes.Dequeue();
            if (!fieldsByType.TryGetValue(typeName, out var fieldTypes))
                continue;
            foreach (var fieldType in fieldTypes)
                EmitValueTypeHelpers(fieldType);
        }
    }
}
