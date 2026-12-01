using System;
using Unbound.UIElements;
using UnityEditor;
using UnityEngine;
using UnityEngine.TextCore;
using UnityEngine.TextCore.Text;
using UnityEngine.UIElements;
using Xunit;

namespace UnityEngine.Tests
{
    public class UitkTextAndImageDefaultsTests
    {
        static UaPainter Paint(VisualElement element)
        {
            using var panel = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);
            var root = panel.visualTree;
            root.style.width = 200;
            root.style.height = 200;
            element.style.position = Position.Absolute;
            root.Add(element);
            panel.ApplyStyles();
            panel.ValidateLayout();
            var painter = new UaPainter();
            painter.Paint(panel, 200f);
            return painter;
        }

        [Fact]
        public void ImageDrawsViaGenerateVisualContentAndSuppressesGeometryWhenCleared()
        {
            var tex = new Texture2D(8, 8);
            var vec = ScriptableObject.CreateInstance<VectorImage>();
            vec.size = new Vector2(16f, 16f);
            vec.vertices = new[]
            {
                new VectorImageVertex { position = new Vector3(0f, 0f, Vertex.nearZ), tint = Color.white },
                new VectorImageVertex { position = new Vector3(16f, 0f, Vertex.nearZ), tint = Color.white },
                new VectorImageVertex { position = new Vector3(0f, 16f, Vertex.nearZ), tint = Color.white },
            };
            vec.indices = new ushort[] { 0, 1, 2 };
            try
            {
                var img = new Image { image = tex };
                img.style.width = 40;
                img.style.height = 40;
                Assert.NotNull(img.generateVisualContent);
                Assert.Equal("OnGenerateVisualContent", img.generateVisualContent.Method.Name);
                Assert.Same(img, img.generateVisualContent.Target);
                Assert.Equal(typeof(Image), img.generateVisualContent.Method.DeclaringType);

                var defaultPaint = Paint(img);
                Assert.NotEmpty(defaultPaint.Positions);
                Assert.NotEmpty(defaultPaint.Indices);

                // Appending a custom handler draws custom geometry after the image.
                img.generateVisualContent += mgc =>
                {
                    var mesh = mgc.Allocate(3, 3);
                    mesh.SetNextVertex(new Vertex { position = new Vector3(0f, 0f, Vertex.nearZ), tint = Color.red });
                    mesh.SetNextVertex(new Vertex { position = new Vector3(10f, 0f, Vertex.nearZ), tint = Color.red });
                    mesh.SetNextVertex(new Vertex { position = new Vector3(0f, 10f, Vertex.nearZ), tint = Color.red });
                    mesh.SetNextIndex(0);
                    mesh.SetNextIndex(1);
                    mesh.SetNextIndex(2);
                };
                var appendedPaint = Paint(img);
                Assert.True(appendedPaint.Positions.Count > defaultPaint.Positions.Count);
                Assert.True(appendedPaint.Indices.Count > defaultPaint.Indices.Count);

                // Clearing generateVisualContent suppresses Image geometry completely (no hardcoded UaPainter fallback).
                img.generateVisualContent = null;
                var clearedPaint = Paint(img);
                Assert.Empty(clearedPaint.Positions);
                Assert.Empty(clearedPaint.Indices);

                // VectorImage also renders through OnGenerateVisualContent and suppresses when cleared.
                var vecImg = new Image { vectorImage = vec };
                vecImg.style.width = 40;
                vecImg.style.height = 40;
                var vecPaint = Paint(vecImg);
                Assert.NotEmpty(vecPaint.Positions);
                Assert.NotEmpty(vecPaint.Indices);
                vecImg.generateVisualContent = null;
                var vecCleared = Paint(vecImg);
                Assert.Empty(vecCleared.Positions);
                Assert.Empty(vecCleared.Indices);
            }
            finally
            {
                Object.DestroyImmediate(vec);
                Object.DestroyImmediate(tex);
            }
        }

