using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.TextCore.LowLevel;
using UnityEngine.TextCore.Text;
using UnityEngine.UIElements;
using TextElement = UnityEngine.UIElements.TextElement;

/// <summary>
/// UI Toolkit text-shadow blur, offset, atlas-padding, clipping, control, opacity, multiline,
/// rich-text, and settings-retention parity cases on a runtime panel rendered at scale 1 and 1.25.
/// </summary>
public static class TextShadowClipProbe
{
    static string Output => Environment.GetEnvironmentVariable("UITK_SHADOW_CLIP_OUT");
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    public const int Columns = 4, CellWidth = 160, CellHeight = 96;

    static TextShadow Shadow(float x, float y, float blur, Color color) =>
        new TextShadow { offset = new Vector2(x, y), blurRadius = blur, color = color };

    public static void Run(UIDocument document, RenderTexture target)
    {
        Directory.CreateDirectory(Output);
        var root = document.rootVisualElement;
        var sheets = new List<StyleSheet>();
        for (int i = 0; i < root.styleSheets.count; i++) sheets.Add(root.styleSheets[i]);
        root.Clear();
        foreach (var s in sheets) root.styleSheets.Add(s);

        Font ttf = Resources.Load<Font>("Sans");
        FontAsset faPad5 = FontAsset.CreateFontAsset(ttf, 90, 5, GlyphRenderMode.SDFAA, 512, 512);
        FontAsset faPad18 = FontAsset.CreateFontAsset(ttf, 90, 18, GlyphRenderMode.SDFAA, 1024, 1024);

        var items = new List<(string name, TextElement te)>();

        VisualElement Cell(int idx, string name)
        {
            var cell = new VisualElement { name = name };
            cell.style.position = Position.Absolute;
            cell.style.left = 2 + (idx % Columns) * CellWidth;
            cell.style.top = 2 + (idx / Columns) * CellHeight;
            cell.style.width = CellWidth - 4;
            cell.style.height = CellHeight - 4;
            cell.style.backgroundColor = new Color(0.55f, 0.65f, 0.45f, 1f);
            root.Add(cell);
            return cell;
        }

        Label AddLabel(VisualElement cell, string name, string text, float fontSize, float left = 14f, float top = 20f, FontAsset fa = null)
        {
            var l = new Label(text) { name = name + "-label" };
            l.style.position = Position.Absolute;
            l.style.left = left;
            l.style.top = top;
            l.style.fontSize = fontSize;
            l.style.color = Color.white;
            if (fa != null) l.style.unityFontDefinition = FontDefinition.FromSDFFont(fa);
            cell.Add(l);
            items.Add((name, l));
            return l;
        }

        // Row 0: USS blur-radius sweep (0, 4, 12, 24px with zero offset)
        AddLabel(Cell(0, "uss-blur0"), "uss-blur0", "Ag", 32f).AddToClassList("ts-blur0");
        AddLabel(Cell(1, "uss-blur4"), "uss-blur4", "Ag", 32f).AddToClassList("ts-blur4");
        AddLabel(Cell(2, "uss-blur12"), "uss-blur12", "Ag", 32f).AddToClassList("ts-blur12");
        AddLabel(Cell(3, "uss-blur24"), "uss-blur24", "Ag", 32f).AddToClassList("ts-blur24");

        // Row 1: large positive/negative X/Y offsets, outline + shadow, Button & TextElement
        AddLabel(Cell(4, "uss-off-pos"), "uss-off-pos", "Ag", 32f).AddToClassList("ts-off-pos");
        AddLabel(Cell(5, "uss-off-neg"), "uss-off-neg", "Ag", 32f).AddToClassList("ts-off-neg");
        AddLabel(Cell(6, "uss-outline-shadow"), "uss-outline-shadow", "Ag", 32f).AddToClassList("ts-outline-shadow");
        {
            var c = Cell(7, "button-textel");
            var b = new Button { text = "Ag", name = "button-btn" };
            b.style.position = Position.Absolute;
            b.style.left = 8; b.style.top = 20; b.style.fontSize = 24;
            b.style.color = Color.white; b.style.backgroundColor = new Color(0.25f, 0.35f, 0.45f, 1f);
            b.AddToClassList("ts-blur12");
            c.Add(b);
            items.Add(("button-btn", b));

            var te = new TextElement { text = "Ag", name = "textel-te" };
            te.style.position = Position.Absolute;
            te.style.left = 88; te.style.top = 22; te.style.fontSize = 28; te.style.color = Color.white;
            te.AddToClassList("ts-blur12");
            c.Add(te);
            items.Add(("textel-te", te));
        }

        // Row 2: varying font sizes and SDF atlas-padding controls (5 vs 18 texels)
        {
            var l = AddLabel(Cell(8, "size-small-14"), "size-small-14", "Shadow Ag", 14f, 10f, 32f);
            l.style.textShadow = Shadow(2f, 2f, 12f, Color.black);
        }
        {
            var l = AddLabel(Cell(9, "size-large-64"), "size-large-64", "Ag", 64f, 14f, 4f);
            l.style.textShadow = Shadow(0f, 0f, 12f, Color.black);
        }
        {
            var l = AddLabel(Cell(10, "ttf-pad5-blur12"), "ttf-pad5-blur12", "Ag", 44f, 14f, 14f, faPad5);
            l.style.textShadow = Shadow(4f, 4f, 12f, Color.black);
        }
        {
            var l = AddLabel(Cell(11, "ttf-pad18-blur24"), "ttf-pad18-blur24", "Ag", 44f, 14f, 14f, faPad18);
            l.style.textShadow = Shadow(8f, 8f, 24f, Color.black);
        }

        // Row 3: overflow: visible vs overflow: hidden controls, rounded container clip, opacity & color alpha
        {
            var l = AddLabel(Cell(12, "overflow-visible"), "overflow-visible", "Ag", 42f, 20f, 20f);
            l.style.width = 44; l.style.height = 34;
            l.style.overflow = Overflow.Visible;
            l.style.backgroundColor = new Color(0.35f, 0.45f, 0.35f, 1f);
            l.style.textShadow = Shadow(6f, 6f, 16f, Color.black);
        }
        {
            var l = AddLabel(Cell(13, "overflow-hidden"), "overflow-hidden", "Ag", 42f, 20f, 20f);
            l.style.width = 44; l.style.height = 34;
            l.style.overflow = Overflow.Hidden;
            l.style.backgroundColor = new Color(0.35f, 0.45f, 0.35f, 1f);
            l.style.textShadow = Shadow(6f, 6f, 16f, Color.black);
        }
        {
            var c = Cell(14, "clip-round-parent");
            var box = new VisualElement();
            box.style.position = Position.Absolute;
            box.style.left = 14; box.style.top = 12; box.style.width = 96; box.style.height = 64;
            box.style.backgroundColor = new Color(0.35f, 0.45f, 0.35f, 1f);
            box.AddToClassList("ts-clip-round");
            var l = new Label("Agjpqy") { name = "clip-round-label" };
            l.style.fontSize = 34; l.style.color = Color.white;
            l.style.textShadow = Shadow(6f, 6f, 12f, Color.black);
            box.Add(l);
            c.Add(box);
            items.Add(("clip-round-parent", l));
        }
        {
            var c = Cell(15, "opacity-and-alpha");
            var lo = AddLabel(c, "opacity-half", "Ag", 30f, 8f, 24f);
            lo.style.opacity = 0.5f;
            lo.style.textShadow = Shadow(4f, 4f, 12f, Color.black);

            var la = AddLabel(c, "color-alpha", "Ag", 30f, 78f, 24f);
            la.style.color = new Color(1f, 1f, 1f, 0.5f);
            la.style.textShadow = Shadow(4f, 4f, 12f, Color.black);
        }

        // Row 4: multiline ascenders/descenders, rich-text multicolor, retained settings on removal, detach reset + DynamicColor
        {
            var l = AddLabel(Cell(16, "multiline-glyphs"), "multiline-glyphs", "Agjpqy\nÉgÇ|", 22f, 10f, 8f);
            l.style.textShadow = Shadow(3f, 3f, 12f, Color.black);
        }
        {
            var l = AddLabel(Cell(17, "richtext-color"), "richtext-color", "<b><color=#ff3333>A</color></b><i><color=#33ff33>g</color></i>", 38f, 14f, 16f);
            l.enableRichText = true;
            l.style.textShadow = Shadow(4f, 4f, 12f, Color.black);
        }
        var dynRemove = AddLabel(Cell(18, "dyn-remove"), "dyn-remove", "Ag", 36f, 14f, 18f);
        dynRemove.style.textShadow = Shadow(6f, 6f, 12f, Color.red);

        var detachCell = Cell(19, "detach-and-dyncolor");
        var detachReset = AddLabel(detachCell, "detach-reset", "Ag", 32f, 8f, 22f);
        detachReset.style.textShadow = Shadow(6f, 6f, 12f, Color.red);
        var dynColor = AddLabel(detachCell, "dyncolor-only", "Ag", 32f, 78f, 22f);
        dynColor.usageHints = UsageHints.DynamicColor;
        dynColor.style.color = new Color(1f, 1f, 1f, 0.5f);
        dynColor.style.textShadow = Shadow(0f, 0f, 0f, Color.red);

        // First render allocates TextCore settings on dynRemove and detachReset.
        document.panelSettings.scale = 1f;
        Update(); Update();
        Render(target, null);

        // Now clear offset and blur while leaving a red shadow colour under a 50% white face:
        // dynRemove stays attached (retains its settings slot); detachReset detaches and re-attaches (resets).
        dynRemove.style.textShadow = Shadow(0f, 0f, 0f, Color.red);
        dynRemove.style.color = new Color(1f, 1f, 1f, 0.5f);

        detachReset.RemoveFromHierarchy();
        detachReset.style.textShadow = Shadow(0f, 0f, 0f, Color.red);
        detachReset.style.color = new Color(1f, 1f, 1f, 0.5f);
        detachCell.Add(detachReset);

        foreach (float scale in new[] { 1f, 1.25f })
        {
            document.panelSettings.scale = scale;
            Update(); Update();
            Render(target, Path.Combine(Output, "clip-" + (scale == 1 ? "1" : "1.25") + ".png"));
        }

        var sb = new StringBuilder();
        foreach (var (name, te) in items)
        {
            var r = te.resolvedStyle;
            sb.Append("{\"case\":\"").Append(name)
              .Append("\",\"outline\":[").Append(F(r.unityTextOutlineWidth)).Append(',').Append(C(r.unityTextOutlineColor))
              .Append("],\"layout\":[").Append(F(te.layout.x)).Append(',').Append(F(te.layout.y)).Append(',')
              .Append(F(te.layout.width)).Append(',').Append(F(te.layout.height)).Append("]}\n");
        }
        File.WriteAllText(Path.Combine(Output, "clip.jsonl"), sb.ToString());
    }

