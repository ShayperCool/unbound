using System;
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
        [Fact]
        public void ImageRegistersOnGenerateVisualContentDelegate()
        {
            var img = new Image();
            Assert.NotNull(img.generateVisualContent);
            Assert.Equal("OnGenerateVisualContent", img.generateVisualContent.Method.Name);
            Assert.Same(img, img.generateVisualContent.Target);
            Assert.Equal(typeof(Image), img.generateVisualContent.Method.DeclaringType);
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
        public void EmptyTextElementCursorPositionUsesDefaultLineHeightAndEditableUnlaidOutFieldIsNaN()
        {
            var material = new Material();
            var fontAsset = ScriptableObject.CreateInstance<FontAsset>();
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

                // Unattached TextElement (cursorIndex == -1, empty text): cursorPosition.y == lineHeightDefault.
                var label = new Label();
                label.style.unityFontDefinition = FontDefinition.FromSDFFont(fontAsset);
                var expectedLineHeight = 3408f / 2816f * 14f;
                Assert.Equal(new Vector2(0f, expectedLineHeight), label.selection.cursorPosition);
                Assert.Equal(
                    new Vector2(0f, expectedLineHeight),
                    label.uaText.GetCursorPositionFromStringIndexUsingCharacterHeight(0));

                // Unattached TextField (editable, cursorIndex == 0, contentRect.height == NaN): cursorPosition.y == NaN.
                var field = new TextField();
                var textInput = field.Q<UnityEngine.UIElements.TextElement>();
                Assert.NotNull(textInput);
                textInput.style.unityFontDefinition = FontDefinition.FromSDFFont(fontAsset);
                // Populate zero-width-space character so TextGenerator produces characterCount == 1 even without native FreeType.
                fontAsset.characterLookupTable[0x200B] = new Character(0x200B, fontAsset, new Glyph(0, new GlyphMetrics(0f, 0f, 0f, 0f, 0f), new GlyphRect(0, 0, 0, 0), 1f, 0));
                var pos = field.cursorPosition;
                Assert.Equal(0f, pos.x);
                Assert.True(float.IsNaN(pos.y), $"Expected NaN cursor y on unlaid-out TextField, got {pos.y}");
            }
            finally
            {
                Object.DestroyImmediate(fontAsset);
                Object.DestroyImmediate(material);
            }
        }
    }
}