        [Fact]
        public void UnattachedVisualElementUsesEditorTextSettingsAndRuntimePanelUsesPanelTextSettings()
        {
            var label = new Label();
            Assert.Same(EditorTextSettings.defaultTextSettings, UITKTextHandle.GetTextSettingsFrom(label));

            var panelSettings = ScriptableObject.CreateInstance<PanelSettings>();
            var customTextSettings = ScriptableObject.CreateInstance<PanelTextSettings>();
            try
            {
                using var panel = RuntimePanel.Create(panelSettings);
                panel.visualTree.Add(label);
                Assert.Same(PanelTextSettings.defaultPanelTextSettings, UITKTextHandle.GetTextSettingsFrom(label));

                panelSettings.textSettings = customTextSettings;
                Assert.Same(customTextSettings, UITKTextHandle.GetTextSettingsFrom(label));
            }
            finally
            {
                Object.DestroyImmediate(customTextSettings);
                Object.DestroyImmediate(panelSettings);
            }
        }

        [Fact]
        public void EmptyTextElementCursorPositionUsesEditorDefaultFontAndRuntimePanelControlDoesNot()
        {
            var material = new Material();
            var fontAsset = ScriptableObject.CreateInstance<FontAsset>();
            var panelSettings = ScriptableObject.CreateInstance<PanelSettings>();
            var editorSettings = EditorTextSettings.defaultTextSettings;
            var prevEditorDefaultFont = editorSettings.defaultFontAsset;
            try
            {
                fontAsset.material = material;
                fontAsset.faceInfo = new FaceInfo
                {
                    pointSize = 2816,
                    lineHeight = 3408f,
                    ascentLine = 2728f,
                    descentLine = -680f,
                };
                fontAsset.atlasPadding = 5;
                fontAsset.ReadFontAssetDefinition();
                // Populate zero-width-space so editable TextField generates the caret placeholder without native FreeType.
                fontAsset.characterLookupTable[0x200B] = new Character(
                    0x200B, fontAsset, new Glyph(0, new GlyphMetrics(0f, 0f, 0f, 0f, 0f), new GlyphRect(0, 0, 0, 0), 1f, 0));

                editorSettings.defaultFontAsset = fontAsset;

                // Unattached Label (no inline unityFontDefinition): resolves EditorTextSettings.defaultTextSettings
                // and returns (0, lineHeightDefault) even with characterCount == 0.
                var label = new Label();
                var expectedLineHeight = 3408f / 2816f * 14f;
                Assert.Equal(new Vector2(0f, expectedLineHeight), label.selection.cursorPosition);
                Assert.Equal(
                    new Vector2(0f, expectedLineHeight),
                    label.uaText.GetCursorPositionFromStringIndexUsingCharacterHeight(0));

                // Unattached TextField (no inline unityFontDefinition): resolves EditorTextSettings.defaultTextSettings
                // and returns (0, NaN) while unlaid-out.
                var field = new TextField();
                var pos = field.cursorPosition;
                Assert.Equal(0f, pos.x);
                Assert.True(float.IsNaN(pos.y), $"Expected NaN cursor y on unlaid-out TextField, got {pos.y}");

                // Control: a Label on a RuntimePanel without PanelSettings.textSettings uses PanelTextSettings,
                // not EditorTextSettings.defaultTextSettings.defaultFontAsset.
                using var runtimePanel = RuntimePanel.Create(panelSettings);
                var runtimeLabel = new Label();
                runtimePanel.visualTree.Add(runtimeLabel);
                Assert.Equal(Vector2.zero, runtimeLabel.selection.cursorPosition);
            }
            finally
            {
                editorSettings.defaultFontAsset = prevEditorDefaultFont;
                Object.DestroyImmediate(panelSettings);
                Object.DestroyImmediate(fontAsset);
                Object.DestroyImmediate(material);
            }
        }
    }
}
