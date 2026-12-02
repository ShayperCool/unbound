using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.Tilemaps;
using UnityEngine.UIElements;
#if UNITY_EDITOR
using UnityEditor;
#endif

public class TileEditorProbe : MonoBehaviour
{
    static bool s_Booted;
    bool m_Done;
    bool m_GuiReady;
    bool m_LayoutDone;
    bool m_RepaintDone;
    bool m_MouseDownDone;
    int m_GuiStage;
    Texture2D m_ClickTex;
    Sprite m_ClickSpr;
    Tile m_ClickTile;
    Editor m_ClickEd;
    int m_ClickShowCalls;
    UnityEngine.Object m_ClickShownObj;
    string m_OutDir;
    RenderTexture m_PanelRt;
    static readonly List<string> s_Rows = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (s_Booted) return;
        s_Booted = true;
        string outDir = Environment.GetEnvironmentVariable("TILE_EDITOR_OUT");
        if (string.IsNullOrEmpty(outDir)) return;
        var go = new GameObject("TileEditorProbeHost");
        DontDestroyOnLoad(go);
        var doc = go.AddComponent<UIDocument>();
        var settings = ScriptableObject.CreateInstance<PanelSettings>();
        settings.scaleMode = PanelScaleMode.ConstantPixelSize;
        settings.scale = 1f;
        doc.panelSettings = settings;
        var host = go.AddComponent<TileEditorProbe>();
        host.m_OutDir = outDir;
    }

    static void Row(string key, object value)
    {
        string text = value == null ? "<null>" : Convert.ToString(value, CultureInfo.InvariantCulture);
        s_Rows.Add("{\"k\":\"" + Esc(key) + "\",\"v\":\"" + Esc(text) + "\"}");
    }

    static string Esc(string s)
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
                    if (c < 0x20) sb.AppendFormat(CultureInfo.InvariantCulture, "\\u{0:x4}", (int)c);
                    else sb.Append(c);
                    break;
            }
        }
        return sb.ToString();
    }

    static string TryType(Func<string> f)
    {
        try { return f(); }
        catch (TargetInvocationException tie) when (tie.InnerException != null)
        {
            return "EX:" + tie.InnerException.GetType().Name;
        }
        catch (Exception e) { return "EX:" + e.GetType().Name; }
    }

    static string C32(Color32 c) => string.Format(CultureInfo.InvariantCulture, "{0},{1},{2},{3}", c.r, c.g, c.b, c.a);

    static Texture2D MakeQuadrants(int w, int h)
    {
        var tex = new Texture2D(w, h, TextureFormat.RGBA32, false, false);
        tex.filterMode = FilterMode.Point;
        int hw = w / 2, hh = h / 2;
        for (int y = 0; y < h; y++)
        {
            for (int x = 0; x < w; x++)
            {
                Color32 c = y < hh
                    ? (x < hw ? new Color32(255, 0, 0, 255) : new Color32(0, 255, 0, 255))
                    : (x < hw ? new Color32(0, 0, 255, 255) : new Color32(255, 255, 0, 255));
                tex.SetPixel(x, y, c);
            }
        }
        tex.Apply(false, false);
        return tex;
    }

    static string SampleQuadrants(Texture2D tex)
    {
        if (tex == null) return "<null>";
        int w = tex.width, h = tex.height;
        return string.Join("|",
            C32(tex.GetPixel(w / 4, h / 4)),
            C32(tex.GetPixel(3 * w / 4, h / 4)),
            C32(tex.GetPixel(w / 4, 3 * h / 4)),
            C32(tex.GetPixel(3 * w / 4, 3 * h / 4)));
    }

