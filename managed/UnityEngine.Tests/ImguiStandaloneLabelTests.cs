using System;
using System.Buffers.Binary;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.TextCore.LowLevel;
using UnityEngine.TextCore.Text;
using Xunit;
using Object = UnityEngine.Object;
using TextCoreSettings = UnityEngine.TextCore.Text.TextGenerationSettings;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Regression and control tests for IMGUI <see cref="GUI.Label"/> executed from
    /// <see cref="MonoBehaviour.OnGUI"/> under <see cref="StandaloneEditorHooks"/>
    /// (standalone desktop and mobile players without <c>UnityEditor</c> loaded).
    /// </summary>
    [Collection("Frames")]
    public unsafe class ImguiStandaloneLabelTests : IDisposable
    {
        const BindingFlags PrivateStatic = BindingFlags.NonPublic | BindingFlags.Static;
        static readonly FieldInfo s_NativeApi = typeof(Native).GetField("s_Api", PrivateStatic);
        static readonly FieldInfo s_NativeReady = typeof(Native).GetField("s_Ready", PrivateStatic);
        static readonly FieldInfo s_OsFontsField = typeof(Font).GetField("s_OsFonts", PrivateStatic);
        static readonly FieldInfo s_LegacyRuntimeField = typeof(BuiltinFonts).GetField("s_LegacyRuntime", PrivateStatic);
        static readonly FieldInfo s_LegacyFailedField = typeof(BuiltinFonts).GetField("s_Failed", PrivateStatic);
        static readonly FieldInfo s_DefaultFontField = typeof(GUIStyle).GetField("s_DefaultFont", PrivateStatic);

        const byte SetTargetOp = 3;
        const byte ClearOp = 4;
        const byte ViewportOp = 5;
        const byte CameraOp = 6;
        const byte DrawOp = 9;
        const byte DrawSetupOp = 22;
        const byte DefaultRenderingLayerOp = 41;
        const byte DefineStringOp = 44;

        static readonly List<(ulong Mesh, ulong Material, int Submesh)> s_DrawOps = new();
        static int s_UploadedMeshCount;

        readonly IEditorHooks m_PreviousHooks;
        readonly Func<Object> m_PreviousTextSettingsGetter;
        readonly object m_PreviousApi;
        readonly object m_PreviousReady;
        readonly List<Action> m_Restore = new();
        readonly List<Object> m_OwnedAssets = new();
        readonly bool m_OwnsGuiMeshes;
        readonly bool m_OwnsLegacyRuntime;

        static ImguiStandaloneLabelTests()
        {
            foreach (var type in new[] { typeof(FrameBuilder), typeof(Material), typeof(TextShaderUtilities) })
                RuntimeHelpers.RunClassConstructor(type.TypeHandle);
        }

        public ImguiStandaloneLabelTests()
        {
            s_DrawOps.Clear();
            s_UploadedMeshCount = 0;
            m_PreviousHooks = EditorHooks.Current;
            m_PreviousTextSettingsGetter = IMGUITextHandle.GetEditorTextSettings;
            m_PreviousApi = s_NativeApi.GetValue(null);
            m_PreviousReady = s_NativeReady.GetValue(null);

            try
            {
                Save(typeof(GUIClip), "s_Stack", "s_Matrix", "s_Inverse", "s_Enabled");
                Save(typeof(GUI), "s_Color", "s_BackgroundColor", "s_ContentColor", "s_Enabled", "s_Skin");
                Save(typeof(GUISkin), "current");
                Save(typeof(Event), "s_Current", "s_Handled", "s_MasterEvent");
                Save(typeof(BuiltinGuiSkin), "s_Skin");
                Save(typeof(GuiRender), "s_Materials", "s_ToGamma", "s_Meshes", "s_MeshesUsed", "s_MeshFrame", "s_PreparedTextMaterials");
                Save(typeof(ShaderPassInfo), "s_Cache");
                Save(typeof(FrameBuilder), "s_CameraCount");
                SaveField(s_OsFontsField);
                SaveField(s_LegacyRuntimeField);
                SaveField(s_LegacyFailedField);
                SaveField(s_DefaultFontField);
                var prevOpenHook = NativeGlyphSource.s_CallForTests;
                m_Restore.Add(() => NativeGlyphSource.s_CallForTests = prevOpenHook);

                NativeGlyphSource.s_CallForTests = null;
                NativeGlyphSource.ClearCache();
                FontEngine.ClearCacheForTests();
                s_OsFontsField.SetValue(null, null);
                s_LegacyRuntimeField.SetValue(null, null);
                m_OwnsLegacyRuntime = true;
                s_LegacyFailedField.SetValue(null, false);
                s_DefaultFontField.SetValue(null, null);

                var api = new NativeApi
                {
                    Version = NativeApi.CurrentVersion,
                    Call = &HandleLegacyCall,
                    CallBinary = &HandleFontBinary,
                    FreeBuffer = &Free,
                    SubmitCommands = &Submit,
                    ReleaseMaterial = &Release,
                    ReleaseTexture = &Release,
                    ReleaseMesh = &Release,
                    UploadMesh = &UploadMesh,
                    UpdateMaterial = &UpdateMaterial,
                    UploadTexture = &UploadTexture,
                    FontGlyphIndex = &HandleGlyphIndex,
                    FontRenderGlyph = &HandleRenderGlyph,
                };
                Native.Initialize(&api);

                // Reset GUI render buffers and provide a minimal standalone GameSkin without needing
                // an Editor install on disk; its font is null so GUIStyle falls back to LegacyRuntime.
                GuiRender.Clear();
                ((List<Mesh>)Field(typeof(GuiRender), "s_Meshes").GetValue(null)).Clear();
                m_OwnsGuiMeshes = true;
                Field(typeof(GuiRender), "s_MeshesUsed").SetValue(null, 0);
                Field(typeof(GuiRender), "s_MeshFrame").SetValue(null, -1);
                ((HashSet<int>)Field(typeof(GuiRender), "s_PreparedTextMaterials").GetValue(null)).Clear();
                m_Restore.Add(GuiRender.Clear);

                var testSkin = ScriptableObject.CreateInstance<GUISkin>();
                testSkin.Apply();
                Field(typeof(BuiltinGuiSkin), "s_Skin").SetValue(null, testSkin);
                m_Restore.Add(() => Object.DestroyImmediate(testSkin));

                // Register pass info for TextCore's SDF shader so FrameBuilder.EmitGuiItems emits draws.
                var sdfShader = TextShaderUtilities.ShaderRef_MobileSDF;
                RegisterShaderPass(sdfShader);

                var materials = (Material[])Field(typeof(GuiRender), "s_Materials").GetValue(null);
                for (int i = 0; i < materials.Length; i++)
                    materials[i] = FakeMaterial($"IMGUI {i}", 3000, 9401 + (ulong)i);

                // Simulate Android / iOS / desktop standalone player: no UnityEditor loaded.
                EditorHooks.ResetToStandalone();
                IMGUITextHandle.GetEditorTextSettings = null;
                IMGUITextHandle.ResetForTests();
            }
            catch
            {
                Dispose();
                throw;
            }
        }

        public void Dispose()
        {
            GfxStream.Flush();
            IMGUITextHandle.GetEditorTextSettings = m_PreviousTextSettingsGetter;
            IMGUITextHandle.ResetForTests();
            EditorHooks.Register(m_PreviousHooks);
            if (m_OwnsGuiMeshes)
            {
                var meshes = (List<Mesh>)Field(typeof(GuiRender), "s_Meshes").GetValue(null);
                for (int i = 0; i < meshes.Count; i++)
                    if (meshes[i] != null) Object.DestroyImmediate(meshes[i], allowDestroyingAssets: true);
                meshes.Clear();
            }
            if (m_OwnsLegacyRuntime && s_LegacyRuntimeField.GetValue(null) is Font fakeLegacy && fakeLegacy != null)
                Object.DestroyImmediate(fakeLegacy, allowDestroyingAssets: true);
            for (int i = m_OwnedAssets.Count - 1; i >= 0; i--)
                if (m_OwnedAssets[i] != null) Object.DestroyImmediate(m_OwnedAssets[i], allowDestroyingAssets: true);
            m_OwnedAssets.Clear();
            FontEngine.ClearCacheForTests();
            NativeGlyphSource.ClearCache();
            for (int i = m_Restore.Count - 1; i >= 0; i--) m_Restore[i]();
            s_NativeReady.SetValue(null, m_PreviousReady);
            s_NativeApi.SetValue(null, m_PreviousApi);
        }

        sealed class FpsLabelBehaviour : MonoBehaviour
        {
            public GUIStyle Style;
            public Rect LabelRect = new Rect(10f, 10f, 100f, 50f);
            public string LabelText = 60.ToString(CultureInfo.InvariantCulture);
            public int CallCount;
            public int RepaintCount;

            void OnGUI()
            {
                CallCount++;
                if (Event.current != null && Event.current.type == EventType.Repaint)
                    RepaintCount++;
                GUI.Label(LabelRect, LabelText, Style);
            }
        }

        [Fact]
        public void StandaloneOnGuiLabel_WithNullStyleFont_ExecutesAndEmitsTextQuadsWithExpectedColorAndBounds()
        {
            Assert.False(EditorHooks.IsEditorLoaded);
            Assert.Null(EditorHooks.Current.DefaultEditorTextSettings);

            var go = new GameObject("StandaloneFpsCounter");
            try
            {
                var style = new GUIStyle
                {
                    fontSize = 32,
                };
                style.normal.textColor = Color.red;
                Assert.Null(style.font);

                var behaviour = go.AddComponent<FpsLabelBehaviour>();
                behaviour.Style = style;
                behaviour.LabelRect = new Rect(10f, 10f, 100f, 50f);
                behaviour.LabelText = 60.ToString(CultureInfo.InvariantCulture);

                var prevScreen = Screen.PushTemporarySize(800, 600);
                try
                {
                    FrameBuilder.DrawOverlayCanvases(null, UISubset.All);
                    GfxStream.Flush();
                }
                finally
                {
                    Screen.PopTemporarySize(prevScreen);
                }

                // 1. OnGUI executed during the player overlay pass.
                Assert.True(behaviour.CallCount >= 1);
                Assert.Equal(1, behaviour.RepaintCount);

                // 2. Style measurement succeeds with default font and positive bounds.
                var preferred = style.CalcSize(new GUIContent("60"));
                Assert.True(preferred.x > 0f && preferred.y > 0f,
                    $"Expected positive GUIStyle.CalcSize under standalone hooks, got {preferred}.");

                // 3. Real IMGUI text draw call was submitted to GfxStream.
                Assert.NotEmpty(s_DrawOps);
                Assert.True(s_UploadedMeshCount >= 1);

                // 4. Uploaded GUI mesh contains glyph quads for "60" with red color inside Rect(10, 10, 100, 50).
                var meshes = (List<Mesh>)Field(typeof(GuiRender), "s_Meshes").GetValue(null);
                Assert.NotEmpty(meshes);
                var guiMesh = meshes[0];
                Assert.NotNull(guiMesh);
                var vertices = guiMesh.vertices;
                var colors = guiMesh.colors32;
                Assert.True(vertices.Length >= 8, $"Expected at least 2 glyph quads (8 vertices) for \"60\", got {vertices.Length}.");
                Assert.Equal(vertices.Length, colors.Length);

                var expectedRed = (Color32)Color.red;
                for (int i = 0; i < colors.Length; i++)
                    Assert.Equal(expectedRed, colors[i]);

                // Screen height is 600; GUI y=[10..60] maps to bottom-up mesh y=[540..590], x=[10..110].
                float minX = float.PositiveInfinity, maxX = float.NegativeInfinity;
                float minY = float.PositiveInfinity, maxY = float.NegativeInfinity;
                for (int i = 0; i < vertices.Length; i++)
                {
                    minX = Math.Min(minX, vertices[i].x);
                    maxX = Math.Max(maxX, vertices[i].x);
                    minY = Math.Min(minY, vertices[i].y);
                    maxY = Math.Max(maxY, vertices[i].y);
                }
                Assert.True(minX >= 5f && maxX <= 115f, $"Glyph X bounds [{minX}, {maxX}] outside expected label rect [10, 110].");
                Assert.True(minY >= 530f && maxY <= 595f, $"Glyph Y bounds [{minY}, {maxY}] outside expected label rect [540, 590].");
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void StandaloneOnGuiLabel_ExplicitNullEditorTextSettingsHook_SuppressesTextGeneration()
        {
            // Control: when a caller explicitly installs GetEditorTextSettings returning null,
            // IMGUITextHandle honors that override instead of silently substituting runtime settings.
            IMGUITextHandle.GetEditorTextSettings = () => null;
            IMGUITextHandle.ResetForTests();

            var go = new GameObject("ExplicitNullSettingsControl");
            try
            {
                var style = new GUIStyle { fontSize = 24 };
                style.normal.textColor = Color.red;
                var behaviour = go.AddComponent<FpsLabelBehaviour>();
                behaviour.Style = style;

                var prevScreen = Screen.PushTemporarySize(800, 600);
                try
                {
                    FrameBuilder.DrawOverlayCanvases(null, UISubset.All);
                    GfxStream.Flush();
                }
                finally
                {
                    Screen.PopTemporarySize(prevScreen);
                }

                Assert.Equal(1, behaviour.RepaintCount);
                Assert.Empty(s_DrawOps);
                Assert.Equal(Vector2.zero, style.CalcSize(new GUIContent("60")));
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void StandaloneOnGuiLabel_DisabledBehaviourOrEmptyText_EmitsNoTextQuads()
        {
            // Control: disabled MonoBehaviour and empty label text emit zero IMGUI draws.
            var go = new GameObject("DisabledAndEmptyControl");
            try
            {
                var style = new GUIStyle { fontSize = 24 };
                style.normal.textColor = Color.red;
                var behaviour = go.AddComponent<FpsLabelBehaviour>();
                behaviour.Style = style;
                behaviour.enabled = false;

                var prevScreen = Screen.PushTemporarySize(800, 600);
                try
                {
                    FrameBuilder.DrawOverlayCanvases(null, UISubset.All);
                    GfxStream.Flush();
                    Assert.Equal(0, behaviour.CallCount);
                    Assert.Empty(s_DrawOps);

                    behaviour.enabled = true;
                    behaviour.LabelText = "";
                    FrameBuilder.DrawOverlayCanvases(null, UISubset.All);
                    GfxStream.Flush();
                    Assert.Equal(1, behaviour.RepaintCount);
                    Assert.Empty(s_DrawOps);
                }
                finally
                {
                    Screen.PopTemporarySize(prevScreen);
                }
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void StandaloneRuntimeTextSettings_IsPersistentReusedAndHonorsEditorHooksWhenPresent()
        {
            // First call under StandaloneEditorHooks creates a persistent RuntimeTextSettings.
            var style = new GUIStyle { fontSize = 24 };
            var tgs = new TextCoreSettings();
            Assert.True(IMGUITextHandle.TryConvertStyleToSettings(tgs, style, Color.red, "60", new Rect(0, 0, 100, 50)));
            var firstSettings = tgs.textSettings;
            Assert.IsType<RuntimeTextSettings>(firstSettings);
            Assert.Same(RuntimeTextSettings.defaultTextSettings, firstSettings);
            Assert.Equal(HideFlags.HideAndDontSave, firstSettings.hideFlags);
            Assert.True(firstSettings.IsPersistentAsset);

            // Survives synchronous unused-asset cleanup and is reused identically on subsequent frames.
            Resources.UnloadUnusedAssetsNow();
            var tgs2 = new TextCoreSettings();
            Assert.True(IMGUITextHandle.TryConvertStyleToSettings(tgs2, style, Color.red, "60", new Rect(0, 0, 100, 50)));
            Assert.Same(firstSettings, tgs2.textSettings);

            // Control: when EditorHooks supplies a non-null DefaultEditorTextSettings (without
            // touching the global EditorTextSettings singleton under the fake NativeApi),
            // IMGUITextHandle uses it instead of RuntimeTextSettings.
            var stubEditorSettings = ScriptableObject.CreateInstance<TextSettings>();
            try
            {
                EditorHooks.Register(EditorHooksWithTextSettings.Create(stubEditorSettings));
                IMGUITextHandle.ResetForTests();
                var tgsEditor = new TextCoreSettings();
                Assert.True(IMGUITextHandle.TryConvertStyleToSettings(tgsEditor, style, Color.red, "60", new Rect(0, 0, 100, 50)));
                Assert.Same(stubEditorSettings, tgsEditor.textSettings);
                Assert.NotSame(firstSettings, tgsEditor.textSettings);
            }
            finally
            {
                EditorHooks.ResetToStandalone();
                IMGUITextHandle.ResetForTests();
                for (int i = 0; i < stubEditorSettings.m_FontReferences.Count; i++)
                {
                    var fontAsset = stubEditorSettings.m_FontReferences[i].fontAsset;
                    if (fontAsset == null) continue;
                    TextResourceManager.RemoveFontAsset(fontAsset);
                    Object.DestroyImmediate(fontAsset, allowDestroyingAssets: true);
                }
                stubEditorSettings.m_FontReferences.Clear();
                stubEditorSettings.m_FontLookup?.Clear();
                Object.DestroyImmediate(stubEditorSettings, allowDestroyingAssets: true);
            }
        }

        public class EditorHooksWithTextSettings : DispatchProxy
        {
            TextSettings m_TextSettings;

            internal static IEditorHooks Create(TextSettings textSettings)
            {
                var proxy = DispatchProxy.Create<IEditorHooks, EditorHooksWithTextSettings>();
                ((EditorHooksWithTextSettings)(object)proxy).m_TextSettings = textSettings;
                return proxy;
            }

            protected override object Invoke(MethodInfo targetMethod, object[] args)
            {
                if (targetMethod?.Name == "get_" + nameof(IEditorHooks.DefaultEditorTextSettings))
                    return m_TextSettings;
                return targetMethod.Invoke(StandaloneEditorHooks.Instance, args);
            }
        }

        // ---- Native font & GfxStream test harness ----

        static NativeBuffer AllocCopy(ReadOnlySpan<byte> bytes)
        {
            if (bytes.IsEmpty) return default;
            byte* ptr = (byte*)NativeMemory.Alloc((nuint)bytes.Length);
            bytes.CopyTo(new Span<byte>(ptr, bytes.Length));
            return new NativeBuffer { Data = ptr, Length = bytes.Length };
        }

        [UnmanagedCallersOnly]
        static void Free(NativeBuffer buffer)
        {
            if (buffer.Data != null) NativeMemory.Free(buffer.Data);
        }

        [UnmanagedCallersOnly]
        static int HandleLegacyCall(byte* method, int methodLength, byte* request, int requestLength, NativeBuffer* response)
        {
            *response = default;
            return 1;
        }

        [UnmanagedCallersOnly] static void Release(ulong handle) { }
        [UnmanagedCallersOnly] static void UploadMesh(ulong handle, MeshPacket* mesh) { s_UploadedMeshCount++; }
        [UnmanagedCallersOnly] static void UpdateMaterial(ulong handle, MaterialPacket* material) { }
        [UnmanagedCallersOnly] static void UploadTexture(ulong handle, TexturePacket* texture) { }

        [UnmanagedCallersOnly]
        static uint HandleGlyphIndex(ulong font, uint codepoint)
        {
            if (font == 0) return 0;
            return codepoint switch
            {
                '0' => 19u,
                '6' => 25u,
                ' ' => 3u,
                _ when codepoint >= '1' && codepoint <= '9' => 19u + (codepoint - '0'),
                _ => 0u,
            };
        }

        [UnmanagedCallersOnly]
        static int HandleRenderGlyph(ulong font, uint glyph, int pixelSize, int loadFlags, int renderMode,
            int padding, TextCoreGlyphInfo* outInfo, NativeBuffer* outBuf)
        {
            *outBuf = default;
            if (font == 0 || glyph == 0) return 0;
            float scale = pixelSize > 0 ? pixelSize / 90f : 1f;
            int w = Math.Max(8, (int)MathF.Round(40f * scale));
            int h = Math.Max(8, (int)MathF.Round(56f * scale));
            int paddedW = w + padding * 2;
            int paddedH = h + padding * 2;
            *outInfo = new TextCoreGlyphInfo
            {
                BearingX = 2f * scale,
                BearingY = h,
                Advance = (w + 6f) * scale,
                Width = w,
                Height = h,
                RectWidth = paddedW,
                RectHeight = paddedH,
                Padding = padding,
            };
            byte[] pixels = new byte[paddedW * paddedH];
            Array.Fill(pixels, (byte)200);
            *outBuf = AllocCopy(pixels);
            return 1;
        }

        static void AppendI32(List<byte> buf, int v) { Span<byte> b = stackalloc byte[4]; BinaryPrimitives.WriteInt32LittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendU32(List<byte> buf, uint v) { Span<byte> b = stackalloc byte[4]; BinaryPrimitives.WriteUInt32LittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendU64(List<byte> buf, ulong v) { Span<byte> b = stackalloc byte[8]; BinaryPrimitives.WriteUInt64LittleEndian(b, v); buf.AddRange(b.ToArray()); }
        static void AppendStr(List<byte> buf, string s)
        {
            byte[] bytes = Encoding.UTF8.GetBytes(s ?? "");
            AppendU32(buf, (uint)bytes.Length);
            buf.AddRange(bytes);
        }

        [UnmanagedCallersOnly]
        static int HandleFontBinary(byte* method, int methodLen, byte* req, int reqLen, byte* blob, long blobLen,
            NativeBuffer* outJson, NativeBuffer* outBlob)
        {
            *outJson = default;
            *outBlob = default;
            string m = Encoding.UTF8.GetString(method, methodLen);
            var reply = new List<byte>();
            switch (m)
            {
                case "font-open-bin":
                    AppendU64(reply, 701ul);
                    AppendI32(reply, 1000); // unitsPerEm
                    AppendI32(reply, 800);  // ascender
                    AppendI32(reply, -200); // descender
                    AppendI32(reply, 100);  // lineGap
                    AppendI32(reply, 900);  // yMax
                    AppendI32(reply, -250); // yMin
                    reply.Add(1);           // found
                    reply.Add(0);           // hasSettings = false
                    reply.AddRange(new byte[6]);
                    AppendStr(reply, "StandaloneSans");
                    AppendStr(reply, "Regular");
                    AppendStr(reply, "/system/fonts/StandaloneSans.ttf");
                    break;
                case "font-face-bin":
                    AppendI32(reply, 1000); // unitsPerEm
                    AppendI32(reply, 800);  // ascender
                    AppendI32(reply, -200); // descender
                    AppendI32(reply, 100);  // lineGap
                    AppendI32(reply, -100); // underlinePos
                    AppendI32(reply, 50);   // underlineThickness
                    AppendI32(reply, 250);  // strikeoutPos
                    AppendI32(reply, 40);   // strikeoutThickness
                    AppendI32(reply, 350);  // superscriptOffset
                    AppendI32(reply, 500);  // superscriptSize
                    AppendI32(reply, -140); // subscriptOffset
                    AppendI32(reply, 500);  // subscriptSize
                    AppendU32(reply, 256u); // glyphCount
                    AppendU32(reply, 1u);   // faceCount
                    reply.Add(0);           // color = false (SDF)
                    reply.AddRange(new byte[3]);
                    AppendStr(reply, "StandaloneSans");
                    AppendStr(reply, "Regular");
                    break;
                case "font-strike-bin":
                    reply.AddRange(new byte[20]); // scalable, no fixed strike
                    break;
                case "font-kerning-bin":
                case "font-legacy-kerning-bin":
                case "font-pair-adjustments-bin":
                case "font-single-adjustments-bin":
                case "font-ligatures-bin":
                case "font-marks-bin":
                case "font-os-fonts-bin":
                case "font-system-list-bin":
                    AppendU32(reply, 0u);
                    break;
                default:
                    return 1;
            }
            *outBlob = AllocCopy(CollectionsMarshal.AsSpan(reply));
            return 0;
        }

        [UnmanagedCallersOnly]
        static void Submit(byte* commands, long length)
        {
            if (commands == null || length <= 0) return;
            var span = new ReadOnlySpan<byte>(commands, (int)length);
            int p = 0;
            while (p < span.Length)
            {
                byte op = span[p++];
                switch (op)
                {
                    case SetTargetOp:
                        if (p + 24 <= span.Length) p += 24;
                        else return;
                        break;
                    case ClearOp:
                        if (p + 25 <= span.Length) p += 25;
                        else return;
                        break;
                    case ViewportOp:
                        if (p + 16 <= span.Length) p += 16;
                        else return;
                        break;
                    case CameraOp:
                        if (p + 132 <= span.Length)
                        {
                            uint flags = BitConverter.ToUInt32(span.Slice(p + 128, 4));
                            int size = 132 + ((flags & GfxStream.CameraClipPlanes) != 0 ? 8 : 0);
                            if (p + size > span.Length) return;
                            p += size;
                        }
                        else return;
                        break;
                    case DefineStringOp:
                        if (p + 8 <= span.Length)
                        {
                            int len = (int)BitConverter.ToUInt32(span.Slice(p + 4, 4));
                            p += 8 + len;
                            if (p > span.Length) return;
                        }
                        else return;
                        break;
                    case DrawOp:
                        if (p + 133 <= span.Length)
                        {
                            ulong mesh = BitConverter.ToUInt64(span.Slice(p, 8));
                            int submesh = BitConverter.ToInt32(span.Slice(p + 8, 4));
                            ulong mat = BitConverter.ToUInt64(span.Slice(p + 12, 8));
                            uint propCount = BitConverter.ToUInt32(span.Slice(p + 129, 4));
                            s_DrawOps.Add((mesh, mat, submesh));
                            p += 133;
                            for (uint i = 0; i < propCount; i++)
                            {
                                if (p + 5 > span.Length) return;
                                p += 4;
                                byte kind = span[p++];
                                p += kind switch
                                {
                                    GfxStream.FloatKind or GfxStream.IntKind or GfxStream.ArrayRefKind => 4,
                                    GfxStream.VectorKind => 16,
                                    GfxStream.MatrixKind => 64,
                                    GfxStream.TextureKind => 24,
                                    GfxStream.BufferKind => 8,
                                    _ => span.Length,
                                };
                                if (p > span.Length) return;
                            }
                        }
                        else return;
                        break;
                    case DrawSetupOp:
                        if (p + 17 <= span.Length) p += 17;
                        else return;
                        break;
                    case DefaultRenderingLayerOp:
                        if (p + 4 <= span.Length) p += 4;
                        else return;
                        break;
                    default:
                        return;
                }
            }
        }

        static void RegisterShaderPass(Shader shader)
        {
            var info = new ShaderPassInfo { Found = true, DrawnShader = shader.name };
            info.Passes.Add(("", new Dictionary<string, string>()));
            ((IDictionary)Field(typeof(ShaderPassInfo), "s_Cache").GetValue(null))[(shader.DrawnName, Shader.globalRenderPipeline)] = info;
        }

        Material FakeMaterial(string name, int queue, ulong handle)
        {
            var shader = Shader.Create(name, queue);
            RegisterShaderPass(shader);
            var material = new Material(shader) { m_Handle = handle, m_Dirty = false };
            m_OwnedAssets.Add(material);
            m_OwnedAssets.Add(shader);
            return material;
        }

        static FieldInfo Field(Type type, string name) =>
            type.GetField(name, BindingFlags.Static | BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public)
            ?? throw new InvalidOperationException($"Missing field {type.Name}.{name}");

        void Save(Type type, params string[] names)
        {
            foreach (var name in names)
                SaveField(Field(type, name));
        }

        void SaveField(FieldInfo field)
        {
            var value = field.GetValue(null);
            if (value is Array array && field.IsInitOnly)
            {
                var copy = (Array)array.Clone();
                m_Restore.Add(() => Array.Copy(copy, array, copy.Length));
                return;
            }
            if (value is IDictionary dict)
            {
                var copy = (IDictionary)Activator.CreateInstance(dict.GetType());
                foreach (DictionaryEntry e in dict) copy[e.Key] = e.Value;
                m_Restore.Add(() => { dict.Clear(); foreach (DictionaryEntry e in copy) dict[e.Key] = e.Value; });
                return;
            }
            if (value is IList list && field.IsInitOnly)
            {
                var copy = new ArrayList(list);
                m_Restore.Add(() => { list.Clear(); foreach (var item in copy) list.Add(item); });
                return;
            }
            if (value is HashSet<int> set && field.IsInitOnly)
            {
                var copy = new List<int>(set);
                m_Restore.Add(() => { set.Clear(); foreach (var item in copy) set.Add(item); });
                return;
            }
            m_Restore.Add(() => field.SetValue(null, value));
        }
    }
}
