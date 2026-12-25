#nullable enable
using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;
using UnityEngine;

namespace Unbound.StandaloneHost;

/// <summary>
/// Shared packed shader and compute shader registry/importer used by Desktop, Android, and iOS
/// standalone hosts. Resolves packed shader GUIDs, strips/applies ShaderLab headers, and exposes
/// packed source lookups to <see cref="BuiltinShaders.PackedSourceLookup"/>.
/// </summary>
internal static class PackedShaderRegistry
{
    static readonly Dictionary<string, string> s_ShaderNameByGuid = new(StringComparer.OrdinalIgnoreCase);
    static readonly Dictionary<string, string> s_ShaderHeaders = new(StringComparer.Ordinal);
    static readonly Dictionary<string, Shader> s_ProjectShaders = new(StringComparer.Ordinal);

    internal static void Reset()
    {
        s_ShaderNameByGuid.Clear();
        s_ShaderHeaders.Clear();
        s_ProjectShaders.Clear();
        BuiltinShaders.PackedSourceLookup = null;
    }

    internal static void AddShaderGuid(string guid, string shaderName)
    {
        if (!string.IsNullOrEmpty(guid) && !string.IsNullOrEmpty(shaderName))
            s_ShaderNameByGuid[guid] = shaderName;
    }

    internal static void AddShaderHeader(string name, string header)
    {
        if (!string.IsNullOrEmpty(name) && !string.IsNullOrEmpty(header))
            s_ShaderHeaders[name] = header;
    }

    internal static void EnablePackedSourceLookup()
    {
        BuiltinShaders.PackedSourceLookup = LookupHeader;
    }

    static string? LookupHeader(string? name) =>
        !string.IsNullOrEmpty(name) && s_ShaderHeaders.TryGetValue(name, out var hdr) ? hdr : null;

    internal static void ApplyShaderHeaderState(Shader? shader, string? name)
    {
        if (shader == null || string.IsNullOrEmpty(name)) return;
        if (s_ShaderHeaders.TryGetValue(name, out var header) && !string.IsNullOrEmpty(header))
        {
            int q = ShaderLab.Queue(header);
            if (q > 0) shader.m_RenderQueue = q;
            shader.m_PassState = ShaderLab.ParsePassState(header);
            BuiltinShaders.ApplySource(shader, header);
        }
    }

    internal static void RegisterImporters(
        IReadOnlyDictionary<string, string>? shaderGuids,
        IReadOnlyDictionary<string, string>? shaderHeaders,
        bool allowComputeFileFallback = false)
    {
        Reset();
        if (shaderGuids != null)
        {
            foreach (var kv in shaderGuids)
                s_ShaderNameByGuid[kv.Key] = kv.Value;
        }
        if (shaderHeaders != null)
        {
            foreach (var kv in shaderHeaders)
                s_ShaderHeaders[kv.Key] = kv.Value;
        }
        EnablePackedSourceLookup();
        AssetImporters.EnsureRegistered();
        AssetDatabaseRuntime.Importers["shader"] = ImportPackedShader;
        AssetDatabaseRuntime.Importers["compute"] = allowComputeFileFallback
            ? ImportPackedComputeShaderWithFileFallback
            : ImportPackedComputeShader;
    }

    internal static LoadedFile ImportPackedShader(AssetDatabaseRuntime.AssetInfo info)
    {
        string shaderName = !string.IsNullOrEmpty(info.Path) ? info.Path : info.Guid;
        if (!string.IsNullOrEmpty(info.Guid)
            && s_ShaderNameByGuid.TryGetValue(info.Guid, out var mapped)
            && !string.IsNullOrEmpty(mapped))
        {
            shaderName = mapped;
        }
        if (!s_ProjectShaders.TryGetValue(shaderName, out var shader) || shader == null)
        {
            using (ObjectRegistry.AsAssets())
                shader = Shader.Create(shaderName, BuiltinShaders.DefaultQueue(shaderName));
            ApplyShaderHeaderState(shader, shaderName);
            shader.IsPersistentAsset = true;
            s_ProjectShaders[shaderName] = shader;
        }
        var file = new LoadedFile { MainObject = shader };
        file.Objects[4800000] = shader;
        file.Objects[-6465566751694194690] = shader;
        return file;
    }

    internal static LoadedFile ImportPackedComputeShader(AssetDatabaseRuntime.AssetInfo info)
    {
        string path = !string.IsNullOrEmpty(info.Path) ? info.Path : info.Guid;
        string name = Path.GetFileNameWithoutExtension(path);
        string stub = !string.IsNullOrEmpty(path) && s_ShaderHeaders.TryGetValue(path, out var h)
            ? h
            : "";
        var shader = ComputeShader.FromFile(path, name, stub);
        var file = new LoadedFile { MainObject = shader };
        file.Objects[ComputeShaderImporter.FileId] = shader;
        return file;
    }

    internal static LoadedFile ImportPackedComputeShaderWithFileFallback(AssetDatabaseRuntime.AssetInfo info)
    {
        string path = !string.IsNullOrEmpty(info.Path) ? info.Path : info.Guid;
        string name = Path.GetFileNameWithoutExtension(path);
        string stub = !string.IsNullOrEmpty(path) && s_ShaderHeaders.TryGetValue(path, out var h)
            ? h
            : (!string.IsNullOrEmpty(info.File) && File.Exists(info.File)
                ? File.ReadAllText(info.File)
                : "");
        var shader = ComputeShader.FromFile(path, name, stub);
        var file = new LoadedFile { MainObject = shader };
        file.Objects[ComputeShaderImporter.FileId] = shader;
        return file;
    }
}
