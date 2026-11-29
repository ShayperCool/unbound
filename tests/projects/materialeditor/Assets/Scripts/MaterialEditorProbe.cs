#if UNITY_EDITOR
using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

public class ProbeShaderGUIA : ShaderGUI
{
    public static readonly List<string> Events = new List<string>();

    public override void AssignNewShaderToMaterial(Material material, Shader oldShader, Shader newShader)
    {
        Events.Add("A.Assign:" + (oldShader != null ? oldShader.name : "null") + "->" + (newShader != null ? newShader.name : "null"));
        base.AssignNewShaderToMaterial(material, oldShader, newShader);
    }

    public override void ValidateMaterial(Material material)
    {
        Events.Add("A.Validate:" + (material != null && material.shader != null ? material.shader.name : "null"));
    }

    public override void OnClosed(Material material)
    {
        Events.Add("A.Closed:" + (material != null ? material.name : "null"));
    }
}

public class ProbeShaderGUIB : ShaderGUI
{
    public static readonly List<string> Events = new List<string>();

    public override void AssignNewShaderToMaterial(Material material, Shader oldShader, Shader newShader)
    {
        Events.Add("B.Assign:" + (oldShader != null ? oldShader.name : "null") + "->" + (newShader != null ? newShader.name : "null"));
        base.AssignNewShaderToMaterial(material, oldShader, newShader);
    }

    public override void ValidateMaterial(Material material)
    {
        Events.Add("B.Validate:" + (material != null && material.shader != null ? material.shader.name : "null"));
    }

    public override void OnClosed(Material material)
    {
        Events.Add("B.Closed:" + (material != null ? material.name : "null"));
    }
}

public class ProbeMaterialEditorSub : MaterialEditor
{
    public readonly List<string> ShaderChanges = new List<string>();

    protected override void OnShaderChanged()
    {
        base.OnShaderChanged();
        var m = target as Material;
        ShaderChanges.Add(m != null && m.shader != null ? m.shader.name : "null");
    }
}

public class ProbeCustomMenuHost : IHasCustomMenu
{
    public void AddItemsToMenu(GenericMenu menu)
    {
        menu.AddItem(new GUIContent("Probe Item"), false, () => { });
    }
}