#if UNITY_EDITOR
    static readonly List<string> s_Logs = new List<string>();
    static void CaptureLog(string condition, string stackTrace, LogType type) => s_Logs.Add($"{type}:{condition}");
    static string CaptureLogs(Action action)
    {
        s_Logs.Clear();
        Application.logMessageReceived += CaptureLog;
        try { action(); }
        finally { Application.logMessageReceived -= CaptureLog; }
        return s_Logs.Count == 0 ? "<none>" : string.Join(" | ", s_Logs);
    }

    void RunNonGui()
    {
        try
        {
            RecordEditorResolutionAndTargetless();
            RecordTileBaseEditorPreview();
            RecordTileEditorOnEnableAndPreview();
        }
        catch (Exception e)
        {
            Row("run.nonGuiException", e.GetType().FullName + ":" + e.Message);
            Finish();
        }
    }

    static void RecordEditorResolutionAndTargetless()
    {
        var tile = ScriptableObject.CreateInstance<Tile>();
        var tile2 = ScriptableObject.CreateInstance<Tile>();
        var custom1 = ScriptableObject.CreateInstance<ProbeCustomTile>();
        var custom2 = ScriptableObject.CreateInstance<ProbeCustomTile>();

        Editor edTile = null, edTileMulti = null, edCustom = null, edCustomMulti = null;
        TileBaseEditor targetlessBase = null;
        TileEditor targetlessTile = null;
        try
        {
            edTile = Editor.CreateEditor(tile);
            edTileMulti = Editor.CreateEditor(new UnityEngine.Object[] { tile, tile2 });
            edCustom = Editor.CreateEditor(custom1);
            edCustomMulti = Editor.CreateEditor(new UnityEngine.Object[] { custom1, custom2 });

            Row("res.tile.single", edTile != null ? edTile.GetType().FullName : "<null>");
            Row("res.tile.multi", edTileMulti != null ? edTileMulti.GetType().FullName : "<null>");
            Row("res.custom.single", edCustom != null ? edCustom.GetType().FullName : "<null>");
            Row("res.custom.multi", edCustomMulti != null ? edCustomMulti.GetType().FullName : "<null>");

            Row("attr.tileBase.canMulti", Attribute.IsDefined(typeof(TileBaseEditor), typeof(CanEditMultipleObjects), false));
            Row("attr.tile.canMulti", Attribute.IsDefined(typeof(TileEditor), typeof(CanEditMultipleObjects), false));
            Row("attr.tile.isSubOfBase", typeof(TileBaseEditor).IsAssignableFrom(typeof(TileEditor)));

            string baseCreateLogs = CaptureLogs(() => targetlessBase = ScriptableObject.CreateInstance<TileBaseEditor>());
            Row("targetless.base.nonNull", targetlessBase != null);
            Row("targetless.base.logs", baseCreateLogs);
            Row("targetless.base.rsp", TryType(() =>
            {
                var t = targetlessBase.RenderStaticPreview("", null, 32, 32);
                if (t != null) DestroyImmediate(t);
                return t == null ? "<null>" : "nonnull";
            }));
            Row("targetless.base.leakedPreview", GameObject.Find("Preview") != null);

            string tileCreateLogs = CaptureLogs(() => targetlessTile = ScriptableObject.CreateInstance<TileEditor>());
            Row("targetless.tile.nonNull", targetlessTile != null);
            Row("targetless.tile.logs", tileCreateLogs);
            Row("targetless.tile.rsp", TryType(() =>
            {
                var t = targetlessTile.RenderStaticPreview("", null, 32, 32);
                if (t != null) DestroyImmediate(t);
                return t == null ? "<null>" : "nonnull";
            }));
            Row("targetless.tile.leakedPreview", GameObject.Find("Preview") != null);
        }
        finally
        {
            if (targetlessBase != null) DestroyImmediate(targetlessBase);
            if (targetlessTile != null) DestroyImmediate(targetlessTile);
            if (edTile != null) DestroyImmediate(edTile);
            if (edTileMulti != null) DestroyImmediate(edTileMulti);
            if (edCustom != null) DestroyImmediate(edCustom);
            if (edCustomMulti != null) DestroyImmediate(edCustomMulti);
            DestroyImmediate(tile);
            DestroyImmediate(tile2);
            DestroyImmediate(custom1);
            DestroyImmediate(custom2);
        }
    }

    static void RecordTileBaseEditorPreview()
    {
        var tex = MakeQuadrants(16, 16);
        var spr = Sprite.Create(tex, new Rect(0, 0, 16, 16), new Vector2(0.5f, 0.5f), 16f);
        var custom = ScriptableObject.CreateInstance<ProbeCustomTile>();
        var ed = Editor.CreateEditor(custom);
        try
        {
            // 1. Custom tile returning sprite + tint + identity transform
            custom.SpriteToReturn = spr;
            custom.ColorToReturn = new Color(1f, 0.5f, 0.5f, 1f);
            custom.TransformToReturn = Matrix4x4.identity;
            custom.ThrowInGetTileData = false;
            custom.ObservedInfo = null;
            var prev = ed.RenderStaticPreview("", null, 32, 32);
            Row("tbe.valid.observed", custom.ObservedInfo);
            Row("tbe.valid.meta", prev == null ? "<null>" : $"{prev.width}x{prev.height}:{prev.format}");
            Row("tbe.valid.pixels", SampleQuadrants(prev));
            Row("tbe.valid.leakedPreview", GameObject.Find("Preview") != null);
            if (prev != null) DestroyImmediate(prev);

            // 2. Custom tile returning null sprite
            custom.SpriteToReturn = null;
            custom.ObservedInfo = null;
            var prevNull = ed.RenderStaticPreview("", null, 32, 32);
            Row("tbe.nullSprite.isNull", prevNull == null);
            Row("tbe.nullSprite.calledGetTileData", custom.ObservedInfo != null);
            Row("tbe.nullSprite.leakedPreview", GameObject.Find("Preview") != null);
            if (prevNull != null) DestroyImmediate(prevNull);

            // 3. Custom tile throwing inside GetTileData -> temporary Preview GO still cleaned up
            custom.ThrowInGetTileData = true;
            Row("tbe.throw.result", TryType(() =>
            {
                var t = ed.RenderStaticPreview("", null, 32, 32);
                if (t != null) DestroyImmediate(t);
                return "noex";
            }));
            Row("tbe.throw.leakedPreview", GameObject.Find("Preview") != null);
        }
        finally
        {
            DestroyImmediate(ed);
            DestroyImmediate(custom);
            DestroyImmediate(spr);
            DestroyImmediate(tex);
        }
    }

    static void RecordTileEditorOnEnableAndPreview()
    {
        var tex = MakeQuadrants(16, 16);
        var spr = Sprite.Create(tex, new Rect(0, 0, 16, 16), new Vector2(0.5f, 0.5f), 16f);
        var tile = ScriptableObject.CreateInstance<Tile>();
        tile.sprite = spr;
        tile.color = new Color(0.5f, 1f, 0.5f, 1f);
        tile.transform = Matrix4x4.TRS(new Vector3(0.25f, -0.5f, 0f), Quaternion.identity, Vector3.one);
        tile.flags = TileFlags.LockColor | TileFlags.LockTransform;
        tile.colliderType = Tile.ColliderType.Grid;

        var ed = Editor.CreateEditor(tile);
        var tileNoSprite = ScriptableObject.CreateInstance<Tile>();
        var edNoSprite = Editor.CreateEditor(tileNoSprite);
        try
        {
            // Verify SerializedProperty fields cached by internal OnEnable
            var flags = BindingFlags.Instance | BindingFlags.NonPublic;
            foreach (var fname in new[] { "m_Color", "m_ColliderType", "m_Sprite", "m_InstancedGameObject", "m_Flags", "m_Transform" })
            {
                var fi = typeof(TileEditor).GetField(fname, flags);
                var sp = fi?.GetValue(ed) as SerializedProperty;
                Row("te.onEnable." + fname, sp != null ? sp.propertyPath : "<null>");
            }

            // RenderStaticPreview with sprite + tint + transform
            var prev = ed.RenderStaticPreview("", null, 32, 32);
            Row("te.rsp.meta", prev == null ? "<null>" : $"{prev.width}x{prev.height}:{prev.format}");
            Row("te.rsp.pixels", SampleQuadrants(prev));
            Row("te.rsp.leakedPreview", GameObject.Find("Preview") != null);
            if (prev != null) DestroyImmediate(prev);

            // RenderStaticPreview with null sprite
            var prevNull = edNoSprite.RenderStaticPreview("", null, 32, 32);
            Row("te.rspNull.isNull", prevNull == null);
            if (prevNull != null) DestroyImmediate(prevNull);
        }
        finally
        {
            DestroyImmediate(edNoSprite);
            DestroyImmediate(tileNoSprite);
            DestroyImmediate(ed);
            DestroyImmediate(tile);
            DestroyImmediate(spr);
            DestroyImmediate(tex);
        }
    }

    IEnumerator Start()
    {
        if (m_Done || string.IsNullOrEmpty(m_OutDir)) yield break;
        m_PanelRt = new RenderTexture(320, 480, 16, RenderTextureFormat.ARGB32) { name = "PanelRT" };
        m_PanelRt.Create();
        var doc = GetComponent<UIDocument>();
        doc.panelSettings.targetTexture = m_PanelRt;
        var container = new IMGUIContainer(RunInsideGui);
        container.style.position = Position.Absolute;
        container.style.left = 0;
        container.style.top = 0;
        container.style.width = 320;
        container.style.height = 480;
        doc.rootVisualElement.Add(container);

        yield return null;
        yield return null;

        RunNonGui();
        if (m_Done) yield break;
        m_GuiReady = true;

        yield return null;
        yield return null;

        // Stage 0: Layout + MouseDown on RecordTileEditorGui inside IMGUIContainer.
        SendMouseDown(container, new Vector2(10, 10));
        yield return null;

        // Stage 1: Repaint on RecordTileEditorGui inside IMGUIContainer (covers DoTilePreview
        // textField border + DrawTextureTransparent).
        m_GuiStage = 1;
        SendMouseDown(container, new Vector2(10, 10));
        yield return null;

        // Stage 2-3: Click the "Sprite Editor" button inside TileEditor.OnInspectorGUI() with a
        // real non-null sprite, verifying Selection.activeObject and ShowSpriteEditorWindow().
        var suwType = typeof(Editor).Assembly.GetType("UnityEditor.SpriteUtilityWindow");
        var setShowWithObj = suwType?.GetMethod("SetShowSpriteEditorWindowWithObject", BindingFlags.Static | BindingFlags.NonPublic);
        var prevSel = Selection.activeObject;
        m_ClickTex = MakeQuadrants(16, 16);
        m_ClickSpr = Sprite.Create(m_ClickTex, new Rect(0, 0, 16, 16), new Vector2(0.5f, 0.5f), 16f);
        m_ClickTile = ScriptableObject.CreateInstance<Tile>();
        m_ClickTile.sprite = m_ClickSpr;
        m_ClickTile.color = Color.white;
        m_ClickEd = Editor.CreateEditor(m_ClickTile);
        m_ClickShowCalls = 0;
        m_ClickShownObj = null;
        Selection.activeObject = null;
        Func<UnityEngine.Object, bool> hook = obj =>
        {
            m_ClickShowCalls++;
            m_ClickShownObj = obj;
            return true;
        };
        setShowWithObj?.Invoke(null, new object[] { hook });

        // "Sprite Editor" button is right-aligned directly below DoTilePreview (32px) + Sprite field (~18px).
        var btnPos = new Vector2(280f, 62f);
        m_GuiStage = 2;
        SendMouseDown(container, btnPos);
        m_GuiStage = 3;
        SendMouseDown(container, btnPos);
        yield return null;

        m_GuiStage = 4;
        Row("gui.click.spriteBtn.showCalls", m_ClickShowCalls);
        Row("gui.click.spriteBtn.shownObjMatchesSprite", ReferenceEquals(m_ClickShownObj, m_ClickSpr));
        Row("gui.click.spriteBtn.selectionMatchesSprite", ReferenceEquals(Selection.activeObject, m_ClickSpr));
        Selection.activeObject = prevSel;
        if (m_ClickEd != null) DestroyImmediate(m_ClickEd);
        if (m_ClickTile != null) DestroyImmediate(m_ClickTile);
        if (m_ClickSpr != null) DestroyImmediate(m_ClickSpr);
        if (m_ClickTex != null) DestroyImmediate(m_ClickTex);
        m_ClickEd = null;
        m_ClickTile = null;
        m_ClickSpr = null;
        m_ClickTex = null;

        yield return null;
        Finish();
    }

    static void SendMouseDown(IMGUIContainer container, Vector2 pos)
    {
        using (var evt = MouseDownEvent.GetPooled(new Event { type = EventType.MouseDown, mousePosition = pos, button = 0, clickCount = 1 }))
        {
            evt.target = container;
            container.SendEvent(evt);
        }
    }

    void RunInsideGui()
    {
        if (m_Done || !m_GuiReady) return;
        try
        {
            var origEv = Event.current;
            if (origEv == null) return;

            if (m_GuiStage == 0)
            {
                if (origEv.type == EventType.Layout)
                {
                    if (m_LayoutDone) return;
                    m_LayoutDone = true;
                    RecordTileEditorGui("gui.layout.");
                }
                else if (origEv.type == EventType.MouseDown)
                {
                    if (m_MouseDownDone) return;
                    m_MouseDownDone = true;
                    RecordTileEditorGui("gui.mouseDown.");
                }
                return;
            }

            if (m_GuiStage == 1)
            {
                if (origEv.type == EventType.Layout)
                {
                    RecordTilePreviewRepaint(null);
                    return;
                }
                if (m_RepaintDone) return;
                m_RepaintDone = true;
                var prev = Event.current;
                Event.current = new Event { type = EventType.Repaint };
                try { RecordTilePreviewRepaint("gui.repaint."); }
                finally { Event.current = prev; }
                return;
            }

            if ((m_GuiStage == 2 || m_GuiStage == 3) && m_ClickEd != null)
            {
                if (origEv.type == EventType.Layout)
                {
                    EditorGUILayout.BeginVertical();
                    m_ClickEd.OnInspectorGUI();
                    EditorGUILayout.EndVertical();
                    return;
                }
                var prev = Event.current;
                Event.current = new Event
                {
                    type = m_GuiStage == 2 ? EventType.MouseDown : EventType.MouseUp,
                    mousePosition = new Vector2(280f, 62f),
                    button = 0,
                    clickCount = 1,
                };
                try
                {
                    EditorGUILayout.BeginVertical();
                    m_ClickEd.OnInspectorGUI();
                    EditorGUILayout.EndVertical();
                }
                finally { Event.current = prev; }
                return;
            }
        }
        catch (Exception e)
        {
            Row("run.guiException", e.GetType().FullName + ":" + e.Message);
            Finish();
        }
    }

    static void RecordTilePreviewRepaint(string pfx)
    {
        void Emit(string suffix, object value)
        {
            if (pfx != null) Row(pfx + suffix, value);
        }
        var mDoPreview = typeof(TileEditor).GetMethod("DoTilePreview", BindingFlags.Static | BindingFlags.NonPublic);
        var tex = MakeQuadrants(16, 16);
        var spr = Sprite.Create(tex, new Rect(0, 0, 16, 16), new Vector2(0.5f, 0.5f), 16f);
        try
        {
            Rect rNull = default;
            string logsNull = CaptureLogs(() =>
            {
                rNull = EditorGUILayout.BeginVertical();
                mDoPreview.Invoke(null, new object[] { null, Color.white, Matrix4x4.identity });
                EditorGUILayout.EndVertical();
            });
            Emit("preview.null.logs", logsNull);
            Emit("preview.null.hasHeight", rNull.height > 0f);

            Rect rSpr = default;
            string logsSpr = CaptureLogs(() =>
            {
                rSpr = EditorGUILayout.BeginVertical();
                mDoPreview.Invoke(null, new object[] { spr, Color.white, Matrix4x4.identity });
                EditorGUILayout.EndVertical();
            });
            Emit("preview.spr.logs", logsSpr);
            Emit("preview.spr.ge32", rSpr.height >= 32f);
        }
        finally
        {
            DestroyImmediate(spr);
            DestroyImmediate(tex);
        }
    }

    static void RecordTileEditorGui(string pfx)
    {
        void Emit(string suffix, object value)
        {
            if (pfx != null) Row(pfx + suffix, value);
        }
        var mDoPreview = typeof(TileEditor).GetMethod("DoTilePreview", BindingFlags.Static | BindingFlags.NonPublic);
        var mTransform = typeof(TileEditor).GetMethod("TransformMatrixOnGUI", BindingFlags.Static | BindingFlags.NonPublic);

        var tex = MakeQuadrants(16, 16);
        var spr = Sprite.Create(tex, new Rect(0, 0, 16, 16), new Vector2(0.5f, 0.5f), 16f);
        var tileWithSprite = ScriptableObject.CreateInstance<Tile>();
        tileWithSprite.sprite = spr;
        tileWithSprite.color = Color.white;
        tileWithSprite.flags = TileFlags.LockTransform;
        tileWithSprite.transform = Matrix4x4.TRS(new Vector3(1.23456f, -2.34567f, 3.45678f), Quaternion.Euler(15f, 30f, 45f), new Vector3(2f, 1.5f, 0.5f));

        var tileLocked = ScriptableObject.CreateInstance<Tile>();
        tileLocked.sprite = spr;
        tileLocked.flags = TileFlags.LockColor;

        var tileNoSprite = ScriptableObject.CreateInstance<Tile>();
        tileNoSprite.flags = TileFlags.LockTransform;

        var edWith = Editor.CreateEditor(tileWithSprite);
        var edLocked = Editor.CreateEditor(tileLocked);
        var edNoSprite = Editor.CreateEditor(tileNoSprite);
        var edMulti = Editor.CreateEditor(new UnityEngine.Object[] { tileWithSprite, tileLocked });

        try
        {
            // 1. DoTilePreview(null) vs DoTilePreview(sprite)
            Rect rNull = default;
            string logsNull = CaptureLogs(() =>
            {
                rNull = EditorGUILayout.BeginVertical();
                mDoPreview.Invoke(null, new object[] { null, Color.white, Matrix4x4.identity });
                EditorGUILayout.EndVertical();
            });
            Emit("preview.null.logs", logsNull);
            Emit("preview.null.hasHeight", rNull.height > 0f);

            Rect rSpr = default;
            string logsSpr = CaptureLogs(() =>
            {
                rSpr = EditorGUILayout.BeginVertical();
                mDoPreview.Invoke(null, new object[] { spr, Color.white, Matrix4x4.identity });
                EditorGUILayout.EndVertical();
            });
            Emit("preview.spr.logs", logsSpr);
            Emit("preview.spr.ge32", rSpr.height >= 32f);

            // 2. TransformMatrixOnGUI: valid TRS (unchanged when no GUI edit)
            var validIn = Matrix4x4.TRS(new Vector3(1.23456f, -2.34567f, 3.45678f), Quaternion.Euler(15f, 30f, 45f), new Vector3(2f, 1.5f, 0.5f));
            Matrix4x4 validOut = default;
            Rect rValid = default;
            string logsValid = CaptureLogs(() =>
            {
                rValid = EditorGUILayout.BeginVertical();
                validOut = (Matrix4x4)mTransform.Invoke(null, new object[] { validIn });
                EditorGUILayout.EndVertical();
            });
            Emit("xform.valid.logs", logsValid);
            Emit("xform.valid.unchanged", validOut == validIn);
            Emit("xform.valid.hasHeight", rValid.height > 0f);

            // 3. TransformMatrixOnGUI: invalid TRS (zero matrix and sheared matrix)
            var zeroIn = Matrix4x4.zero;
            Matrix4x4 zeroOut = default;
            Rect rZero = default;
            string logsZero = CaptureLogs(() =>
            {
                rZero = EditorGUILayout.BeginVertical();
                zeroOut = (Matrix4x4)mTransform.Invoke(null, new object[] { zeroIn });
                EditorGUILayout.EndVertical();
            });
            Emit("xform.zero.validTrs", zeroIn.ValidTRS());
            Emit("xform.zero.logs", logsZero);
            Emit("xform.zero.unchanged", zeroOut == zeroIn);
            Emit("xform.zero.hasHeight", rZero.height > 0f);

            var projIn = Matrix4x4.Perspective(60f, 1f, 0.1f, 10f);
            Matrix4x4 projOut = default;
            string logsProj = CaptureLogs(() =>
            {
                EditorGUILayout.BeginVertical();
                projOut = (Matrix4x4)mTransform.Invoke(null, new object[] { projIn });
                EditorGUILayout.EndVertical();
            });
            Emit("xform.proj.validTrs", projIn.ValidTRS());
            Emit("xform.proj.logs", logsProj);
            Emit("xform.proj.unchanged", projOut == projIn);

            // 4. TileEditor.OnInspectorGUI: with sprite + LockTransform, with sprite + LockColor, without sprite, multi-object
            Rect rInspWith = default;
            var beforeMat = tileWithSprite.transform;
            string logsInspWith = CaptureLogs(() =>
            {
                rInspWith = EditorGUILayout.BeginVertical();
                edWith.OnInspectorGUI();
                EditorGUILayout.EndVertical();
            });
            Emit("insp.withSprite.logs", logsInspWith);
            Emit("insp.withSprite.hasHeight", rInspWith.height > 0f);
            Emit("insp.withSprite.xformUnchanged", tileWithSprite.transform == beforeMat);

            Rect rInspLocked = default;
            string logsInspLocked = CaptureLogs(() =>
            {
                rInspLocked = EditorGUILayout.BeginVertical();
                edLocked.OnInspectorGUI();
                EditorGUILayout.EndVertical();
            });
            Emit("insp.locked.logs", logsInspLocked);
            Emit("insp.locked.hasHeight", rInspLocked.height > 0f);

            Rect rInspNoSprite = default;
            string logsInspNoSprite = CaptureLogs(() =>
            {
                rInspNoSprite = EditorGUILayout.BeginVertical();
                edNoSprite.OnInspectorGUI();
                EditorGUILayout.EndVertical();
            });
            Emit("insp.noSprite.logs", logsInspNoSprite);
            Emit("insp.noSprite.shorterThanWithSprite", rInspNoSprite.height > 0f && rInspNoSprite.height < rInspWith.height);

            Rect rInspMulti = default;
            string logsInspMulti = CaptureLogs(() =>
            {
                rInspMulti = EditorGUILayout.BeginVertical();
                edMulti.OnInspectorGUI();
                EditorGUILayout.EndVertical();
            });
            Emit("insp.multi.logs", logsInspMulti);
            Emit("insp.multi.hasHeight", rInspMulti.height > 0f);
        }
        finally
        {
            DestroyImmediate(edMulti);
            DestroyImmediate(edNoSprite);
            DestroyImmediate(edLocked);
            DestroyImmediate(edWith);
            DestroyImmediate(tileNoSprite);
            DestroyImmediate(tileLocked);
            DestroyImmediate(tileWithSprite);
            DestroyImmediate(spr);
            DestroyImmediate(tex);
        }
    }

    void Finish()
    {
        if (m_Done) return;
        m_Done = true;
        if (m_PanelRt != null)
        {
            m_PanelRt.Release();
            DestroyImmediate(m_PanelRt);
            m_PanelRt = null;
        }
        s_Rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(m_OutDir);
        File.WriteAllText(Path.Combine(m_OutDir, "values.jsonl"), string.Join("\n", s_Rows) + "\n");
        if (Application.isBatchMode) EditorApplication.Exit(0);
        else Application.Quit(0);
    }
