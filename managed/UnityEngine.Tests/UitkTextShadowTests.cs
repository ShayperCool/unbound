using UnityEngine.TextCore;
using UnityEngine.TextCore.LowLevel;
using UnityEngine.TextCore.Text;
using UnityEngine.UIElements;
using Xunit;
using TextElement = UnityEngine.UIElements.TextElement;
using TextCoreGenerationSettings = UnityEngine.TextCore.Text.TextGenerationSettings;
using TextCoreGenerator = UnityEngine.TextCore.Text.TextGenerator;
using TextCoreInfo = UnityEngine.TextCore.Text.TextInfo;

namespace UnityEngine.Tests
{
    /// <summary>The outline and shadow of a text element's distance field text, as the panel shader
    /// takes them (tests/projects/uitktextshadow measures the drawn result against the Editor).</summary>
    public class UitkTextShadowTests
    {
        static (Panel panel, Label label, FontAsset font, PanelSettings settings) Setup()
        {
            var font = ScriptableObject.CreateInstance<FontAsset>();
            font.atlasPadding = 9;
            font.faceInfo = new FaceInfo { pointSize = 90 };
            var settings = ScriptableObject.CreateInstance<PanelSettings>();
            var panel = new Panel(settings, ContextType.Player, EventDispatcher.CreateDefault(), null);
            var label = new Label("Ag");
            label.style.unityFontDefinition = FontDefinition.FromSDFFont(font);
            label.style.fontSize = 30;
            panel.visualTree.Add(label);
            return (panel, label, font, settings);
        }

        static void TearDown(Panel panel, FontAsset font, PanelSettings settings)
        {
            panel.Dispose();
            Object.DestroyImmediate(font);
            Object.DestroyImmediate(settings);
        }

        [Fact]
        public void ShadowAndOutlineAreFractionsOfTheAtlasPaddingAtTheFontsPointSize()
        {
            var (panel, label, font, settings) = Setup();
            try
            {
                // One pixel at 30 points is 90 / 30 = 3 units of the font's point size, a third of its padding of 9.
                label.style.textShadow = new TextShadow { offset = new Vector2(1.5f, -6f), blurRadius = 0.75f, color = Color.red };
                label.style.unityTextOutlineWidth = 0.6f;
                label.style.unityTextOutlineColor = Color.blue;
                label.style.color = Color.green;
                panel.ApplyStyles();
                var s = TextElement.TextCoreSettings(label);
                Assert.Equal(0.5f, s.underlayOffset.x, 5);
                Assert.Equal(-1f, s.underlayOffset.y, 5); // -2 paddings: within one
                Assert.Equal(0.25f, s.underlaySoftness, 5);
                Assert.Equal(Color.red, s.underlayColor);
                Assert.Equal(0.2f, s.outlineWidth, 5);
                Assert.Equal(Color.blue, s.outlineColor);
                Assert.Equal(Color.green, s.faceColor);

                // A wide blur and offset stop at one padding; an outline of no width has no colour.
                label.style.textShadow = new TextShadow { offset = new Vector2(9f, 0f), blurRadius = 9f, color = Color.black };
                label.style.unityTextOutlineWidth = 0f;
                panel.ApplyStyles();
                s = TextElement.TextCoreSettings(label);
                Assert.Equal(new Vector2(1f, 0f), s.underlayOffset);
                Assert.Equal(1f, s.underlaySoftness);
                Assert.Equal(0f, s.outlineWidth);
                Assert.Equal(new Color(0f, 0f, 0f, 0f), s.outlineColor);

                // On a distance field (Alpha8) atlas a translucent outline colour is premultiplied, the shadow's is not.
                label.style.unityTextOutlineWidth = 0.6f;
                label.style.unityTextOutlineColor = new Color(0.5f, 0.5f, 0.5f, 0.5f);
                label.style.textShadow = new TextShadow { offset = new Vector2(3f, 3f), color = new Color(1f, 0f, 0f, 0.5f) };
                panel.ApplyStyles();
                s = TextElement.TextCoreSettings(label);
                Assert.Equal(new Color(0.25f, 0.25f, 0.25f, 0.5f), s.outlineColor);
                Assert.Equal(new Color(1f, 0f, 0f, 0.5f), s.underlayColor);
            }
            finally
            {
                TearDown(panel, font, settings);
            }
        }

