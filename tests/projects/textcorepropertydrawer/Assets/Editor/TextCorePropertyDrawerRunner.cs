using System;
using System.Collections;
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

public static class TextCorePropertyDrawerRunner
{
    const string OutVar = "TEXTCORE_PROPERTY_DRAWER_OUT";
    const BindingFlags AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
    const BindingFlags AnyInstance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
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
        try
        {
            var r = f();
            return r == null ? "null" : r.ToString();
        }
        catch (TargetInvocationException tie)
        {
            var e = tie.InnerException ?? tie;
            return "ERR:" + e.GetType().Name;
        }
        catch (Exception e)
        {
            return "ERR:" + e.GetType().Name;
        }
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

    static Type FindType(string fullName)
    {
        foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
        {
            var t = asm.GetType(fullName, false);
            if (t != null) return t;
        }
        return null;
    }

    static string FmtRect(GlyphRect r) => $"{r.x},{r.y},{r.width},{r.height}";

    static string FmtMetrics(GlyphMetrics m) =>
        string.Format(CultureInfo.InvariantCulture, "{0:R},{1:R},{2:R},{3:R},{4:R}",
            m.width, m.height, m.horizontalBearingX, m.horizontalBearingY, m.horizontalAdvance);

    static string FmtProxy(Type proxyType, object proxy)
    {
        if (proxy == null) return "null";
        uint index = (uint)proxyType.GetField("index", AnyInstance).GetValue(proxy);
        var rect = (GlyphRect)proxyType.GetField("glyphRect", AnyInstance).GetValue(proxy);
        var metrics = (GlyphMetrics)proxyType.GetField("metrics", AnyInstance).GetValue(proxy);
        int atlasIndex = (int)proxyType.GetField("atlasIndex", AnyInstance).GetValue(proxy);
        return $"{index}|[{FmtRect(rect)}]|[{FmtMetrics(metrics)}]|{atlasIndex}";
    }

    static string FmtDict(Type proxyType, object dictObj)
    {
        if (dictObj == null) return "null";
        var idict = (IDictionary)dictObj;
        var keys = new List<uint>();
        foreach (object k in idict.Keys) keys.Add((uint)k);
        keys.Sort();
        var sb = new StringBuilder();
        sb.Append($"count={keys.Count}");
        foreach (uint k in keys)
            sb.Append(';').Append(k).Append('=').Append(FmtProxy(proxyType, idict[k]));
        return sb.ToString();
    }