#endif
}

public class ProbeCustomTile : TileBase
{
    public Sprite SpriteToReturn;
    public Color ColorToReturn = Color.white;
    public Matrix4x4 TransformToReturn = Matrix4x4.identity;
    public bool ThrowInGetTileData;
    public string ObservedInfo;

    public override void GetTileData(Vector3Int position, ITilemap tilemap, ref TileData tileData)
    {
        var tm = tilemap.GetComponent<Tilemap>();
        ObservedInfo = string.Format(
            CultureInfo.InvariantCulture,
            "pos={0} go={1} grid={2} rend={3} initSpr={4} initCol=({5:0.##},{6:0.##},{7:0.##},{8:0.##}) initValidTrs={9}",
            position,
            tm != null ? tm.gameObject.name : "<null>",
            tm != null && tm.GetComponent<Grid>() != null,
            tm != null && tm.GetComponent<TilemapRenderer>() != null,
            tileData.sprite == null,
            tileData.color.r, tileData.color.g, tileData.color.b, tileData.color.a,
            tileData.transform.ValidTRS());
        if (ThrowInGetTileData)
            throw new InvalidOperationException("probe-boom");
        tileData.sprite = SpriteToReturn;
        tileData.color = ColorToReturn;
        tileData.transform = TransformToReturn;
    }
}