    static string F(float v) => v.ToString("R", Inv);
    static string C(Color c) => "[" + F(c.r) + "," + F(c.g) + "," + F(c.b) + "," + F(c.a) + "]";

    static void Update()
    {
        var t = typeof(VisualElement).Assembly.GetType("UnityEngine.UIElements.UIElementsRuntimeUtility");
        t.GetMethod("UpdatePanels", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic).Invoke(null, null);
    }

    static void Render(RenderTexture target, string path)
    {
        var t = typeof(VisualElement).Assembly.GetType("UnityEngine.UIElements.UIElementsRuntimeUtility");
        t.GetMethod("RepaintPanels", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic).Invoke(null, new object[] { false });
        t.GetMethod("RenderOffscreenPanels", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic).Invoke(null, null);
        if (string.IsNullOrEmpty(path)) return;
        var old = RenderTexture.active;
        RenderTexture.active = target;
        var tex = new Texture2D(target.width, target.height, TextureFormat.RGBA32, false);
        tex.ReadPixels(new UnityEngine.Rect(0, 0, target.width, target.height), 0, 0); tex.Apply();
        File.WriteAllBytes(path, tex.EncodeToPNG());
        UnityEngine.Object.DestroyImmediate(tex);
        RenderTexture.active = old;
    }
}
