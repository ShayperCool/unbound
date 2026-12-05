using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEditor.Rendering;
using UnityEngine;

public class ImporterReimportPostprocessor : AssetPostprocessor
{
    public static readonly List<string> Events = new List<string>();

    void OnPreprocessTexture() => Events.Add("preTex:" + assetPath);
    void OnPostprocessTexture(Texture2D texture) => Events.Add("postTex:" + assetPath);
    void OnPreprocessModel() => Events.Add("preModel:" + assetPath);
    void OnPostprocessModel(GameObject go) => Events.Add("postModel:" + assetPath);
}

public static class ImporterReimportProbe
{
    const string OutVar = "IMPORTER_REIMPORT_OUT";
    static readonly List<string> s_Lines = new List<string>();

    static void Put(string key, object value)
    {
        string jsonVal = value switch
        {
            null => "null",
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            long l => l.ToString(CultureInfo.InvariantCulture),
            float f => float.IsNaN(f) ? "\"NaN\"" : float.IsInfinity(f) ? "\"Inf\"" : f.ToString("R", CultureInfo.InvariantCulture),
            double d => d.ToString("R", CultureInfo.InvariantCulture),
            _ => "\"" + Escape(value.ToString()) + "\"",
        };
        s_Lines.Add("{\"k\":\"" + Escape(key) + "\",\"v\":" + jsonVal + "}");
    }

    static string Escape(string s)
    {
        if (s == null) return "";
        var sb = new StringBuilder(s.Length);
        foreach (char c in s)
        {
            switch (c)
            {
                case '\\': sb.Append("\\\\"); break;
                case '"': sb.Append("\\\""); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default:
                    if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4"));
                    else sb.Append(c);
                    break;
            }
        }
        return sb.ToString();
    }

    static string V3(Vector3 v) =>
        $"{Math.Round(v.x, 3).ToString(CultureInfo.InvariantCulture)},{Math.Round(v.y, 3).ToString(CultureInfo.InvariantCulture)},{Math.Round(v.z, 3).ToString(CultureInfo.InvariantCulture)}";

