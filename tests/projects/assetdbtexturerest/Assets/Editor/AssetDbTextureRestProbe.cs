#pragma warning disable CS0618
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEngine;

public static class AssetDbTextureRestProbe
{
    const string OutVar = "ASSETDB_TEXTURE_REST_OUT";
    const string PlainTex = "Assets/Tex/Plain.png";
    const string SingleTex = "Assets/Tex/Single.png";
    const string SheetTex = "Assets/Tex/Sheet.png";
    const string TextAssetPath = "Assets/Deps/Text.txt";
    const string MatPath = "Assets/Deps/Mat.mat";
    const string PrefabPath = "Assets/Deps/Prefab.prefab";
    const string DepTexPath = "Assets/Deps/Tex.png";

    static readonly List<(string k, string v)> s_Rows = new List<(string, string)>();

    public static void RecordAndExit()
    {
        int code = 0;
        try
        {
            Record();
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            code = 1;
        }
        EditorApplication.Exit(code);
    }

    public static void Record()
    {
        s_Rows.Clear();
        if (Environment.GetEnvironmentVariable("ASSETDB_TEXTURE_REST_TARGET_ONLY") == "1")
        {
            Add("plainHash", AssetDatabase.GetAssetDependencyHash(PlainTex).ToString());
            Add("textHash", AssetDatabase.GetAssetDependencyHash(TextAssetPath).ToString());
            WriteOut();
            return;
        }
        Add("depHash/initialPlain", AssetDatabase.GetAssetDependencyHash(PlainTex).ToString());
        Add("depHash/initialText", AssetDatabase.GetAssetDependencyHash(TextAssetPath).ToString());
        RecordTextureSpritesheet();
        RecordTextureFormat();
        RecordDependencyHashes();
        RecordAllLabels();
        RecordSaveBuildPanelAndOpenApp();
        RecordAssetImporterEditorDrawPreview();
        WriteOut();
    }

