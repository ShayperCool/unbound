using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using UnityEditor;

namespace Unbound.Host;

internal sealed class ScriptRefItem
{
    public string Guid { get; set; } = "";
    public long FileId { get; set; }
}

internal sealed class FilterOnValidateScriptsRequest
{
    public List<ScriptRefItem> Scripts { get; set; } = new();
}

internal sealed class FilterOnValidateScriptsResponse
{
    public List<ScriptRefItem> Matching { get; set; } = new();
}

internal sealed class ValidateBuildDocumentItem
{
    public string Id { get; set; } = "";
    public string Kind { get; set; } = "";
    public string Guid { get; set; } = "";
    public string Path { get; set; } = "";
    public string Uyb2Path { get; set; } = "";
}

internal sealed class ValidateBuildDocumentsRequest
{
    public List<ValidateBuildDocumentItem> Documents { get; set; } = new();
}

internal sealed class ValidatedObjectPatchDto
{
    public long FileId { get; set; }
    public string FieldsYaml { get; set; } = "";
}

internal sealed class ValidateBuildDocumentResult
{
    public string Id { get; set; } = "";
    public List<ValidatedObjectPatchDto> Patches { get; set; } = new();
}

internal sealed class ValidateBuildDocumentsResponse
{
    public List<ValidateBuildDocumentResult> Results { get; set; } = new();
}

public static partial class BuildCallbacksHost
{
    internal static FilterOnValidateScriptsResponse FilterOnValidateScripts(
        FilterOnValidateScriptsRequest request)
    {
        var resp = new FilterOnValidateScriptsResponse();
        if (request?.Scripts == null || request.Scripts.Count == 0)
            return resp;

        var matching = BuildDocumentValidator.FilterOnValidateScripts(
            request.Scripts.Select(s => (s.Guid ?? "", s.FileId)));
        foreach (var (guid, fileId) in matching)
        {
            resp.Matching.Add(new ScriptRefItem
            {
                Guid = guid.ToLowerInvariant(),
                FileId = fileId,
            });
        }
        return resp;
    }

    internal static ValidateBuildDocumentsResponse ValidateBuildDocuments(
        ValidateBuildDocumentsRequest request)
    {
        var resp = new ValidateBuildDocumentsResponse();
        if (request?.Documents == null || request.Documents.Count == 0)
            return resp;

        string prevCwd = Directory.GetCurrentDirectory();
        string workDir = !string.IsNullOrEmpty(s_WorkingDirectory) && Directory.Exists(s_WorkingDirectory)
            ? s_WorkingDirectory
            : UnityEngine.ProjectInfo.ProjectPath;
        bool changedCwd = !string.IsNullOrEmpty(workDir) && Directory.Exists(workDir);
        if (changedCwd) Directory.SetCurrentDirectory(workDir);
        try
        {
            foreach (var item in request.Documents)
            {
                if (string.IsNullOrEmpty(item.Uyb2Path) || !File.Exists(item.Uyb2Path))
                    continue;
                try
                {
                    var patches = BuildDocumentValidator.ValidateUyb2File(
                        item.Uyb2Path, item.Kind, item.Guid, item.Path);
                    if (patches.Count == 0) continue;
                    var result = new ValidateBuildDocumentResult { Id = item.Id };
                    for (int i = 0; i < patches.Count; i++)
                    {
                        result.Patches.Add(new ValidatedObjectPatchDto
                        {
                            FileId = patches[i].FileId,
                            FieldsYaml = patches[i].FieldsYaml,
                        });
                    }
                    resp.Results.Add(result);
                }
                catch (Exception e)
                {
                    UnityEngine.Debug.LogWarning(
                        $"Unbound: OnValidate build baking skipped for '{item.Path}' ({item.Guid}): {e.Message}");
                }
            }
        }
        finally
        {
            if (changedCwd && Directory.Exists(prevCwd))
                Directory.SetCurrentDirectory(prevCwd);
        }

        return resp;
    }
}
