using System;
using System.Collections.Generic;
using System.Globalization;
using System.Reflection;
using System.Text.Json;
using System.Text.Json.Nodes;
using UnityEditor;

namespace Unbound.Runtime
{
    internal static partial class EditMcpBridge
    {
        static bool s_InBatchExecute;

        static readonly HashSet<string> s_NonBatchableTools = new HashSet<string>(StringComparer.Ordinal)
        {
            // Recursive batching is explicitly forbidden.
            "batch_execute",
            // Session/process lifecycle and async multi-frame/Rust-handled transitions.
            "session_close",
            "session_status",
            "console_read",
            "console_clear",
            "play_enter",
            "play_stop",
            "play_step",
            "scripts_compile",
            "tests_run",
            "wait_frames",
            "wait_for",
            "input_mouse",
            "input_key",
            "input_text",
            "screenshot",
            "_wait_for_probe",
        };

        static readonly HashSet<string> s_UndoControlTools = new HashSet<string>(StringComparer.Ordinal)
        {
            "undo_begin_group",
            "undo_end_group",
            "undo",
            "redo",
        };

        static JsonNode HandleBatchExecute(JsonElement args)
        {
            if (s_InBatchExecute)
                throw new McpError("recursive_batch", "Nested 'batch_execute' calls are not allowed.");

            if (!TryProp(args, "operations", out var opsEl) || opsEl.ValueKind != JsonValueKind.Array)
                throw new McpError("invalid_argument", "Parameter 'operations' must be a non-empty array of { tool, arguments? } objects.");

            int total = opsEl.GetArrayLength();
            if (total == 0)
                throw new McpError("invalid_argument", "Parameter 'operations' must contain at least one operation.");

            bool stopOnError = GetBool(args, "stopOnError") ?? true;
            string undoGroupName = GetString(args, "undoGroupName");
            bool manageUndoGroup = !string.IsNullOrEmpty(undoGroupName);

            // Validate every operation up front before executing anything so invalid batches leave zero partial mutations.
            var parsedOps = new List<(string Tool, JsonElement RawArgs, bool HasArgs)>(total);
            for (int i = 0; i < total; i++)
            {
                var item = opsEl[i];
                if (item.ValueKind != JsonValueKind.Object)
                {
                    throw new McpError(
                        "invalid_argument",
                        $"Operation at index {i} must be an object with 'tool' and optional 'arguments'.",
                        new JsonObject { ["index"] = i });
                }

                string opTool = GetString(item, "tool");
                if (string.IsNullOrWhiteSpace(opTool))
                {
                    throw new McpError(
                        "invalid_argument",
                        $"Operation at index {i} is missing required string 'tool'.",
                        new JsonObject { ["index"] = i });
                }

                if (opTool == "batch_execute")
                {
                    throw new McpError(
                        "recursive_batch",
                        $"Operation at index {i} cannot invoke 'batch_execute' recursively.",
                        new JsonObject { ["index"] = i, ["tool"] = opTool });
                }

                if (s_NonBatchableTools.Contains(opTool))
                {
                    throw new McpError(
                        "disallowed_in_batch",
                        $"Tool '{opTool}' at index {i} cannot be executed inside 'batch_execute'. Invoke it directly instead.",
                        new JsonObject { ["index"] = i, ["tool"] = opTool });
                }

                if (manageUndoGroup && s_UndoControlTools.Contains(opTool))
                {
                    throw new McpError(
                        "disallowed_in_batch",
                        $"Undo control tool '{opTool}' at index {i} cannot be used while 'batch_execute' is managing 'undoGroupName'.",
                        new JsonObject { ["index"] = i, ["tool"] = opTool });
                }

                bool hasArgs = TryProp(item, "arguments", out var opArgs);
                if (hasArgs && opArgs.ValueKind != JsonValueKind.Object && opArgs.ValueKind != JsonValueKind.Null)
                {
                    throw new McpError(
                        "invalid_argument",
                        $"Operation at index {i} ('{opTool}') has non-object 'arguments'.",
                        new JsonObject { ["index"] = i, ["tool"] = opTool });
                }

                parsedOps.Add((opTool, hasArgs && opArgs.ValueKind == JsonValueKind.Object ? opArgs : default, hasArgs && opArgs.ValueKind == JsonValueKind.Object));
            }

            var resultsArray = new JsonArray();
            var stepResults = new List<JsonNode>(total);
            int succeeded = 0;
            int failed = 0;
            int? failedIndex = null;
            bool stoppedOnError = false;

            int? prevExplicitUndoGroup = s_ExplicitUndoGroup;
            string prevExplicitUndoGroupName = s_ExplicitUndoGroupName;
            int managedGroup = -1;
            if (manageUndoGroup && !s_ExplicitUndoGroup.HasValue)
            {
                Undo.IncrementCurrentGroup();
                managedGroup = Undo.GetCurrentGroup();
                Undo.SetCurrentGroupName(undoGroupName);
                s_ExplicitUndoGroup = managedGroup;
                s_ExplicitUndoGroupName = undoGroupName;
            }

            s_InBatchExecute = true;
            try
            {
                for (int i = 0; i < parsedOps.Count; i++)
                {
                    var (opTool, rawOpArgs, hasArgs) = parsedOps[i];
                    JsonDocument resolvedDoc = null;
                    try
                    {
                        JsonElement execArgs = default;
                        if (hasArgs)
                        {
                            if (ContainsBatchReference(rawOpArgs))
                            {
                                var resolvedNode = ResolveBatchNode(rawOpArgs, stepResults, i);
                                resolvedDoc = JsonDocument.Parse(resolvedNode.ToJsonString(s_JsonOptions));
                                execArgs = resolvedDoc.RootElement;
                            }
                            else
                            {
                                execArgs = rawOpArgs;
                            }
                        }

                        JsonNode stepOut = Dispatch(opTool, execArgs) ?? new JsonObject();
                        stepResults.Add(stepOut);
                        succeeded++;
                        resultsArray.Add(new JsonObject
                        {
                            ["index"] = i,
                            ["tool"] = opTool,
                            ["ok"] = true,
                            ["result"] = stepOut.DeepClone(),
                        });
                    }
                    catch (McpError err)
                    {
                        stepResults.Add(null);
                        failed++;
                        failedIndex ??= i;
                        var errObj = new JsonObject
                        {
                            ["code"] = err.Code,
                            ["message"] = err.Message ?? "",
                            ["phase"] = CurrentPhaseName(),
                        };
                        if (err.Details != null) errObj["details"] = err.Details.DeepClone();
                        resultsArray.Add(new JsonObject
                        {
                            ["index"] = i,
                            ["tool"] = opTool,
                            ["ok"] = false,
                            ["error"] = errObj,
                        });
                        if (stopOnError)
                        {
                            stoppedOnError = true;
                            break;
                        }
                    }
                    catch (TargetInvocationException tie) when (tie.InnerException != null)
                    {
                        stepResults.Add(null);
                        failed++;
                        failedIndex ??= i;
                        resultsArray.Add(new JsonObject
                        {
                            ["index"] = i,
                            ["tool"] = opTool,
                            ["ok"] = false,
                            ["error"] = new JsonObject
                            {
                                ["code"] = "exception",
                                ["message"] = tie.InnerException.Message ?? "",
                                ["phase"] = CurrentPhaseName(),
                            },
                        });
                        if (stopOnError)
                        {
                            stoppedOnError = true;
                            break;
                        }
                    }
                    catch (Exception ex)
                    {
                        stepResults.Add(null);
                        failed++;
                        failedIndex ??= i;
                        resultsArray.Add(new JsonObject
                        {
                            ["index"] = i,
                            ["tool"] = opTool,
                            ["ok"] = false,
                            ["error"] = new JsonObject
                            {
                                ["code"] = "exception",
                                ["message"] = $"Tool '{opTool}' failed: {ex.Message}",
                                ["phase"] = CurrentPhaseName(),
                            },
                        });
                        if (stopOnError)
                        {
                            stoppedOnError = true;
                            break;
                        }
                    }
                    finally
                    {
                        resolvedDoc?.Dispose();
                    }
                }
            }
            finally
            {
                s_InBatchExecute = false;
                if (managedGroup >= 0)
                {
                    s_ExplicitUndoGroup = prevExplicitUndoGroup;
                    s_ExplicitUndoGroupName = prevExplicitUndoGroupName;
                    Undo.CollapseUndoOperations(managedGroup);
                }
            }

            var response = new JsonObject
            {
                ["ok"] = failed == 0,
                ["total"] = total,
                ["completed"] = resultsArray.Count,
                ["succeeded"] = succeeded,
                ["failed"] = failed,
                ["stoppedOnError"] = stoppedOnError,
                ["results"] = resultsArray,
            };
            if (failedIndex.HasValue) response["failedIndex"] = failedIndex.Value;
            if (manageUndoGroup) response["undoGroupName"] = undoGroupName;
            return response;
        }

