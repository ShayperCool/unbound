#if UNITY_EDITOR
using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.Rendering;
using Object = UnityEngine.Object;

public class ProbeFieldsShaderGUI : ShaderGUI
{
    public static int OnGuiCalls;
    public static int LastPropCount;
    public static bool TriggerRecursive;

    public override void OnGUI(MaterialEditor materialEditor, MaterialProperty[] properties)
    {
        OnGuiCalls++;
        LastPropCount = properties != null ? properties.Length : -1;
        if (TriggerRecursive)
        {
            TriggerRecursive = false;
            materialEditor.PropertiesGUI();
        }
    }
}

public sealed class MaterialEditorFieldsProbe : MonoBehaviour
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly List<string> m_Lines = new List<string>();
    string m_Directory;
    bool m_SawLayout;
    bool m_GuiCaptured;

    Shader m_PlainShader, m_InstShader, m_ProcShader, m_SurfDefShader, m_SurfNoInstShader, m_CustomShader;
    Texture2D m_DefaultTex, m_NormalTex, m_FixTex, m_FixPropTex, m_MemTex;
    Material m_Mat1, m_Mat2, m_InstMat, m_CustomMat, m_EmitMatA, m_EmitMatB;
    MaterialEditor m_Me1, m_MeMulti, m_MeInst, m_MeCustom, m_MeCustomNotFirst, m_MeEmitSingle, m_MeEmitMulti;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void StartProbe()
    {
        var directory = Environment.GetEnvironmentVariable("MATERIAL_EDITOR_FIELDS_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        ProbeFieldsShaderGUI.OnGuiCalls = 0;
        ProbeFieldsShaderGUI.LastPropCount = -1;
        ProbeFieldsShaderGUI.TriggerRecursive = false;
        var go = new GameObject("MaterialEditorFieldsProbe");
        var probe = go.AddComponent<MaterialEditorFieldsProbe>();
        probe.m_Directory = directory;
        probe.LoadAssetsAndRecordNonGui();
        probe.CreateGuiObjects();
    }

    static string CatchType(Action a)
    {
        try { a(); return "ok"; }
        catch (Exception ex)
        {
            if (ex is TargetInvocationException tie && tie.InnerException != null) ex = tie.InnerException;
            return ex.GetType().Name;
        }
    }

    static string CatchMsg(Action a)
    {
        try { a(); return "ok"; }
        catch (Exception ex)
        {
            if (ex is TargetInvocationException tie && tie.InnerException != null) ex = tie.InnerException;
            return ex.GetType().Name + ":" + ex.Message;
        }
    }

    static string FmtRect(Rect r) =>
        string.Format(Inv, "{0:0.##},{1:0.##},{2:0.##},{3:0.##}", r.x, r.y, r.width, r.height);

    static string FmtColor(Color c) =>
        string.Format(Inv, "{0:0.###},{1:0.###},{2:0.###},{3:0.###}", c.r, c.g, c.b, c.a);

    static string FmtVec4(Vector4 v) =>
        string.Format(Inv, "{0:0.###},{1:0.###},{2:0.###},{3:0.###}", v.x, v.y, v.z, v.w);

    static string FmtVec2(Vector2 v) =>
        string.Format(Inv, "{0:0.###},{1:0.###}", v.x, v.y);

    void Record(string key, object value)
    {
        string jsonVal = value switch
        {
            null => "null",
            bool b => b ? "true" : "false",
            int i => i.ToString(Inv),
            float f => float.IsNaN(f) ? "\"NaN\"" : float.IsPositiveInfinity(f) ? "\"Inf\"" : float.IsNegativeInfinity(f) ? "\"-Inf\"" : f.ToString("R", Inv),
            Rect r => "\"" + FmtRect(r) + "\"",
            string s => "\"" + Esc(s) + "\"",
            _ => "\"" + Esc(value.ToString()) + "\"",
        };
        m_Lines.Add("{\"k\":\"" + Esc(key) + "\",\"v\":" + jsonVal + "}");
    }

    static string Esc(string s) =>
        s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");

    void LoadAssetsAndRecordNonGui()
    {
        m_PlainShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/PlainFields.shader");
        m_InstShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/InstancedFields.shader");
        m_ProcShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/ProceduralOnly.shader");
        m_SurfDefShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/SurfaceDefault.shader");
        m_SurfNoInstShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/SurfaceNoInstancing.shader");
        m_CustomShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/CustomGuiFields.shader");

        m_DefaultTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Textures/DefaultTex.png");
        m_NormalTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Textures/NormalTex.png");
        m_FixTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Textures/FixTargetTex.png");
        m_FixPropTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Textures/FixTargetPropTex.png");
        m_MemTex = new Texture2D(2, 2) { name = "MemTex" };

        // 1. ShaderUtil.HasInstancing
        var hasInst = typeof(ShaderUtil).GetMethod("HasInstancing", BindingFlags.Static | BindingFlags.NonPublic);
        Record("instancing/null", CatchType(() => hasInst.Invoke(null, new object[] { null })));
        Record("instancing/plain", (bool)hasInst.Invoke(null, new object[] { m_PlainShader }));
        Record("instancing/instanced", (bool)hasInst.Invoke(null, new object[] { m_InstShader }));
        Record("instancing/proceduralOnly", (bool)hasInst.Invoke(null, new object[] { m_ProcShader }));
        Record("instancing/surfaceDefault", (bool)hasInst.Invoke(null, new object[] { m_SurfDefShader }));
        Record("instancing/surfaceNoInst", (bool)hasInst.Invoke(null, new object[] { m_SurfNoInstShader }));
        Record("instancing/surfaceDefault.passCount", m_SurfDefShader.passCount);
        Record("instancing/surfaceNoInst.passCount", m_SurfNoInstShader.passCount);
        Record("instancing/builtin.Standard", (bool)hasInst.Invoke(null, new object[] { Shader.Find("Standard") }));
        Record("instancing/builtin.UnlitColor", (bool)hasInst.Invoke(null, new object[] { Shader.Find("Unlit/Color") }));
        Record("instancing/builtin.SpritesDefault", (bool)hasInst.Invoke(null, new object[] { Shader.Find("Sprites/Default") }));
        Record("instancing/builtin.Error", (bool)hasInst.Invoke(null, new object[] { Shader.Find("Hidden/InternalErrorShader") }));

        var dynPlain = ShaderUtil.CreateShaderAsset("Shader \"Probe/DynPlain\" { SubShader { Pass { } } }", false);
        var dynInst = ShaderUtil.CreateShaderAsset("Shader \"Probe/DynInst\" { SubShader { Pass { CGPROGRAM\n#pragma vertex vert\n#pragma fragment frag\n#pragma multi_compile_instancing\nfloat4 vert(float4 v:POSITION):SV_POSITION{return v;}\nfixed4 frag():SV_Target{return 1;}\nENDCG } } }", false);
        Record("instancing/dynPlain", (bool)hasInst.Invoke(null, new object[] { dynPlain }));
        Record("instancing/dynInst", (bool)hasInst.Invoke(null, new object[] { dynInst }));
        Object.DestroyImmediate(dynPlain);
        Object.DestroyImmediate(dynInst);

        // 2. InternalEditorUtility normal map fixing
        var bumpMat = new Material(m_PlainShader) { name = "BumpMat" };
        Record("bump/nullMat", CatchType(() => InternalEditorUtility.BumpMapTextureNeedsFixingInternal(null, "_BumpMap", true)));
        Record("bump/nullTex", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_BumpMap", true));

        bumpMat.SetTexture("_BumpMap", m_DefaultTex);
        bumpMat.SetTexture("_CustomNormal", m_DefaultTex);
        bumpMat.SetTexture("_DetailNormalMap", m_DefaultTex);
        bumpMat.SetTexture("_NormalMap", m_DefaultTex);
        bumpMat.SetTexture("_MainTex", m_DefaultTex);
        bumpMat.SetTexture("_UnflaggedBump", m_DefaultTex);
        Record("bump/defaultOnBump.flaggedTrue", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_BumpMap", true));
        Record("bump/defaultOnBump.flaggedFalse", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_BumpMap", false));
        Record("bump/defaultOnCustomNormal.flaggedFalse", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_CustomNormal", false));
        Record("bump/defaultOnDetailNormal.flaggedFalse", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_DetailNormalMap", false));
        Record("bump/defaultOnNormalMap.flaggedFalse", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_NormalMap", false));
        Record("bump/defaultOnMain.flaggedFalse", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_MainTex", false));
        Record("bump/defaultOnMain.flaggedTrue", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_MainTex", true));
        Record("bump/defaultOnUnflaggedBump.flaggedFalse", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_UnflaggedBump", false));
        var noAttrShader = ShaderUtil.CreateShaderAsset("Shader \"Probe/BumpNoAttr\" { Properties { _BumpMap (\"Bump\", 2D) = \"bump\" {} } SubShader { Pass { } } }", false);
        var noAttrMat = new Material(noAttrShader);
        noAttrMat.SetTexture("_BumpMap", m_DefaultTex);
        Record("bump/noAttrBumpName.flaggedFalse", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(noAttrMat, "_BumpMap", false));
        Record("bump/noAttrBumpName.flaggedTrue", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(noAttrMat, "_BumpMap", true));
        Object.DestroyImmediate(noAttrMat);
        Object.DestroyImmediate(noAttrShader);

        bumpMat.SetTexture("_BumpMap", m_NormalTex);
        Record("bump/normalOnBump.flaggedTrue", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_BumpMap", true));

        bumpMat.SetTexture("_BumpMap", m_MemTex);
        Record("bump/memTexOnBump.flaggedTrue", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_BumpMap", true));

        var bumpNeedsProp = typeof(InternalEditorUtility).GetMethod("BumpMapTextureNeedsFixing", BindingFlags.Static | BindingFlags.NonPublic);
        var fixNormProp = typeof(InternalEditorUtility).GetMethod("FixNormalmapTexture", BindingFlags.Static | BindingFlags.NonPublic);
        bumpMat.SetTexture("_BumpMap", m_DefaultTex);
        var bumpMp = MaterialEditor.GetMaterialProperty(new Object[] { bumpMat }, "_BumpMap");
        var floatMp = MaterialEditor.GetMaterialProperty(new Object[] { bumpMat }, "_Val");
        var mainMp = MaterialEditor.GetMaterialProperty(new Object[] { bumpMat }, "_MainTex");
        Record("bump/mp.bumpDefault", (bool)bumpNeedsProp.Invoke(null, new object[] { bumpMp }));
        Record("bump/mp.floatProp", (bool)bumpNeedsProp.Invoke(null, new object[] { floatMp }));
        Record("bump/mp.mainDefault", (bool)bumpNeedsProp.Invoke(null, new object[] { mainMp }));

        // FixNormalmapTextureInternal on FixTargetTex.png (private project copy)
        bumpMat.SetTexture("_BumpMap", m_FixTex);
        Record("bump/fixTarget.before", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_BumpMap", true));
        var impBefore = AssetImporter.GetAtPath("Assets/Textures/FixTargetTex.png") as TextureImporter;
        Record("bump/fixTarget.importerTypeBefore", impBefore != null ? impBefore.textureType.ToString() : "null");
        InternalEditorUtility.FixNormalmapTextureInternal(bumpMat, "_BumpMap");
        Record("bump/fixTarget.after", InternalEditorUtility.BumpMapTextureNeedsFixingInternal(bumpMat, "_BumpMap", true));
        var impAfter = AssetImporter.GetAtPath("Assets/Textures/FixTargetTex.png") as TextureImporter;
        Record("bump/fixTarget.importerTypeAfter", impAfter != null ? impAfter.textureType.ToString() : "null");
        Record("bump/fixNullMat", CatchType(() => InternalEditorUtility.FixNormalmapTextureInternal(null, "_BumpMap")));

        // FixNormalmapTexture(MaterialProperty) on FixTargetPropTex.png
        bumpMat.SetTexture("_BumpMap", m_FixPropTex);
        var fixPropMp = MaterialEditor.GetMaterialProperty(new Object[] { bumpMat }, "_BumpMap");
        Record("bump/fixProp.before", (bool)bumpNeedsProp.Invoke(null, new object[] { fixPropMp }));
        var impPropBefore = AssetImporter.GetAtPath("Assets/Textures/FixTargetPropTex.png") as TextureImporter;
        Record("bump/fixProp.importerTypeBefore", impPropBefore != null ? impPropBefore.textureType.ToString() : "null");
        fixNormProp.Invoke(null, new object[] { fixPropMp });
        Record("bump/fixProp.after", (bool)bumpNeedsProp.Invoke(null, new object[] { fixPropMp }));
        var impPropAfter = AssetImporter.GetAtPath("Assets/Textures/FixTargetPropTex.png") as TextureImporter;
        Record("bump/fixProp.importerTypeAfter", impPropAfter != null ? impPropAfter.textureType.ToString() : "null");

        // 3. FixupEmissiveFlag (both overloads)
        Record("emissive/blackBaked", MaterialEditor.FixupEmissiveFlag(Color.black, MaterialGlobalIlluminationFlags.BakedEmissive).ToString());
        Record("emissive/whiteBakedBlack", MaterialEditor.FixupEmissiveFlag(Color.white, MaterialGlobalIlluminationFlags.BakedEmissive | MaterialGlobalIlluminationFlags.EmissiveIsBlack).ToString());
        Record("emissive/blackRealtime", MaterialEditor.FixupEmissiveFlag(Color.black, MaterialGlobalIlluminationFlags.RealtimeEmissive).ToString());
        Record("emissive/blackRealtimeBlack", MaterialEditor.FixupEmissiveFlag(Color.black, MaterialGlobalIlluminationFlags.RealtimeEmissive | MaterialGlobalIlluminationFlags.EmissiveIsBlack).ToString());
        Record("emissive/blackIsBlack", MaterialEditor.FixupEmissiveFlag(Color.black, MaterialGlobalIlluminationFlags.EmissiveIsBlack).ToString());
        Record("emissive/whiteIsBlack", MaterialEditor.FixupEmissiveFlag(Color.white, MaterialGlobalIlluminationFlags.EmissiveIsBlack).ToString());
        Record("emissive/blackNone", MaterialEditor.FixupEmissiveFlag(Color.black, MaterialGlobalIlluminationFlags.None).ToString());
        Record("emissive/nullMat", CatchType(() => MaterialEditor.FixupEmissiveFlag(null)));

        var emMat = new Material(m_PlainShader) { name = "EmMat" };
        emMat.SetColor("_EmissionColor", Color.black);
        emMat.globalIlluminationFlags = MaterialGlobalIlluminationFlags.BakedEmissive;
        MaterialEditor.FixupEmissiveFlag(emMat);
        Record("emissive/matBlackBaked", emMat.globalIlluminationFlags.ToString());
        emMat.SetColor("_EmissionColor", new Color(0.5f, 0f, 0f, 1f));
        MaterialEditor.FixupEmissiveFlag(emMat);
        Record("emissive/matRedBaked", emMat.globalIlluminationFlags.ToString());

        // 4. MaterialEditor.isVisible & Editor.firstInspectedEditor
        var firstProp = typeof(Editor).GetProperty("firstInspectedEditor", BindingFlags.Instance | BindingFlags.NonPublic);
        var visMat = new Material(m_PlainShader) { name = "VisMat" };
        var visMe = (MaterialEditor)Editor.CreateEditor(visMat);
        Record("vis/initialFirst", (bool)firstProp.GetValue(visMe));
        Record("vis/initialExpanded", InternalEditorUtility.GetIsInspectorExpanded(visMat));
        Record("vis/initialVisible", visMe.isVisible);
        InternalEditorUtility.SetIsInspectorExpanded(visMat, true);
        Record("vis/afterExpand", visMe.isVisible);
        InternalEditorUtility.SetIsInspectorExpanded(visMat, false);
        Record("vis/afterCollapse", visMe.isVisible);
        firstProp.SetValue(visMe, true);
        Record("vis/afterFirstTrue", visMe.isVisible);
        Object.DestroyImmediate(visMe);
        Object.DestroyImmediate(visMat);

        // 5. Obsolete Get/Set helpers on single & multi targets
        var ob1 = new Material(m_PlainShader) { name = "Ob1" };
        var ob2 = new Material(m_PlainShader) { name = "Ob2" };
        ob1.SetFloat("_Val", 3.5f);
        ob2.SetFloat("_Val", 3.5f);
        ob1.SetColor("_Color", new Color(0.2f, 0.4f, 0.6f, 1f));
        ob2.SetColor("_Color", new Color(0.8f, 0.4f, 0.6f, 1f));
        ob1.SetVector("_Vec", new Vector4(1, 2, 3, 4));
        ob2.SetVector("_Vec", new Vector4(1, 2, 3, 4));
        ob1.SetTexture("_MainTex", m_DefaultTex);
        ob2.SetTexture("_MainTex", m_NormalTex);
        ob1.SetTextureScale("_MainTex", new Vector2(2f, 3f));
        ob2.SetTextureScale("_MainTex", new Vector2(2f, 5f));
        ob1.SetTextureOffset("_MainTex", new Vector2(0.1f, 0.2f));
        ob2.SetTextureOffset("_MainTex", new Vector2(0.9f, 0.2f));

        var obMe = (MaterialEditor)Editor.CreateEditor(new Object[] { ob1, ob2 });
#pragma warning disable 0618
        bool mixed;
        Record("obsolete/getFloat.same", obMe.GetFloat("_Val", out mixed));
        Record("obsolete/getFloat.sameMixed", mixed);
        obMe.SetFloat("_Val", 9.25f);
        Record("obsolete/setFloat.m1", ob1.GetFloat("_Val"));
        Record("obsolete/setFloat.m2", ob2.GetFloat("_Val"));

        Record("obsolete/getColor.diff", FmtColor(obMe.GetColor("_Color", out mixed)));
        Record("obsolete/getColor.diffMixed", mixed);
        obMe.SetColor("_Color", new Color(0.1f, 0.2f, 0.3f, 0.4f));
        Record("obsolete/setColor.m2", FmtColor(ob2.GetColor("_Color")));

        Record("obsolete/getVector.same", FmtVec4(obMe.GetVector("_Vec", out mixed)));
        Record("obsolete/getVector.sameMixed", mixed);
        obMe.SetVector("_Vec", new Vector4(5, 6, 7, 8));
        Record("obsolete/setVector.m2", FmtVec4(ob2.GetVector("_Vec")));

        var gotTex = obMe.GetTexture("_MainTex", out mixed);
        Record("obsolete/getTex.diff", gotTex != null ? gotTex.name : "null");
        Record("obsolete/getTex.diffMixed", mixed);
        obMe.SetTexture("_MainTex", m_NormalTex);
        Record("obsolete/setTex.m1", ob1.GetTexture("_MainTex").name);

        bool mx, my;
        Record("obsolete/getScale", FmtVec2(obMe.GetTextureScale("_MainTex", out mx, out my)));
        Record("obsolete/getScale.mixed", mx + "," + my);
        obMe.SetTextureScale("_MainTex", new Vector2(7f, 8f), 0);
        Record("obsolete/setScaleCoord0.m1", FmtVec2(ob1.GetTextureScale("_MainTex")));
        Record("obsolete/setScaleCoord0.m2", FmtVec2(ob2.GetTextureScale("_MainTex")));

        Record("obsolete/getOffset", FmtVec2(obMe.GetTextureOffset("_MainTex", out mx, out my)));
        Record("obsolete/getOffset.mixed", mx + "," + my);
        obMe.SetTextureOffset("_MainTex", new Vector2(0.5f, 0.6f), 1);
        Record("obsolete/setOffsetCoord1.m1", FmtVec2(ob1.GetTextureOffset("_MainTex")));
        Record("obsolete/setOffsetCoord1.m2", FmtVec2(ob2.GetTextureOffset("_MainTex")));
#pragma warning restore 0618
        Object.DestroyImmediate(obMe);
        Object.DestroyImmediate(ob1);
        Object.DestroyImmediate(ob2);
        Object.DestroyImmediate(bumpMat);
        Object.DestroyImmediate(emMat);

        // 6. EditorGUI.lineHeight & GetRectsForMiniThumbnailField
        var lineHeightProp = typeof(EditorGUI).GetProperty("lineHeight", BindingFlags.Static | BindingFlags.NonPublic);
        Record("egui/lineHeight.default", (float)lineHeightProp.GetValue(null));

        var getMiniRects = typeof(EditorGUI).GetMethod("GetRectsForMiniThumbnailField", BindingFlags.Static | BindingFlags.NonPublic);
        float savedLw = EditorGUIUtility.labelWidth;
        int savedIndent = EditorGUI.indentLevel;
        EditorGUIUtility.labelWidth = 150f;
        EditorGUI.indentLevel = 0;
        var args0 = new object[] { new Rect(10, 20, 300, 18), default(Rect), default(Rect) };
        getMiniRects.Invoke(null, args0);
        Record("egui/miniRects.i0.thumb", (Rect)args0[1]);
        Record("egui/miniRects.i0.label", (Rect)args0[2]);

        EditorGUI.indentLevel = 2;
        EditorGUIUtility.labelWidth = 200f;
        var args2 = new object[] { new Rect(10, 20, 300, 20), default(Rect), default(Rect) };
        getMiniRects.Invoke(null, args2);
        Record("egui/miniRects.i2.thumb", (Rect)args2[1]);
        Record("egui/miniRects.i2.label", (Rect)args2[2]);
        EditorGUI.indentLevel = savedIndent;
        EditorGUIUtility.labelWidth = savedLw;
    }

    void CreateGuiObjects()
    {
        m_Mat1 = new Material(m_PlainShader) { name = "Mat1" };
        m_Mat1.SetFloat("_Val", 2.5f);
        m_Mat1.SetFloat("_Range", 15f); // intentionally above max 10 to check clamping vs return value
        m_Mat1.SetFloat("_InvRange", 4f);
        m_Mat1.SetInteger("_IntVal", 11);
        m_Mat1.SetColor("_Color", new Color(0.25f, 0.5f, 0.75f, 1f));
        m_Mat1.SetColor("_HdrColor", new Color(2f, 1f, 0.5f, 1f));
        m_Mat1.SetVector("_Vec", new Vector4(1, 2, 3, 4));
        m_Mat1.SetTexture("_MainTex", m_DefaultTex);
        m_Mat1.SetTextureScale("_MainTex", new Vector2(2f, 3f));
        m_Mat1.SetTextureOffset("_MainTex", new Vector2(0.25f, 0.5f));
        m_Mat1.SetTexture("_BumpMap", m_DefaultTex); // triggers compatibility warning!
        m_Mat1.enableInstancing = true;

        m_Mat2 = new Material(m_PlainShader) { name = "Mat2" };
        m_Mat2.SetFloat("_Val", 7.5f);
        m_Mat2.renderQueue = 2050;

        m_InstMat = new Material(m_InstShader) { name = "InstMat" };
        m_InstMat.enableInstancing = false;

        m_CustomMat = new Material(m_CustomShader) { name = "CustomMat" };

        m_EmitMatA = new Material(m_PlainShader) { name = "EmitMatA" };
        m_EmitMatA.SetColor("_EmissionColor", Color.black);
        m_EmitMatA.globalIlluminationFlags = MaterialGlobalIlluminationFlags.BakedEmissive;

        m_EmitMatB = new Material(m_PlainShader) { name = "EmitMatB" };
        m_EmitMatB.SetColor("_EmissionColor", Color.white);
        m_EmitMatB.globalIlluminationFlags = MaterialGlobalIlluminationFlags.EmissiveIsBlack;

        m_Me1 = (MaterialEditor)Editor.CreateEditor(m_Mat1);
        m_MeMulti = (MaterialEditor)Editor.CreateEditor(new Object[] { m_Mat1, m_Mat2 });
        m_MeInst = (MaterialEditor)Editor.CreateEditor(m_InstMat);
        m_MeCustom = (MaterialEditor)Editor.CreateEditor(m_CustomMat);
        typeof(Editor).GetProperty("firstInspectedEditor", BindingFlags.Instance | BindingFlags.NonPublic).SetValue(m_MeCustom, true);
        m_MeCustomNotFirst = (MaterialEditor)Editor.CreateEditor(m_CustomMat);
        m_MeEmitSingle = (MaterialEditor)Editor.CreateEditor(m_EmitMatA);
        m_MeEmitMulti = (MaterialEditor)Editor.CreateEditor(new Object[] { m_EmitMatA, m_EmitMatB });
    }

    void OnGUI()
    {
        if (m_GuiCaptured || string.IsNullOrEmpty(m_Directory) || Event.current == null) return;
        try
        {
            if (Event.current.type == EventType.Layout)
            {
                m_SawLayout = true;
                RecordGui(false);
            }
            else if (Event.current.type == EventType.Repaint && m_SawLayout)
            {
                RecordGui(true);
                m_GuiCaptured = true;
                CleanupAndFinish();
            }
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            m_GuiCaptured = true;
            EditorApplication.Exit(1);
        }
    }

    void CleanupAndFinish()
    {
        Object.DestroyImmediate(m_Me1);
        Object.DestroyImmediate(m_MeMulti);
        Object.DestroyImmediate(m_MeInst);
        Object.DestroyImmediate(m_MeCustom);
        Object.DestroyImmediate(m_MeCustomNotFirst);
        Object.DestroyImmediate(m_MeEmitSingle);
        Object.DestroyImmediate(m_MeEmitMulti);
        Object.DestroyImmediate(m_Mat1);
        Object.DestroyImmediate(m_Mat2);
        Object.DestroyImmediate(m_InstMat);
        Object.DestroyImmediate(m_CustomMat);
        Object.DestroyImmediate(m_EmitMatA);
        Object.DestroyImmediate(m_EmitMatB);
        Object.DestroyImmediate(m_MemTex);
        Finish();
    }

    void RecordGui(bool capture)
    {
        void Rec(string k, object v) { if (capture) Record(k, v); }

        GUILayout.BeginArea(new Rect(0, 0, 400, 4000));
        EditorGUIUtility.labelWidth = 150f;
        EditorGUIUtility.fieldWidth = 64f;
        EditorGUI.indentLevel = 0;

        var props = MaterialEditor.GetMaterialProperties(new Object[] { m_Mat1 });
        MaterialProperty Find(string name) => Array.Find(props, p => p.name == name);

        var pColor = Find("_Color");
        var pHdr = Find("_HdrColor");
        var pVal = Find("_Val");
        var pRange = Find("_Range");
        var pInvRange = Find("_InvRange");
        var pInt = Find("_IntVal");
        var pVec = Find("_Vec");
        var pMainTex = Find("_MainTex");
        var pNoScale = Find("_NoScaleTex");
        var pBump = Find("_BumpMap");
        var pNonMod = Find("_NonModTex");
        var pPerRend = Find("_PerRend");
        var pHidden = Find("_Hidden");

        // PowerSlider (6-arg internal overloads)
        var psStr = typeof(EditorGUI).GetMethod("PowerSlider", BindingFlags.Static | BindingFlags.NonPublic, null,
            new[] { typeof(Rect), typeof(string), typeof(float), typeof(float), typeof(float), typeof(float) }, null);
        var psGc = typeof(EditorGUI).GetMethod("PowerSlider", BindingFlags.Static | BindingFlags.NonPublic, null,
            new[] { typeof(Rect), typeof(GUIContent), typeof(float), typeof(float), typeof(float), typeof(float) }, null);
        Rec("gui/powerSlider.str", (float)psStr.Invoke(null, new object[] { new Rect(0, 0, 200, 18), "P", 3f, 0f, 10f, 2f }));
        Rec("gui/powerSlider.gc", (float)psGc.Invoke(null, new object[] { new Rect(0, 0, 200, 18), new GUIContent("P"), 4f, 0f, 10f, 0.5f }));

        // RangeProperty / DoPowerRangeProperty / DoIntRangeProperty
        float rLayout = m_Me1.RangeProperty(pRange, "Range");
        Rec("gui/range.layoutVal", rLayout);
        Rec("gui/range.layoutRect", GUILayoutUtility.GetLastRect());
        Rec("gui/range.labelWidthPreserved", EditorGUIUtility.labelWidth);
        float rRect = m_Me1.RangeProperty(new Rect(0, 0, 250, 18), pInvRange, "InvRange");
        Rec("gui/range.invVal", rRect);
        var doIntRange = typeof(MaterialEditor).GetMethod("DoIntRangeProperty", BindingFlags.Static | BindingFlags.NonPublic);
        Rec("gui/range.intRangeVal", (int)doIntRange.Invoke(null, new object[] { new Rect(0, 0, 250, 18), pInvRange, new GUIContent("IR") }));

        // IntegerProperty / FloatProperty / ColorProperty / VectorProperty
        Rec("gui/int.layoutVal", m_Me1.IntegerProperty(pInt, "Int"));
        Rec("gui/int.layoutRect", GUILayoutUtility.GetLastRect());
        Rec("gui/int.rectVal", m_Me1.IntegerProperty(new Rect(0, 0, 250, 18), pInt, "IntR"));

        Rec("gui/float.layoutVal", m_Me1.FloatProperty(pVal, "Float"));
        Rec("gui/float.layoutRect", GUILayoutUtility.GetLastRect());
        Rec("gui/float.rectVal", m_Me1.FloatProperty(new Rect(0, 0, 250, 18), pVal, "FloatR"));

        Rec("gui/color.layoutVal", FmtColor(m_Me1.ColorProperty(pColor, "Color")));
        Rec("gui/color.layoutRect", GUILayoutUtility.GetLastRect());
        Rec("gui/color.hdrVal", FmtColor(m_Me1.ColorProperty(new Rect(0, 0, 250, 18), pHdr, "HDR")));

        Rec("gui/vector.layoutVal", FmtVec4(m_Me1.VectorProperty(pVec, "Vec")));
        Rec("gui/vector.layoutRect", GUILayoutUtility.GetLastRect());
        Rec("gui/vector.labelWidthPreserved", EditorGUIUtility.labelWidth);
        Rec("gui/vector.rectVal", FmtVec4(m_Me1.VectorProperty(new Rect(0, 0, 250, 36), pVec, new GUIContent("VecR"))));

        // TextureScaleOffsetProperty (layout, rect, static)
        EditorGUI.indentLevel = 1;
        m_Me1.TextureScaleOffsetProperty(pMainTex);
        Rec("gui/tso.layoutRect", GUILayoutUtility.GetLastRect());
        Rec("gui/tso.indentPreserved", EditorGUI.indentLevel);
        float tsoH = m_Me1.TextureScaleOffsetProperty(new Rect(0, 0, 250, 36), pMainTex);
        Rec("gui/tso.rectHeight", tsoH);
        Vector4 tsoStat = MaterialEditor.TextureScaleOffsetProperty(new Rect(0, 0, 250, 36), new Vector4(2, 3, 0.25f, 0.5f), true);
        Rec("gui/tso.staticVal", FmtVec4(tsoStat));
        EditorGUI.indentLevel = 0;

        // TextureProperty (layout, noScale, nonModifiable, wrong prop type)
        var tp1 = m_Me1.TextureProperty(pMainTex, "Main");
        Rec("gui/tex.layoutName", tp1 != null ? tp1.name : "null");
        var tp2 = m_Me1.TextureProperty(pNoScale, "NoScale");
        Rec("gui/tex.noScaleName", tp2 != null ? tp2.name : "null");
        bool enBefore = GUI.enabled;
        m_Me1.TextureProperty(new Rect(0, 0, 250, 64), pNonMod, "NonMod", false);
        Rec("gui/tex.nonModRestoredEnabled", GUI.enabled == enBefore);
        if (capture)
        {
            Rec("gui/tex.wrongType", CatchMsg(() => m_Me1.TextureProperty(new Rect(0, 0, 250, 64), pVal, "Bad", false)));
            typeof(MaterialProperty).GetMethod("ClearStack", BindingFlags.Static | BindingFlags.NonPublic).Invoke(null, null);
        }

        // TexturePropertyMiniThumbnail
        var miniTex = m_Me1.TexturePropertyMiniThumbnail(new Rect(0, 0, 250, 18), pMainTex, "Mini", "Tip");
        Rec("gui/miniThumb.name", miniTex != null ? miniTex.name : "null");

        // TexturePropertySingleLine (2-arg, 3-arg, 4-arg Color+Float, 4-arg Float+Color)
        EditorGUI.indentLevel = 1;
        Rec("gui/singleLine.2arg", m_Me1.TexturePropertySingleLine(new GUIContent("SL2"), pMainTex));
        Rec("gui/singleLine.3arg", m_Me1.TexturePropertySingleLine(new GUIContent("SL3"), pMainTex, pVal));
        Rec("gui/singleLine.4argCF", m_Me1.TexturePropertySingleLine(new GUIContent("SL4CF"), pMainTex, pColor, pVal));
        Rec("gui/singleLine.4argFC", m_Me1.TexturePropertySingleLine(new GUIContent("SL4FC"), pMainTex, pVal, pColor));
        Rec("gui/singleLine.indentPreserved", EditorGUI.indentLevel);

        // TexturePropertyWithHDRColor (valid & invalid error log)
        Rec("gui/hdrLine.rect", m_Me1.TexturePropertyWithHDRColor(new GUIContent("HDR"), pMainTex, pHdr, true));
        if (capture)
        {
            string hdrErr = null;
            Application.LogCallback onErr = (msg, st, t) => { if (t == LogType.Error && hdrErr == null) hdrErr = msg; };
            Application.logMessageReceived += onErr;
            m_Me1.TexturePropertyWithHDRColor(new GUIContent("HDRBad"), pMainTex, pVal, false);
            Application.logMessageReceived -= onErr;
            Rec("gui/hdrLine.nonColorError", hdrErr ?? "<none>");
        }
        else
        {
            m_Me1.TexturePropertyWithHDRColor(new GUIContent("HDRBad"), pMainTex, pVal, false);
        }

        // TexturePropertyTwoLines (extra2 == null vs non-null)
        Rec("gui/twoLines.nullExtra2", m_Me1.TexturePropertyTwoLines(new GUIContent("TL1"), pMainTex, pColor, new GUIContent("L2"), null));
        Rec("gui/twoLines.withExtra2", m_Me1.TexturePropertyTwoLines(new GUIContent("TL2"), pMainTex, pColor, new GUIContent("L2"), pVal));
        Rec("gui/twoLines.indentPreserved", EditorGUI.indentLevel);
        EditorGUI.indentLevel = 0;

        // ShaderProperty & DefaultShaderProperty (including PerRendererData & labelIndent)
        EditorGUI.indentLevel = 1;
        bool enBeforePr = GUI.enabled;
        m_Me1.ShaderProperty(pPerRend, "PerRend", 2);
        Rec("gui/shaderProp.perRendEnabledRestored", GUI.enabled == enBeforePr);
        Rec("gui/shaderProp.indentRestored", EditorGUI.indentLevel);
        m_Me1.DefaultShaderProperty(pVal, "DefVal");
        Rec("gui/defaultShaderProp.rect", GUILayoutUtility.GetLastRect());
        EditorGUI.indentLevel = 0;

        // Obsolete field overloads
#pragma warning disable 0618
        Rec("gui/obs.float", m_Me1.FloatProperty("_Val", "OF"));
        Rec("gui/obs.range", m_Me1.RangeProperty("_InvRange", "OR", 0f, 10f));
        Rec("gui/obs.color", FmtColor(m_Me1.ColorProperty("_Color", "OC")));
        Rec("gui/obs.vec", FmtVec4(m_Me1.VectorProperty("_Vec", "OV")));
        m_Me1.ShaderProperty(m_PlainShader, 3); // _Val
        Rec("gui/obs.shaderPropRect", GUILayoutUtility.GetLastRect());
#pragma warning restore 0618

        // RenderQueueField (From Shader, Geometry, Custom 2050, Custom 2950)
        float lwBeforeRq = EditorGUIUtility.labelWidth;
        float fwBeforeRq = EditorGUIUtility.fieldWidth;
        m_Me1.RenderQueueField();
        Rec("gui/rq.layoutRect", GUILayoutUtility.GetLastRect());
        Rec("gui/rq.widthsRestored", EditorGUIUtility.labelWidth == lwBeforeRq && EditorGUIUtility.fieldWidth == fwBeforeRq);
        m_MeMulti.RenderQueueField(new Rect(0, 0, 300, 18)); // Mat1 raw=-1, Mat2 raw=2050
        var customMatQ = new Material(m_PlainShader) { renderQueue = 2050 };
        var customMeQ = (MaterialEditor)Editor.CreateEditor(customMatQ);
        customMeQ.RenderQueueField(new Rect(0, 0, 300, 18));
        var stylesType = typeof(MaterialEditor).GetNestedType("Styles", BindingFlags.NonPublic);
        var customNames = (GUIContent[])stylesType.GetField("customQueueNames", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic).GetValue(null);
        Rec("gui/rq.custom2050Name", customNames[4].text);
        customMatQ.renderQueue = 2950;
        customMeQ.RenderQueueField(new Rect(0, 0, 300, 18));
        Rec("gui/rq.custom2950Name", customNames[4].text);
        Object.DestroyImmediate(customMeQ);
        Object.DestroyImmediate(customMatQ);

        // EnableInstancingField & IsInstancingEnabled
        Rec("gui/inst.plainField", m_Me1.EnableInstancingField());
        Rec("gui/inst.plainEnabled", m_Me1.IsInstancingEnabled()); // m_Mat1.enableInstancing is true, but shader has no instancing!
        m_InstMat.enableInstancing = false;
        Rec("gui/inst.instField", m_MeInst.EnableInstancingField());
        Rec("gui/inst.instRect", GUILayoutUtility.GetLastRect());
        Rec("gui/inst.instEnabledFalse", m_MeInst.IsInstancingEnabled());
        m_InstMat.enableInstancing = true;
        Rec("gui/inst.instEnabledTrue", m_MeInst.IsInstancingEnabled());

        // DoubleSidedGIField
        Rec("gui/dsgi.ret", m_Me1.DoubleSidedGIField());
        Rec("gui/dsgi.rect", GUILayoutUtility.GetLastRect());

        // EmissionEnabledProperty / LightmapEmissionProperty / LightmapEmissionFlagsProperty
        Rec("gui/emit.singleEnabled", m_MeEmitSingle.EmissionEnabledProperty());
        Rec("gui/emit.multiMixed", m_MeEmitMulti.EmissionEnabledProperty());
        EditorGUI.indentLevel = 1;
        m_MeEmitSingle.LightmapEmissionProperty(2);
        Rec("gui/emit.lmPropIndentRestored", EditorGUI.indentLevel);
        EditorGUI.indentLevel = 0;

        // LightmapEmissionFlagsProperty: ignoreEmissionColor=true vs false
        m_EmitMatA.SetColor("_EmissionColor", Color.black);
        m_EmitMatA.globalIlluminationFlags = MaterialGlobalIlluminationFlags.BakedEmissive;
        m_MeEmitSingle.LightmapEmissionFlagsProperty(0, true, true);
        Rec("gui/emit.flagsIgnoreColor", m_EmitMatA.globalIlluminationFlags.ToString());
        m_MeEmitSingle.LightmapEmissionFlagsProperty(0, true, false);
        Rec("gui/emit.flagsFixupColor", m_EmitMatA.globalIlluminationFlags.ToString());

        // HelpBoxWithButton & TextureCompatibilityWarning
        Rec("gui/helpBox.clicked", m_Me1.HelpBoxWithButton(new GUIContent("Msg"), new GUIContent("Fix")));
        m_Me1.TextureCompatibilityWarning(pBump);
        Rec("gui/bumpWarn.rectHeight", GUILayoutUtility.GetLastRect().height);

        // PropertiesDefaultGUI: measure height with HideInInspector filter, editableMaterialRenderQueue true vs false, and instancing shader
        var defSubset = new[] { pVal, pHidden };
        Rect beforeDef = GUILayoutUtility.GetRect(1f, 1f);
        m_Me1.PropertiesDefaultGUI(defSubset);
        Rect afterDef = GUILayoutUtility.GetRect(1f, 1f);
        Rec("gui/propsDefault.fieldWidthAfter", EditorGUIUtility.fieldWidth);
        Rec("gui/propsDefault.heightWithRq", afterDef.y - beforeDef.yMax);

        bool prevEditableRq = SupportedRenderingFeatures.active.editableMaterialRenderQueue;
        SupportedRenderingFeatures.active.editableMaterialRenderQueue = false;
        Rect beforeNoRq = GUILayoutUtility.GetRect(1f, 1f);
        m_Me1.PropertiesDefaultGUI(defSubset);
        Rect afterNoRq = GUILayoutUtility.GetRect(1f, 1f);
        SupportedRenderingFeatures.active.editableMaterialRenderQueue = prevEditableRq;
        Rec("gui/propsDefault.heightNoRq", afterNoRq.y - beforeNoRq.yMax);

        var instProps = MaterialEditor.GetMaterialProperties(new Object[] { m_InstMat });
        Rect beforeInstDef = GUILayoutUtility.GetRect(1f, 1f);
        m_MeInst.PropertiesDefaultGUI(instProps);
        Rect afterInstDef = GUILayoutUtility.GetRect(1f, 1f);
        Rec("gui/propsDefault.heightInst", afterInstDef.y - beforeInstDef.yMax);

        // PropertiesGUI (custom ShaderGUI + recursive warning guard + !firstInspectedEditor vertical split)
        if (capture)
        {
            ProbeFieldsShaderGUI.OnGuiCalls = 0;
            ProbeFieldsShaderGUI.TriggerRecursive = true;
            string recWarn = null;
            Application.LogCallback onWarn = (msg, st, t) => { if (t == LogType.Warning && recWarn == null) recWarn = msg; };
            Application.logMessageReceived += onWarn;
            bool changed = m_MeCustom.PropertiesGUI();
            Application.logMessageReceived -= onWarn;
            Rec("gui/propsGui.customCalls", ProbeFieldsShaderGUI.OnGuiCalls);
            Rec("gui/propsGui.customPropCount", ProbeFieldsShaderGUI.LastPropCount);
            Rec("gui/propsGui.changed", changed);
            Rec("gui/propsGui.recursiveWarn", recWarn ?? "<none>");
        }
        else
        {
            m_MeCustom.PropertiesGUI();
        }

        // !firstInspectedEditor inside BeginVertical(EditorStyles.helpBox) splits and restores the vertical group style
        EditorGUILayout.BeginVertical(EditorStyles.helpBox);
        Rect nfBefore = GUILayoutUtility.GetRect(10f, 18f);
        m_MeCustomNotFirst.PropertiesGUI();
        Rect nfAfter = GUILayoutUtility.GetRect(10f, 18f);
        var topLevelProp = typeof(GUILayoutUtility).GetProperty("topLevel", BindingFlags.Static | BindingFlags.NonPublic);
        var topGroup = topLevelProp.GetValue(null);
        var styleProp = topGroup.GetType().GetProperty("style", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        var topStyle = (GUIStyle)styleProp.GetValue(topGroup);
        Rec("gui/propsGui.notFirst.styleName", topStyle != null ? topStyle.name : "<null>");
        Rec("gui/propsGui.notFirst.yDelta", nfAfter.y - nfBefore.yMax);
        EditorGUILayout.EndVertical();

        GUILayout.EndArea();
    }

    void Finish()
    {
        Record("complete", true);
        Directory.CreateDirectory(m_Directory);
        File.WriteAllLines(Path.Combine(m_Directory, "values.jsonl"), m_Lines, new UTF8Encoding(false));
        EditorApplication.Exit(0);
    }
}
#endif
