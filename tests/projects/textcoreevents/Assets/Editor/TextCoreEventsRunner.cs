using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.TextCore;
using UnityEngine.TextCore.LowLevel;
using UnityEngine.TextCore.Text;
using Object = UnityEngine.Object;

public static class TextCoreEventsRunner
{
    const string OutVar = "TEXTCORE_EVENTS_OUT";
    const BindingFlags AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = f.ToString("R", CultureInfo.InvariantCulture);
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2).Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        return sb.Append('"').ToString();
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    static bool IsExecuteMethod()
    {
        foreach (var arg in Environment.GetCommandLineArgs())
            if (arg == "-executeMethod") return true;
        return false;
    }

    [InitializeOnLoadMethod]
    static void AutoRun()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(OutVar))) return;
        if (IsExecuteMethod()) return;
        Record();
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out.Clear();

        try
        {
            RecordFastAction();
            RecordTextEventManager();
            RecordTextResourceManager();
            RecordFontEngineEditorUtilities();
            RecordAnimationPlaybackAndEvents();
            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            if (IsExecuteMethod()) EditorApplication.Exit(1);
            return;
        }

        if (IsExecuteMethod()) EditorApplication.Exit(0);
    }

    static void RecordFastAction()
    {
        var fa = new FastAction();
        var log = new List<string>();
        Action a = () => log.Add("a");
        Action b = () => log.Add("b");
        fa.Add(a);
        fa.Add(b);
        fa.Add(a);
        fa.Call();
        string first = string.Join(",", log);
        log.Clear();
        fa.Remove(a);
        fa.Remove(a);
        fa.Call();
        string afterRemoveA = string.Join(",", log);
        log.Clear();
        fa.Add(a);
        fa.Call();
        string afterReaddA = string.Join(",", log);
        Emit("fastaction.orderAndDedup", $"{first}|{afterRemoveA}|{afterReaddA}");

        Emit("fastaction.nulls",
            TryEval(() => { fa.Add(null); return "ok"; }) + "|" +
            TryEval(() => { fa.Remove(null); return "ok"; }));

        // Self-removal during Call(): verify whether traversal stops or continues to next node.
        var fa2 = new FastAction();
        var log2 = new List<string>();
        Action selfRem = null;
        selfRem = () => { log2.Add("self"); fa2.Remove(selfRem); };
        Action afterSelf = () => log2.Add("next");
        fa2.Add(selfRem);
        fa2.Add(afterSelf);
        fa2.Call();
        string run1 = string.Join(",", log2);
        log2.Clear();
        fa2.Call();
        string run2 = string.Join(",", log2);
        Emit("fastaction.selfRemoveDuringCall", $"{run1}|{run2}");

        // Generic FastAction<A>, <A,B>, <A,B,C>
        var faA = new FastAction<int>();
        int sumA = 0;
        Action<int> hA = x => sumA += x;
        faA.Add(hA);
        faA.Add(hA);
        faA.Call(7);
        faA.Remove(hA);
        faA.Call(100);

        var faAB = new FastAction<bool, string>();
        string seenAB = "";
        Action<bool, string> hAB = (flag, s) => seenAB += $"{flag}:{s};";
        faAB.Add(hAB);
        faAB.Add(hAB);
        faAB.Call(true, "hi");
        faAB.Remove(hAB);
        faAB.Call(false, "no");

        var faABC = new FastAction<int, string, bool>();
        string seenABC = "";
        Action<int, string, bool> hABC = (n, s, flag) => seenABC += $"{n}:{s}:{flag};";
        faABC.Add(hABC);
        faABC.Add(hABC);
        faABC.Call(3, "ok", true);
        faABC.Remove(hABC);
        faABC.Call(4, "no", false);

        Emit("fastaction.generics",
            $"{sumA}|{seenAB}|{seenABC}|" +
            TryEval(() => { faA.Add(null); return "ok"; }) + "|" +
            TryEval(() => { faAB.Remove(null); return "ok"; }) + "|" +
            TryEval(() => { faABC.Add(null); return "ok"; }));
    }

    static void RecordTextEventManager()
    {
        bool allNonNull =
            TextEventManager.MATERIAL_PROPERTY_EVENT != null &&
            TextEventManager.FONT_PROPERTY_EVENT != null &&
            TextEventManager.SPRITE_ASSET_PROPERTY_EVENT != null &&
            TextEventManager.TEXTMESHPRO_PROPERTY_EVENT != null &&
            TextEventManager.DRAG_AND_DROP_MATERIAL_EVENT != null &&
            TextEventManager.TEXT_STYLE_PROPERTY_EVENT != null &&
            TextEventManager.COLOR_GRADIENT_PROPERTY_EVENT != null &&
            TextEventManager.TMP_SETTINGS_PROPERTY_EVENT != null &&
            TextEventManager.RESOURCE_LOAD_EVENT != null &&
            TextEventManager.TEXTMESHPRO_UGUI_PROPERTY_EVENT != null &&
            TextEventManager.OnPreRenderObject_Event != null &&
            TextEventManager.TEXT_CHANGED_EVENT != null;
        Emit("textevents.fieldsNonNull", allNonNull);

        var log = new List<string>();
        var go = new GameObject("EvtGo");
        var mat1 = new Material(Shader.Find("Hidden/InternalErrorShader") ?? Shader.Find("Sprites/Default"));
        mat1.name = "Mat1";
        var mat2 = new Material(mat1) { name = "Mat2" };
        var fontObj = ScriptableObject.CreateInstance<FontAsset>();
        fontObj.name = "EvtFont";

        Action onPre = () => log.Add("pre");
        Action<bool, Material> onMat = (b, m) => log.Add($"mat:{b}:{(m != null ? m.name : "null")}");
        Action<bool, Object> onFont = (b, o) => log.Add($"font:{b}:{(o != null ? o.name : "null")}");
        Action<bool, Object> onSprite = (b, o) => log.Add($"sprite:{b}:{(o != null ? o.name : "null")}");
        Action<bool, Object> onTmp = (b, o) => log.Add($"tmp:{b}:{(o != null ? o.name : "null")}");
        Action<GameObject, Material, Material> onDnd = (g, c, n) => log.Add($"dnd:{(g != null ? g.name : "null")}:{(c != null ? c.name : "null")}:{(n != null ? n.name : "null")}");
        Action<bool> onStyle = b => log.Add($"style:{b}");
        Action<Object> onGrad = o => log.Add($"grad:{(o != null ? o.name : "null")}");
        Action<Object> onText = o => log.Add($"text:{(o != null ? o.name : "null")}");
        Action onSettings = () => log.Add("settings");
        Action onRes = () => log.Add("res");
        Action<bool, Object> onUgui = (b, o) => log.Add($"ugui:{b}:{(o != null ? o.name : "null")}");

        TextEventManager.OnPreRenderObject_Event.Add(onPre);
        TextEventManager.MATERIAL_PROPERTY_EVENT.Add(onMat);
        TextEventManager.FONT_PROPERTY_EVENT.Add(onFont);
        TextEventManager.SPRITE_ASSET_PROPERTY_EVENT.Add(onSprite);
        TextEventManager.TEXTMESHPRO_PROPERTY_EVENT.Add(onTmp);
        TextEventManager.DRAG_AND_DROP_MATERIAL_EVENT.Add(onDnd);
        TextEventManager.TEXT_STYLE_PROPERTY_EVENT.Add(onStyle);
        TextEventManager.COLOR_GRADIENT_PROPERTY_EVENT.Add(onGrad);
        TextEventManager.TEXT_CHANGED_EVENT.Add(onText);
        TextEventManager.TMP_SETTINGS_PROPERTY_EVENT.Add(onSettings);
        TextEventManager.RESOURCE_LOAD_EVENT.Add(onRes);
        TextEventManager.TEXTMESHPRO_UGUI_PROPERTY_EVENT.Add(onUgui);

        try
        {
            TextEventManager.ON_PRE_RENDER_OBJECT_CHANGED();
            TextEventManager.ON_MATERIAL_PROPERTY_CHANGED(true, mat1);
            TextEventManager.ON_FONT_PROPERTY_CHANGED(true, fontObj);
            TextEventManager.ON_FONT_PROPERTY_CHANGED(false, null);
            TextEventManager.ON_SPRITE_ASSET_PROPERTY_CHANGED(true, fontObj);
            TextEventManager.ON_TEXTMESHPRO_PROPERTY_CHANGED(false, go);
            TextEventManager.ON_DRAG_AND_DROP_MATERIAL_CHANGED(go, mat1, mat2);
            TextEventManager.ON_TEXT_STYLE_PROPERTY_CHANGED(true);
            TextEventManager.ON_COLOR_GRADIENT_PROPERTY_CHANGED(fontObj);
            TextEventManager.ON_TEXT_CHANGED(go);
            TextEventManager.ON_TMP_SETTINGS_CHANGED();
            TextEventManager.ON_RESOURCES_LOADED();
            TextEventManager.ON_TEXTMESHPRO_UGUI_PROPERTY_CHANGED(true, go);
        }
        finally
        {
            TextEventManager.OnPreRenderObject_Event.Remove(onPre);
            TextEventManager.MATERIAL_PROPERTY_EVENT.Remove(onMat);
            TextEventManager.FONT_PROPERTY_EVENT.Remove(onFont);
            TextEventManager.SPRITE_ASSET_PROPERTY_EVENT.Remove(onSprite);
            TextEventManager.TEXTMESHPRO_PROPERTY_EVENT.Remove(onTmp);
            TextEventManager.DRAG_AND_DROP_MATERIAL_EVENT.Remove(onDnd);
            TextEventManager.TEXT_STYLE_PROPERTY_EVENT.Remove(onStyle);
            TextEventManager.COLOR_GRADIENT_PROPERTY_EVENT.Remove(onGrad);
            TextEventManager.TEXT_CHANGED_EVENT.Remove(onText);
            TextEventManager.TMP_SETTINGS_PROPERTY_EVENT.Remove(onSettings);
            TextEventManager.RESOURCE_LOAD_EVENT.Remove(onRes);
            TextEventManager.TEXTMESHPRO_UGUI_PROPERTY_EVENT.Remove(onUgui);
            Object.DestroyImmediate(fontObj);
            Object.DestroyImmediate(mat2);
            Object.DestroyImmediate(mat1);
            Object.DestroyImmediate(go);
        }

        Emit("textevents.allDispatch", string.Join("|", log));
    }

    static void RecordTextResourceManager()
    {
        var trmType = typeof(FontAsset).Assembly.GetType("UnityEngine.TextCore.Text.TextResourceManager");
        var addMethod = trmType.GetMethod("AddFontAsset", AnyStatic);
        var removeMethod = trmType.GetMethod("RemoveFontAsset", AnyStatic);
        var tryByName = trmType.GetMethod("TryGetFontAssetByName", AnyStatic);
        var tryByFamily = trmType.GetMethod("TryGetFontAssetByFamilyName", AnyStatic);
        var clearCache = trmType.GetMethod("ClearFontAssetGlyphCache", AnyStatic);
        var rebuildCache = trmType.GetMethod("RebuildFontAssetCache", AnyStatic);
        var hashMethod = typeof(FontAsset).Assembly.GetType("UnityEngine.TextCore.Text.TextUtilities")
            .GetMethod("GetHashCodeCaseInSensitive", AnyStatic);
        int Hash(string s) => (int)hashMethod.Invoke(null, new object[] { s });

        bool TryName(int h, out FontAsset fa)
        {
            var args = new object[] { h, null };
            bool ok = (bool)tryByName.Invoke(null, args);
            fa = (FontAsset)args[1];
            return ok;
        }

        bool TryFamily(int f, int st, out FontAsset fa)
        {
            var args = new object[] { f, st, null };
            bool ok = (bool)tryByFamily.Invoke(null, args);
            fa = (FontAsset)args[2];
            return ok;
        }

        var legacyFont = Resources.GetBuiltinResource<Font>("LegacyRuntime.ttf");
        var faLive = FontAsset.CreateFontAsset(legacyFont, 24, 4, GlyphRenderMode.SDFAA, 128, 128, AtlasPopulationMode.Dynamic, false);
        faLive.name = "ProbeLiveFont";
        faLive.faceInfo = new FaceInfo { familyName = "ProbeFamilyLive", styleName = "Regular", pointSize = 24, lineHeight = 28 };
        faLive.ReadFontAssetDefinition();

        var faDead = FontAsset.CreateFontAsset(legacyFont, 24, 4, GlyphRenderMode.SDFAA, 128, 128, AtlasPopulationMode.Dynamic, false);
        faDead.name = "ProbeDeadFont";
        faDead.faceInfo = new FaceInfo { familyName = "ProbeFamilyDead", styleName = "Bold", pointSize = 24, lineHeight = 28 };
        faDead.ReadFontAssetDefinition();

        var events = new List<string>();
        Action<bool, Object> onFont = (b, o) => events.Add($"{b}:{(o == null ? "null" : o.name)}");
        TextEventManager.FONT_PROPERTY_EVENT.Add(onFont);

        try
        {
            addMethod.Invoke(null, new object[] { faLive });
            addMethod.Invoke(null, new object[] { faDead });

            bool foundLiveByName = TryName(Hash("ProbeLiveFont"), out var got1) && got1 == faLive;
            bool foundLiveByFamilyZeroStyle = TryFamily(Hash("ProbeFamilyLive"), 0, out var got2) && got2 == faLive;
            bool foundDeadByName = TryName(Hash("ProbeDeadFont"), out var got3) && got3 == faDead;
            bool foundDeadByFamily = TryFamily(Hash("ProbeFamilyDead"), Hash("Bold"), out var got4) && got4 == faDead;

            // Mutate live lookup table to verify RebuildFontAssetCache rebuilds it.
            faLive.characterLookupTable.Clear();
            int countBefore = faLive.characterLookupTable.Count;

            // Destroy faDead without RemoveFontAsset to verify pruning happens in RebuildFontAssetCache.
            Object.DestroyImmediate(faDead);
            bool deadBeforeRebuildName = TryName(Hash("ProbeDeadFont"), out var deadBeforeObj);
            bool deadBeforeIsNull = deadBeforeObj == null;
            bool deadBeforeRebuildFamily = TryFamily(Hash("ProbeFamilyDead"), Hash("Bold"), out _);

            rebuildCache.Invoke(null, null);
            int countAfterRebuild = faLive.characterLookupTable.Count;
            bool hasSynthTab = faLive.characterLookupTable.ContainsKey(9);
            bool deadAfterRebuildName = TryName(Hash("ProbeDeadFont"), out _);
            bool deadAfterRebuildFamily = TryFamily(Hash("ProbeFamilyDead"), Hash("Bold"), out _);
            string eventsAfterRebuild = string.Join(",", events);

            events.Clear();
            faLive.characterLookupTable.Clear();
            clearCache.Invoke(null, null);
            int countAfterClear = faLive.characterLookupTable.Count;
            string eventsAfterClear = string.Join(",", events);

            // Rename faLive and re-AddFontAsset to check dictionary re-keying.
            faLive.name = "ProbeLiveFontRenamed";
            faLive.faceInfo = new FaceInfo { familyName = "ProbeFamilyRenamed", styleName = "Italic", pointSize = 16, lineHeight = 20 };
            faLive.ReadFontAssetDefinition();
            addMethod.Invoke(null, new object[] { faLive });
            bool oldNameGone = !TryName(Hash("ProbeLiveFont"), out _);
            bool newNameFound = TryName(Hash("ProbeLiveFontRenamed"), out var got5) && got5 == faLive;
            bool oldFamGone = !TryFamily(Hash("ProbeFamilyLive"), Hash("Regular"), out _);
            bool newFamFound = TryFamily(Hash("ProbeFamilyRenamed"), Hash("Italic"), out var got6) && got6 == faLive;

            // Unnamed FontAsset (hashCode == 0): initial registration keys by familyNameHashCode; re-add re-keys to 0.
            var faUnnamed = FontAsset.CreateFontAsset(legacyFont, 24, 4, GlyphRenderMode.SDFAA, 64, 64, AtlasPopulationMode.Dynamic, false);
            try
            {
                removeMethod.Invoke(null, new object[] { faUnnamed });
                faUnnamed.name = "";
                faUnnamed.faceInfo = new FaceInfo { familyName = "ProbeUnnamedFam", styleName = "Regular", pointSize = 24, lineHeight = 28 };
                faUnnamed.ReadFontAssetDefinition();
                bool firstByFam = TryName(Hash("ProbeUnnamedFam"), out var u1) && u1 == faUnnamed;
                bool firstByZero = TryName(0, out var u0) && u0 == faUnnamed;
                addMethod.Invoke(null, new object[] { faUnnamed });
                bool secondByFam = TryName(Hash("ProbeUnnamedFam"), out var u2) && u2 == faUnnamed;
                bool secondByZero = TryName(0, out var u3) && u3 == faUnnamed;
                Emit("trm.unnamed", $"firstFam={firstByFam}|firstZero={firstByZero}|secondFam={secondByFam}|secondZero={secondByZero}");
            }
            finally
            {
                removeMethod.Invoke(null, new object[] { faUnnamed });
                Object.DestroyImmediate(faUnnamed);
            }

            Emit("trm.lookup", $"liveName={foundLiveByName}|liveFamZero={foundLiveByFamilyZeroStyle}|deadName={foundDeadByName}|deadFam={foundDeadByFamily}");
            Emit("trm.rebuild", $"before={countBefore}|after={countAfterRebuild > 0}|hasTab={hasSynthTab}|deadBeforeName={deadBeforeRebuildName}|deadBeforeNull={deadBeforeIsNull}|deadBeforeFam={deadBeforeRebuildFamily}|deadPrunedName={!deadAfterRebuildName}|deadPrunedFam={!deadAfterRebuildFamily}|events={eventsAfterRebuild}");
            Emit("trm.clearGlyphCache", $"after={countAfterClear > 0}|events={eventsAfterClear}");
            Emit("trm.rekey", $"oldNameGone={oldNameGone}|newNameFound={newNameFound}|oldFamGone={oldFamGone}|newFamFound={newFamFound}");
        }
        finally
        {
            TextEventManager.FONT_PROPERTY_EVENT.Remove(onFont);
            if (faLive != null)
            {
                removeMethod.Invoke(null, new object[] { faLive });
                Object.DestroyImmediate(faLive);
            }
        }
    }

    static void RecordFontEngineEditorUtilities()
    {
        var utilType = typeof(Editor).Assembly.GetType("UnityEditor.TextCore.LowLevel.FontEngineEditorUtilities")
            ?? Type.GetType("UnityEditor.TextCore.LowLevel.FontEngineEditorUtilities, UnityEditor.TextCoreFontEngineModule");
        var setReadable = utilType?.GetMethod("SetAtlasTextureIsReadable", AnyStatic);
        Emit("fontatlas.found", setReadable != null);
        if (setReadable == null) return;

        var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false) { name = "AtlasProbeTex" };
        var px = new Color32[16];
        for (int i = 0; i < px.Length; i++) px[i] = new Color32(10, 20, 30, 200);
        tex.SetPixels32(px);
        tex.Apply(false, true);

        bool r0 = tex.isReadable;
        string read0 = TryEval(() => tex.GetPixels32()[0].a);

        setReadable.Invoke(null, new object[] { tex, true });
        bool r1 = tex.isReadable;
        string read1 = TryEval(() => { var c = tex.GetPixels32()[0]; return $"{c.r},{c.g},{c.b},{c.a}"; });

        setReadable.Invoke(null, new object[] { tex, false });
        bool r2 = tex.isReadable;
        string read2 = TryEval(() => tex.GetPixels32()[0].a);

        setReadable.Invoke(null, new object[] { tex, true });
        bool r3 = tex.isReadable;
        string read3 = TryEval(() => { var c = tex.GetPixels32()[0]; return $"{c.r},{c.g},{c.b},{c.a}"; });
        bool reinitOk = tex.Reinitialize(8, 8);

        Emit("fontatlas.toggleRGBA32", $"r0={r0}|read0={read0}|r1={r1}|read1={read1}|r2={r2}|read2={read2}|r3={r3}|read3={read3}|reinit={reinitOk}");
        Object.DestroyImmediate(tex);

        // Alpha8 atlas texture (standard TextCore SDF atlas format)
        var alpha = new Texture2D(4, 4, TextureFormat.Alpha8, false) { name = "AtlasProbeAlpha8" };
        var raw = alpha.GetRawTextureData<byte>();
        for (int i = 0; i < raw.Length; i++) raw[i] = 177;
        alpha.Apply(false, true);
        bool a0 = alpha.isReadable;
        setReadable.Invoke(null, new object[] { alpha, true });
        bool a1 = alpha.isReadable;
        string a1Val = TryEval(() => alpha.GetRawTextureData<byte>()[0]);
        setReadable.Invoke(null, new object[] { alpha, false });
        bool a2 = alpha.isReadable;
        Emit("fontatlas.toggleAlpha8", $"a0={a0}|a1={a1}|val={a1Val}|a2={a2}");
        Object.DestroyImmediate(alpha);

        // End-to-end FontAsset.ClearFontAssetData with an unreadable atlas texture (same-size and zero-size).
        var legacyFont = Resources.GetBuiltinResource<Font>("LegacyRuntime.ttf");
        var fa = FontAsset.CreateFontAsset(legacyFont, 24, 4, GlyphRenderMode.SDFAA, 64, 64, AtlasPopulationMode.Dynamic, false);
        try
        {
            // First expand the 1x1 dynamic atlas to its full m_AtlasWidth x m_AtlasHeight size so the
            // measured ClearFontAssetData(false) call genuinely takes the same-size path without resizing.
            fa.ClearFontAssetData(false);
            fa.atlasTextures[0].Apply(false, true);
            int bw = fa.atlasTextures[0].width;
            int bh = fa.atlasTextures[0].height;
            bool beforeSame = fa.atlasTextures[0].isReadable;
            string clearSameRes = TryEval(() => { fa.ClearFontAssetData(false); return "ok"; });
            bool afterSame = fa.atlasTextures[0].isReadable;
            int sw = fa.atlasTextures[0].width;
            int sh = fa.atlasTextures[0].height;
            Emit("fontatlas.clearFontAssetDataSameSizeUnreadable", $"beforeSize={bw}x{bh}|before={beforeSame}|res={clearSameRes}|after={afterSame}|size={sw}x{sh}");

            fa.atlasTextures[0].Apply(false, true);
            bool beforeReadable = fa.atlasTextures[0].isReadable;
            string clearRes = TryEval(() => { fa.ClearFontAssetData(true); return "ok"; });
            bool afterReadable = fa.atlasTextures[0].isReadable;
            int w = fa.atlasTextures[0].width;
            int h = fa.atlasTextures[0].height;
            Emit("fontatlas.clearFontAssetDataUnreadable", $"before={beforeReadable}|res={clearRes}|after={afterReadable}|size={w}x{h}");
        }
        finally
        {
            Object.DestroyImmediate(fa);
        }
    }

    static void RecordAnimationPlaybackAndEvents()
    {
        var modeType = typeof(AnimationMode);
        var inPlay = modeType.GetMethod("InAnimationPlaybackMode", AnyStatic);
        var startPlay = modeType.GetMethod("StartAnimationPlaybackMode", AnyStatic);
        var stopPlay = modeType.GetMethod("StopAnimationPlaybackMode", AnyStatic);
        var evStart = modeType.GetEvent("onAnimationPlaybackStart", AnyStatic);
        var evStop = modeType.GetEvent("onAnimationPlaybackStop", AnyStatic);
        var evModeStop = modeType.GetEvent("onAnimationModeStop", AnyStatic);
        var evSampleEnd = modeType.GetEvent("onAnimationSampleEnd", AnyStatic);

        int playStarts = 0, playStops = 0, modeStops = 0, sampleEnds = 0;
        Action onPS = () => playStarts++;
        Action onPE = () => playStops++;
        Action onMS = () => modeStops++;
        Action onSE = () => sampleEnds++;

        evStart.AddMethod.Invoke(null, new object[] { onPS });
        evStop.AddMethod.Invoke(null, new object[] { onPE });
        evModeStop.AddMethod.Invoke(null, new object[] { onMS });
        evSampleEnd.AddMethod.Invoke(null, new object[] { onSE });

        var unstartedDriver = ScriptableObject.CreateInstance<AnimationModeDriver>();
        try
        {
            bool p0 = (bool)inPlay.Invoke(null, null);
            startPlay.Invoke(null, null);
            bool p1 = (bool)inPlay.Invoke(null, null);
            bool m1 = AnimationMode.InAnimationMode();
            startPlay.Invoke(null, null);
            int ps2 = playStarts;
            stopPlay.Invoke(null, null);
            bool p2 = (bool)inPlay.Invoke(null, null);
            stopPlay.Invoke(null, null);
            int pe2 = playStops;

            // Interaction with AnimationMode.StartAnimationMode / StopAnimationMode + BeginSampling/EndSampling
            AnimationMode.StartAnimationMode();
            startPlay.Invoke(null, null);
            AnimationMode.BeginSampling();
            AnimationMode.EndSampling();
            int se1 = sampleEnds;
            AnimationMode.StopAnimationMode(unstartedDriver);
            int msUnstarted = modeStops;
            bool inModeAfterUnstarted = AnimationMode.InAnimationMode();
            AnimationMode.StopAnimationMode();
            int msStopped = modeStops;
            bool pAfterModeStop = (bool)inPlay.Invoke(null, null);
            stopPlay.Invoke(null, null);

            Emit("animplayback.lifecycle", $"p0={p0}|p1={p1}|m1={m1}|ps2={ps2}|p2={p2}|pe2={pe2}");
            Emit("animplayback.modeAndSample", $"se1={se1}|msUnstarted={msUnstarted}|inModeAfterUnstarted={inModeAfterUnstarted}|msStopped={msStopped}|pAfterModeStop={pAfterModeStop}");
        }
        finally
        {
            evStart.RemoveMethod.Invoke(null, new object[] { onPS });
            evStop.RemoveMethod.Invoke(null, new object[] { onPE });
            evModeStop.RemoveMethod.Invoke(null, new object[] { onMS });
            evSampleEnd.RemoveMethod.Invoke(null, new object[] { onSE });
            if ((bool)inPlay.Invoke(null, null)) stopPlay.Invoke(null, null);
            if (AnimationMode.InAnimationMode()) AnimationMode.StopAnimationMode();
            Object.DestroyImmediate(unstartedDriver);
        }
    }
}
