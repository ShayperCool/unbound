using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEngine;

/// <summary>
/// Records UnityEditor.GUID, UnityEditor.FileUtil internal read-only/write helpers,
/// UnityEditor.Compilation.CompilationPipeline asmdef reference helpers, and
/// UnityEditor.Tools non-visual state against the Unity 6000.0.71f1 Editor.
/// </summary>
public static class EditorToolsApiProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORTOOLSAPI_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("fatal", e.GetType().Name + ": " + e.Message); }
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Record()
    {
        RecordGuid();
        RecordCompilationPipelineRefs();
        RecordFileUtil();
        RecordTools();
    }

    static void RecordGuid()
    {
        var gZero = new GUID();
        var gAll0 = new GUID("00000000000000000000000000000000");
        var gBad = new GUID("not-a-guid");
        var gShort = new GUID("1234");
        var gUpper = new GUID("0123456789ABCDEF0123456789ABCDEF");
        var gA = new GUID("01000000000000000000000000000000");
        var gB = new GUID("10000000000000000000000000000000");
        var gC = new GUID("00000001000000000000000000000000");
        var gD = new GUID("00000010000000000000000000000000");
        var gW1 = new GUID("00000000010000000000000000000000");
        var gW2 = new GUID("00000000000000000100000000000000");
        var gW3 = new GUID("00000000000000000000000001000000");

        Row("guid.default", gZero + "|" + gZero.Empty());
        Row("guid.all0", gAll0 + "|" + gAll0.Empty());
        Row("guid.bad", gBad + "|" + gBad.Empty());
        Row("guid.short", gShort + "|" + gShort.Empty());
        Row("guid.upper", gUpper + "|" + gUpper.Empty());
        Row("guid.tryparse.all0", GUID.TryParse("00000000000000000000000000000000", out var r0) + "|" + r0);
        Row("guid.tryparse.bad", GUID.TryParse("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", out var rb) + "|" + rb);
        Row("guid.tryparse.null", GUID.TryParse(null, out var rn) + "|" + rn);
        Row("guid.tryparse.valid", GUID.TryParse("0123456789abcdef0123456789abcdef", out var rv) + "|" + rv);
        Row("guid.tryparse.long", GUID.TryParse("0123456789abcdef0123456789abcdef0", out var rl) + "|" + rl);
        Row("guid.tryparse.space", GUID.TryParse(" 0123456789abcdef0123456789abcdef", out var rs) + "|" + rs);
#pragma warning disable 618
        var gp = new GUID("11111111111111111111111111111111");
        Row("guid.parseexact.bad", gp.ParseExact("bad") + "|" + gp);
        Row("guid.parseexact.ok", gp.ParseExact("abcdef0123456789abcdef0123456789") + "|" + gp);
#pragma warning restore 618
        Row("guid.ord.A_B", (gA < gB) + "|" + (gA > gB) + "|" + gA.CompareTo(gB));
        Row("guid.ord.A_C", (gA < gC) + "|" + (gA > gC) + "|" + gA.CompareTo(gC));
        Row("guid.ord.C_D", (gC < gD) + "|" + (gC > gD) + "|" + gC.CompareTo(gD));
        Row("guid.ord.eq", (gA < gA) + "|" + (gA > gA) + "|" + (gA == gA) + "|" + (gA != gA) + "|" + gA.CompareTo(gA));
        Row("guid.ord.words", (gW3 < gW2) + "|" + (gW2 < gW1) + "|" + (gW1 < gA));
        Row("guid.compare.null", gA.CompareTo((object)null));
        Row("guid.compare.wrong", Catch(() => gA.CompareTo("str")));
        Row("guid.hash.A", gA.GetHashCode());
        Row("guid.hash.upper", gUpper.GetHashCode());

        var createFrom64 = typeof(GUID).GetMethod("CreateGUIDFromSInt64", BindingFlags.Static | BindingFlags.NonPublic);
        foreach (long v in new long[] { 0, 1, -1, 42, 0x0123456789ABCDEF, long.MinValue, long.MaxValue })
        {
            var gv = (GUID)createFrom64.Invoke(null, new object[] { v });
            Row("guid.from64." + v, gv.ToString());
        }
        var gen1 = GUID.Generate();
        var gen2 = GUID.Generate();
        Row("guid.generate", (!gen1.Empty()) + "|" + (gen1.ToString().Length == 32) + "|" + (gen1 != gen2));
        Row("guid.json", JsonUtility.ToJson(gUpper));
    }

    static void RecordCompilationPipelineRefs()
    {
        var asmPath = "Assets/SubAsm/EditorToolsApiSubAsm.asmdef";
        var asmGuid = AssetDatabase.AssetPathToGUID(asmPath);
        var emptyAsmPath = "Assets/EmptyAsm/EditorToolsApiEmptyAsm.asmdef";
        var emptyAsmGuid = AssetDatabase.AssetPathToGUID(emptyAsmPath);
        var txtGuid = AssetDatabase.AssetPathToGUID("Assets/SampleText.txt");
        Row("cp.has_asm_guid", !string.IsNullOrEmpty(asmGuid) && asmGuid.Length == 32);
        Row("cp.has_empty_asm_guid", !string.IsNullOrEmpty(emptyAsmGuid) && emptyAsmGuid.Length == 32);

        var cases = new (string tag, string value)[]
        {
            ("null", null),
            ("empty", ""),
            ("name", "EditorToolsApiSubAsm"),
            ("name_dll", "EditorToolsApiSubAsm.dll"),
            ("name_dir_dll", "Library/ScriptAssemblies/EditorToolsApiSubAsm.dll"),
            ("name_empty_asmdef", "EditorToolsApiEmptyAsm"),
            ("guid_upper", "GUID:" + asmGuid),
            ("guid_lower", "guid:" + asmGuid),
            ("guid_mixed", "Guid:" + asmGuid),
            ("guid_hex_upper", "GUID:" + asmGuid.ToUpperInvariant()),
            ("guid_empty_asmdef", "GUID:" + emptyAsmGuid),
            ("guid_empty", "GUID:"),
            ("guid_zero", "GUID:00000000000000000000000000000000"),
            ("guid_txt", "GUID:" + txtGuid),
            ("unknown", "NoSuchAsmDefName"),
        };
        foreach (var (tag, val) in cases)
        {
            Row("cp.reftype." + tag, Catch(() => CompilationPipeline.GetAssemblyDefinitionReferenceType(val)));
            Row("cp.ref2guid." + tag, Catch(() =>
            {
                var res = CompilationPipeline.AssemblyDefinitionReferenceGUIDToGUID(val);
                return NormalizeGuids(res, asmGuid, txtGuid, emptyAsmGuid);
            }));
            Row("cp.ref2path." + tag, Catch(() => CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyReference(val)));
        }
        Row("cp.name2path.null", Catch(() => CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyName(null)));
        Row("cp.name2path.dir_dll", Catch(() => CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyName("Library/ScriptAssemblies/EditorToolsApiSubAsm.dll")));
        Row("cp.name2path.upper_dll", Catch(() => CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyName("EditorToolsApiSubAsm.DLL")));
        Row("cp.name2path.empty_asmdef", Catch(() => CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyName("EditorToolsApiEmptyAsm")));
        Row("cp.defines.name", CompilationPipeline.GetDefinesFromAssemblyName("EditorToolsApiSubAsm") != null);
        Row("cp.defines.dir_dll", CompilationPipeline.GetDefinesFromAssemblyName("Library/ScriptAssemblies/EditorToolsApiSubAsm.dll") != null);
        Row("cp.rspdefines.dir_dll", CompilationPipeline.GetResponseFileDefinesFromAssemblyName("Library/ScriptAssemblies/EditorToolsApiSubAsm.dll") != null);
        Row("cp.guid2ref.null", CompilationPipeline.GUIDToAssemblyDefinitionReferenceGUID(null));
        Row("cp.guid2ref.empty", CompilationPipeline.GUIDToAssemblyDefinitionReferenceGUID(""));
        Row("cp.guid2ref.abc", CompilationPipeline.GUIDToAssemblyDefinitionReferenceGUID("abc"));
        Row("cp.guid2ref.asm", NormalizeGuids(CompilationPipeline.GUIDToAssemblyDefinitionReferenceGUID(asmGuid), asmGuid, txtGuid, emptyAsmGuid));
    }

    static void RecordFileUtil()
    {
        var isRO = typeof(FileUtil).GetMethod("IsReadOnly", BindingFlags.Static | BindingFlags.NonPublic);
        var hasRO = typeof(FileUtil).GetMethod("HasReadOnly", BindingFlags.Static | BindingFlags.NonPublic);
        var makeW = typeof(FileUtil).GetMethod("MakeWritable", BindingFlags.Static | BindingFlags.NonPublic);
        var write2 = typeof(FileUtil).GetMethod("WriteTextFileToDisk", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(string), typeof(string) }, null);
        var write3 = typeof(FileUtil).GetMethod("WriteTextFileToDisk", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(string), typeof(string), typeof(string).MakeByRefType() }, null);

        var txtAsset = AssetDatabase.LoadAssetAtPath<TextAsset>("Assets/SampleText.txt");
        var rtGo = new GameObject("TempFileUtilGO");
        var fullTxt = Path.GetFullPath("Assets/SampleText.txt");
        try
        {
            Row("fu.isro.null", Catch(() => isRO.Invoke(null, new object[] { null })));
            Row("fu.isro.rt", Catch(() => isRO.Invoke(null, new object[] { rtGo })));
            Row("fu.isro.writable", Catch(() => isRO.Invoke(null, new object[] { txtAsset })));

            File.SetAttributes(fullTxt, File.GetAttributes(fullTxt) | FileAttributes.ReadOnly);
            Row("fu.isro.readonly", Catch(() => isRO.Invoke(null, new object[] { txtAsset })));
            Row("fu.hasro.true", Catch(() => hasRO.Invoke(null, new object[] { new UnityEngine.Object[] { rtGo, txtAsset } })));
            Row("fu.hasro.empty", Catch(() => hasRO.Invoke(null, new object[] { Array.Empty<UnityEngine.Object>() })));
            Row("fu.hasro.null_elem", Catch(() => hasRO.Invoke(null, new object[] { new UnityEngine.Object[] { null } })));
            Row("fu.hasro.null_enum", Catch(() => hasRO.Invoke(null, new object[] { null })));

            Row("fu.makew.file", Catch(() => makeW.Invoke(null, new object[] { "Assets/SampleText.txt" })));
            Row("fu.isro.after_makew", Catch(() => isRO.Invoke(null, new object[] { txtAsset })));
            Row("fu.makew.missing", Catch(() => makeW.Invoke(null, new object[] { "Assets/NoSuchFileForMakeW.txt" })));

            var dirTmp = "Assets/TmpFileUtilDir";
            Directory.CreateDirectory(dirTmp);
            var f1 = Path.Combine(dirTmp, "nested.txt");
            File.WriteAllText(f1, "x");
            File.SetAttributes(f1, File.GetAttributes(f1) | FileAttributes.ReadOnly);
            Row("fu.makew.dir", Catch(() => makeW.Invoke(null, new object[] { dirTmp })));
            Row("fu.makew.dir_ro_after", (File.GetAttributes(f1) & FileAttributes.ReadOnly) != 0);

            var outFile = Path.Combine(dirTmp, "out.txt");
            Row("fu.write2.ok", write2.Invoke(null, new object[] { outFile, "abc" }) + "|" + File.ReadAllText(outFile));

            File.SetAttributes(outFile, File.GetAttributes(outFile) | FileAttributes.ReadOnly);
            var args3 = new object[] { outFile, "def", null };
            var ok3 = write3.Invoke(null, args3);
            Row("fu.write3.ro", ok3 + "|" + (args3[2] ?? "<null>") + "|" + File.ReadAllText(outFile));

            var argsBad = new object[] { "Assets/NoSuchDirXYZ999/out.txt", "ghi", null };
            var okBad = write3.Invoke(null, argsBad);
            Row("fu.write3.baddir", okBad + "|has_msg=" + !string.IsNullOrEmpty(argsBad[2] as string));

            var builtinMat = AssetDatabase.GetBuiltinExtraResource<Material>("Default-Material.mat");
            var builtinMesh = Resources.GetBuiltinResource<Mesh>("Cube.fbx");
            Row("fu.isro.builtin_extra", (builtinMat != null) + "|" + CatchTypeOnly(() => isRO.Invoke(null, new object[] { builtinMat })));
            Row("fu.isro.builtin_mesh", (builtinMesh != null) + "|" + CatchTypeOnly(() => isRO.Invoke(null, new object[] { builtinMesh })));
            Row("fu.write3.empty_path", CatchTypeOnly(() => write3.Invoke(null, new object[] { "", "x", null })));

            // Divergent control: re-mark file read-only on disk before denying IsOpenForEdit so
            // IsReadOnly(txtAsset) returns False ONLY because of the IsOpenForEdit check.
            var origContent = File.ReadAllText(fullTxt);
            File.SetAttributes(fullTxt, File.GetAttributes(fullTxt) | FileAttributes.ReadOnly);
            EditabilityHook.DenyPath = "Assets/SampleText.txt";
            try
            {
                EditabilityHook.DenyMessage = "denied-by-hook";
                EditabilityHook.DenyMakeEditable = true;
                Row("fu.isro.hook_denied", Catch(() => isRO.Invoke(null, new object[] { txtAsset })));

                var argsDenyMsg = new object[] { "Assets/SampleText.txt", "blocked-msg", null };
                var okDenyMsg = write3.Invoke(null, argsDenyMsg);
                Row("fu.write3.hook_deny_msg", okDenyMsg + "|" + (argsDenyMsg[2] ?? "<null>") + "|unchanged=" + (File.ReadAllText(fullTxt) == origContent));

                EditabilityHook.DenyMessage = "";
                var argsDenyEmpty = new object[] { "Assets/SampleText.txt", "blocked-empty", null };
                var okDenyEmpty = write3.Invoke(null, argsDenyEmpty);
                Row("fu.write3.hook_deny_empty", okDenyEmpty + "|" + (argsDenyEmpty[2] ?? "<null>") + "|unchanged=" + (File.ReadAllText(fullTxt) == origContent));

                EditabilityHook.DenyMessage = "denied-by-hook";
                EditabilityHook.DenyMakeEditable = false;
                var argsAllowMake = new object[] { "Assets/SampleText.txt", "allowed-via-make", null };
                var okAllowMake = write3.Invoke(null, argsAllowMake);
                Row("fu.write3.hook_allow_make", okAllowMake + "|" + (argsAllowMake[2] ?? "<null>") + "|text=" + File.ReadAllText(fullTxt));
            }
            finally
            {
                EditabilityHook.DenyPath = null;
                EditabilityHook.DenyMakeEditable = false;
                EditabilityHook.DenyMessage = "denied-by-hook";
                if (File.Exists(fullTxt))
                {
                    new FileInfo(fullTxt).IsReadOnly = false;
                    File.WriteAllText(fullTxt, origContent);
                }
            }
        }
        finally
        {
            if (File.Exists(fullTxt)) new FileInfo(fullTxt).IsReadOnly = false;
            if (Directory.Exists("Assets/TmpFileUtilDir")) Directory.Delete("Assets/TmpFileUtilDir", true);
            UnityEngine.Object.DestroyImmediate(rtGo);
        }
    }

    static void RecordTools()
    {
        var savedHidden = Tools.hidden;
        var savedView = Tools.viewTool;
        var savedBp = Tools.rectBlueprintMode;
        var savedMode = Tools.pivotMode;
        var savedRot = Tools.pivotRotation;
        var savedTool = Tools.current;
        var savedSel = Selection.activeObject;

        var resetRot = typeof(Tools).GetMethod("ResetGlobalHandleRotation", BindingFlags.Static | BindingFlags.NonPublic);
        var getPivot = typeof(Tools).GetMethod("GetPivotMode", BindingFlags.Static | BindingFlags.NonPublic);
        var invPos = typeof(Tools).GetMethod("InvalidateHandlePosition", BindingFlags.Static | BindingFlags.NonPublic);
        var lockPosV = typeof(Tools).GetMethod("LockHandlePosition", BindingFlags.Static | BindingFlags.NonPublic, null, new[] { typeof(Vector3) }, null);
        var lockPos0 = typeof(Tools).GetMethod("LockHandlePosition", BindingFlags.Static | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
        var unlockPos = typeof(Tools).GetMethod("UnlockHandlePosition", BindingFlags.Static | BindingFlags.NonPublic);
        var onSelChange = typeof(Tools).GetMethod("OnSelectionChange", BindingFlags.Static | BindingFlags.NonPublic);
        var handleOffF = typeof(Tools).GetField("handleOffset", BindingFlags.Static | BindingFlags.NonPublic);
        var localOffF = typeof(Tools).GetField("localHandleOffset", BindingFlags.Static | BindingFlags.NonPublic);
        var vdragF = typeof(Tools).GetField("vertexDragging", BindingFlags.Static | BindingFlags.NonPublic);
        var lockedVtF = typeof(Tools).GetField("s_LockedViewTool", BindingFlags.Static | BindingFlags.NonPublic);

        GameObject go = null;
        GameObject uiParent = null;
        GameObject uiChild = null;
        int vtEvents = 0;
        Action onVt = () => vtEvents++;
        Tools.viewToolChanged += onVt;
        try
        {
            Row("tools.hidden.init", Tools.hidden);
            Tools.hidden = true;
            Row("tools.hidden.true", Tools.hidden);
            Tools.hidden = false;

            Row("tools.viewTool.init", Tools.viewTool + "|" + Tools.viewToolActive);
            Tools.viewTool = ViewTool.Orbit;
            Tools.viewTool = ViewTool.Orbit;
            Tools.viewTool = ViewTool.Zoom;
            Row("tools.viewTool.changes", Tools.viewTool + "|" + vtEvents);
            lockedVtF.SetValue(null, ViewTool.FPS);
            Row("tools.viewTool.locked", Tools.viewTool + "|" + Tools.viewToolActive);
            lockedVtF.SetValue(null, ViewTool.None);

            var hadBpPref = EditorPrefs.HasKey("RectBlueprintMode");
            var savedBpPref = hadBpPref && EditorPrefs.GetBool("RectBlueprintMode", false);
            Tools.rectBlueprintMode = true;
            Row("tools.rectBP.true", Tools.rectBlueprintMode + "|" + EditorPrefs.GetBool("RectBlueprintMode", false));
            Tools.rectBlueprintMode = false;
            Row("tools.rectBP.false", Tools.rectBlueprintMode + "|" + EditorPrefs.GetBool("RectBlueprintMode", true));
            if (hadBpPref) EditorPrefs.SetBool("RectBlueprintMode", savedBpPref);
            else EditorPrefs.DeleteKey("RectBlueprintMode");

            Tools.pivotMode = PivotMode.Center;
            Row("tools.getPivot.center", getPivot.Invoke(null, null));
            Tools.pivotMode = PivotMode.Pivot;
            Row("tools.getPivot.pivot", getPivot.Invoke(null, null));

            Row("tools.vdrag.init", vdragF.GetValue(null));
            vdragF.SetValue(null, true);
            Row("tools.vdrag.true", vdragF.GetValue(null));
            vdragF.SetValue(null, false);

            Selection.activeObject = null;
            Tools.pivotRotation = PivotRotation.Local;
            Row("tools.none.pos", Fmt(Tools.handlePosition));
            Row("tools.none.rot_local", Fmt(Tools.handleRotation));
            Tools.pivotRotation = PivotRotation.Global;
            resetRot.Invoke(null, null);
            Row("tools.none.rot_global", Fmt(Tools.handleRotation));

            go = new GameObject("ToolTarget");
            go.transform.position = new Vector3(1f, 2f, 3f);
            go.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
            Selection.activeGameObject = go;
            Tools.current = Tool.Move;
            Tools.pivotMode = PivotMode.Pivot;
            Tools.pivotRotation = PivotRotation.Local;
            invPos.Invoke(null, null);
            Row("tools.go.pos_pivot", Fmt(Tools.handlePosition));
            Row("tools.go.rot_local", Fmt(Tools.handleRotation));
            Tools.handleRotation = Quaternion.Euler(0f, 45f, 0f);
            Row("tools.go.rot_local_set_ignored", Fmt(Tools.handleRotation));

            Tools.pivotRotation = PivotRotation.Global;
            Row("tools.go.rot_global_init", Fmt(Tools.handleRotation));
            Tools.handleRotation = Quaternion.Euler(0f, 45f, 0f);
            Row("tools.go.rot_global_set", Fmt(Tools.handleRotation));
            resetRot.Invoke(null, null);
            Row("tools.go.rot_global_reset", Fmt(Tools.handleRotation));

            Tools.pivotRotation = PivotRotation.Local;
            handleOffF.SetValue(null, new Vector3(10f, 0f, 0f));
            localOffF.SetValue(null, new Vector3(0f, 0f, 5f));
            invPos.Invoke(null, null);
            Row("tools.go.pos_offsets", Fmt(Tools.handlePosition));
            handleOffF.SetValue(null, Vector3.zero);
            localOffF.SetValue(null, Vector3.zero);
            invPos.Invoke(null, null);

            lockPosV.Invoke(null, new object[] { new Vector3(9f, 8f, 7f) });
            Row("tools.go.pos_locked_v", Fmt(Tools.handlePosition));
            unlockPos.Invoke(null, null);
            Row("tools.go.pos_unlocked", Fmt(Tools.handlePosition));

            lockPos0.Invoke(null, null);
            go.transform.position = new Vector3(50f, 60f, 70f);
            invPos.Invoke(null, null);
            Row("tools.go.pos_locked_0", Fmt(Tools.handlePosition));
            unlockPos.Invoke(null, null);
            Row("tools.go.pos_after_move", Fmt(Tools.handlePosition));

            Tools.pivotRotation = PivotRotation.Global;
            Tools.handleRotation = Quaternion.Euler(0f, 45f, 0f);
            localOffF.SetValue(null, new Vector3(1f, 2f, 3f));
            onSelChange.Invoke(null, null);
            Row("tools.on_sel_change", Fmt(Tools.handleRotation) + "|" + Fmt((Vector3)localOffF.GetValue(null)));

            uiParent = new GameObject("UiParent", typeof(RectTransform));
            uiParent.transform.rotation = Quaternion.Euler(0f, 30f, 0f);
            uiChild = new GameObject("UiChild", typeof(RectTransform));
            uiChild.transform.SetParent(uiParent.transform, false);
            uiChild.transform.localPosition = new Vector3(2f, 4f, 6f);
            uiChild.transform.localRotation = Quaternion.Euler(0f, 60f, 0f);
            Selection.activeGameObject = uiChild;
            Tools.pivotRotation = PivotRotation.Local;
            Tools.pivotMode = PivotMode.Pivot;
            Tools.current = Tool.Rect;
            Tools.rectBlueprintMode = false;
            invPos.Invoke(null, null);
            Row("tools.ui.rot_normal", Fmt(Tools.handleRotation));
            Row("tools.ui.pos_normal", Fmt(Tools.handlePosition));
            Tools.rectBlueprintMode = true;
            Row("tools.ui.pos_bp_no_inv", Fmt(Tools.handlePosition));
            invPos.Invoke(null, null);
            Row("tools.ui.rot_bp", Fmt(Tools.handleRotation));
            Row("tools.ui.pos_bp", Fmt(Tools.handlePosition));
            Tools.current = Tool.Move;
            Row("tools.ui.pos_move_bp", Fmt(Tools.handlePosition));
            Row("tools.ui.rot_move_bp", Fmt(Tools.handleRotation));
        }
        finally
        {
            Tools.viewToolChanged -= onVt;
            lockedVtF.SetValue(null, ViewTool.None);
            handleOffF.SetValue(null, Vector3.zero);
            localOffF.SetValue(null, Vector3.zero);
            unlockPos.Invoke(null, null);
            resetRot.Invoke(null, null);
            Tools.hidden = savedHidden;
            Tools.viewTool = savedView;
            Tools.rectBlueprintMode = savedBp;
            Tools.pivotMode = savedMode;
            Tools.pivotRotation = savedRot;
            Tools.current = savedTool;
            Selection.activeObject = savedSel;
            if (uiChild != null) UnityEngine.Object.DestroyImmediate(uiChild);
            if (uiParent != null) UnityEngine.Object.DestroyImmediate(uiParent);
            if (go != null) UnityEngine.Object.DestroyImmediate(go);
        }
    }

    static string NormalizeGuids(string s, string asmGuid, string txtGuid, string emptyAsmGuid)
    {
        if (s == null) return "<null>";
        if (!string.IsNullOrEmpty(asmGuid))
            s = s.Replace(asmGuid, "ASMGUID").Replace(asmGuid.ToUpperInvariant(), "ASMGUID_UPPER");
        if (!string.IsNullOrEmpty(emptyAsmGuid))
            s = s.Replace(emptyAsmGuid, "EMPTYASMGUID").Replace(emptyAsmGuid.ToUpperInvariant(), "EMPTYASMGUID_UPPER");
        if (!string.IsNullOrEmpty(txtGuid))
            s = s.Replace(txtGuid, "TXTGUID");
        return s;
    }

    static string CatchTypeOnly(Func<object> fn)
    {
        try
        {
            var v = fn();
            return "ok:" + (v == null ? "<null>" : v.ToString());
        }
        catch (TargetInvocationException tie)
        {
            var e = tie.InnerException ?? tie;
            return "ex:" + e.GetType().Name;
        }
        catch (Exception e)
        {
            return "ex:" + e.GetType().Name;
        }
    }

    static string Catch(Func<object> fn)
    {
        try
        {
            var v = fn();
            return "ok:" + (v == null ? "<null>" : v.ToString());
        }
        catch (TargetInvocationException tie)
        {
            var e = tie.InnerException ?? tie;
            return FormatException(e);
        }
        catch (Exception e)
        {
            return FormatException(e);
        }
    }

    static string FormatException(Exception e)
    {
        if (e is NullReferenceException || e is InvalidCastException)
            return "ex:" + e.GetType().Name;
        return "ex:" + e.GetType().Name + ":" + e.Message.Replace("\r\n", "\n");
    }

    static string Fmt(Vector3 v) =>
        string.Format(CultureInfo.InvariantCulture, "({0},{1},{2})", FmtF(v.x), FmtF(v.y), FmtF(v.z));

    static string Fmt(Quaternion q) =>
        string.Format(CultureInfo.InvariantCulture, "({0},{1},{2},{3})", FmtF(q.x), FmtF(q.y), FmtF(q.z), FmtF(q.w));

    static string FmtF(float f)
    {
        if (float.IsPositiveInfinity(f)) return "Inf";
        if (float.IsNegativeInfinity(f)) return "-Inf";
        if (float.IsNaN(f)) return "NaN";
        float r = Mathf.Abs(f) < 1e-6f ? 0f : (float)Math.Round(f, 4);
        return r.ToString("0.####", CultureInfo.InvariantCulture);
    }

    static void Row(string key, object value)
    {
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"")
            .Append(Escape(value?.ToString() ?? "<null>")).Append("\"}\n");
    }

    static string Escape(string s) => s
        .Replace("\\", "\\\\")
        .Replace("\"", "\\\"")
        .Replace("\n", "\\n")
        .Replace("\r", "\\r");
}

public class EditabilityHook : AssetModificationProcessor
{
    public static string DenyPath;
    public static string DenyMessage = "denied-by-hook";
    public static bool DenyMakeEditable;

    static bool IsOpenForEdit(string assetPath, out string message)
    {
        if (DenyPath != null && string.Equals(assetPath, DenyPath, StringComparison.Ordinal))
        {
            message = DenyMessage;
            return false;
        }
        message = "";
        return true;
    }

    static bool MakeEditable(string[] paths, string prompt, List<string> outNotEditablePaths)
    {
        if (DenyMakeEditable && DenyPath != null && paths != null)
        {
            foreach (var p in paths)
            {
                if (string.Equals(p, DenyPath, StringComparison.Ordinal))
                {
                    outNotEditablePaths?.Add(p);
                    return false;
                }
            }
        }
        return true;
    }
}