        [Fact]
        public void AColourAtlasTakesAWhiteFaceAndAnOutlineColourAsItIs()
        {
            var (panel, label, font, settings) = Setup();
            var atlas = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            font.material = new Material(Shader.Create("Hidden/TextShadowTestAtlas", 2000)) { mainTexture = atlas };
            try
            {
                label.style.color = new Color(0.2f, 0.4f, 0.6f, 0.8f);
                label.style.unityTextOutlineWidth = 0.6f;
                label.style.unityTextOutlineColor = new Color(0.5f, 0.5f, 0.5f, 0.5f);
                panel.ApplyStyles();
                var s = TextElement.TextCoreSettings(label);
                Assert.Equal(new Color(1f, 1f, 1f, 0.8f), s.faceColor);
                Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 0.5f), s.outlineColor);
            }
            finally
            {
                Object.DestroyImmediate(font.material);
                Object.DestroyImmediate(atlas);
                TearDown(panel, font, settings);
            }
        }

        [Fact]
        public void TextWithoutOutlineWidthShadowOffsetOrBlurHasTheDefaultSettings()
        {
            var (panel, label, font, settings) = Setup();
            try
            {
                panel.ApplyStyles();
                Assert.True(TextElement.TextCoreSettings(label).IsDefault);
                // A shadow colour without offset or blur (and no outline width) draws nothing.
                label.style.textShadow = new TextShadow { color = Color.black };
                label.style.unityTextOutlineColor = Color.red;
                panel.ApplyStyles();
                Assert.True(TextElement.TextCoreSettings(label).IsDefault);
                // Hinted DynamicColor (as a colour transition hints it), the element keeps its settings.
                label.usageHints |= UsageHints.DynamicColor;
                var dynamic = TextElement.TextCoreSettings(label);
                Assert.False(dynamic.IsDefault);
                Assert.Equal(Color.black, dynamic.underlayColor);
                Assert.Equal(Vector2.zero, dynamic.underlayOffset);
                Assert.Equal(TestRelease.RunMeasured, dynamic.dynamicFaceColor);

                // DynamicColor with a transparent shadow still allocates settings on 6000.0 so faceColor is read from shader info.
                label.style.textShadow = default;
                panel.ApplyStyles();
                var dynamicClear = TextElement.TextCoreSettings(label);
                Assert.Equal(!TestRelease.RunMeasured, dynamicClear.IsDefault);
                Assert.Equal(TestRelease.RunMeasured, dynamicClear.dynamicFaceColor);
            }
            finally
            {
                TearDown(panel, font, settings);
            }
        }

        [Fact]
        public void VertexPaddingExpandsForBlurOffsetAndOutlineAndClampsAtAtlasPadding()
        {
            var (panel, label, font, settings) = Setup();
            try
            {
                panel.ApplyStyles();
                Assert.Equal(UITKTextHandle.k_MinPadding, label.uitkTextHandle.GetVertexPadding(font), 5);

                // At fontSize 90 (pointSize 90, atlasPadding 9): unitsPerPixel = 1/9, atlasPadding+1 = 10.
                // blur=2 -> (2 + 6) * (1/9) * 10 = 8.88889 < 10.
                label.style.fontSize = 90;
                label.style.textShadow = new TextShadow { offset = Vector2.zero, blurRadius = 2f, color = Color.black };
                panel.ApplyStyles();
                Assert.Equal(8f * (1f / 9f) * 10f, label.uitkTextHandle.GetVertexPadding(font), 4);

                // Negative blur/offset uses absolute value and clamps at atlasPadding + 1 (10).
                label.style.textShadow = new TextShadow { offset = new Vector2(-12f, -12f), blurRadius = -24f, color = Color.black };
                panel.ApplyStyles();
                Assert.Equal(10f, label.uitkTextHandle.GetVertexPadding(font), 5);

                // Larger atlas padding expands the clamp proportionally.
                font.atlasPadding = 18;
                label.style.textShadow = new TextShadow { offset = new Vector2(8f, 8f), blurRadius = 24f, color = Color.black };
                panel.ApplyStyles();
                Assert.Equal(19f, label.uitkTextHandle.GetVertexPadding(font), 5);
            }
            finally
            {
                TearDown(panel, font, settings);
            }
        }

        [Fact]
        public void RetainedSettingsPersistUntilPanelDetachAndDynamicFaceColorMatchesRelease()
        {
            var (panel, label, font, settings) = Setup();
            try
            {
                label.style.textShadow = new TextShadow { offset = new Vector2(3f, 3f), blurRadius = 4f, color = Color.red };
                panel.ApplyStyles();
                var active = TextElement.TextCoreSettings(label);
                Assert.False(active.IsDefault);
                Assert.Equal(TestRelease.RunMeasured, active.dynamicFaceColor);

                // Simulate drawing on the attached panel allocating settings, then clearing offset & blur.
                label.uaHasTextCoreSettings = true;
                label.style.textShadow = new TextShadow { offset = Vector2.zero, blurRadius = 0f, color = Color.red };
                panel.ApplyStyles();
                var retained = TextElement.TextCoreSettings(label);
                Assert.Equal(!TestRelease.RunMeasured, retained.IsDefault);
                Assert.False(retained.dynamicFaceColor);
                if (TestRelease.RunMeasured) Assert.Equal(Color.red, retained.underlayColor);

                // Detaching from the panel clears the retained settings allocation.
                label.RemoveFromHierarchy();
                Assert.False(label.uaHasTextCoreSettings);
                panel.visualTree.Add(label);
                panel.ApplyStyles();
                Assert.True(TextElement.TextCoreSettings(label).IsDefault);

                // Single-colour SDF vertices set flags.a = 2 when dynamicFaceColor is active; rich-text multi-colour stays 0.
                var vDynamic = TextElement.ToUIRVertex(default, Vector2.zero, isDynamicColor: true);
                var vVertex = TextElement.ToUIRVertex(default, Vector2.zero, isDynamicColor: false);
                Assert.Equal((byte)2, vDynamic.flags.a);
                Assert.Equal((byte)0, vVertex.flags.a);
            }
            finally
            {
                TearDown(panel, font, settings);
            }
        }

        [Fact]
        public void UnmeasuredReleaseRetainsPerDrawSettingsAndVertexFaceColor()
        {
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                var (panel, label, font, settings) = Setup();
                try
                {
                    label.uaHasTextCoreSettings = true;
                    label.style.textShadow = new TextShadow { color = Color.red };
                    panel.ApplyStyles();
                    Assert.True(TextElement.TextCoreSettings(label).IsDefault);

                    label.style.textShadow = new TextShadow { offset = new Vector2(2f, 2f), color = Color.red };
                    panel.ApplyStyles();
                    var active = TextElement.TextCoreSettings(label);
                    Assert.False(active.IsDefault);
                    Assert.False(active.dynamicFaceColor);
                }
                finally
                {
                    TearDown(panel, font, settings);
                }
            }
        }

        [Fact]
        public void RichTextHexAndAlphaTagsSetHasMultipleColorsAndKeepVertexTint()
        {
            var (panel, label, font, settings) = Setup();
            var atlas = new Texture2D(64, 64, TextureFormat.Alpha8, false);
            var material = new Material(TextShaderUtilities.ShaderRef_MobileSDF);
            var textSettings = ScriptableObject.CreateInstance<TextSettings>();
            try
            {
                font.version = "1.1.0";
                font.faceInfo = new FaceInfo
                {
                    familyName = "Test",
                    pointSize = 90f,
                    scale = 1f,
                    unitsPerEM = 1000,
                    lineHeight = 100f,
                    ascentLine = 80f,
                    capLine = 70f,
                    meanLine = 50f,
                    baseline = 0f,
                    descentLine = -20f,
                };
                font.atlasPopulationMode = AtlasPopulationMode.Static;
                font.atlasWidth = 64;
                font.atlasHeight = 64;
                font.atlasPadding = 9;
                font.atlasRenderMode = GlyphRenderMode.SDFAA;
                font.atlasTextures = new[] { atlas };
                material.SetTexture(TextShaderUtilities.ID_MainTex, atlas);
                material.SetFloat(TextShaderUtilities.ID_GradientScale, 10f);
                font.material = material;

                var glyphA = new Glyph(1, new GlyphMetrics(20, 20, 0, 20, 24), new GlyphRect(10, 10, 20, 20), 1f, 0);
                var glyphB = new Glyph(2, new GlyphMetrics(20, 20, 0, 20, 24), new GlyphRect(34, 10, 20, 20), 1f, 0);
                font.glyphTable.Add(glyphA);
                font.glyphTable.Add(glyphB);
                font.characterTable.Add(new Character('A', font, glyphA));
                font.characterTable.Add(new Character('B', font, glyphB));
                font.ReadFontAssetDefinition();

                label.style.textShadow = new TextShadow { offset = new Vector2(2f, 2f), blurRadius = 2f, color = Color.black };
                panel.ApplyStyles();
                var coreSettings = TextElement.TextCoreSettings(label);

                var generator = new TextCoreGenerator();
                var textInfo = new TextCoreInfo();

                bool Generate(string text, bool richText)
                {
                    var genSettings = new TextCoreGenerationSettings
                    {
                        text = text,
                        screenRect = new Rect(0f, 0f, 200f, 100f),
                        fontAsset = font,
                        textSettings = textSettings,
                        fontSize = 30f,
                        color = Color.white,
                        richText = richText,
                    };
                    generator.GenerateText(genSettings, textInfo);
                    return textInfo.hasMultipleColors;
                }

                Assert.False(Generate("AB", richText: true));
                Assert.Equal(TestRelease.RunMeasured, TextElement.UseDynamicFaceColor(10f, true, textInfo.hasMultipleColors, coreSettings));

                foreach (var tagged in new[]
                {
                    "A<color=#00ff00>B</color>",
                    "A<#00ff00>B</color>",
                    "A<#0f0>B</color>",
                    "A<#0f08>B</color>",
                    "A<#00ff0080>B</color>",
                    "A<alpha=#80>B",
                })
                {
                    Assert.True(Generate(tagged, richText: true), $"Expected hasMultipleColors for {tagged}");
                    Assert.False(TextElement.UseDynamicFaceColor(10f, true, textInfo.hasMultipleColors, coreSettings), $"Expected vertex tint for {tagged}");
                }

                // Disabled rich text leaves tags literal and preserves single-colour dynamic face colour.
                Assert.False(Generate("A<#00ff00>B", richText: false));
                Assert.Equal(TestRelease.RunMeasured, TextElement.UseDynamicFaceColor(10f, true, textInfo.hasMultipleColors, coreSettings));
                Assert.False(Generate("A<alpha=#80>B", richText: false));
                Assert.Equal(TestRelease.RunMeasured, TextElement.UseDynamicFaceColor(10f, true, textInfo.hasMultipleColors, coreSettings));
            }
            finally
            {
                Object.DestroyImmediate(textSettings);
                Object.DestroyImmediate(material);
                Object.DestroyImmediate(atlas);
                TearDown(panel, font, settings);
            }
        }
    }
}