    public static void Record()
    {
        var dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out.Clear();

        try
        {
            RecordAll();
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

    static void RecordAll()
    {
        var utilType = FindType("UnityEditor.TextCore.Text.TextCorePropertyDrawerUtilities");
        var proxyType = FindType("UnityEditor.TextCore.Text.GlyphProxy");
        Emit("types.found", $"{utilType != null}|{proxyType != null}");
        if (utilType == null || proxyType == null) return;

        var fRefresh = utilType.GetField("s_RefreshGlyphProxyLookup", AnyStatic);
        var mClear = utilType.GetMethod("ClearGlyphProxyLookups", AnyStatic);
        var mRefresh = utilType.GetMethod("RefreshGlyphProxyLookup", AnyStatic);
        var mGetDict = utilType.GetMethod("GetGlyphProxyLookupDictionary", AnyStatic);
        var mGetRect = utilType.GetMethod("GetGlyphRectFromGlyphSerializedProperty", AnyStatic);
        var mGetMetrics = utilType.GetMethod("GetGlyphMetricsFromGlyphSerializedProperty", AnyStatic);
        var mGetProxy = utilType.GetMethod("GetGlyphProxyFromSerializedProperty", AnyStatic);
        var mTryAtlas = utilType.GetMethod("TryGetAtlasTextureFromSerializedObject", AnyStatic);
        var mTryMat = utilType.GetMethod("TryGetMaterial", AnyStatic);

        // 1. GlyphProxy default + round-trip
        object defProxy = Activator.CreateInstance(proxyType);
        Emit("proxy.default", FmtProxy(proxyType, defProxy));
        proxyType.GetField("index", AnyInstance).SetValue(defProxy, 42u);
        proxyType.GetField("glyphRect", AnyInstance).SetValue(defProxy, new GlyphRect(1, 2, 3, 4));
        proxyType.GetField("metrics", AnyInstance).SetValue(defProxy, new GlyphMetrics(5f, 6f, 7f, 8f, 9f));
        proxyType.GetField("atlasIndex", AnyInstance).SetValue(defProxy, 2);
        Emit("proxy.assigned", FmtProxy(proxyType, defProxy));

        // 2. Initial s_RefreshGlyphProxyLookup
        Emit("refreshFlag.initial", fRefresh.GetValue(null));

        // Build FontAsset with 2 atlases, 4 glyphs (indices 0, 65, 70, 71), and a material
        var tex0 = new Texture2D(16, 16, TextureFormat.RGBA32, false) { name = "AtlasTex0" };
        var tex1 = new Texture2D(32, 32, TextureFormat.RGBA32, false) { name = "AtlasTex1" };
        var texOther = new Texture2D(8, 8, TextureFormat.RGBA32, false) { name = "OtherTex" };
        var shader = Shader.Find("Sprites/Default") ?? Shader.Find("Hidden/Internal-Colored");
        var mat0 = new Material(shader) { name = "FontMat0", mainTexture = tex0 };

        var fa = ScriptableObject.CreateInstance<FontAsset>();
        fa.name = "ProbeFontAsset";
        fa.glyphTable.Add(new Glyph(0, new GlyphMetrics(10f, 12f, 1f, 11f, 13f), new GlyphRect(2, 3, 10, 12), 1f, 1));
        fa.glyphTable.Add(new Glyph(65, new GlyphMetrics(20.5f, 24.25f, 1.5f, 22f, 25f), new GlyphRect(14, 15, 20, 24), 1f, 0));
        fa.glyphTable.Add(new Glyph(70, new GlyphMetrics(15f, 18f, -2f, 16f, 17f), new GlyphRect(40, 41, 15, 18), 1f, 1));
        fa.glyphTable.Add(new Glyph(71, new GlyphMetrics(8f, 9f, 0f, 8f, 10f), new GlyphRect(60, 61, 8, 9), 1f, 5)); // out-of-range atlasIndex
        fa.glyphTable.Add(new Glyph(72, new GlyphMetrics(7f, 8f, 0f, 7f, 9f), new GlyphRect(70, 71, 7, 8), 1f, -1)); // negative atlasIndex
        fa.atlasTextures = new[] { tex0, tex1, null };
        fa.material = mat0;

        var so = new SerializedObject(fa);
        var soSameTarget = new SerializedObject(fa);

        var fa2 = ScriptableObject.CreateInstance<FontAsset>();
        fa2.name = "ProbeFontAsset2";
        fa2.glyphTable.Add(new Glyph(99, new GlyphMetrics(3f, 4f, 0.5f, 3.5f, 5f), new GlyphRect(1, 2, 3, 4), 1f, 0));
        var so2 = new SerializedObject(fa2);

        // 3. GetGlyphProxyLookupDictionary + caching + refresh + clear
        mClear.Invoke(null, null);
        object d1 = mGetDict.Invoke(null, new object[] { so });
        Emit("dict.fontAsset", FmtDict(proxyType, d1));
        object d1Again = mGetDict.Invoke(null, new object[] { so });
        object dSameTarget = mGetDict.Invoke(null, new object[] { soSameTarget });
        object d2 = mGetDict.Invoke(null, new object[] { so2 });
        Emit("dict.identity",
            $"{ReferenceEquals(d1, d1Again)}|{ReferenceEquals(d1, dSameTarget)}|{ReferenceEquals(d1, d2)}");

        // Mutate fa glyph table and update so without setting s_RefreshGlyphProxyLookup
        fa.glyphTable.Add(new Glyph(73, new GlyphMetrics(1f, 2f, 0f, 1f, 2f), new GlyphRect(9, 9, 1, 2), 1f, 0));
        so.Update();
        object dStale = mGetDict.Invoke(null, new object[] { so });
        Emit("dict.staleAfterUpdate",
            $"{ReferenceEquals(d1, dStale)}|{((IDictionary)dStale).Count}");

        // Set s_RefreshGlyphProxyLookup = true and read again
        fRefresh.SetValue(null, true);
        object dRefreshedViaFlag = mGetDict.Invoke(null, new object[] { so });
        bool flagAfterGet = (bool)fRefresh.GetValue(null);
        Emit("dict.refreshViaFlag",
            $"{ReferenceEquals(d1, dRefreshedViaFlag)}|{((IDictionary)dRefreshedViaFlag).Count}|flagAfter={flagAfterGet}");

        // RefreshGlyphProxyLookup(so) directly with s_RefreshGlyphProxyLookup = true:
        // verifies both cached refresh (clears flag) and uncached refresh (preserves flag).
        fa.glyphTable.Add(new Glyph(74, new GlyphMetrics(2f, 3f, 0f, 2f, 3f), new GlyphRect(10, 10, 2, 3), 1f, 0));
        fa2.glyphTable.Add(new Glyph(100, new GlyphMetrics(4f, 5f, 0f, 4f, 5f), new GlyphRect(11, 11, 4, 5), 1f, 0));
        so.Update();
        so2.Update();
        var faUncachedFlag = ScriptableObject.CreateInstance<FontAsset>();
        var soUncachedFlag = new SerializedObject(faUncachedFlag);
        fRefresh.SetValue(null, true);
        mRefresh.Invoke(null, new object[] { soUncachedFlag });
        bool flagAfterUncachedRefresh = (bool)fRefresh.GetValue(null);
        mRefresh.Invoke(null, new object[] { so });
        bool flagAfterRefreshCall = (bool)fRefresh.GetValue(null);
        object dAfterRefresh = mGetDict.Invoke(null, new object[] { so });
        object d2AfterRefreshSo1 = mGetDict.Invoke(null, new object[] { so2 });
        Emit("dict.refreshExplicit",
            $"{ReferenceEquals(dRefreshedViaFlag, dAfterRefresh)}|soCount={((IDictionary)dAfterRefresh).Count}|so2Count={((IDictionary)d2AfterRefreshSo1).Count}|flagAfter={flagAfterRefreshCall}|flagAfterUncached={flagAfterUncachedRefresh}");
        Object.DestroyImmediate(faUncachedFlag);

        // ClearGlyphProxyLookups() clears both so and so2
        fRefresh.SetValue(null, true);
        mClear.Invoke(null, null);
        bool flagAfterClear = (bool)fRefresh.GetValue(null);
        fRefresh.SetValue(null, false);
        object d2AfterClear = mGetDict.Invoke(null, new object[] { so2 });
        Emit("dict.afterClear",
            $"so2Same={ReferenceEquals(d2, d2AfterClear)}|so2Count={((IDictionary)d2AfterClear).Count}|flagAfterClear={flagAfterClear}");

        // Duplicate glyph index behavior
        var faDup = ScriptableObject.CreateInstance<FontAsset>();
        faDup.glyphTable.Add(new Glyph(50, new GlyphMetrics(1f, 1f, 0f, 1f, 1f), new GlyphRect(1, 1, 1, 1), 1f, 0));
        faDup.glyphTable.Add(new Glyph(50, new GlyphMetrics(9f, 9f, 0f, 9f, 9f), new GlyphRect(9, 9, 9, 9), 1f, 1));
        var soDup = new SerializedObject(faDup);
        Emit("dict.duplicateIndex", TryEval(() => FmtDict(proxyType, mGetDict.Invoke(null, new object[] { soDup }))));

        // Empty FontAsset
        var faEmpty = ScriptableObject.CreateInstance<FontAsset>();
        var soEmptyFa = new SerializedObject(faEmpty);
        Emit("dict.emptyFontAsset", TryEval(() => FmtDict(proxyType, mGetDict.Invoke(null, new object[] { soEmptyFa }))));

        // SpriteAsset (m_SpriteGlyphTable vs m_GlyphTable)
        var sa = ScriptableObject.CreateInstance<SpriteAsset>();
        sa.spriteGlyphTable.Add(new SpriteGlyph(11, new GlyphMetrics(4f, 5f, 0f, 4f, 6f), new GlyphRect(0, 0, 4, 5), 1f, 0));
        var soSpriteInit = new SerializedObject(sa);
        var spSheet = soSpriteInit.FindProperty("m_SpriteAtlasTexture");
        if (spSheet != null) { spSheet.objectReferenceValue = tex0; soSpriteInit.ApplyModifiedPropertiesWithoutUndo(); }
        sa.material = mat0;
        var soSprite = new SerializedObject(sa);
        Emit("dict.spriteAsset", TryEval(() => FmtDict(proxyType, mGetDict.Invoke(null, new object[] { soSprite }))));

        // Custom ScriptableObject with m_GlyphTable
        var dummy = ScriptableObject.CreateInstance<DummyGlyphContainer>();
        dummy.m_GlyphTable.Add(new Glyph(88, new GlyphMetrics(6f, 7f, 1f, 6f, 8f), new GlyphRect(3, 4, 6, 7), 1f, 0));
        dummy.m_AtlasTextures = new[] { tex0, tex1 };
        dummy.m_Material = mat0;
        var soDummy = new SerializedObject(dummy);
        Emit("dict.customWithGlyphTable", TryEval(() => FmtDict(proxyType, mGetDict.Invoke(null, new object[] { soDummy }))));

        // Custom ScriptableObject without m_GlyphTable
        var emptyObj = ScriptableObject.CreateInstance<EmptyDrawerTarget>();
        var soEmptyObj = new SerializedObject(emptyObj);
        Emit("dict.missingGlyphTable", TryEval(() => FmtDict(proxyType, mGetDict.Invoke(null, new object[] { soEmptyObj }))));

        // RefreshGlyphProxyLookup on an uncached valid FontAsset SerializedObject
        var faUncached = ScriptableObject.CreateInstance<FontAsset>();
        faUncached.glyphTable.Add(new Glyph(12, new GlyphMetrics(1f, 2f, 0f, 1f, 2f), new GlyphRect(1, 2, 3, 4), 1f, 0));
        var soUncached = new SerializedObject(faUncached);
        mRefresh.Invoke(null, new object[] { soUncached });
        faUncached.glyphTable.Add(new Glyph(13, new GlyphMetrics(2f, 3f, 0f, 2f, 3f), new GlyphRect(5, 6, 7, 8), 1f, 0));
        soUncached.Update();
        object dUncachedAfterRefresh = mGetDict.Invoke(null, new object[] { soUncached });
        Emit("dict.refreshUncachedThenMutate", $"count={((IDictionary)dUncachedAfterRefresh).Count}");
        Object.DestroyImmediate(faUncached);

        // Null SerializedObject
        Emit("dict.nullSo", TryEval(() => FmtDict(proxyType, mGetDict.Invoke(null, new object[] { null }))));
        Emit("refresh.nullSo", TryEval(() => { mRefresh.Invoke(null, new object[] { null }); return "ok"; }));
        Emit("refresh.missingGlyphTable", TryEval(() => { mRefresh.Invoke(null, new object[] { soEmptyObj }); return "ok"; }));

        // 4. Property helpers: GetGlyphRectFromGlyphSerializedProperty, GetGlyphMetricsFromGlyphSerializedProperty, GetGlyphProxyFromSerializedProperty
        var glyphTableProp = so.FindProperty("m_GlyphTable");
        var elem1 = glyphTableProp.GetArrayElementAtIndex(1); // index=65
        var rectSubProp = elem1.FindPropertyRelative("m_GlyphRect");
        var metricsSubProp = elem1.FindPropertyRelative("m_Metrics");
        var otherProp = soEmptyObj.FindProperty("m_Value");

        Emit("prop.rect.fromGlyph", TryEval(() => FmtRect((GlyphRect)mGetRect.Invoke(null, new object[] { elem1 }))));
        Emit("prop.rect.fromSubProp", TryEval(() => FmtRect((GlyphRect)mGetRect.Invoke(null, new object[] { rectSubProp }))));
        Emit("prop.rect.fromOther", TryEval(() => FmtRect((GlyphRect)mGetRect.Invoke(null, new object[] { otherProp }))));
        Emit("prop.rect.null", TryEval(() => FmtRect((GlyphRect)mGetRect.Invoke(null, new object[] { null }))));

        Emit("prop.metrics.fromGlyph", TryEval(() => FmtMetrics((GlyphMetrics)mGetMetrics.Invoke(null, new object[] { elem1 }))));
        Emit("prop.metrics.fromSubProp", TryEval(() => FmtMetrics((GlyphMetrics)mGetMetrics.Invoke(null, new object[] { metricsSubProp }))));
        Emit("prop.metrics.fromOther", TryEval(() => FmtMetrics((GlyphMetrics)mGetMetrics.Invoke(null, new object[] { otherProp }))));
        Emit("prop.metrics.null", TryEval(() => FmtMetrics((GlyphMetrics)mGetMetrics.Invoke(null, new object[] { null }))));

        Emit("prop.proxy.fromGlyph", TryEval(() => FmtProxy(proxyType, mGetProxy.Invoke(null, new object[] { elem1 }))));
        Emit("prop.proxy.fromOther", TryEval(() => FmtProxy(proxyType, mGetProxy.Invoke(null, new object[] { otherProp }))));
        Emit("prop.proxy.null", TryEval(() => FmtProxy(proxyType, mGetProxy.Invoke(null, new object[] { null }))));

        // 5. TryGetAtlasTextureFromSerializedObject
        string EvalAtlas(SerializedObject sObj, int idx)
        {
            return TryEval(() =>
            {
                object[] invokeArgs = { sObj, idx, null };
                bool ok = (bool)mTryAtlas.Invoke(null, invokeArgs);
                var tex = invokeArgs[2] as Texture2D;
                return $"{ok}|{(tex != null ? tex.name : "null")}";
            });
        }

        Emit("atlas.fa.idx0", EvalAtlas(so, 0));
        Emit("atlas.fa.idx1", EvalAtlas(so, 1));
        Emit("atlas.fa.idx2NullSlot", EvalAtlas(so, 2));
        Emit("atlas.fa.idx3Oob", EvalAtlas(so, 3));
        Emit("atlas.fa.idxNeg", EvalAtlas(so, -1));
        Emit("atlas.fa.glyph65", EvalAtlas(so, 65));
        Emit("atlas.fa.glyph70", EvalAtlas(so, 70));
        Emit("atlas.fa.glyph71OobAtlas", EvalAtlas(so, 71));
        Emit("atlas.fa.glyph72NegAtlas", EvalAtlas(so, 72));
        Emit("atlas.fa.glyph999Missing", EvalAtlas(so, 999));
        Emit("atlas.faEmpty.idx0", EvalAtlas(soEmptyFa, 0));
        Emit("atlas.sprite.idx0", EvalAtlas(soSprite, 0));
        Emit("atlas.sprite.glyph11", EvalAtlas(soSprite, 11));
        Emit("atlas.dummy.idx0", EvalAtlas(soDummy, 0));
        Emit("atlas.dummy.glyph88", EvalAtlas(soDummy, 88));
        Emit("atlas.missingProp.idx0", EvalAtlas(soEmptyObj, 0));
        Emit("atlas.nullSo.idx0", EvalAtlas(null, 0));

        // 6. TryGetMaterial
        string EvalMat(SerializedObject sObj, Texture2D tex, Material expectedMat)
        {
            return TryEval(() =>
            {
                object[] invokeArgs = { sObj, tex, null };
                bool ok = (bool)mTryMat.Invoke(null, invokeArgs);
                var m = invokeArgs[2] as Material;
                if (m == null) return $"{ok}|null";
                string shaderName = m.shader != null ? m.shader.name : "null";
                string mainTexName = m.mainTexture != null ? m.mainTexture.name : "null";
                return $"{ok}|same={ReferenceEquals(m, expectedMat)}|name={m.name}|shader={shaderName}|mainTex={mainTexName}|flags={m.hideFlags}";
            });
        }

        Emit("mat.fa.sameTex", EvalMat(so, tex0, mat0));
        Emit("mat.fa.otherAtlasTex", EvalMat(so, tex1, mat0));
        Emit("mat.fa.unrelatedTex", EvalMat(so, texOther, mat0));
        Emit("mat.fa.nullTex", EvalMat(so, null, mat0));
        Emit("mat.faNoMat.tex0", EvalMat(soEmptyFa, tex0, null));
        Emit("mat.faNoMat.nullTex", EvalMat(soEmptyFa, null, null));
        Emit("mat.sprite.tex0", EvalMat(soSprite, tex0, mat0));
        Emit("mat.dummy.tex0", EvalMat(soDummy, tex0, mat0));
        Emit("mat.missingProp.tex0", EvalMat(soEmptyObj, tex0, null));
        Emit("mat.nullSo.tex0", EvalMat(null, tex0, null));

        // 7. TryGetMaterial across render modes, shader properties, and repeated-call identity
        GlyphRenderMode[] modes =
        {
            GlyphRenderMode.DEFAULT,
            GlyphRenderMode.SMOOTH,
            GlyphRenderMode.SMOOTH_HINTED,
            GlyphRenderMode.RASTER,
            GlyphRenderMode.RASTER_HINTED,
            GlyphRenderMode.SDF,
            GlyphRenderMode.SDF8,
            GlyphRenderMode.SDF16,
            GlyphRenderMode.SDF32,
            GlyphRenderMode.SDFAA,
            GlyphRenderMode.SDFAA_HINTED,
            GlyphRenderMode.COLOR,
            GlyphRenderMode.COLOR_HINTED,
        };
        foreach (var mode in modes)
        {
            var mFa = ScriptableObject.CreateInstance<FontAsset>();
            var mSo = new SerializedObject(mFa);
            mSo.FindProperty("m_AtlasRenderMode").intValue = (int)mode;
            mSo.FindProperty("m_AtlasWidth").intValue = 128;
            mSo.FindProperty("m_AtlasHeight").intValue = 256;
            mSo.FindProperty("m_AtlasPadding").intValue = 7;
            mSo.ApplyModifiedPropertiesWithoutUndo();
            object[] args1 = { mSo, tex0, null };
            bool ok1 = (bool)mTryMat.Invoke(null, args1);
            var m1 = args1[2] as Material;
            object[] args2 = { mSo, tex1, null };
            bool ok2 = (bool)mTryMat.Invoke(null, args2);
            var m2 = args2[2] as Material;
            string props = "null";
            if (m1 != null)
            {
                string sh = m1.shader != null ? m1.shader.name : "null";
                string tw = m1.HasProperty("_TextureWidth") ? m1.GetFloat("_TextureWidth").ToString("R", CultureInfo.InvariantCulture) : "none";
                string th = m1.HasProperty("_TextureHeight") ? m1.GetFloat("_TextureHeight").ToString("R", CultureInfo.InvariantCulture) : "none";
                string gs = m1.HasProperty("_GradientScale") ? m1.GetFloat("_GradientScale").ToString("R", CultureInfo.InvariantCulture) : "none";
                string sr = m1.HasProperty("_ScaleRatioA") ? m1.GetFloat("_ScaleRatioA").ToString("R", CultureInfo.InvariantCulture) : "none";
                string pt = m1.HasProperty("_Padding") ? m1.GetFloat("_Padding").ToString("R", CultureInfo.InvariantCulture) : "none";
                string mt = m1.mainTexture != null ? m1.mainTexture.name : "null";
                props = $"sh={sh}|tw={tw}|th={th}|gs={gs}|sr={sr}|pad={pt}|mt={mt}|sameMat={ReferenceEquals(m1, m2)}";
            }
            Emit($"mat.mode.{mode}", $"{ok1}|{ok2}|{props}");
            if (m1 != null) Object.DestroyImmediate(m1);
            if (m2 != null && !ReferenceEquals(m1, m2)) Object.DestroyImmediate(m2);
            Object.DestroyImmediate(mFa);
        }

        // Verify _GradientScale vs m_AtlasPadding (0 and 11) and custom SO with m_AtlasRenderMode + m_AtlasPadding
        foreach (int pad in new[] { 0, 11 })
        {
            var pFa = ScriptableObject.CreateInstance<FontAsset>();
            var pSo = new SerializedObject(pFa);
            pSo.FindProperty("m_AtlasRenderMode").intValue = (int)GlyphRenderMode.SDFAA;
            pSo.FindProperty("m_AtlasPadding").intValue = pad;
            pSo.ApplyModifiedPropertiesWithoutUndo();
            object[] a = { pSo, tex0, null };
            bool ok = (bool)mTryMat.Invoke(null, a);
            var pm = a[2] as Material;
            string gs = pm != null && pm.HasProperty("_GradientScale") ? pm.GetFloat("_GradientScale").ToString("R", CultureInfo.InvariantCulture) : "none";
            Emit($"mat.sdf.pad{pad}", $"{ok}|gs={gs}");
            if (pm != null) Object.DestroyImmediate(pm);
            Object.DestroyImmediate(pFa);
        }
        var dMat = ScriptableObject.CreateInstance<DummyMaterialTarget>();
        var dMatSo = new SerializedObject(dMat);
        Emit("mat.customWithRenderMode", TryEval(() =>
        {
            object[] a = { dMatSo, tex0, null };
            bool ok = (bool)mTryMat.Invoke(null, a);
            var pm = a[2] as Material;
            string gs = pm != null && pm.HasProperty("_GradientScale") ? pm.GetFloat("_GradientScale").ToString("R", CultureInfo.InvariantCulture) : "none";
            string sh = pm != null && pm.shader != null ? pm.shader.name : "null";
            if (pm != null) Object.DestroyImmediate(pm);
            return $"{ok}|sh={sh}|gs={gs}";
        }));
        Object.DestroyImmediate(dMat);

        // High-bit uint m_Index control (> int.MaxValue)
        var faHigh = ScriptableObject.CreateInstance<FontAsset>();
        faHigh.glyphTable.Add(new Glyph(2147483649u, new GlyphMetrics(1f, 2f, 0f, 1f, 2f), new GlyphRect(1, 2, 3, 4), 1f, 0));
        var soHigh = new SerializedObject(faHigh);
        Emit("prop.proxy.highBitUint", TryEval(() => FmtProxy(proxyType, mGetProxy.Invoke(null, new object[] { soHigh.FindProperty("m_GlyphTable").GetArrayElementAtIndex(0) }))));
        Object.DestroyImmediate(faHigh);

        // TryGetMaterial color reset control on cached bitmap and color preview materials
        foreach (var (label, mode) in new[] { ("bitmap", GlyphRenderMode.SMOOTH), ("color", GlyphRenderMode.COLOR) })
        {
            var cFa = ScriptableObject.CreateInstance<FontAsset>();
            var cSo = new SerializedObject(cFa);
            cSo.FindProperty("m_AtlasRenderMode").intValue = (int)mode;
            cSo.ApplyModifiedPropertiesWithoutUndo();
            object[] a1 = { cSo, tex0, null };
            bool ok1 = (bool)mTryMat.Invoke(null, a1);
            var m1 = a1[2] as Material;
            m1.color = Color.red;
            object[] a2 = { cSo, tex1, null };
            bool ok2 = (bool)mTryMat.Invoke(null, a2);
            var m2 = a2[2] as Material;
            Emit($"mat.colorReset.{label}", $"{ok1}|{ok2}|same={ReferenceEquals(m1, m2)}|c={m2.color.r.ToString("R", CultureInfo.InvariantCulture)},{m2.color.g.ToString("R", CultureInfo.InvariantCulture)},{m2.color.b.ToString("R", CultureInfo.InvariantCulture)},{m2.color.a.ToString("R", CultureInfo.InvariantCulture)}");
            if (m1 != null) Object.DestroyImmediate(m1);
            if (m2 != null && !ReferenceEquals(m1, m2)) Object.DestroyImmediate(m2);
            Object.DestroyImmediate(cFa);
        }

        // TryGetMaterial non-enum raw bitmask controls (65536 = color bit without bitmap bit; 65552 = color+bitmap bits)
        foreach (var (label, rawMode) in new[] { ("colorBitOnly", 65536), ("colorAndBitmapBits", 65552) })
        {
            var rFa = ScriptableObject.CreateInstance<FontAsset>();
            var rSo = new SerializedObject(rFa);
            rSo.FindProperty("m_AtlasRenderMode").intValue = rawMode;
            rSo.FindProperty("m_AtlasPadding").intValue = 4;
            rSo.ApplyModifiedPropertiesWithoutUndo();
            object[] a = { rSo, tex0, null };
            bool ok = (bool)mTryMat.Invoke(null, a);
            var rm = a[2] as Material;
            string sh = rm != null && rm.shader != null ? rm.shader.name : "null";
            string gs = rm != null && rm.HasProperty("_GradientScale") ? rm.GetFloat("_GradientScale").ToString("R", CultureInfo.InvariantCulture) : "none";
            Emit($"mat.rawMode.{label}", $"{ok}|sh={sh}|gs={gs}");
            if (rm != null) Object.DestroyImmediate(rm);
            Object.DestroyImmediate(rFa);
        }

        // Cleanup
        mClear.Invoke(null, null);
        Object.DestroyImmediate(mat0);
        Object.DestroyImmediate(tex0);
        Object.DestroyImmediate(tex1);
        Object.DestroyImmediate(texOther);
        Object.DestroyImmediate(fa);
        Object.DestroyImmediate(fa2);
        Object.DestroyImmediate(faDup);
        Object.DestroyImmediate(faEmpty);
        Object.DestroyImmediate(sa);
        Object.DestroyImmediate(dummy);
        Object.DestroyImmediate(emptyObj);
    }
}