public sealed class MaterialEditorProbe : MonoBehaviour
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly List<string> m_Lines = new List<string>();
    string m_Directory;
    bool m_GuiCaptured;
    RenderTexture m_PanelRt;
    Material m_GuiBaseMat, m_GuiBaseMat2, m_GuiVarMat, m_GuiVarLocked;
    MaterialEditor m_GuiMe;

    const string PlainShaderSrc = @"Shader ""Probe/Plain""
{
    Properties
    {
        _Color (""Color"", Color) = (1,0.5,0.25,1)
        _Val (""Float Val"", Float) = 1.5
        _Range (""Range Val"", Range(0, 10)) = 5.0
        _IntVal (""Int Val"", Integer) = 7
        _Vec (""Vector Val"", Vector) = (1,2,3,4)
        _MainTex (""Main Tex"", 2D) = ""white"" {}
        [PerRendererData] _PerRend (""Per Renderer"", Float) = 2.0
    }
    SubShader { Pass { } }
}";

    const string ShaderASrc = @"Shader ""Probe/CustomA""
{
    Properties { _Val (""Val"", Float) = 1 }
    SubShader { Pass { } }
    CustomEditor ""ProbeShaderGUIA""
}";

    const string ShaderA2Src = @"Shader ""Probe/CustomA2""
{
    Properties { _Val (""Val"", Float) = 2 }
    SubShader { Pass { } }
    CustomEditor ""ProbeShaderGUIA""
}";

    const string ShaderBSrc = @"Shader ""Probe/CustomB""
{
    Properties { _Val (""Val"", Float) = 3 }
    SubShader { Pass { } }
    CustomEditor ""ProbeShaderGUIB""
    CustomEditorForRenderPipeline ""ProbeShaderGUIA"" ""UnityEngine.Material""
}";

    const string ShaderDupRpSrc = @"Shader ""Probe/DupRp""
{
    Properties { _Val (""Val"", Float) = 1 }
    SubShader { Pass { } }
    CustomEditorForRenderPipeline ""ProbeShaderGUIA"" ""UnityEngine.Material""
    CustomEditorForRenderPipeline ""ProbeShaderGUIB"" ""UnityEngine.Material""
}";

    const string TexTestShaderSrc = @"Shader ""Probe/TexTest""
{
    Properties
    {
        _MainTex (""Main Tex"", 2D) = ""white"" {}
        _SecondTex (""Second Tex"", 2D) = ""white"" {}
        _NonModTex (""NonMod Tex"", 2D) = ""white"" {}
    }
    SubShader { Pass { } }
}";

    const string ShaderMulti1Src = @"Shader ""Probe/Multi1""
{
    Properties
    {
        _Common (""Common"", Float) = 1
        _Only1 (""Only1"", Float) = 2
    }
    SubShader { Pass { } }
}";

    const string ShaderMulti2Src = @"Shader ""Probe/Multi2""
{
    Properties
    {
        _Common (""Common"", Float) = 3
        _Only2 (""Only2"", Float) = 4
    }
    SubShader { Pass { } }
}";

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("MATERIAL_EDITOR_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        ProbeShaderGUIA.Events.Clear();
        ProbeShaderGUIB.Events.Clear();
        var go = new GameObject("MaterialEditorProbe");
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var probe = go.AddComponent<MaterialEditorProbe>();
        probe.m_Directory = directory;
        probe.RecordNonGui();
    }

    IEnumerator Start()
    {
        if (string.IsNullOrEmpty(m_Directory)) yield break;
        yield return null;
        m_PanelRt = new RenderTexture(320, 180, 24, RenderTextureFormat.ARGB32) { name = "PanelRT" };
        m_PanelRt.Create();
        var doc = GetComponent<UIDocument>();
        doc.panelSettings.targetTexture = m_PanelRt;
        var container = new IMGUIContainer(RunInsideGui);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 320;
        container.style.height = 180;
        doc.rootVisualElement.Add(container);

        var plainShader = ShaderUtil.CreateShaderAsset(PlainShaderSrc, false);
        m_GuiBaseMat = new Material(plainShader) { name = "GuiBaseMat" };
        m_GuiBaseMat2 = new Material(plainShader) { name = "GuiBaseMat2" };
        m_GuiBaseMat2.SetFloat("_Val", 42f);
        m_GuiBaseMat2.SetFloat("_PerRend", 99f);
        m_GuiVarMat = new Material(plainShader) { name = "GuiVarMat", parent = m_GuiBaseMat };
        m_GuiVarMat.SetFloat("_Val", 77f);
        m_GuiVarLocked = new Material(plainShader) { name = "GuiVarLocked", parent = m_GuiBaseMat };
        m_GuiBaseMat.SetPropertyLock("_Range", true);
        m_GuiBaseMat.enableInstancing = false;
        m_GuiBaseMat2.enableInstancing = true;
        m_GuiMe = (MaterialEditor)Editor.CreateEditor(m_GuiBaseMat);

        yield return null;
        yield return null;

        var down = new Event { type = EventType.MouseDown, mousePosition = new Vector2(10, 10), button = 0, clickCount = 1 };
        using (var evt = MouseDownEvent.GetPooled(down))
        {
            evt.target = container;
            container.SendEvent(evt);
        }
        yield return null;

        Object.DestroyImmediate(m_GuiMe);
        Object.DestroyImmediate(m_GuiBaseMat);
        Object.DestroyImmediate(m_GuiBaseMat2);
        Object.DestroyImmediate(m_GuiVarMat);
        Object.DestroyImmediate(m_GuiVarLocked);
        if (m_PanelRt != null) m_PanelRt.Release();
        Finish();
    }

    void RunInsideGui()
    {
        if (m_GuiCaptured || Event.current == null) return;
        bool isLayout = Event.current.type == EventType.Layout;
        bool isMouse = Event.current.type == EventType.MouseDown;
        if (!isLayout && !isMouse) return;
        RecordGui(isMouse);
        if (isMouse) m_GuiCaptured = true;
    }

    void Finish()
    {
        Record("complete", true);
        Directory.CreateDirectory(m_Directory);
        File.WriteAllLines(Path.Combine(m_Directory, "values.jsonl"), m_Lines, new UTF8Encoding(false));
        EditorApplication.Exit(0);
    }

    void Record(string key, object value)
    {
        string jsonVal = value switch
        {
            null => "null",
            bool b => b ? "true" : "false",
            int i => i.ToString(Inv),
            float f => float.IsNaN(f) ? "\"NaN\"" : float.IsPositiveInfinity(f) ? "\"Inf\"" : float.IsNegativeInfinity(f) ? "\"-Inf\"" : f.ToString("R", Inv),
            string s => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"",
            _ => "\"" + value.ToString().Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"",
        };
        m_Lines.Add("{\"k\":\"" + key + "\",\"v\":" + jsonVal + "}");
    }

    void RecordRect(string key, Rect r)
    {
        Record(key + ".x", r.x);
        Record(key + ".y", r.y);
        Record(key + ".w", r.width);
        Record(key + ".h", r.height);
    }

    static string CatchType(Action a)
    {
        try { a(); return "ok"; }
        catch (TargetInvocationException tie) { return tie.InnerException?.GetType().Name ?? tie.GetType().Name; }
        catch (Exception e) { return e.GetType().Name; }
    }

    static string CatchMsg(Action a)
    {
        try { a(); return "ok"; }
        catch (TargetInvocationException tie) { var ex = tie.InnerException ?? tie; return ex.GetType().Name + ":" + ex.Message; }
        catch (Exception e) { return e.GetType().Name + ":" + e.Message; }
    }

    void RecordNonGui()
    {
        // 1. IHasCustomMenu
        var menu = new GenericMenu();
        IHasCustomMenu host = new ProbeCustomMenuHost();
        host.AddItemsToMenu(menu);
        Record("customMenu/itemCount", menu.GetItemCount());

        // 2. Shaders + ShaderUtil custom editors
        var plainShader = ShaderUtil.CreateShaderAsset(PlainShaderSrc, false);
        var shaderA = ShaderUtil.CreateShaderAsset(ShaderASrc, false);
        var shaderA2 = ShaderUtil.CreateShaderAsset(ShaderA2Src, false);
        var shaderB = ShaderUtil.CreateShaderAsset(ShaderBSrc, false);
        var shaderDupRp = ShaderUtil.CreateShaderAsset(ShaderDupRpSrc, false);

        var shaderCustomEditorProp = typeof(Shader).GetProperty("customEditor", BindingFlags.Instance | BindingFlags.NonPublic);
        Record("shader/plain.customEditor", shaderCustomEditorProp.GetValue(plainShader) ?? "<null>");
        Record("shader/A.customEditor", shaderCustomEditorProp.GetValue(shaderA) ?? "<null>");
        Record("shader/plain.currentEditor", ShaderUtil.GetCurrentCustomEditor(plainShader) ?? "<null>");
        Record("shader/A.currentEditor", ShaderUtil.GetCurrentCustomEditor(shaderA) ?? "<null>");
        Record("shader/null.currentEditor", ShaderUtil.GetCurrentCustomEditor(null) ?? "<null>");
        Record("shader/B.rpFullName", ShaderUtil.GetCustomEditorForRenderPipeline(shaderB, "UnityEngine.Material") ?? "<null>");
        Record("shader/B.rpShortName", ShaderUtil.GetCustomEditorForRenderPipeline(shaderB, "Material") ?? "<null>");
        Record("shader/B.rpType", ShaderUtil.GetCustomEditorForRenderPipeline(shaderB, typeof(Material)) ?? "<null>");
        Record("shader/B.rpNullType", ShaderUtil.GetCustomEditorForRenderPipeline(shaderB, (Type)null) ?? "<null>");
        Record("shader/B.rpMiss", ShaderUtil.GetCustomEditorForRenderPipeline(shaderB, "No.Such.Pipeline") ?? "<null>");
        Record("shader/null.rp", ShaderUtil.GetCustomEditorForRenderPipeline(null, "UnityEngine.Material") ?? "<null>");
        Record("shader/dupRp.result", ShaderUtil.GetCustomEditorForRenderPipeline(shaderDupRp, "UnityEngine.Material") ?? "<null>");

        // 3. EditorMaterialUtility
        var disableProp = typeof(EditorMaterialUtility).GetProperty("disableApplyMaterialPropertyDrawers", BindingFlags.Static | BindingFlags.NonPublic);
        var getDefaultTex = typeof(EditorMaterialUtility).GetMethod("GetShaderDefaultTexture", BindingFlags.Static | BindingFlags.NonPublic);
        Record("emu/disableDrawers.default", (bool)disableProp.GetValue(null));
        disableProp.SetValue(null, true);
        Record("emu/disableDrawers.setTrue", (bool)disableProp.GetValue(null));
        disableProp.SetValue(null, false);
        Record("emu/disableDrawers.setFalse", (bool)disableProp.GetValue(null));

        var defTex = new Texture2D(2, 2) { name = "DefaultTex" };
        var altTex = new Texture2D(2, 2) { name = "AltTex" };
        var nonModTex = new Texture2D(2, 2) { name = "NonModTex" };
        EditorMaterialUtility.SetShaderDefaults(plainShader, new[] { "_MainTex" }, new Texture[] { defTex });
        Record("emu/getDefaultTex.hit", ((Texture)getDefaultTex.Invoke(null, new object[] { plainShader, "_MainTex" }))?.name ?? "<null>");
        Record("emu/getDefaultTex.miss", ((Texture)getDefaultTex.Invoke(null, new object[] { plainShader, "_NoSuch" }))?.name ?? "<null>");
        Record("emu/getDefaultTex.nullShader", CatchType(() => getDefaultTex.Invoke(null, new object[] { null, "_MainTex" })));

        var matReset = new Material(plainShader) { name = "ResetMat" };
        matReset.SetTexture("_MainTex", null);
        EditorMaterialUtility.ResetDefaultTextures(matReset, false);
        Record("emu/resetDefault.fromNull", matReset.GetTexture("_MainTex")?.name ?? "<null>");
        matReset.SetTexture("_MainTex", altTex);
        EditorMaterialUtility.ResetDefaultTextures(matReset, false);
        Record("emu/resetDefault.noOverride", matReset.GetTexture("_MainTex")?.name ?? "<null>");
        EditorMaterialUtility.ResetDefaultTextures(matReset, true);
        Record("emu/resetDefault.override", matReset.GetTexture("_MainTex")?.name ?? "<null>");
        Record("emu/resetDefault.nullMat", CatchType(() => EditorMaterialUtility.ResetDefaultTextures(null, false)));

        var texShader = ShaderUtil.CreateShaderAsset(TexTestShaderSrc, false);
        EditorMaterialUtility.SetShaderNonModifiableDefaults(texShader, new[] { "_NonModTex" }, new Texture[] { nonModTex });
        Record("emu/getDefaultTex.nonMod", ((Texture)getDefaultTex.Invoke(null, new object[] { texShader, "_NonModTex" }))?.name ?? "<null>");
        var matTex = new Material(texShader) { name = "TexTestMat" };
        matTex.SetTexture("_SecondTex", altTex);
        EditorMaterialUtility.ResetDefaultTextures(matTex, false);
        Record("emu/resetDefault.noDef.noOverride", matTex.GetTexture("_SecondTex")?.name ?? "<null>");
        EditorMaterialUtility.ResetDefaultTextures(matTex, true);
        Record("emu/resetDefault.noDef.override", matTex.GetTexture("_SecondTex")?.name ?? "<null>");
        Record("emu/resetDefault.nonMod.afterReset", matTex.GetTexture("_NonModTex")?.name ?? "<null>");

        var texShader2 = ShaderUtil.CreateShaderAsset(TexTestShaderSrc, false);
        EditorMaterialUtility.SetShaderNonModifiableDefaults(texShader2, new[] { "_MainTex" }, new Texture[] { defTex });
        EditorMaterialUtility.SetShaderDefaults(texShader2, new[] { "_MainTex" }, new Texture[] { altTex });
        Record("emu/getDefaultTex.nonModThenDef", ((Texture)getDefaultTex.Invoke(null, new object[] { texShader2, "_MainTex" }))?.name ?? "<null>");
        var matTex2 = new Material(texShader2) { name = "TexTestMat2" };
        matTex2.SetTexture("_MainTex", null);
        EditorMaterialUtility.ResetDefaultTextures(matTex2, true);
        Record("emu/resetDefault.nonModThenDef", matTex2.GetTexture("_MainTex")?.name ?? "<null>");

        // 4. EditorGUIUtility GetBoldDefaultFont / SetBoldDefaultFont
        var getBold = typeof(EditorGUIUtility).GetMethod("GetBoldDefaultFont", BindingFlags.Static | BindingFlags.NonPublic);
        var setBold = typeof(EditorGUIUtility).GetMethod("SetBoldDefaultFont", BindingFlags.Static | BindingFlags.NonPublic);
        bool initBold = (bool)getBold.Invoke(null, null);
        Record("boldFont/initial", initBold);
        setBold.Invoke(null, new object[] { true });
        Record("boldFont/afterTrue", (bool)getBold.Invoke(null, null));
        setBold.Invoke(null, new object[] { false });
        Record("boldFont/afterFalse", (bool)getBold.Invoke(null, null));
        setBold.Invoke(null, new object[] { initBold });

        // 5. Material.GetPropertyState & allowLocking
        var baseMat = new Material(plainShader) { name = "BaseMat" };
        var varMat = new Material(plainShader) { name = "VarMat", parent = baseMat };
        var allowLockProp = typeof(Material).GetProperty("allowLocking", BindingFlags.Instance | BindingFlags.NonPublic);
        Record("matState/allowLocking.default", (bool)allowLockProp.GetValue(baseMat));
        allowLockProp.SetValue(baseMat, false);
        Record("matState/allowLocking.setFalse", (bool)allowLockProp.GetValue(baseMat));
        var soAllow = new SerializedObject(baseMat);
        Record("matState/allowLocking.serializedFalse", soAllow.FindProperty("m_AllowLocking").boolValue);
        soAllow.FindProperty("m_AllowLocking").boolValue = true;
        soAllow.ApplyModifiedPropertiesWithoutUndo();
        Record("matState/allowLocking.appliedTrue", (bool)allowLockProp.GetValue(baseMat));

        var serPropEnum = typeof(Material).Assembly.GetType("UnityEngine.MaterialSerializedProperty");
        var getStateInt = typeof(Material).GetMethod("GetPropertyState", BindingFlags.Instance | BindingFlags.NonPublic, null,
            new[] { typeof(int), typeof(bool).MakeByRefType(), typeof(bool).MakeByRefType(), typeof(bool).MakeByRefType() }, null);
        var getStateSer = typeof(Material).GetMethod("GetPropertyState", BindingFlags.Instance | BindingFlags.NonPublic, null,
            new[] { serPropEnum, typeof(bool).MakeByRefType(), typeof(bool).MakeByRefType(), typeof(bool).MakeByRefType() }, null);

        void RecordState(string k, Material m, int id)
        {
            var args = new object[] { id, false, false, false };
            getStateInt.Invoke(m, args);
            Record(k, $"{args[1]},{args[2]},{args[3]}");
        }
        void RecordSerState(string k, Material m, string enumName)
        {
            var args = new object[] { Enum.Parse(serPropEnum, enumName), false, false, false };
            getStateSer.Invoke(m, args);
            Record(k, $"{args[1]},{args[2]},{args[3]}");
        }

        int valId = Shader.PropertyToID("_Val");
        RecordState("matState/base.plain", baseMat, valId);
        RecordState("matState/var.inherited", varMat, valId);
        varMat.SetFloat("_Val", 99f);
        RecordState("matState/var.overriden", varMat, valId);
        baseMat.SetPropertyLock("_Val", true);
        RecordState("matState/base.locked", baseMat, valId);
        RecordState("matState/var.lockedByAncestor", varMat, valId);
        baseMat.SetPropertyLock("_Val", false);

        RecordSerState("matState/ser.base.queue", baseMat, "CustomRenderQueue");
        RecordSerState("matState/ser.var.queue.init", varMat, "CustomRenderQueue");
        varMat.renderQueue = 2500;
        RecordSerState("matState/ser.var.queue.set", varMat, "CustomRenderQueue");

        var varSer = new Material(plainShader) { name = "VarSer", parent = baseMat };
        varSer.RevertAllPropertyOverrides();
        RecordSerState("matState/ser.revert.queue", varSer, "CustomRenderQueue");
        RecordSerState("matState/ser.revert.gi", varSer, "LightmapFlags");
        RecordSerState("matState/ser.revert.inst", varSer, "EnableInstancingVariants");
        RecordSerState("matState/ser.revert.dsgi", varSer, "DoubleSidedGI");
        // Set same values as parent
        varSer.renderQueue = baseMat.renderQueue;
        varSer.globalIlluminationFlags = baseMat.globalIlluminationFlags;
        varSer.enableInstancing = baseMat.enableInstancing;
        varSer.doubleSidedGI = baseMat.doubleSidedGI;
        RecordSerState("matState/ser.same.queue", varSer, "CustomRenderQueue");
        RecordSerState("matState/ser.same.gi", varSer, "LightmapFlags");
        RecordSerState("matState/ser.same.inst", varSer, "EnableInstancingVariants");
        RecordSerState("matState/ser.same.dsgi", varSer, "DoubleSidedGI");
        // Set same rawRenderQueue as parent (-1 over -1, and 2500 over 2500)
        varSer.RevertAllPropertyOverrides();
        varSer.renderQueue = -1;
        RecordSerState("matState/ser.sameRawNeg1.queue", varSer, "CustomRenderQueue");
        baseMat.renderQueue = 2500;
        varSer.RevertAllPropertyOverrides();
        varSer.renderQueue = 2500;
        RecordSerState("matState/ser.sameRaw2500.queue", varSer, "CustomRenderQueue");
        baseMat.renderQueue = 2600;
        Record("matState/ser.sameRaw2500.afterParentEdit", varSer.renderQueue);
        baseMat.renderQueue = -1;

        // Set different values and mutate parent afterwards
        varSer.RevertAllPropertyOverrides();
        varSer.renderQueue = 2500;
        varSer.globalIlluminationFlags = MaterialGlobalIlluminationFlags.RealtimeEmissive;
        varSer.enableInstancing = true;
        varSer.doubleSidedGI = true;
        baseMat.renderQueue = 2600;
        baseMat.globalIlluminationFlags = MaterialGlobalIlluminationFlags.BakedEmissive;
        baseMat.enableInstancing = false;
        baseMat.doubleSidedGI = false;
        Record("matState/ser.afterParentEdit.queue", varSer.renderQueue);
        Record("matState/ser.afterParentEdit.gi", (int)varSer.globalIlluminationFlags);
        Record("matState/ser.afterParentEdit.inst", varSer.enableInstancing);
        Record("matState/ser.afterParentEdit.dsgi", varSer.doubleSidedGI);
        allowLockProp.SetValue(varSer, false);
        var varSerCopy = new Material(varSer);
        RecordSerState("matState/ser.copy.queue", varSerCopy, "CustomRenderQueue");
        RecordSerState("matState/ser.copy.inst", varSerCopy, "EnableInstancingVariants");
        Record("matState/ser.copy.allowLocking", (bool)allowLockProp.GetValue(varSerCopy));
        // Restore baseMat defaults for later tests
        baseMat.renderQueue = -1;
        baseMat.globalIlluminationFlags = MaterialGlobalIlluminationFlags.EmissiveIsBlack;

        // 6. MaterialEditor & ShaderUtil GetMaterialPropertyNames, statics & constants
        Record("me/kMiniTextureFieldLabelIndentLevel", MaterialEditor.kMiniTextureFieldLabelIndentLevel);
        Record("me/propNames.plain", string.Join(",", MaterialEditor.GetMaterialPropertyNames(new Object[] { baseMat })));
        Record("me/propNames.empty", MaterialEditor.GetMaterialPropertyNames(Array.Empty<Object>()).Length);
        Record("me/propNames.null", CatchType(() => MaterialEditor.GetMaterialPropertyNames(null)));
        Record("me/propNames.nullElem", CatchType(() => MaterialEditor.GetMaterialPropertyNames(new Object[] { null })));

        var shaderM1 = ShaderUtil.CreateShaderAsset(ShaderMulti1Src, false);
        var shaderM2 = ShaderUtil.CreateShaderAsset(ShaderMulti2Src, false);
        var matM1 = new Material(shaderM1) { name = "MatM1" };
        var matM2 = new Material(shaderM2) { name = "MatM2" };
        var notAMat = new GameObject("NotAMat");
        var suGetPropNames = typeof(ShaderUtil).GetMethod("GetMaterialPropertyNames", BindingFlags.Static | BindingFlags.NonPublic);
        string CallPropNames(Func<string[]> fn)
        {
            try { return "ok:" + string.Join(",", fn()); }
            catch (TargetInvocationException tie) { return "throw:" + (tie.InnerException?.GetType().Name ?? tie.GetType().Name); }
            catch (Exception e) { return "throw:" + e.GetType().Name; }
        }
        Record("me/propNames.multiShader", CallPropNames(() => MaterialEditor.GetMaterialPropertyNames(new Object[] { matM1, matM2 })));
        Record("me/propNames.nonMat", CallPropNames(() => MaterialEditor.GetMaterialPropertyNames(new Object[] { notAMat })));
        Record("me/propNames.mixedNonMat", CallPropNames(() => MaterialEditor.GetMaterialPropertyNames(new Object[] { matM1, notAMat })));
        Record("me/propNames.nonMatFirst", CallPropNames(() => MaterialEditor.GetMaterialPropertyNames(new Object[] { notAMat, matM1 })));
        Record("su/propNames.multiShader", CallPropNames(() => (string[])suGetPropNames.Invoke(null, new object[] { new Object[] { matM1, matM2 } })));
        Record("su/propNames.empty", CallPropNames(() => (string[])suGetPropNames.Invoke(null, new object[] { Array.Empty<Object>() })));
        Record("su/propNames.null", CallPropNames(() => (string[])suGetPropNames.Invoke(null, new object[] { null })));
        Record("su/propNames.nonMat", CallPropNames(() => (string[])suGetPropNames.Invoke(null, new object[] { new Object[] { notAMat } })));
        Record("su/propNames.mixedNonMat", CallPropNames(() => (string[])suGetPropNames.Invoke(null, new object[] { new Object[] { matM1, notAMat } })));
        Record("su/propNames.nonMatFirst", CallPropNames(() => (string[])suGetPropNames.Invoke(null, new object[] { new Object[] { notAMat, matM1 } })));

        var getTexType = typeof(MaterialEditor).GetMethod("GetTextureTypeFromDimension", BindingFlags.Static | BindingFlags.NonPublic);
        foreach (TextureDimension dim in new[] { TextureDimension.Unknown, TextureDimension.None, TextureDimension.Any, TextureDimension.Tex2D, TextureDimension.Tex3D, TextureDimension.Cube, TextureDimension.Tex2DArray, TextureDimension.CubeArray })
        {
            var t = (Type)getTexType.Invoke(null, new object[] { dim });
            Record("me/texType." + dim, t != null ? t.Name : "<null>");
        }

        var getVarCount = typeof(MaterialEditor).GetMethod("GetVariantCount", BindingFlags.Static | BindingFlags.NonPublic);
        Record("me/variantCount.base", (int)getVarCount.Invoke(null, new object[] { new Object[] { baseMat } }));
        Record("me/variantCount.var", (int)getVarCount.Invoke(null, new object[] { new Object[] { varMat } }));
        Record("me/variantCount.mixed", (int)getVarCount.Invoke(null, new object[] { new Object[] { baseMat, varMat } }));

        // 7. Property heights
        var props = MaterialEditor.GetMaterialProperties(new Object[] { baseMat });
        var meBase = (MaterialEditor)Editor.CreateEditor(baseMat);
        foreach (var p in props)
        {
            Record("me/defaultHeight." + p.name, MaterialEditor.GetDefaultPropertyHeight(p));
            Record("me/propHeight." + p.name, meBase.GetPropertyHeight(p));
            Record("me/propHeightLabel." + p.name, meBase.GetPropertyHeight(p, "Custom"));
        }

        // 8. targetTitle + RegisterPropertyChangeUndo
        var targetTitleProp = typeof(MaterialEditor).GetProperty("targetTitle", BindingFlags.Instance | BindingFlags.NonPublic);
        Record("me/targetTitle.singleMat", (string)targetTitleProp.GetValue(meBase));
        var meVar = (MaterialEditor)Editor.CreateEditor(varMat);
        Record("me/targetTitle.singleVar", (string)targetTitleProp.GetValue(meVar));
        var baseMat2 = new Material(plainShader) { name = "BaseMat2" };
        var varMat2 = new Material(plainShader) { name = "VarMat2", parent = baseMat };
        var meMultiMat = (MaterialEditor)Editor.CreateEditor(new Object[] { baseMat, baseMat2 });
        var meMultiVar = (MaterialEditor)Editor.CreateEditor(new Object[] { varMat, varMat2 });
        var meMultiMix = (MaterialEditor)Editor.CreateEditor(new Object[] { baseMat, varMat });
        Record("me/targetTitle.multiMat", (string)targetTitleProp.GetValue(meMultiMat));
        Record("me/targetTitle.multiVar", (string)targetTitleProp.GetValue(meMultiVar));
        Record("me/targetTitle.multiMix", (string)targetTitleProp.GetValue(meMultiMix));

        Undo.IncrementCurrentGroup();
        meBase.RegisterPropertyChangeUndo("MyProp");
        baseMat.SetFloat("_Val", 123f);
        Undo.FlushUndoRecordObjects();
        Record("me/undo.single", Undo.GetCurrentGroupName());
        Undo.PerformUndo();
        Record("me/undo.singleReverted", baseMat.GetFloat("_Val"));
        Undo.IncrementCurrentGroup();
        meMultiMat.RegisterPropertyChangeUndo("MyProp");
        baseMat.SetFloat("_Val", 200f);
        baseMat2.SetFloat("_Val", 200f);
        Undo.FlushUndoRecordObjects();
        Record("me/undo.multi", Undo.GetCurrentGroupName());
        Undo.PerformUndo();
        Record("me/undo.multiReverted", baseMat2.GetFloat("_Val"));

        // 9. customShaderGUI + SetShader + OnShaderChanged + PropertiesChanged
        var customMat = new Material(shaderA) { name = "CustomMat" };
        var subEd = (ProbeMaterialEditorSub)Editor.CreateEditor(customMat, typeof(ProbeMaterialEditorSub));
        Record("me/customGui.init", subEd.customShaderGUI != null ? subEd.customShaderGUI.GetType().Name : "<null>");
        ProbeShaderGUIA.Events.Clear();
        ProbeShaderGUIB.Events.Clear();
        subEd.ShaderChanges.Clear();

        subEd.SetShader(shaderA2, false);
        Record("me/setShader.AtoA2.shader", customMat.shader.name);
        Record("me/setShader.AtoA2.gui", subEd.customShaderGUI?.GetType().Name ?? "<null>");
        Record("me/setShader.AtoA2.eventsA", string.Join("|", ProbeShaderGUIA.Events));
        Record("me/setShader.AtoA2.onShaderChanged", string.Join("|", subEd.ShaderChanges));

        ProbeShaderGUIA.Events.Clear();
        ProbeShaderGUIB.Events.Clear();
        subEd.ShaderChanges.Clear();

        Undo.IncrementCurrentGroup();
        subEd.SetShader(shaderB);
        Undo.FlushUndoRecordObjects();
        Record("me/setShader.A2toB.shader", customMat.shader.name);
        Record("me/setShader.A2toB.gui", subEd.customShaderGUI?.GetType().Name ?? "<null>");
        Record("me/setShader.A2toB.eventsA", string.Join("|", ProbeShaderGUIA.Events));
        Record("me/setShader.A2toB.eventsB", string.Join("|", ProbeShaderGUIB.Events));
        Record("me/setShader.A2toB.onShaderChanged", string.Join("|", subEd.ShaderChanges));

        subEd.ShaderChanges.Clear();
        Undo.PerformUndo();
        Record("me/setShader.undo.shader", customMat.shader.name);
        Record("me/setShader.undo.gui", subEd.customShaderGUI?.GetType().Name ?? "<null>");
        Record("me/setShader.undo.onShaderChanged", string.Join("|", subEd.ShaderChanges));

        ProbeShaderGUIA.Events.Clear();
        ProbeShaderGUIB.Events.Clear();
        subEd.SetShader(shaderB, false);

        ProbeShaderGUIB.Events.Clear();
        subEd.SetShader(plainShader, false);
        Record("me/setShader.BtoPlain.shader", customMat.shader.name);
        Record("me/setShader.BtoPlain.gui", subEd.customShaderGUI?.GetType().Name ?? "<null>");
        Record("me/setShader.BtoPlain.eventsB", string.Join("|", ProbeShaderGUIB.Events));

        subEd.PropertiesChanged();
        Record("me/propertiesChanged", "ok");

        // 10. BeginNoApplyMaterialPropertyDrawers / EndNoApplyMaterialPropertyDrawers / ApplyMaterialPropertyDrawers
        var beginNoApply = typeof(MaterialEditor).GetMethod("BeginNoApplyMaterialPropertyDrawers", BindingFlags.Static | BindingFlags.NonPublic);
        var endNoApply = typeof(MaterialEditor).GetMethod("EndNoApplyMaterialPropertyDrawers", BindingFlags.Static | BindingFlags.NonPublic);
        beginNoApply.Invoke(null, null);
        Record("me/noApply.inside", (bool)disableProp.GetValue(null));
        endNoApply.Invoke(null, null);
        Record("me/noApply.outside", (bool)disableProp.GetValue(null));
        MaterialEditor.ApplyMaterialPropertyDrawers(baseMat);
        MaterialEditor.ApplyMaterialPropertyDrawers(Array.Empty<Object>());
        MaterialEditor.ApplyMaterialPropertyDrawers((Object[])null);
        Record("me/applyDrawers", "ok");

        // 11. Rect helpers
        float oldLw = EditorGUIUtility.labelWidth;
        float oldFw = EditorGUIUtility.fieldWidth;
        int oldIndent = EditorGUI.indentLevel;
        EditorGUIUtility.labelWidth = 100f;
        EditorGUIUtility.fieldWidth = 64f;
        EditorGUI.indentLevel = 0;
        var sample = new Rect(10f, 20f, 260f, 18f);
        RecordRect("me/rect.customArea.i0", meBase.GetTexturePropertyCustomArea(sample));
        Record("me/rect.customArea.indentRestored0", EditorGUI.indentLevel);
        EditorGUI.indentLevel = 2;
        RecordRect("me/rect.customArea.i2", meBase.GetTexturePropertyCustomArea(sample));
        Record("me/rect.customArea.indentRestored2", EditorGUI.indentLevel);
        EditorGUI.indentLevel = 0;
        RecordRect("me/rect.rightAligned", MaterialEditor.GetRightAlignedFieldRect(sample));
        RecordRect("me/rect.leftAligned", MaterialEditor.GetLeftAlignedFieldRect(sample));
        RecordRect("me/rect.flexLabelField", MaterialEditor.GetFlexibleRectBetweenLabelAndField(sample));
        RecordRect("me/rect.flexFieldRight", MaterialEditor.GetFlexibleRectBetweenFieldAndRightEdge(sample));
        RecordRect("me/rect.afterLabel", MaterialEditor.GetRectAfterLabelWidth(sample));
        EditorGUIUtility.labelWidth = oldLw;
        EditorGUIUtility.fieldWidth = oldFw;
        EditorGUI.indentLevel = oldIndent;

        Object.DestroyImmediate(meBase);
        Object.DestroyImmediate(meVar);
        Object.DestroyImmediate(meMultiMat);
        Object.DestroyImmediate(meMultiVar);
        Object.DestroyImmediate(meMultiMix);
        Object.DestroyImmediate(subEd);
        Object.DestroyImmediate(defTex);
        Object.DestroyImmediate(altTex);
        Object.DestroyImmediate(nonModTex);
        Object.DestroyImmediate(matReset);
        Object.DestroyImmediate(matTex);
        Object.DestroyImmediate(matTex2);
        Object.DestroyImmediate(baseMat);
        Object.DestroyImmediate(baseMat2);
        Object.DestroyImmediate(varMat);
        Object.DestroyImmediate(varMat2);
        Object.DestroyImmediate(varSer);
        Object.DestroyImmediate(varSerCopy);
        Object.DestroyImmediate(matM1);
        Object.DestroyImmediate(matM2);
        Object.DestroyImmediate(notAMat);
        Object.DestroyImmediate(customMat);
    }

    void RecordGui(bool capture)
    {
        void Rec(string k, object v) { if (capture) Record(k, v); }
        var baseMat = m_GuiBaseMat;
        var baseMat2 = m_GuiBaseMat2;
        var varMat = m_GuiVarMat;
        var varLocked = m_GuiVarLocked;
        var me = m_GuiMe;

        var getBold = typeof(EditorGUIUtility).GetMethod("GetBoldDefaultFont", BindingFlags.Static | BindingFlags.NonPublic);
        var clearStack = typeof(MaterialProperty).GetMethod("ClearStack", BindingFlags.Static | BindingFlags.NonPublic);
        clearStack.Invoke(null, null);

        GUILayout.BeginArea(new Rect(0, 0, 300, 200));

        float savedLw = EditorGUIUtility.labelWidth;
        float savedFw = EditorGUIUtility.fieldWidth;
        me.SetDefaultGUIWidths();
        Rec("gui/defaultWidths.fieldWidth", EditorGUIUtility.fieldWidth);
        Rec("gui/defaultWidths.labelWidth", EditorGUIUtility.labelWidth);
        EditorGUIUtility.labelWidth = savedLw;
        EditorGUIUtility.fieldWidth = savedFw;

        var mixedProp = MaterialEditor.GetMaterialProperty(new Object[] { baseMat, baseMat2 }, "_Val");
        MaterialEditor.BeginProperty(new Rect(0, 0, 200, 18), mixedProp);
        Rec("gui/beginProp.mixed.showMixed", EditorGUI.showMixedValue);
        Rec("gui/beginProp.mixed.bold", (bool)getBold.Invoke(null, null));
        Rec("gui/beginProp.mixed.enabled", GUI.enabled);
        MaterialEditor.BeginProperty(new Rect(0, 0, 200, 18), mixedProp);
        MaterialEditor.EndProperty();
        Rec("gui/beginProp.dup.stillMixed", EditorGUI.showMixedValue);
        MaterialEditor.EndProperty();
        Rec("gui/beginProp.mixed.afterShowMixed", EditorGUI.showMixedValue);

        var overrideProp = MaterialEditor.GetMaterialProperty(new Object[] { varMat }, "_Val");
        MaterialEditor.BeginProperty(new Rect(0, 0, 200, 18), overrideProp);
        Rec("gui/beginProp.override.bold", (bool)getBold.Invoke(null, null));
        Rec("gui/beginProp.override.enabled", GUI.enabled);
        MaterialEditor.EndProperty();
        Rec("gui/beginProp.override.afterBold", (bool)getBold.Invoke(null, null));

        var lockedProp = MaterialEditor.GetMaterialProperty(new Object[] { varLocked }, "_Range");
        MaterialEditor.BeginProperty(new Rect(0, 0, 200, 18), lockedProp);
        Rec("gui/beginProp.locked.enabled", GUI.enabled);
        Rec("gui/beginProp.locked.bold", (bool)getBold.Invoke(null, null));
        MaterialEditor.EndProperty();
        Rec("gui/beginProp.locked.afterEnabled", GUI.enabled);

        var perRendProp = MaterialEditor.GetMaterialProperty(new Object[] { baseMat, baseMat2 }, "_PerRend");
        MaterialEditor.BeginProperty(new Rect(0, 0, 200, 18), perRendProp);
        Rec("gui/beginProp.perRend.showMixed", EditorGUI.showMixedValue);
        MaterialEditor.EndProperty();

        MaterialEditor.BeginProperty(overrideProp);
        Rec("gui/beginProp.layout.bold", (bool)getBold.Invoke(null, null));
        MaterialEditor.EndProperty();
        Rec("gui/beginProp.layout.afterBold", (bool)getBold.Invoke(null, null));

        var soMixed = new SerializedObject(new Object[] { baseMat, baseMat2 });
        var spInst = soMixed.FindProperty("m_EnableInstancingVariants");
        MaterialEditor.BeginProperty(new Rect(0, 0, 200, 18), spInst);
        Rec("gui/beginProp.serProp.mixed", EditorGUI.showMixedValue);
        MaterialEditor.EndProperty();
        Rec("gui/beginProp.serProp.afterMixed", EditorGUI.showMixedValue);

        MaterialEditor.BeginProperty(spInst);
        Rec("gui/beginProp.serPropLayout.mixed", EditorGUI.showMixedValue);
        MaterialEditor.EndProperty();

        var spUnsupported = soMixed.FindProperty("m_Name");
        Rec("gui/beginProp.serProp.unsupported", CatchMsg(() => MaterialEditor.BeginProperty(spUnsupported)));

        if (capture)
        {
            string capturedErr = null;
            Application.LogCallback onLog = (msg, stack, type) => { if (type == LogType.Error && capturedErr == null) capturedErr = msg; };
            Application.logMessageReceived += onLog;
            MaterialEditor.EndProperty();
            Application.logMessageReceived -= onLog;
            Rec("gui/endProp.emptyStackError", capturedErr ?? "<none>");
        }

        var bgBefore = GUI.backgroundColor;
        me.BeginAnimatedCheck(new Rect(0, 0, 100, 18), overrideProp);
        me.BeginAnimatedCheck(overrideProp);
        me.EndAnimatedCheck();
        me.EndAnimatedCheck();
        Rec("gui/animCheck.bgUnchanged", GUI.backgroundColor == bgBefore);

        GUILayout.EndArea();
    }
}
#endif