        static bool ContainsBatchReference(JsonElement el)
        {
            switch (el.ValueKind)
            {
                case JsonValueKind.String:
                    return TryParseBatchReference(el.GetString(), out _, out _);
                case JsonValueKind.Object:
                    foreach (var p in el.EnumerateObject())
                        if (ContainsBatchReference(p.Value)) return true;
                    return false;
                case JsonValueKind.Array:
                    foreach (var item in el.EnumerateArray())
                        if (ContainsBatchReference(item)) return true;
                    return false;
                default:
                    return false;
            }
        }

        static JsonNode ResolveBatchNode(JsonElement el, List<JsonNode> previousResults, int currentIndex)
        {
            switch (el.ValueKind)
            {
                case JsonValueKind.String:
                {
                    string s = el.GetString();
                    if (TryParseBatchReference(s, out int refIdx, out string path))
                    {
                        int actualIndex = refIdx < 0 ? currentIndex - 1 : refIdx;
                        if (actualIndex < 0 || actualIndex >= previousResults.Count)
                        {
                            throw new McpError(
                                "invalid_argument",
                                $"Batch reference '{s}' at step {currentIndex} refers to unavailable step index {actualIndex}.");
                        }
                        var targetRoot = previousResults[actualIndex];
                        if (targetRoot == null)
                        {
                            throw new McpError(
                                "invalid_argument",
                                $"Batch reference '{s}' at step {currentIndex} refers to step {actualIndex}, which failed and produced no result.");
                        }
                        var resolved = NavigateJsonPath(targetRoot, path);
                        if (resolved == null)
                        {
                            throw new McpError(
                                "invalid_argument",
                                $"Batch reference '{s}' at step {currentIndex} could not find field '{path}' in step {actualIndex} result.");
                        }
                        return resolved.DeepClone();
                    }
                    return JsonValue.Create(s);
                }
                case JsonValueKind.Object:
                {
                    var obj = new JsonObject();
                    foreach (var p in el.EnumerateObject())
                        obj[p.Name] = ResolveBatchNode(p.Value, previousResults, currentIndex);
                    return obj;
                }
                case JsonValueKind.Array:
                {
                    var arr = new JsonArray();
                    foreach (var item in el.EnumerateArray())
                        arr.Add(ResolveBatchNode(item, previousResults, currentIndex));
                    return arr;
                }
                case JsonValueKind.True:
                    return JsonValue.Create(true);
                case JsonValueKind.False:
                    return JsonValue.Create(false);
                case JsonValueKind.Null:
                case JsonValueKind.Undefined:
                    return null;
                default:
                    return JsonNode.Parse(el.GetRawText());
            }
        }