    static void Add(string k, string v) => s_Rows.Add((k, v ?? "<null>"));
    static string F(float v) => v.ToString("G9", CultureInfo.InvariantCulture);
    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "\\r").Replace("\n", "\\n");

    static void WriteOut()
    {
        string dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) throw new InvalidOperationException(OutVar + " not set");
        Directory.CreateDirectory(dir);
        var sb = new StringBuilder();
        foreach (var (k, v) in s_Rows)
            sb.Append("{\"k\":\"").Append(Escape(k)).Append("\",\"v\":\"").Append(Escape(v)).Append("\"}\n");
        sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), sb.ToString(), new UTF8Encoding(false));
    }

    static string TryStr(Func<string> fn)
    {
        try { return fn(); }
        catch (Exception ex) { return "EX:" + ex.GetType().Name + ":" + ex.Message.Replace("\r", "").Replace("\n", "|"); }
    }

    static string SpriteStr(SpriteMetaData s)
    {
        var cdField = typeof(SpriteMetaData).GetField("customData", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        string cd = cdField != null ? (cdField.GetValue(s) as string ?? "<null>") : "<nofield>";
        return $"{s.name}({F(s.rect.x)},{F(s.rect.y)},{F(s.rect.width)},{F(s.rect.height)}|a={s.alignment}|p={F(s.pivot.x)},{F(s.pivot.y)}|b={F(s.border.x)},{F(s.border.y)},{F(s.border.z)},{F(s.border.w)}|cd={cd})";
    }

    static string SheetStr(SpriteMetaData[] arr) =>
        arr == null ? "<null>" : $"len={arr.Length}:[" + string.Join(";", arr.Select(SpriteStr)) + "]";

    static void RecordTextureSpritesheet()
    {
        var plain = (TextureImporter)AssetImporter.GetAtPath(PlainTex);
        var single = (TextureImporter)AssetImporter.GetAtPath(SingleTex);
        var sheet = (TextureImporter)AssetImporter.GetAtPath(SheetTex);

        Add("tex/spritesheet/initial",
            $"plain={SheetStr(plain.spritesheet)}|single={SheetStr(single.spritesheet)}|sheet={SheetStr(sheet.spritesheet)}");

        // Fresh copy check: mutating returned array does not mutate importer
        var copy = sheet.spritesheet;
        copy[0].name = "MutatedCopy";
        Add("tex/spritesheet/copyIsolated", sheet.spritesheet[0].name);

        // SerializedObject edit is visible through spritesheet getter
        var so = new SerializedObject(sheet);
        var prop = so.FindProperty("m_SpriteSheet.m_Sprites.Array.data[1].m_Name");
        prop.stringValue = "Sheet_renamed";
        so.ApplyModifiedPropertiesWithoutUndo();
        Add("tex/spritesheet/afterSoEdit", string.Join(",", sheet.spritesheet.Select(s => s.name)));

        // Setting spritesheet with custom fields + SaveAndReimport + reload
        var cdField = typeof(SpriteMetaData).GetField("customData", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        object s0Obj = new SpriteMetaData
        {
            name = "Sheet_a",
            rect = new Rect(0, 0, 16, 16),
            alignment = 9,
            pivot = new Vector2(0.25f, 0.75f),
            border = new Vector4(1, 2, 3, 4),
        };
        if (cdField != null) cdField.SetValue(s0Obj, "meta-a");
        object s1Obj = new SpriteMetaData
        {
            name = "Custom_new",
            rect = new Rect(16, 0, 16, 16),
            alignment = 0,
            pivot = new Vector2(0.5f, 0.5f),
            border = Vector4.zero,
        };
        if (cdField != null) cdField.SetValue(s1Obj, "");
        sheet.spritesheet = new[] { (SpriteMetaData)s0Obj, (SpriteMetaData)s1Obj };
        Add("tex/spritesheet/afterSet", SheetStr(sheet.spritesheet));

        // Verify SerializedObject sees setter edits
        var so2 = new SerializedObject(sheet);
        Add("tex/spritesheet/soSeesSet",
            $"len={so2.FindProperty("m_SpriteSheet.m_Sprites").arraySize}" +
            $"|n0={so2.FindProperty("m_SpriteSheet.m_Sprites.Array.data[0].m_Name")?.stringValue}" +
            $"|n1={so2.FindProperty("m_SpriteSheet.m_Sprites.Array.data[1].m_Name")?.stringValue}" +
            $"|a0={so2.FindProperty("m_SpriteSheet.m_Sprites.Array.data[0].m_Alignment")?.intValue}");

        sheet.SaveAndReimport();
        var reloaded = (TextureImporter)AssetImporter.GetAtPath(SheetTex);
        Add("tex/spritesheet/reloaded", SheetStr(reloaded.spritesheet));

        // Inspect saved .meta details for Custom_new (tessellationDetail, spriteID, internalID, nameFileIdTable)
        string savedSheetMeta = File.ReadAllText(SheetTex + ".meta");
        Add("tex/spritesheet/savedMetaDetail", SummarizeCustomNewMeta(savedSheetMeta));

        // Loaded Sprite sub-assets reflect updated spritesheet
        var loadedSprites = AssetDatabase.LoadAllAssetsAtPath(SheetTex).OfType<Sprite>().OrderBy(s => s.name, StringComparer.Ordinal).ToArray();
        Add("tex/spritesheet/loadedSprites", string.Join(";", loadedSprites.Select(s => $"{s.name}({F(s.rect.x)},{F(s.rect.y)},{F(s.rect.width)},{F(s.rect.height)}|b={F(s.border.x)},{F(s.border.y)},{F(s.border.z)},{F(s.border.w)})")));

        // Empty array and null
        reloaded.spritesheet = Array.Empty<SpriteMetaData>();
        string afterEmpty = SheetStr(reloaded.spritesheet);
        string afterNull = TryStr(() => { reloaded.spritesheet = null; return SheetStr(reloaded.spritesheet); });
        Add("tex/spritesheet/emptyAndNull", $"empty={afterEmpty}|null={afterNull}");
    }

    static string SummarizeCustomNewMeta(string meta)
    {
        var lines = meta.Replace("\r\n", "\n").Split('\n');
        string tess = "<missing>";
        string spriteIdPresent = "False";
        string internalIdNonZero = "False";
        bool inCustom = false;
        bool inNameTable = false;
        bool nameTableHasCustom = false;
        foreach (var raw in lines)
        {
            string trimmed = raw.Trim();
            if (trimmed == "name: Custom_new") { inCustom = true; continue; }
            if (inCustom)
            {
                if (trimmed.StartsWith("tessellationDetail:")) tess = trimmed.Substring("tessellationDetail:".Length).Trim();
                else if (trimmed.StartsWith("spriteID:")) spriteIdPresent = (trimmed.Substring("spriteID:".Length).Trim().Length > 0).ToString();
                else if (trimmed.StartsWith("internalID:"))
                {
                    string v = trimmed.Substring("internalID:".Length).Trim();
                    internalIdNonZero = (v.Length > 0 && v != "0").ToString();
                }
                else if (trimmed == "weights: []" || trimmed.StartsWith("- serializedVersion:")) inCustom = false;
            }
            if (trimmed == "nameFileIdTable:") { inNameTable = true; continue; }
            if (inNameTable)
            {
                if (!raw.StartsWith("      ")) inNameTable = false;
                else if (trimmed.StartsWith("Custom_new:")) nameTableHasCustom = true;
            }
        }
        return $"tess={tess}|spriteId={spriteIdPresent}|internalIdNonZero={internalIdNonZero}|inNameTable={nameTableHasCustom}";
    }

    static string PlatformSnap(TextureImporter imp)
    {
        var def = imp.GetDefaultPlatformTextureSettings();
        var std = imp.GetPlatformTextureSettings("Standalone");
        return $"tf={(int)imp.textureFormat},tc={(int)imp.textureCompression},cr={imp.crunchedCompression},def=({(int)def.format},{(int)def.textureCompression},{def.crunchedCompression}),std=({(int)std.format},{(int)std.textureCompression},{std.crunchedCompression},{std.overridden})";
    }

    static void RecordTextureFormat()
    {
        var plain = (TextureImporter)AssetImporter.GetAtPath(PlainTex);
        var single = (TextureImporter)AssetImporter.GetAtPath(SingleTex);
        Add("tex/format/initial", $"plain=({PlatformSnap(plain)})|single=({PlatformSnap(single)})");

        var steps = new List<string>();
        foreach (var tc in new[] {
            TextureImporterCompression.Uncompressed,
            TextureImporterCompression.CompressedLQ,
            TextureImporterCompression.Compressed,
            TextureImporterCompression.CompressedHQ,
        })
        {
            plain.textureCompression = tc;
            steps.Add($"setTc({(int)tc})=>({PlatformSnap(plain)})");
        }
        plain.crunchedCompression = true;
        steps.Add($"setCrunchT=>({PlatformSnap(plain)})");
        plain.crunchedCompression = false;

        var logs = new List<string>();
        Application.LogCallback onLog = (c, t, ty) => logs.Add($"{ty}:{c}");
        Application.logMessageReceived += onLog;
        try
        {
            foreach (var fmt in new[] {
                TextureImporterFormat.Automatic,
                (TextureImporterFormat)(-2), // Automatic16bit
                (TextureImporterFormat)(-3), // AutomaticTruecolor
                (TextureImporterFormat)(-5), // AutomaticCrunched
                (TextureImporterFormat)(-6), // AutomaticHDR
                (TextureImporterFormat)(-7), // AutomaticCompressedHDR
                TextureImporterFormat.RGBA32,
                TextureImporterFormat.RGB24,
                TextureImporterFormat.ARGB32,
                TextureImporterFormat.RGB16,
                TextureImporterFormat.RGBA16,
                TextureImporterFormat.ARGB16,
                TextureImporterFormat.R16,
                TextureImporterFormat.R8,
                TextureImporterFormat.RG16,
                TextureImporterFormat.Alpha8,
                TextureImporterFormat.RHalf,
                TextureImporterFormat.RGBAHalf,
                TextureImporterFormat.RGBAFloat,
                TextureImporterFormat.RGB9E5,
                TextureImporterFormat.DXT1,
                TextureImporterFormat.DXT5,
                TextureImporterFormat.DXT1Crunched,
                TextureImporterFormat.DXT5Crunched,
                TextureImporterFormat.ETC_RGB4Crunched,
                TextureImporterFormat.ETC2_RGBA8Crunched,
                TextureImporterFormat.BC4,
                TextureImporterFormat.BC5,
                TextureImporterFormat.BC6H,
                TextureImporterFormat.BC7,
                TextureImporterFormat.ETC_RGB4,
                TextureImporterFormat.ETC2_RGB4,
                TextureImporterFormat.ETC2_RGBA8,
                TextureImporterFormat.ASTC_4x4,
                TextureImporterFormat.ASTC_6x6,
                TextureImporterFormat.ASTC_12x12,
                TextureImporterFormat.PVRTC_RGBA4,
                TextureImporterFormat.ASTC_HDR_4x4,
            })
            {
                // Reset to CompressedLQ (3), crunched=false before each format so we see
                // whether each format writes tc=0/1/2/3 or leaves tc unchanged!
                plain.textureCompression = TextureImporterCompression.CompressedLQ;
                plain.crunchedCompression = false;
                plain.ClearPlatformTextureSettings("Standalone");
                logs.Clear();
                plain.textureFormat = fmt;
                steps.Add($"setFmt({(int)fmt})=>({PlatformSnap(plain)})");
            }
            // Also test Automatic (-1) and AutomaticTruecolor (-3) starting from crunched=true & Uncompressed
            plain.textureCompression = TextureImporterCompression.Uncompressed;
            plain.crunchedCompression = true;
            plain.textureFormat = TextureImporterFormat.Automatic;
            steps.Add($"fromUncrCrunch_Auto=>({PlatformSnap(plain)})");
            plain.textureCompression = TextureImporterCompression.Compressed;
            plain.crunchedCompression = true;
            plain.textureFormat = (TextureImporterFormat)(-3);
            steps.Add($"fromCompCrunch_Truecolor=>({PlatformSnap(plain)})");
            plain.textureCompression = TextureImporterCompression.Compressed;
            plain.crunchedCompression = true;
            plain.textureFormat = TextureImporterFormat.RGBA32;
            steps.Add($"fromCompCrunch_RGBA32=>({PlatformSnap(plain)})");
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
        Add("tex/format/transitions", string.Join(";", steps));

        // SaveAndReimport with RGBA32, then reload and inspect textureFormat
        plain.textureFormat = TextureImporterFormat.RGBA32;
        plain.SaveAndReimport();
        var plainRel = (TextureImporter)AssetImporter.GetAtPath(PlainTex);
        Add("tex/format/afterSaveRgba32", PlatformSnap(plainRel));

        plainRel.textureFormat = (TextureImporterFormat)(-5); // AutomaticCrunched
        plainRel.SaveAndReimport();
        var plainRel2 = (TextureImporter)AssetImporter.GetAtPath(PlainTex);
        Add("tex/format/afterSaveCrunch", PlatformSnap(plainRel2));

        // Fresh untouched importer control: AutomaticTruecolor (-3) and RGBA32 first
        single.textureFormat = (TextureImporterFormat)(-3);
        string sTruecolor = PlatformSnap(single);
        single.textureFormat = TextureImporterFormat.RGBA32;
        string sRgba32 = PlatformSnap(single);
        // HQ formats (BC7, Automatic16bit) starting from crunchedCompression = true
        single.textureCompression = TextureImporterCompression.Compressed;
        single.crunchedCompression = true;
        single.textureFormat = TextureImporterFormat.BC7;
        string sBc7FromCrunch = PlatformSnap(single);
        single.textureCompression = TextureImporterCompression.Compressed;
        single.crunchedCompression = true;
        single.textureFormat = (TextureImporterFormat)(-2); // Automatic16bit
        string sAuto16FromCrunch = PlatformSnap(single);
        Add("tex/format/freshControls", $"truecolor=({sTruecolor})|rgba32=({sRgba32})|bc7FromCrunch=({sBc7FromCrunch})|auto16FromCrunch=({sAuto16FromCrunch})");
    }

    static void RecordDependencyHashes()
    {
        var invalid = new List<string>();
        invalid.Add("emptyPath=" + AssetDatabase.GetAssetDependencyHash("").isValid + ":" + AssetDatabase.GetAssetDependencyHash(""));
        invalid.Add("nullPath=" + TryStr(() => { var h = AssetDatabase.GetAssetDependencyHash((string)null); return h.isValid + ":" + h; }));
        invalid.Add("missingPath=" + AssetDatabase.GetAssetDependencyHash("Assets/NoSuch_12345.txt").isValid + ":" + AssetDatabase.GetAssetDependencyHash("Assets/NoSuch_12345.txt"));
        invalid.Add("defaultGuid=" + AssetDatabase.GetAssetDependencyHash(default(GUID)).isValid + ":" + AssetDatabase.GetAssetDependencyHash(default(GUID)));
        invalid.Add("unknownGuid=" + AssetDatabase.GetAssetDependencyHash(new GUID("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")).isValid + ":" + AssetDatabase.GetAssetDependencyHash(new GUID("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")));
        Add("assetdb/depHash/invalid", string.Join(";", invalid));

        var folderH = AssetDatabase.GetAssetDependencyHash("Assets/Deps");
        var textH1 = AssetDatabase.GetAssetDependencyHash(TextAssetPath);
        var textG = AssetDatabase.GUIDFromAssetPath(TextAssetPath);
        var textHGuid = AssetDatabase.GetAssetDependencyHash(textG);
        var textH2 = AssetDatabase.GetAssetDependencyHash(TextAssetPath);
        var matH1 = AssetDatabase.GetAssetDependencyHash(MatPath);
        var prefabH1 = AssetDatabase.GetAssetDependencyHash(PrefabPath);
        var texH1 = AssetDatabase.GetAssetDependencyHash(PlainTex);

        // Edit Text.txt source content (check before and after ImportAsset)
        string origTxt = File.ReadAllText(TextAssetPath);
        File.WriteAllText(TextAssetPath, origTxt + "\nchanged");
        var textHBeforeImport = AssetDatabase.GetAssetDependencyHash(TextAssetPath);
        AssetDatabase.ImportAsset(TextAssetPath);
        var textHAfterEdit = AssetDatabase.GetAssetDependencyHash(TextAssetPath);
        File.WriteAllText(TextAssetPath, origTxt);
        AssetDatabase.ImportAsset(TextAssetPath);
        var textHAfterRestore = AssetDatabase.GetAssetDependencyHash(TextAssetPath);

        // Edit Plain.png .meta import setting
        var plainImp = (TextureImporter)AssetImporter.GetAtPath(PlainTex);
        int origMax = plainImp.maxTextureSize;
        plainImp.maxTextureSize = origMax == 512 ? 256 : 512;
        plainImp.SaveAndReimport();
        var texHAfterMeta = AssetDatabase.GetAssetDependencyHash(PlainTex);

        // Edit DepTexPath (dependency of Mat.mat -> Prefab.prefab)
        var depImp = (TextureImporter)AssetImporter.GetAtPath(DepTexPath);
        int origDepMax = depImp.maxTextureSize;
        depImp.maxTextureSize = origDepMax == 512 ? 256 : 512;
        depImp.SaveAndReimport();
        var matHAfterDep = AssetDatabase.GetAssetDependencyHash(MatPath);
        var prefabHAfterDep = AssetDatabase.GetAssetDependencyHash(PrefabPath);

        // ProjectSettings asset (by path and by GUID)
        const string tagMgrPath = "ProjectSettings/TagManager.asset";
        var tagMgrPathH = AssetDatabase.GetAssetDependencyHash(tagMgrPath);
        var tagMgrGuid = AssetDatabase.GUIDFromAssetPath(tagMgrPath);
        var tagMgrGuidH = AssetDatabase.GetAssetDependencyHash(tagMgrGuid);

        // Shader + .cginc include dependency
        const string incPath = "Assets/Deps/TestInc.cginc";
        const string shdPath = "Assets/Deps/TestInc.shader";
        File.WriteAllText(incPath, "fixed4 HelperColor() { return fixed4(1,0,0,1); }\n");
        File.WriteAllText(shdPath, "Shader \"Unbound/TestInc\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\n#pragma fragment frag\n#include \"TestInc.cginc\"\nfloat4 vert(float4 v : POSITION) : SV_POSITION { return v; }\nfixed4 frag() : SV_Target { return HelperColor(); }\nENDCG } } }\n");
        AssetDatabase.ImportAsset(incPath);
        AssetDatabase.ImportAsset(shdPath);
        var shdH1 = AssetDatabase.GetAssetDependencyHash(shdPath);
        File.WriteAllText(incPath, "fixed4 HelperColor() { return fixed4(0,1,0,1); }\n");
        AssetDatabase.ImportAsset(incPath);
        var shdHAfterInc = AssetDatabase.GetAssetDependencyHash(shdPath);

        Add("assetdb/depHash/behaviour", string.Join(";", new[]
        {
            "folderValid=" + folderH.isValid,
            "textValid=" + textH1.isValid,
            "matValid=" + matH1.isValid,
            "prefabValid=" + prefabH1.isValid,
            "texValid=" + texH1.isValid,
            "pathEqGuid=" + (textH1 == textHGuid),
            "deterministic=" + (textH1 == textH2),
            "distinct=" + (textH1 != matH1 && matH1 != prefabH1 && textH1 != prefabH1),
            "changesBeforeImport=" + (textHBeforeImport != textH1),
            "changesOnSourceEdit=" + (textHAfterEdit != textH1),
            "restoresOriginal=" + (textHAfterRestore == textH1),
            "changesOnMetaEdit=" + (texHAfterMeta != texH1),
            "matChangesOnTexDep=" + (matHAfterDep != matH1),
            "prefabChangesOnTexDep=" + (prefabHAfterDep != prefabH1),
            "tagMgrPathValid=" + tagMgrPathH.isValid,
            "tagMgrGuidValid=" + tagMgrGuidH.isValid,
            "tagMgrPathEqGuid=" + (tagMgrPathH == tagMgrGuidH),
            "shaderValid=" + shdH1.isValid,
            "shaderChangesOnCgincDep=" + (shdHAfterInc != shdH1),
        }));
    }

    static string DictStr(Dictionary<string, float> d)
    {
        if (d == null) return "<null>";
        return string.Join(",", d.OrderBy(kv => kv.Key, StringComparer.Ordinal).Select(kv => $"{kv.Key}={F(kv.Value)}"));
    }

    static Dictionary<string, float> CallGetAllLabels()
    {
        var m = typeof(AssetDatabase).GetMethod("GetAllLabels", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        return (Dictionary<string, float>)m.Invoke(null, null);
    }

    static void RecordAllLabels()
    {
        var init = CallGetAllLabels();
        var t1 = AssetDatabase.LoadMainAssetAtPath(TextAssetPath);
        var t2 = AssetDatabase.LoadMainAssetAtPath(MatPath);
        var t3 = AssetDatabase.LoadMainAssetAtPath(PrefabPath);

        AssetDatabase.SetLabels(t1, new[] { "Alpha", "Beta" });
        var after1 = CallGetAllLabels();
        AssetDatabase.SetLabels(t2, new[] { "Beta", "Gamma" });
        var after2 = CallGetAllLabels();
        AssetDatabase.SetLabels(t3, new[] { "beta", "Alpha" });
        var after3 = CallGetAllLabels();
        AssetDatabase.ClearLabels(t1);
        var afterClear = CallGetAllLabels();
        AssetDatabase.ClearLabels(t2);
        var afterClear2 = CallGetAllLabels();
        AssetDatabase.SetLabels(t1, new[] { "Dup", "Dup" });
        var afterDup = CallGetAllLabels();
        AssetDatabase.ClearLabels(t1);

        // Filter out any Unity built-in labels that exist before we set ours
        var customKeys = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "Alpha", "Beta", "Gamma", "Dup" };
        Func<Dictionary<string, float>, string> customOnly = d =>
            DictStr(d.Where(kv => customKeys.Contains(kv.Key)).ToDictionary(kv => kv.Key, kv => kv.Value));

        Add("assetdb/allLabels/custom", string.Join(";", new[]
        {
            "initHasCustom=" + init.Keys.Any(k => customKeys.Contains(k)),
            "after1=[" + customOnly(after1) + "]",
            "after2=[" + customOnly(after2) + "]",
            "after3=[" + customOnly(after3) + "]",
            "afterClear=[" + customOnly(afterClear) + "]",
            "afterClear2=[" + customOnly(afterClear2) + "]",
            "afterDup=[" + customOnly(afterDup) + "]",
        }));
    }

    static void RecordSaveBuildPanelAndOpenApp()
    {
        var logs = new List<string>();
        Application.LogCallback onLog = (c, t, ty) => logs.Add($"{ty}:{c}");
        Application.logMessageReceived += onLog;
        try
        {
            var m = typeof(EditorUtility).GetMethod("SaveBuildPanel", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
            object[] args = new object[] { BuildTarget.StandaloneLinux64, "Build Title", "", "MyBuild", "x86_64", true };
            logs.Clear();
            string res = (string)m.Invoke(null, args);
            bool updateExisting = (bool)args[5];
            Add("editorUtility/saveBuildPanel", $"ret='{res ?? "<null>"}'|update={updateExisting}|logs=[{string.Join("|", logs)}]");

            logs.Clear();
            string openEmpty = TryStr(() => { EditorUtility.OpenWithDefaultApp(""); return "ok"; });
            string openNull = TryStr(() => { EditorUtility.OpenWithDefaultApp(null); return "ok"; });
            string openMissing = TryStr(() => { EditorUtility.OpenWithDefaultApp("Assets/NoSuchFile_12345.xyz"); return "ok"; });
            Add("editorUtility/openWithDefaultApp", $"empty={openEmpty}|null={openNull}|missing={openMissing}|logs=[{string.Join("|", logs)}]");
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
    }

    sealed class RecordingAssetEditor : Editor
    {
        public readonly List<string> Calls = new List<string>();
        public override void OnPreviewGUI(Rect r, GUIStyle background) =>
            Calls.Add($"AssetEditor.OnPreviewGUI({F(r.x)},{F(r.y)},{F(r.width)},{F(r.height)})");
    }

    sealed class ProbeImporterEditor : AssetImporterEditor
    {
        public bool UseAssetPreviewFlag = true;
        public readonly List<string> Calls = new List<string>();
        protected override bool useAssetDrawPreview => UseAssetPreviewFlag;
        public override void OnInspectorGUI() { }
        public override void OnPreviewGUI(Rect r, GUIStyle background) =>
            Calls.Add($"ImporterEditor.OnPreviewGUI({F(r.x)},{F(r.y)},{F(r.width)},{F(r.height)})");
    }

    static void RecordAssetImporterEditorDrawPreview()
    {
        var imp = AssetImporter.GetAtPath(PlainTex);
        var tex = AssetDatabase.LoadMainAssetAtPath(PlainTex);
        var assetEd = (RecordingAssetEditor)Editor.CreateEditor(tex, typeof(RecordingAssetEditor));
        var impEd = (ProbeImporterEditor)Editor.CreateEditor(imp, typeof(ProbeImporterEditor));
        var setTargetEd = typeof(AssetImporterEditor).GetMethod("InternalSetAssetImporterTargetEditor", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        var previewProp = typeof(Editor).GetProperty("preview", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        try
        {
            var r = new Rect(10, 20, 100, 80);
            Func<object, string> who = o => ReferenceEquals(o, assetEd) ? "assetEd" : ReferenceEquals(o, impEd) ? "impEd" : (o == null ? "null" : o.GetType().Name);

            // 1. No asset editor, useAssetDrawPreview = true
            impEd.UseAssetPreviewFlag = true;
            impEd.Calls.Clear(); assetEd.Calls.Clear();
            string r1 = TryStr(() => { impEd.DrawPreview(r); return "ok"; });
            string c1 = $"prev={who(previewProp.GetValue(impEd))},ret={r1},imp=[{string.Join("|", impEd.Calls)}],asset=[{string.Join("|", assetEd.Calls)}]";

            // 2. With asset editor, useAssetDrawPreview = true
            setTargetEd.Invoke(impEd, new object[] { assetEd });
            impEd.Calls.Clear(); assetEd.Calls.Clear();
            string r2 = TryStr(() => { impEd.DrawPreview(r); return "ok"; });
            string c2 = $"prev={who(previewProp.GetValue(impEd))},ret={r2},imp=[{string.Join("|", impEd.Calls)}],asset=[{string.Join("|", assetEd.Calls)}]";

            // 3. With asset editor, useAssetDrawPreview = false
            impEd.UseAssetPreviewFlag = false;
            impEd.Calls.Clear(); assetEd.Calls.Clear();
            string r3 = TryStr(() => { impEd.DrawPreview(r); return "ok"; });
            string c3 = $"prev={who(previewProp.GetValue(impEd))},ret={r3},imp=[{string.Join("|", impEd.Calls)}],asset=[{string.Join("|", assetEd.Calls)}]";

            // 4. Reset asset editor to null, useAssetDrawPreview = true
            setTargetEd.Invoke(impEd, new object[] { null });
            impEd.UseAssetPreviewFlag = true;
            impEd.Calls.Clear(); assetEd.Calls.Clear();
            string r4 = TryStr(() => { impEd.DrawPreview(r); return "ok"; });
            string c4 = $"prev={who(previewProp.GetValue(impEd))},ret={r4},imp=[{string.Join("|", impEd.Calls)}],asset=[{string.Join("|", assetEd.Calls)}]";

            Add("importerEditor/drawPreview", $"noAssetTrue=({c1});withAssetTrue=({c2});withAssetFalse=({c3});clearedAssetTrue=({c4})");

            // Multi-target referenceTargetIndex sync with m_AssetEditor + MoveNextTarget / ResetTarget
            var imp2 = AssetImporter.GetAtPath(SingleTex);
            var tex2 = AssetDatabase.LoadMainAssetAtPath(SingleTex);
            var multiAssetEd = (RecordingAssetEditor)Editor.CreateEditor(new UnityEngine.Object[] { tex, tex2 }, typeof(RecordingAssetEditor));
            var multiImpEd = (ProbeImporterEditor)Editor.CreateEditor(new UnityEngine.Object[] { imp, imp2 }, typeof(ProbeImporterEditor));
            var refIdxProp = typeof(Editor).GetProperty("referenceTargetIndex", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
            try
            {
                setTargetEd.Invoke(multiImpEd, new object[] { multiAssetEd });
                int initImp = (int)refIdxProp.GetValue(multiImpEd);
                int initAsset = (int)refIdxProp.GetValue(multiAssetEd);
                refIdxProp.SetValue(multiImpEd, 1);
                int afterSetImp = (int)refIdxProp.GetValue(multiImpEd);
                int afterSetAsset = (int)refIdxProp.GetValue(multiAssetEd);
                bool next1 = multiImpEd.MoveNextTarget();
                int afterNextImp = (int)refIdxProp.GetValue(multiImpEd);
                int afterNextAsset = (int)refIdxProp.GetValue(multiAssetEd);
                multiImpEd.ResetTarget();
                int afterResetImp = (int)refIdxProp.GetValue(multiImpEd);
                int afterResetAsset = (int)refIdxProp.GetValue(multiAssetEd);
                Add("importerEditor/referenceTargetIndex",
                    $"init=({initImp},{initAsset})|afterSet1=({afterSetImp},{afterSetAsset})|moveNext=({next1},{afterNextImp},{afterNextAsset})|afterReset=({afterResetImp},{afterResetAsset})");
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(multiImpEd);
                UnityEngine.Object.DestroyImmediate(multiAssetEd);
            }
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(impEd);
            UnityEngine.Object.DestroyImmediate(assetEd);
        }
    }
}