    static string CatchType(Action action)
    {
        try { action(); return "none"; }
        catch (Exception ex) { return ex.GetType().Name; }
    }

    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        s_Lines.Clear();
        string outDir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(outDir)) return;
        Directory.CreateDirectory(outDir);

        RecordTextureImporter();
        RecordModelImporter();
        RecordShaderMessages();

        Put("complete", true);
        File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), s_Lines, new UTF8Encoding(false));
    }

    static void RecordTextureImporter()
    {
        const string texPath = "Assets/Fixtures/TestTex.png";
        var before = AssetDatabase.LoadAssetAtPath<Texture2D>(texPath);
        Put("tex.loaded", before != null);
        if (before == null) return;
        int id0 = before.GetInstanceID();
        var mat = new Material(Shader.Find("Sprites/Default") ?? Shader.Find("Unlit/Texture") ?? Shader.Find("Standard"));
        mat.mainTexture = before;

        Put("tex.init.w", before.width);
        Put("tex.init.h", before.height);
        Put("tex.init.filter", before.filterMode.ToString());
        Put("tex.init.wrap", before.wrapMode.ToString());
        Put("tex.init.aniso", before.anisoLevel);
        Put("tex.init.readable", before.isReadable);
        Put("tex.init.mips", before.mipmapCount);

        // 1) TextureImporter.SaveAndReimport updating multiple settings on a loaded texture.
        ImporterReimportPostprocessor.Events.Clear();
        var ti = AssetImporter.GetAtPath(texPath) as TextureImporter;
        Put("tex.importerNotNull", ti != null);
        ti.filterMode = FilterMode.Point;
        ti.wrapMode = TextureWrapMode.Clamp;
        ti.anisoLevel = 4;
        ti.isReadable = true;
        ti.mipmapEnabled = false;
        ti.maxTextureSize = 8;
        ti.SaveAndReimport();

        var after1 = AssetDatabase.LoadAssetAtPath<Texture2D>(texPath);
        Put("tex.save1.sameObj", before == after1);
        Put("tex.save1.sameId", after1 != null && after1.GetInstanceID() == id0);
        Put("tex.save1.matSameObj", mat.mainTexture == before);
        Put("tex.save1.beforeAlive", (bool)before);
        Put("tex.save1.w", before.width);
        Put("tex.save1.h", before.height);
        Put("tex.save1.filter", before.filterMode.ToString());
        Put("tex.save1.wrap", before.wrapMode.ToString());
        Put("tex.save1.aniso", before.anisoLevel);
        Put("tex.save1.readable", before.isReadable);
        Put("tex.save1.mips", before.mipmapCount);
        Put("tex.save1.postEvents", string.Join("|", ImporterReimportPostprocessor.Events));

        // 2) Switch textureType Default -> Sprite (Single) via SaveAndReimport.
        ti = AssetImporter.GetAtPath(texPath) as TextureImporter;
        ti.textureType = TextureImporterType.Sprite;
        ti.spriteImportMode = SpriteImportMode.Single;
        ti.spritePixelsPerUnit = 32f;
        ti.maxTextureSize = 16;
        ti.SaveAndReimport();
        var afterSpriteTex = AssetDatabase.LoadAssetAtPath<Texture2D>(texPath);
        var sprite = AssetDatabase.LoadAssetAtPath<Sprite>(texPath);
        Put("tex.sprite.sameTexObj", before == afterSpriteTex);
        Put("tex.sprite.sameTexId", afterSpriteTex != null && afterSpriteTex.GetInstanceID() == id0);
        Put("tex.sprite.hasSprite", sprite != null);
        Put("tex.sprite.ppu", sprite != null ? sprite.pixelsPerUnit : -1f);
        Put("tex.sprite.texMatch", sprite != null && sprite.texture == before);
        Put("tex.sprite.w", before.width);

        // Switch back Sprite -> Default via SaveAndReimport.
        ti = AssetImporter.GetAtPath(texPath) as TextureImporter;
        ti.textureType = TextureImporterType.Default;
        ti.SaveAndReimport();
        var afterBackTex = AssetDatabase.LoadAssetAtPath<Texture2D>(texPath);
        var afterBackSprite = AssetDatabase.LoadAssetAtPath<Sprite>(texPath);
        Put("tex.backDefault.sameTexObj", before == afterBackTex);
        Put("tex.backDefault.spriteAlive", (bool)sprite);
        Put("tex.backDefault.loadSpriteNull", afterBackSprite == null);

        // 3) WriteImportSettingsIfDirty + AssetDatabase.ImportAsset.
        ti = AssetImporter.GetAtPath(texPath) as TextureImporter;
        ti.filterMode = FilterMode.Trilinear;
        ti.wrapMode = TextureWrapMode.Mirror;
        bool wrote = AssetDatabase.WriteImportSettingsIfDirty(texPath);
        Put("tex.writeDirty.wrote", wrote);
        Put("tex.writeDirty.beforeImportFilter", before.filterMode.ToString());
        AssetDatabase.ImportAsset(texPath, ImportAssetOptions.Default);
        var afterImport = AssetDatabase.LoadAssetAtPath<Texture2D>(texPath);
        Put("tex.writeDirty.sameObj", before == afterImport);
        Put("tex.writeDirty.afterImportFilter", before.filterMode.ToString());
        Put("tex.writeDirty.afterImportWrap", before.wrapMode.ToString());

        // 4) Edit .meta on disk directly + AssetDatabase.Refresh.
        string metaPath = texPath + ".meta";
        string metaText = File.ReadAllText(metaPath);
        string editedMeta = metaText.Replace("filterMode: 2", "filterMode: 0");
        File.WriteAllText(metaPath, editedMeta);
        AssetDatabase.Refresh();
        var afterRefresh = AssetDatabase.LoadAssetAtPath<Texture2D>(texPath);
        Put("tex.refresh.sameObj", before == afterRefresh);
        Put("tex.refresh.filter", before.filterMode.ToString());

        // 5) Unchanged ImportAsset(ForceUpdate) runs postprocessors and preserves identity.
        ImporterReimportPostprocessor.Events.Clear();
        AssetDatabase.ImportAsset(texPath, ImportAssetOptions.ForceUpdate);
        var afterForce = AssetDatabase.LoadAssetAtPath<Texture2D>(texPath);
        Put("tex.forceUnchanged.sameObj", before == afterForce);
        Put("tex.forceUnchanged.postEvents", string.Join("|", ImporterReimportPostprocessor.Events));

        UnityEngine.Object.DestroyImmediate(mat);
    }

    static void RecordModelImporter()
    {
        const string modelPath = "Assets/Fixtures/Cube.obj";
        var beforeGo = AssetDatabase.LoadAssetAtPath<GameObject>(modelPath);
        var beforeMesh = AssetDatabase.LoadAssetAtPath<Mesh>(modelPath);
        Put("mdl.loaded", beforeGo != null && beforeMesh != null);
        if (beforeGo == null || beforeMesh == null) return;
        int goId0 = beforeGo.GetInstanceID();
        int meshId0 = beforeMesh.GetInstanceID();

        Put("mdl.init.readable", beforeMesh.isReadable);
        Put("mdl.init.size", V3(beforeMesh.bounds.size));
        Put("mdl.init.hasNormals", beforeMesh.normals != null && beforeMesh.normals.Length > 0);

        // 1) ModelImporter.SaveAndReimport changing globalScale and isReadable.
        ImporterReimportPostprocessor.Events.Clear();
        var mi = AssetImporter.GetAtPath(modelPath) as ModelImporter;
        Put("mdl.importerNotNull", mi != null);
        mi.globalScale = 2f;
        mi.isReadable = false;
        mi.SaveAndReimport();

        var afterGo1 = AssetDatabase.LoadAssetAtPath<GameObject>(modelPath);
        var afterMesh1 = AssetDatabase.LoadAssetAtPath<Mesh>(modelPath);
        Put("mdl.save1.sameGoObj", beforeGo == afterGo1);
        Put("mdl.save1.sameGoId", afterGo1 != null && afterGo1.GetInstanceID() == goId0);
        Put("mdl.save1.sameMeshObj", beforeMesh == afterMesh1);
        Put("mdl.save1.sameMeshId", afterMesh1 != null && afterMesh1.GetInstanceID() == meshId0);
        Put("mdl.save1.beforeMeshAlive", (bool)beforeMesh);
        Put("mdl.save1.beforeMeshReadable", beforeMesh.isReadable);
        Put("mdl.save1.beforeMeshSize", V3(beforeMesh.bounds.size));
        Put("mdl.save1.readable", afterMesh1.isReadable);
        Put("mdl.save1.size", V3(afterMesh1.bounds.size));
        Put("mdl.save1.postEvents", string.Join("|", ImporterReimportPostprocessor.Events));

        // 2) ModelImporter.SaveAndReimport changing globalScale=3, isReadable=true, importNormals=None.
        mi = AssetImporter.GetAtPath(modelPath) as ModelImporter;
        mi.globalScale = 3f;
        mi.isReadable = true;
        mi.importNormals = ModelImporterNormals.None;
        mi.SaveAndReimport();

        var afterMesh2 = AssetDatabase.LoadAssetAtPath<Mesh>(modelPath);
        Put("mdl.save2.sameMeshObj", beforeMesh == afterMesh2);
        Put("mdl.save2.readable", afterMesh2.isReadable);
        Put("mdl.save2.size", V3(afterMesh2.bounds.size));
        Put("mdl.save2.beforeMeshSize", V3(beforeMesh.bounds.size));
        Put("mdl.save2.hasNormals", afterMesh2.normals != null && afterMesh2.normals.Length > 0);

        // 3) Edit .obj.meta on disk (globalScale -> 4) + AssetDatabase.Refresh.
        string metaPath = modelPath + ".meta";
        string metaText = File.ReadAllText(metaPath);
        File.WriteAllText(metaPath, metaText.Replace("globalScale: 3", "globalScale: 4"));
        AssetDatabase.Refresh();
        var afterMesh3 = AssetDatabase.LoadAssetAtPath<Mesh>(modelPath);
        Put("mdl.refresh.sameMeshObj", beforeMesh == afterMesh3);
        Put("mdl.refresh.size", V3(afterMesh3.bounds.size));
        Put("mdl.refresh.beforeMeshSize", V3(beforeMesh.bounds.size));

        // 4) Unchanged ImportAsset(ForceUpdate) on model runs postprocessors.
        ImporterReimportPostprocessor.Events.Clear();
        AssetDatabase.ImportAsset(modelPath, ImportAssetOptions.ForceUpdate);
        var afterMesh4 = AssetDatabase.LoadAssetAtPath<Mesh>(modelPath);
        Put("mdl.forceUnchanged.sameMeshObj", beforeMesh == afterMesh4);
        Put("mdl.forceUnchanged.postEvents", string.Join("|", ImporterReimportPostprocessor.Events));
    }

    static void RecordShaderMessages()
    {
        // Null checks on all ShaderUtil message APIs.
        Put("su.null.count", CatchType(() => ShaderUtil.GetShaderMessageCount(null)));
        Put("su.null.msgs", CatchType(() => ShaderUtil.GetShaderMessages(null)));
        Put("su.null.msgsPlat", CatchType(() => ShaderUtil.GetShaderMessages(null, ShaderCompilerPlatform.None)));
        Put("su.null.clear", CatchType(() => ShaderUtil.ClearShaderMessages(null)));
#pragma warning disable 618
        Put("su.null.clearErr", CatchType(() => ShaderUtil.ClearShaderErrors(null)));
#pragma warning restore 618
        Put("su.null.hasErr", CatchType(() => ShaderUtil.ShaderHasError(null)));
        Put("su.null.hasWarn", CatchType(() => ShaderUtil.ShaderHasWarnings(null)));
        Put("su.null.compCount", CatchType(() => ShaderUtil.GetComputeShaderMessageCount(null)));
        Put("su.null.compMsgs", CatchType(() => ShaderUtil.GetComputeShaderMessages(null)));
        Put("su.null.rtCount", CatchType(() => ShaderUtil.GetRayTracingShaderMessageCount(null)));
        Put("su.null.rtMsgs", CatchType(() => ShaderUtil.GetRayTracingShaderMessages(null)));

        // Valid shader asset.
        var valid = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Fixtures/ValidShader.shader");
        Put("su.valid.loaded", valid != null);
        Put("su.valid.count", ShaderUtil.GetShaderMessageCount(valid));
        Put("su.valid.msgsLen", ShaderUtil.GetShaderMessages(valid).Length);
        Put("su.valid.hasErr", ShaderUtil.ShaderHasError(valid));
        Put("su.valid.hasWarn", ShaderUtil.ShaderHasWarnings(valid));

        // Syntax-error ShaderLab asset.
        var syn = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Fixtures/SyntaxErrorShader.shader");
        Put("su.syntax.loaded", syn != null);
        int synCount = ShaderUtil.GetShaderMessageCount(syn);
        var synMsgs = ShaderUtil.GetShaderMessages(syn);
        Put("su.syntax.hasCount", synCount > 0);
        Put("su.syntax.lenMatchesCount", synMsgs.Length == synCount);
        Put("su.syntax.hasErr", ShaderUtil.ShaderHasError(syn));
        Put("su.syntax.hasWarn", ShaderUtil.ShaderHasWarnings(syn));
        Put("su.syntax.firstSeverity", synMsgs.Length > 0 ? synMsgs[0].severity.ToString() : "none");
        Put("su.syntax.firstHasFile", synMsgs.Length > 0 && !string.IsNullOrEmpty(synMsgs[0].file));
        Put("su.syntax.firstLinePos", synMsgs.Length > 0 && synMsgs[0].line > 0);
        Put("su.syntax.firstPlat", synMsgs.Length > 0 ? synMsgs[0].platform.ToString() : "none");

        // Compile-error HLSL/CGPROGRAM asset.
        const string errPath = "Assets/Fixtures/CompileErrorShader.shader";
        var err = AssetDatabase.LoadAssetAtPath<Shader>(errPath);
        Put("su.err.loaded", err != null);
        // ShaderHasError fetches cached compiler messages first; verify count/messages after that.
        Put("su.err.hasErr", ShaderUtil.ShaderHasError(err));
        Put("su.err.hasWarn", ShaderUtil.ShaderHasWarnings(err));
        int errCount = ShaderUtil.GetShaderMessageCount(err);
        var errMsgs = ShaderUtil.GetShaderMessages(err);
        Put("su.err.hasCount", errCount > 0);
        Put("su.err.lenMatchesCount", errMsgs.Length == errCount);
        Put("su.err.anyErrorSeverity", errMsgs.Any(m => m.severity == ShaderCompilerMessageSeverity.Error));
        Put("su.err.anyLinePos", errMsgs.Any(m => m.line > 0));
        var firstPlat = errMsgs.Length > 0 ? errMsgs[0].platform : ShaderCompilerPlatform.None;
        Put("su.err.platNoneLen", ShaderUtil.GetShaderMessages(err, ShaderCompilerPlatform.None).Length == errCount);
        Put("su.err.platMatchAny", ShaderUtil.GetShaderMessages(err, firstPlat).Length > 0);
        Put("su.err.platOtherZero", ShaderUtil.GetShaderMessages(err, ShaderCompilerPlatform.PS5).Length == 0);

        // ClearShaderMessages clears messages; ForceUpdate reimport restores them.
        ShaderUtil.ClearShaderMessages(err);
        Put("su.err.afterClear.count", ShaderUtil.GetShaderMessageCount(err));
        Put("su.err.afterClear.msgsLen", ShaderUtil.GetShaderMessages(err).Length);
        Put("su.err.afterClear.hasErr", ShaderUtil.ShaderHasError(err));
        AssetDatabase.ImportAsset(errPath, ImportAssetOptions.ForceUpdate);
        var errAfterReimport = AssetDatabase.LoadAssetAtPath<Shader>(errPath);
        Put("su.err.afterReimport.sameObj", err == errAfterReimport);
        Put("su.err.afterReimport.hasCount", ShaderUtil.GetShaderMessageCount(err) > 0);
        Put("su.err.afterReimport.hasErr", ShaderUtil.ShaderHasError(err));

        // ClearShaderErrors (obsolete) also clears messages.
#pragma warning disable 618
        ShaderUtil.ClearShaderErrors(syn);
#pragma warning restore 618
        Put("su.syntax.afterClearErr.count", ShaderUtil.GetShaderMessageCount(syn));
        Put("su.syntax.afterClearErr.hasErr", ShaderUtil.ShaderHasError(syn));

        // Warning shader asset.
        var warn = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Fixtures/WarningShader.shader");
        Put("su.warn.loaded", warn != null);
        Put("su.warn.hasErr", ShaderUtil.ShaderHasError(warn));
        Put("su.warn.hasWarn", ShaderUtil.ShaderHasWarnings(warn));
        Put("su.warn.count", ShaderUtil.GetShaderMessageCount(warn));

        // Compute shaders: valid vs compile error.
        const string compErrPath = "Assets/Fixtures/ErrorCompute.compute";
        var validComp = AssetDatabase.LoadAssetAtPath<ComputeShader>("Assets/Fixtures/ValidCompute.compute");
        var errComp = AssetDatabase.LoadAssetAtPath<ComputeShader>(compErrPath);
        Put("su.compValid.loaded", validComp != null);
        Put("su.compValid.count", ShaderUtil.GetComputeShaderMessageCount(validComp));
        Put("su.compValid.msgsLen", ShaderUtil.GetComputeShaderMessages(validComp).Length);
        Put("su.compErr.loaded", errComp != null);
        AssetDatabase.ImportAsset(compErrPath, ImportAssetOptions.ForceUpdate);
        int compErrCount = ShaderUtil.GetComputeShaderMessageCount(errComp);
        var compErrMsgs = ShaderUtil.GetComputeShaderMessages(errComp);
        Put("su.compErr.hasCount", compErrCount > 0);
        Put("su.compErr.lenMatchesCount", compErrMsgs.Length == compErrCount);
        Put("su.compErr.anyError", compErrMsgs.Any(m => m.severity == ShaderCompilerMessageSeverity.Error));
        Put("su.compErr.anyLinePos", compErrMsgs.Any(m => m.line > 0));
    }
}
