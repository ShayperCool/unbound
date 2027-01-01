using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using EditorSession = Unbound.Editor.EditorSession;

namespace Unbound.Host;

public static unsafe partial class EditorGuiNativeBridge
{
    // A prompt describes the live documents affected by this command, including those
    // outside the visible hierarchy. Recreate it on confirmation to detect stale decisions.
    readonly record struct Document(SceneData Data, PrefabStage? Stage = null)
    {
        internal int Handle => Data.Handle.Value;
        internal string Path => Stage?.assetPath ?? Data.Path ?? "";
    }

    sealed class DocumentPrompt(List<Document> documents) : Exception
    {
        internal readonly List<Document> Documents = documents;
    }

    static bool DestinationTaken(string path)
    {
        string full = Path.Combine(ProjectInfo.ProjectPath, path);
        return File.Exists(full) || Directory.Exists(full) || File.Exists(full + ".meta")
            || SceneRegistry.Loaded.Exists(s => string.Equals(s.Path, path, StringComparison.OrdinalIgnoreCase));
    }

    static void WriteDocumentPrompt(List<Document> docs, byte** outPtr, int* outLen)
    {
        s_Scratch.SetLength(0);
        using (var w = new BinaryWriter(s_Scratch, Encoding.UTF8, leaveOpen: true))
        {
            w.Write(MagicOpResp);
            w.Write((byte)2);
            w.Write(docs.Count);
            int next = 0;
            foreach (var doc in docs)
            {
                w.Write(doc.Handle);
                w.Write(doc.Data.DirtyID);
                WriteUtf8(w, doc.Path);
                string suggested = doc.Path;
                if (string.IsNullOrEmpty(suggested))
                {
                    do
                    {
                        suggested = next == 0 ? "Assets/NewScene.unity" : $"Assets/NewScene {next}.unity";
                        next++;
                    } while (DestinationTaken(suggested));
                }
                WriteUtf8(w, suggested);
            }
        }
        ExportBuffer(s_Scratch, outPtr, outLen);
    }

    static void SaveGuiScene(SceneData data, string destination)
    {
        var scene = new Scene(data.Handle);
        bool saved;
        if (destination == data.Path && !string.IsNullOrEmpty(destination))
            saved = EditorSceneManager.SaveScene(scene);
        else
        {
            destination = ValidateGuiAssetPath(destination);
            if (DestinationTaken(destination))
                throw new GuiOpError("already_exists", $"'{destination}' already exists. Choose a new scene path.");
            saved = EditorSceneManager.SaveNewAsset(scene, destination);
        }
        if (!saved || data.IsDirty)
            throw new GuiOpError("save_failed", SceneFiles.LastWriteError ?? $"Failed to save scene '{destination}'.");
    }

    static List<Document> DirtyDocuments(SceneData? only, bool includeStages)
    {
        Undo.FlushDirtiness();
        var docs = new List<Document>();
        if (includeStages)
        {
            var history = StageNavigationManager.instance.stageHistory;
            for (int i = history.Count - 1; i > 0; i--)
                if (history[i] is PrefabStage ps && ps.isValid && ps.hasUnsavedChanges)
                    docs.Add(new(ps.scene.Data, ps));
        }
        foreach (var scene in SceneRegistry.Loaded)
            if (scene.IsDirty && !SceneRegistry.IsDontDestroyOnLoad(scene) && (only == null || only == scene))
                docs.Add(new(scene));
        return docs;
    }

    static void GuardDocuments(ReadOnlySpan<byte> req, ref int pos, SceneData? only = null, bool saveAll = false)
    {
        var docs = DirtyDocuments(only, includeStages: only == null && !saveAll);
        if (docs.Count == 0) return;
        if (saveAll && !docs.Exists(d => string.IsNullOrEmpty(d.Path)))
        {
            if (!EditorSceneManager.SaveOpenScenes())
                throw new GuiOpError("save_failed", SceneFiles.LastWriteError ?? "Failed to save open scenes.");
            return;
        }
        if (pos == req.Length) throw new DocumentPrompt(docs);
        byte decision = ReadU8(req, ref pos);
        if ((decision != 1 && (decision != 2 || saveAll)) || ReadI32(req, ref pos) != docs.Count)
            throw new DocumentPrompt(docs);
        var paths = new string[docs.Count];
        for (int i = 0; i < docs.Count; i++)
        {
            var doc = docs[i];
            if (ReadI32(req, ref pos) != doc.Handle || ReadI32(req, ref pos) != doc.Data.DirtyID
                || ReadUtf8(req, ref pos) != doc.Path)
                throw new DocumentPrompt(docs);
            paths[i] = ReadUtf8(req, ref pos);
        }
        if (decision == 2) return;

        RequireWritableProjectOp("save");
        RestoreAnimPreviewPose();
        for (int i = 0; i < docs.Count; i++)
        {
            var doc = docs[i];
            if (doc.Stage != null) SavePrefabStageOrThrow(doc.Stage);
            else SaveGuiScene(doc.Data, string.IsNullOrEmpty(doc.Path) ? paths[i] : doc.Path);
        }
        // A save callback can dirty a different document. Do not close it implicitly.
        var remaining = DirtyDocuments(only, includeStages: only == null && !saveAll);
        if (remaining.Count != 0) throw new DocumentPrompt(remaining);
    }

    static BinVal? OpSceneSaveAll(ReadOnlySpan<byte> req, ref int pos)
    {
        RequireEditModeOp("scene_save_all");
        RequireWritableProjectOp("scene_save_all");
        RestoreAnimPreviewPose();
        GuardDocuments(req, ref pos, saveAll: true);
        return null;
    }

    static BinVal? OpSceneSaveAs(ReadOnlySpan<byte> req, ref int pos)
    {
        RequireEditModeOp("scene_save_as");
        RequireWritableProjectOp("scene_save_as");
        var data = ResolveSceneHandle(ReadOptStr(req, ref pos));
        throw new DocumentPrompt(new() { new(data) });
    }

    static BinVal? OpEditorExit(ReadOnlySpan<byte> req, ref int pos)
    {
        if (EditorSession.IsPlaying || EditorSession.PlayRestorePending) OpPlayStop();
        GuardDocuments(req, ref pos);
        return null;
    }
}