        static bool TryParseBatchReference(string text, out int stepIndex, out string fieldPath)
        {
            stepIndex = 0;
            fieldPath = null;
            if (string.IsNullOrEmpty(text) || text.Length < 4 || text[0] != '$')
                return false;
            int dot = text.IndexOf('.');
            if (dot <= 1 || dot == text.Length - 1)
                return false;
            string head = text.Substring(1, dot - 1);
            string tail = text.Substring(dot + 1);
            for (int i = 0; i < tail.Length; i++)
            {
                char c = tail[i];
                bool valid = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_' || c == '.' || c == '-';
                if (!valid) return false;
            }
            if (string.Equals(head, "prev", StringComparison.Ordinal))
            {
                stepIndex = -1;
                fieldPath = tail;
                return true;
            }
            if (int.TryParse(head, NumberStyles.None, CultureInfo.InvariantCulture, out int idx))
            {
                stepIndex = idx;
                fieldPath = tail;
                return true;
            }
            return false;
        }

        static JsonNode NavigateJsonPath(JsonNode root, string path)
        {
            var cur = root;
            var segments = path.Split('.');
            for (int i = 0; i < segments.Length; i++)
            {
                string seg = segments[i];
                if (cur is JsonObject obj)
                {
                    if (!obj.TryGetPropertyValue(seg, out cur)) return null;
                }
                else if (cur is JsonArray arr)
                {
                    if (!int.TryParse(seg, NumberStyles.None, CultureInfo.InvariantCulture, out int idx)
                        || idx < 0 || idx >= arr.Count)
                        return null;
                    cur = arr[idx];
                }
                else
                {
                    return null;
                }
            }
            return cur;
        }
    }
}
