using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Runtime.Loader;
using Microsoft.CodeAnalysis;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public sealed class MaterialEditorFieldsTests
    {
        const string PlainSrc = @"Shader ""Tests/MEFieldsPlain""
{
    Properties
    {
        _Color (""Color"", Color) = (1,0.5,0.25,1)
        _EmissionColor (""Emission"", Color) = (0,0,0,1)
        _Val (""Val"", Float) = 2.5
        _Range (""Range"", Range(0, 10)) = 5
        _IntVal (""Int"", Integer) = 7
        _Vec (""Vec"", Vector) = (1,2,3,4)
        _MainTex (""Main"", 2D) = ""white"" {}
        [Toggle] _Toggled (""Toggled"", Float) = 0
    }
    SubShader { Pass { } }
}";

        const string InstancedSrc = @"Shader ""Tests/MEFieldsInst""
{
    Properties { _Val (""Val"", Float) = 1 }
    SubShader { Pass { CGPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile_instancing
ENDCG } }
}";

        const string IncludePragmaSrc = @"Shader ""Tests/MEFieldsInc""
{
    Properties { _Val (""Val"", Float) = 1 }
    SubShader { Pass { CGPROGRAM
#include_with_pragmas ""Extra.hlsl""
ENDCG } }
}";

        const string CustomGuiSrc = @"Shader ""Tests/MEFieldsCustom""
{
    Properties { _Val (""Val"", Float) = 1 }
    SubShader { Pass { } }
    CustomEditor ""MaterialEditorFieldsProbe.NoOpShaderGUI""
}";

        static readonly Lazy<Assembly> s_CustomGuiProbeAssembly = new Lazy<Assembly>(() =>
        {
            const string ProbeSource = @"
using UnityEditor;

namespace MaterialEditorFieldsProbe
{
    public sealed class NoOpShaderGUI : ShaderGUI
    {
        public int Calls;
        public bool RecurseOnce;
        public bool RecursiveResult = true;

        public override void OnGUI(MaterialEditor materialEditor, MaterialProperty[] properties)
        {
            Calls++;
            if (RecurseOnce)
            {
                RecurseOnce = false;
                RecursiveResult = materialEditor.PropertiesGUI();
            }
        }
    }
}
";
            var (image, pdb) = WideFloatsTests.Emit(WideFloatsTests.Compilation(
                ProbeSource, OptimizationLevel.Release, "MaterialEditorFieldsCustomGuiProbe", engine: true));
            return new AssemblyLoadContext("material editor fields custom gui " + Guid.NewGuid())
                .LoadFromStream(new MemoryStream(image), new MemoryStream(pdb));
        });

        sealed class LogCapture : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Entries.Add((logType, args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context)
                => Entries.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void ShaderUtilHasInstancingHandlesSourcePragmasAndUnknownIncludes()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            Assert.Throws<ArgumentNullException>(() => ShaderUtil.HasInstancing(null));

            var plain = ShaderUtil.CreateShaderAsset(PlainSrc, false);
            var inst = ShaderUtil.CreateShaderAsset(InstancedSrc, false);
            var procOnly = ShaderUtil.CreateShaderAsset("Shader \"Tests/MEProc\" { SubShader { Pass { CGPROGRAM\n#pragma instancing_options procedural:Setup\nENDCG } } }", false);
            var surfDef = ShaderUtil.CreateShaderAsset("Shader \"Tests/MESurf\" { SubShader { CGPROGRAM\n#pragma surface surf Lambert\nENDCG } }", false);
            var surfNoInst = ShaderUtil.CreateShaderAsset("Shader \"Tests/MESurfNo\" { SubShader { CGPROGRAM\n#pragma surface surf Lambert noinstancing // off\nENDCG } }", false);
            var commentSlashStar = ShaderUtil.CreateShaderAsset("Shader \"Tests/MEComment1\" { SubShader { Pass { CGPROGRAM\n// /* note\n#pragma multi_compile_instancing\n// */\nENDCG } } }", false);
            var multilineBlockEnd = ShaderUtil.CreateShaderAsset("Shader \"Tests/MEComment2\" { SubShader { Pass { CGPROGRAM\nfloat x; /*\n*/ #pragma multi_compile_instancing\nENDCG } } }", false);
            var inc = ShaderUtil.CreateShaderAsset(IncludePragmaSrc, false);
            var usePass = ShaderUtil.CreateShaderAsset("Shader \"Tests/MEUsePass\" { SubShader { usepass \"Standard/FORWARD\" } }", false);
            var fallback = ShaderUtil.CreateShaderAsset("Shader \"Tests/MEFallback\" { SubShader { Pass { } } FallBack \"Standard\" }", false);
            var multiSub = ShaderUtil.CreateShaderAsset("Shader \"Tests/MEMultiSub\" { Subshader { Pass { CGPROGRAM\n#pragma multi_compile_instancing\nENDCG } } Subshader { Pass { } } }", false);
            var rpTag = ShaderUtil.CreateShaderAsset("Shader \"Tests/MERpTag\" { SubShader { Tags { \"renderpipeline\"=\"UniversalPipeline\" } Pass { CGPROGRAM\n#pragma multi_compile_instancing\nENDCG } } }", false);
            var lodLower = ShaderUtil.CreateShaderAsset("Shader \"Tests/MELod\" { SubShader { lod 200 Pass { CGPROGRAM\n#pragma multi_compile_instancing\nENDCG } } }", false);
            var strUrlBeforeFallback = ShaderUtil.CreateShaderAsset("Shader \"http://Tests/MEUrl\" { SubShader { Pass { } } FallBack \"Standard\" }", false);
            var excl = ShaderUtil.CreateShaderAsset("Shader \"Tests/MEExcl\" { SubShader { Pass { CGPROGRAM\n#pragma exclude_renderers d3d11\n#pragma multi_compile_instancing\nENDCG } } }", false);
            var diskStyle = Shader.Create("Tests/MEDiskUnreadable", 2000);

            Assert.False(ShaderUtil.HasInstancing(plain));
            Assert.True(ShaderUtil.HasInstancing(inst));
            Assert.False(ShaderUtil.HasInstancing(procOnly));
            Assert.True(ShaderUtil.HasInstancing(surfDef));
            Assert.False(ShaderUtil.HasInstancing(surfNoInst));
            Assert.True(ShaderUtil.HasInstancing(commentSlashStar));
            Assert.True(ShaderUtil.HasInstancing(multilineBlockEnd));

            const string unknownKey = "ShaderUtil.HasInstancing of a shader Unbound cannot read";
            var capture = new LogCapture();
            var prev = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            try
            {
                foreach (var unknownShader in new[] { inc, usePass, fallback, multiSub, rpTag, lodLower, strUrlBeforeFallback, excl, diskStyle })
                {
                    capture.Entries.Clear();
                    Stubs.Forget(unknownKey);
                    Assert.False(ShaderUtil.HasInstancing(unknownShader));
                    Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains(unknownKey, StringComparison.Ordinal));
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
            }
        }

        [Fact]
        public void MaterialEditorFieldHelpersAndIgnoredNoticesBehaveAsMeasured()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var plain = ShaderUtil.CreateShaderAsset(PlainSrc, false);
            var inst = ShaderUtil.CreateShaderAsset(InstancedSrc, false);
            var mat = new Material(plain) { name = "FieldMat" };
            var instMat = new Material(inst) { name = "InstFieldMat" };
            var me = (MaterialEditor)Editor.CreateEditor(mat);
            var meInst = (MaterialEditor)Editor.CreateEditor(instMat);

            Assert.Throws<ArgumentNullException>(() => InternalEditorUtility.BumpMapTextureNeedsFixingInternal(null, "_BumpMap", true));
            Assert.Throws<ArgumentNullException>(() => InternalEditorUtility.FixNormalmapTextureInternal(null, "_BumpMap"));
            Assert.False(InternalEditorUtility.BumpMapTextureNeedsFixingInternal(mat, "_BumpMap", true));

            // Editor.firstInspectedEditor & MaterialEditor.isVisible
            Assert.False(me.firstInspectedEditor);
            Assert.False(me.isVisible);
            InternalEditorUtility.SetIsInspectorExpanded(mat, true);
            Assert.True(me.isVisible);
            InternalEditorUtility.SetIsInspectorExpanded(mat, false);
            Assert.False(me.isVisible);
            me.firstInspectedEditor = true;
            Assert.True(me.isVisible);
            me.firstInspectedEditor = false;

            // EditorGUI.lineHeight & GetRectsForMiniThumbnailField
            Assert.Equal(18f, EditorGUI.lineHeight);
            EditorGUI.lineHeight = 20f;
            Assert.Equal(20f, EditorGUI.lineHeight);
            EditorGUI.lineHeight = 18f;

            float savedLw = EditorGUIUtility.labelWidth;
            int savedIndent = EditorGUI.indentLevel;
            try
            {
                EditorGUIUtility.labelWidth = 150f;
                EditorGUI.indentLevel = 0;
                EditorGUI.GetRectsForMiniThumbnailField(new Rect(10f, 20f, 300f, 18f), out var thumb, out var label);
                Assert.Equal(new Rect(10f, 20f, 32f, 18f), thumb);
                Assert.Equal(new Rect(40f, 20f, 120f, 18f), label);
            }
            finally
            {
                EditorGUIUtility.labelWidth = savedLw;
                EditorGUI.indentLevel = savedIndent;
            }

            // IsInstancingEnabled requires both shader support and mat.enableInstancing.
            mat.enableInstancing = true;
            Assert.False(me.IsInstancingEnabled());
            instMat.enableInstancing = false;
            Assert.False(meInst.IsInstancingEnabled());
            instMat.enableInstancing = true;
            Assert.True(meInst.IsInstancingEnabled());

            // ShaderProperty with [Toggle] drawer logs Stubs.Ignored; PropertiesGUI with external VC & AnimationMode log Stubs.Ignored.
            const string drawerKey = "UnityEditor.MaterialEditor.ShaderProperty.MaterialPropertyDrawer";
            const string vcKey = "UnityEditor.PropertyEditor.VersionControlBar";
            const string animKey = "UnityEditor.MaterialEditor.PropertiesGUI.AnimationMode";
            Stubs.Forget(drawerKey);
            Stubs.Forget(vcKey);
            Stubs.Forget(animKey);

            var capture = new LogCapture();
            var prevLog = Debug.unityLogger.logHandler;
            var prevEvent = Event.current;
            var vcModeField = typeof(VersionControlSettings).GetField("s_SetMode", BindingFlags.Static | BindingFlags.NonPublic)!;
            var prevVc = vcModeField.GetValue(null);
            var assemblies = (List<Assembly>)typeof(GameDomain)
                .GetField("s_Assemblies", BindingFlags.NonPublic | BindingFlags.Static)!.GetValue(null)!;
            var genField = typeof(GameDomain).GetField("s_Generation", BindingFlags.NonPublic | BindingFlags.Static)!;
            var typeCacheForField = typeof(TypeCache).GetField("s_CachedFor", BindingFlags.NonPublic | BindingFlags.Static)!;
            void InvalidateDomainCaches()
            {
                genField.SetValue(null, (int)genField.GetValue(null)! + 1);
                typeCacheForField.SetValue(null, null);
            }
            var probeAsm = s_CustomGuiProbeAssembly.Value;
            var probeGuiType = probeAsm.GetType("MaterialEditorFieldsProbe.NoOpShaderGUI")!;
            bool addedAssembly = false;
            MaterialEditor meCustom = null;

            try
            {
                Debug.unityLogger.logHandler = capture;
                if (!assemblies.Contains(probeAsm))
                {
                    assemblies.Add(probeAsm);
                    addedAssembly = true;
                    InvalidateDomainCaches();
                }

                var customShader = ShaderUtil.CreateShaderAsset(CustomGuiSrc, false);
                var customMat = new Material(customShader) { name = "CustomGuiMat" };
                meCustom = (MaterialEditor)Editor.CreateEditor(customMat);
                Assert.Equal(probeGuiType, meCustom.customShaderGUI?.GetType());

                var toggledProp = MaterialEditor.GetMaterialProperty(new Object[] { mat }, "_Toggled");
                var valProp = MaterialEditor.GetMaterialProperty(new Object[] { mat }, "_Val");

                GUIUtility.BeginGUI(0, 911, 1);
                try
                {
                    Event.current = new Event { type = EventType.Repaint };
                    me.ShaderProperty(new Rect(0, 0, 200, 18), toggledProp, "Toggled");

                    var ex = Assert.Throws<ArgumentException>(() => me.TextureProperty(new Rect(0, 0, 200, 64), valProp, "Bad", false));
                    Assert.Equal("The MaterialProperty '_Val' should be of type 'Texture' (its type is 'Float)'", ex.Message);
                    // Balance BeginProperty left open when TextureProperty threw before EndProperty.
                    MaterialProperty.ClearStack();

                    // CalculateClosestQueueIndexToValue picks closest non-FromShader queue (2000, 2450, 3000).
                    Assert.Equal(1, MaterialEditor.CalculateClosestQueueIndexToValue(1000));
                    Assert.Equal(1, MaterialEditor.CalculateClosestQueueIndexToValue(2000));
                    Assert.Equal(2, MaterialEditor.CalculateClosestQueueIndexToValue(2400));
                    Assert.Equal(2, MaterialEditor.CalculateClosestQueueIndexToValue(2450));
                    Assert.Equal(2, MaterialEditor.CalculateClosestQueueIndexToValue(2600));
                    Assert.Equal(3, MaterialEditor.CalculateClosestQueueIndexToValue(3000));
                    Assert.Equal(3, MaterialEditor.CalculateClosestQueueIndexToValue(4000));
                }
                finally
                {
                    GUIUtility.EndGUI(1);
                }

                // PropertiesGUI with !firstInspectedEditor splits/restores BeginVertical, logs VersionControlBar notice, and dispatches custom ShaderGUI.
                VersionControlSettings.mode = "Perforce";
                var customGui = meCustom.customShaderGUI!;
                var callsField = probeGuiType.GetField("Calls")!;
                var recurseField = probeGuiType.GetField("RecurseOnce")!;
                var recursiveResultField = probeGuiType.GetField("RecursiveResult")!;
                var markerStyle = new GUIStyle { name = "TestVerticalStyle" };
                foreach (var evType in new[] { EventType.Layout, EventType.Repaint })
                {
                    Event.current = new Event { type = evType };
                    GUIUtility.BeginGUI(0, 915, 1);
                    try
                    {
                        GUILayout.BeginArea(new Rect(0, 0, 400, 400));
                        EditorGUILayout.BeginVertical(markerStyle);
                        meCustom.PropertiesGUI();
                        Assert.Same(markerStyle, GUILayoutUtility.topLevel.style);
                        EditorGUILayout.EndVertical();
                        GUILayout.EndArea();
                    }
                    finally
                    {
                        GUIUtility.EndGUI(1);
                    }
                }
                Assert.Equal(2, (int)callsField.GetValue(customGui)!);

                // Recursive PropertiesGUI guard + AnimationMode.InAnimationMode() loud notice.
                GUIUtility.BeginGUI(0, 916, 1);
                try
                {
                    meCustom.firstInspectedEditor = true;
                    recurseField.SetValue(customGui, true);
                    Event.current = new Event { type = EventType.Repaint };
                    meCustom.PropertiesGUI();
                    Assert.Equal(3, (int)callsField.GetValue(customGui)!);
                    Assert.False((bool)recursiveResultField.GetValue(customGui)!);

                    AnimationMode.StartAnimationMode();
                    try
                    {
                        Event.current = new Event { type = EventType.Repaint };
                        meCustom.PropertiesGUI();
                    }
                    finally
                    {
                        AnimationMode.StopAnimationMode();
                    }

                    // EnableInstancingField() and IsInstancingEnabled() throw ArgumentNullException when m_Shader is null (matching Unity 6000.0).
                    var nullShaderField = typeof(MaterialEditor).GetField("m_Shader", BindingFlags.Instance | BindingFlags.NonPublic)!;
                    var savedShader = nullShaderField.GetValue(me);
                    nullShaderField.SetValue(me, null);
                    try
                    {
                        Assert.Throws<ArgumentNullException>(() => me.EnableInstancingField());
                        Assert.Throws<ArgumentNullException>(() => me.IsInstancingEnabled());
                    }
                    finally
                    {
                        nullShaderField.SetValue(me, savedShader);
                    }
                }
                finally
                {
                    GUIUtility.EndGUI(1);
                }

                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains(drawerKey, StringComparison.Ordinal));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains(vcKey, StringComparison.Ordinal));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains(animKey, StringComparison.Ordinal));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("PropertiesGUI() is being called recursively", StringComparison.Ordinal));
            }
            finally
            {
                if (addedAssembly)
                {
                    assemblies.Remove(probeAsm);
                    InvalidateDomainCaches();
                }
                vcModeField.SetValue(null, prevVc);
                Event.current = prevEvent;
                Debug.unityLogger.logHandler = prevLog;
                Object.DestroyImmediate(me);
                Object.DestroyImmediate(meInst);
                if (meCustom != null) Object.DestroyImmediate(meCustom);
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsStubsNotImplementedForBatch5bMembers()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            var plain = ShaderUtil.CreateShaderAsset(PlainSrc, false);
            var mat = new Material(plain) { name = "UnmFieldMat" };
            var me = (MaterialEditor)Editor.CreateEditor(mat);
            var prop = MaterialEditor.GetMaterialProperty(new Object[] { mat }, "_Val");
            var texProp = MaterialEditor.GetMaterialProperty(new Object[] { mat }, "_MainTex");

            string[] expectedKeys =
            {
                "UnityEditor.Editor.firstInspectedEditor",
                "UnityEditor.EditorGUI.PowerSlider",
                "UnityEditor.EditorGUI.GetRectsForMiniThumbnailField",
                "UnityEditor.EditorGUI.lineHeight",
                "UnityEditor.ShaderUtil.HasInstancing",
                "UnityEditorInternal.InternalEditorUtility.BumpMapTextureNeedsFixingInternal",
                "UnityEditorInternal.InternalEditorUtility.FixNormalmapTextureInternal",
                "UnityEditorInternal.InternalEditorUtility.FixNormalmapTexture",
                "UnityEditor.MaterialEditor.isVisible",
                "UnityEditor.MaterialEditor.RangeProperty",
                "UnityEditor.MaterialEditor.IntegerProperty",
                "UnityEditor.MaterialEditor.FloatProperty",
                "UnityEditor.MaterialEditor.ColorProperty",
                "UnityEditor.MaterialEditor.VectorProperty",
                "UnityEditor.MaterialEditor.TextureScaleOffsetProperty",
                "UnityEditor.MaterialEditor.TextureProperty",
                "UnityEditor.MaterialEditor.TexturePropertyMiniThumbnail",
                "UnityEditor.MaterialEditor.TexturePropertySingleLine",
                "UnityEditor.MaterialEditor.TexturePropertyWithHDRColor",
                "UnityEditor.MaterialEditor.TexturePropertyTwoLines",
                "UnityEditor.MaterialEditor.ShaderProperty",
                "UnityEditor.MaterialEditor.DefaultShaderProperty",
                "UnityEditor.MaterialEditor.RenderQueueField",
                "UnityEditor.MaterialEditor.EnableInstancingField",
                "UnityEditor.MaterialEditor.IsInstancingEnabled",
                "UnityEditor.MaterialEditor.DoubleSidedGIField",
                "UnityEditor.MaterialEditor.LightmapEmissionProperty",
                "UnityEditor.MaterialEditor.EmissionEnabledProperty",
                "UnityEditor.MaterialEditor.LightmapEmissionFlagsProperty",
                "UnityEditor.MaterialEditor.HelpBoxWithButton",
                "UnityEditor.MaterialEditor.TextureCompatibilityWarning",
                "UnityEditor.MaterialEditor.PropertiesGUI",
                "UnityEditor.MaterialEditor.PropertiesDefaultGUI",
            };
            foreach (var k in expectedKeys) Stubs.Forget(k);

            var capture = new LogCapture();
            var prev = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            try
            {
                _ = me.firstInspectedEditor;
                _ = EditorGUI.PowerSlider(new Rect(0, 0, 100, 18), "P", 1f, 0f, 10f, 1f);
                EditorGUI.GetRectsForMiniThumbnailField(new Rect(0, 0, 100, 18), out _, out _);
                _ = EditorGUI.lineHeight;
                _ = ShaderUtil.HasInstancing(plain);
                _ = InternalEditorUtility.BumpMapTextureNeedsFixingInternal(mat, "_BumpMap", true);
                InternalEditorUtility.FixNormalmapTextureInternal(mat, "_BumpMap");
                InternalEditorUtility.FixNormalmapTexture(texProp);
                _ = me.isVisible;
                _ = me.RangeProperty(new Rect(0, 0, 100, 18), prop, "R");
                _ = me.IntegerProperty(new Rect(0, 0, 100, 18), prop, "I");
                _ = me.FloatProperty(new Rect(0, 0, 100, 18), prop, "F");
                _ = me.ColorProperty(new Rect(0, 0, 100, 18), prop, "C");
                _ = me.VectorProperty(new Rect(0, 0, 100, 18), prop, "V");
                _ = me.TextureScaleOffsetProperty(new Rect(0, 0, 100, 36), texProp);
                _ = me.TextureProperty(new Rect(0, 0, 100, 64), texProp, "T");
                _ = me.TexturePropertyMiniThumbnail(new Rect(0, 0, 100, 18), texProp, "M", "");
                _ = me.TexturePropertySingleLine(new GUIContent("S"), texProp);
                _ = me.TexturePropertyWithHDRColor(new GUIContent("H"), texProp, prop, true);
                _ = me.TexturePropertyTwoLines(new GUIContent("2"), texProp, prop, new GUIContent("B"), prop);
                me.ShaderProperty(new Rect(0, 0, 100, 18), prop, "S");
#pragma warning disable 0618
                me.ShaderProperty(plain, 0);
#pragma warning restore 0618
                me.DefaultShaderProperty(new Rect(0, 0, 100, 18), prop, "D");
                me.RenderQueueField(new Rect(0, 0, 100, 18));
                _ = me.EnableInstancingField();
                _ = me.IsInstancingEnabled();
                _ = me.DoubleSidedGIField();
                me.LightmapEmissionProperty(new Rect(0, 0, 100, 18), 0);
                _ = me.EmissionEnabledProperty();
                me.LightmapEmissionFlagsProperty(0, true);
                _ = me.HelpBoxWithButton(new GUIContent("M"), new GUIContent("B"));
                me.TextureCompatibilityWarning(texProp);
                _ = me.PropertiesGUI();
                me.PropertiesDefaultGUI(new[] { prop });

                foreach (var k in expectedKeys)
                    Assert.Contains(capture.Entries, e => e.Message.Contains(k, StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prev;
                Object.DestroyImmediate(me);
            }
        }

        [Fact]
        public void InteractiveWriteBacksAndTextureValidatorWorkAsExpected()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            var plain = ShaderUtil.CreateShaderAsset(PlainSrc, false);
            var inst = ShaderUtil.CreateShaderAsset(InstancedSrc, false);
            var mat1 = new Material(plain) { name = "WBMat1", doubleSidedGI = false };
            var mat2 = new Material(plain) { name = "WBMat2", doubleSidedGI = false };
            mat1.SetFloat("_Val", 1f);
            mat2.SetFloat("_Val", 1f);
            mat1.SetInteger("_IntVal", 3);
            mat2.SetInteger("_IntVal", 3);
            mat1.SetColor("_EmissionColor", Color.black);
            mat2.SetColor("_EmissionColor", Color.black);
            mat1.globalIlluminationFlags = MaterialGlobalIlluminationFlags.EmissiveIsBlack;
            mat2.globalIlluminationFlags = MaterialGlobalIlluminationFlags.EmissiveIsBlack;

            var inst1 = new Material(inst) { name = "WBInst1", enableInstancing = false };
            var inst2 = new Material(inst) { name = "WBInst2", enableInstancing = false };

            var meMulti = (MaterialEditor)Editor.CreateEditor(new Object[] { mat1, mat2 });
            var meInst = (MaterialEditor)Editor.CreateEditor(new Object[] { inst1, inst2 });
            var tex2d = new Texture2D(2, 2) { name = "Val2D" };
            var cube = new Cubemap(2, TextureFormat.RGBA32, false) { name = "ValCube" };

            var darkPopupField = typeof(EditorStyles).GetField("s_DarkPopup", BindingFlags.Static | BindingFlags.NonPublic)!;
            var lightPopupField = typeof(EditorStyles).GetField("s_LightPopup", BindingFlags.Static | BindingFlags.NonPublic)!;
            var savedDarkPopup = darkPopupField.GetValue(null);
            var savedLightPopup = lightPopupField.GetValue(null);
            var fakePopup = new GUIStyle { name = "MiniPopup", fixedHeight = 18 };
            darkPopupField.SetValue(null, fakePopup);
            lightPopupField.SetValue(null, fakePopup);
            EditorStyles.SetToggleForTests(new GUIStyle { name = "toggle", fixedWidth = 14, fixedHeight = 14 });
            var prevEvent = Event.current;
            float savedLw = EditorGUIUtility.labelWidth;
            float savedFw = EditorGUIUtility.fieldWidth;
            var savedIme = Input.imeCompositionMode;
            EditorGUIUtility.labelWidth = 100f;
            EditorGUIUtility.fieldWidth = 64f;

            GUI.ResetState();
            GUIUtility.hotControl = 0;
            GUIUtility.keyboardControl = 0;

            void Pass(Event e, Action body, int instance = 912)
            {
                Event.current = e;
                GUIUtility.BeginGUI(0, instance, 1);
                try { body(); }
                finally { GUIUtility.EndGUI(1); }
            }

            try
            {
                // 1. TextureValidator dimension filtering
                var desiredField = typeof(MaterialEditor).GetField("m_DesiredTexdim", BindingFlags.Instance | BindingFlags.NonPublic)!;
                var validatorMethod = typeof(MaterialEditor).GetMethod("TextureValidator", BindingFlags.Instance | BindingFlags.NonPublic)!;
                Object Validate(TextureDimension dim, Object[] refs)
                {
                    desiredField.SetValue(meMulti, dim);
                    return (Object)validatorMethod.Invoke(meMulti, new object[] { refs, typeof(Texture), null, (EditorGUI.ObjectFieldValidatorOptions)0 });
                }
                Assert.Same(tex2d, Validate(TextureDimension.Tex2D, new Object[] { mat1, cube, tex2d }));
                Assert.Null(Validate(TextureDimension.Tex2D, new Object[] { mat1, cube }));
                Assert.Same(cube, Validate(TextureDimension.Cube, new Object[] { tex2d, cube }));
                Assert.Same(cube, Validate(TextureDimension.Any, new Object[] { mat1, cube, tex2d }));

                // 2. EnableInstancingField(Rect) click write-back across multiple targets
                var toggleRect = new Rect(0, 0, 200, 18);
                var clickPos = new Vector2(106f, 9f);
                Pass(new Event { type = EventType.MouseDown, button = 0, mousePosition = clickPos }, () => meInst.EnableInstancingField(toggleRect));
                Pass(new Event { type = EventType.MouseUp, button = 0, mousePosition = clickPos }, () => meInst.EnableInstancingField(toggleRect));
                Assert.True(inst1.enableInstancing);
                Assert.True(inst2.enableInstancing);

                // 3. DoubleSidedGIField() click write-back across multiple targets
                Rect dsRect = default;
                void DrawDs(Event e) => Pass(e, () =>
                {
                    GUILayout.BeginArea(new Rect(0, 0, 300, 100));
                    meMulti.DoubleSidedGIField();
                    dsRect = GUILayoutUtility.GetLastRect();
                    GUILayout.EndArea();
                }, instance: 913);
                DrawDs(new Event { type = EventType.Layout });
                DrawDs(new Event { type = EventType.Repaint });
                var dsClick = new Vector2(dsRect.x + 106f, dsRect.center.y);
                DrawDs(new Event { type = EventType.Layout });
                DrawDs(new Event { type = EventType.MouseDown, button = 0, mousePosition = dsClick });
                DrawDs(new Event { type = EventType.Layout });
                DrawDs(new Event { type = EventType.MouseUp, button = 0, mousePosition = dsClick });
                Assert.True(mat1.doubleSidedGI);
                Assert.True(mat2.doubleSidedGI);

                // 4. EmissionEnabledProperty() click write-back toggles EmissiveIsBlack -> defaultEnabled + Undo
                Undo.IncrementCurrentGroup();
                Rect emitRect = default;
                bool emitRet = false;
                void DrawEmit(Event e) => Pass(e, () =>
                {
                    GUILayout.BeginArea(new Rect(0, 0, 300, 100));
                    emitRet = meMulti.EmissionEnabledProperty();
                    emitRect = GUILayoutUtility.GetLastRect();
                    GUILayout.EndArea();
                }, instance: 914);
                DrawEmit(new Event { type = EventType.Layout });
                DrawEmit(new Event { type = EventType.Repaint });
                var emitClick = new Vector2(emitRect.x + 106f, emitRect.center.y);
                DrawEmit(new Event { type = EventType.Layout });
                DrawEmit(new Event { type = EventType.MouseDown, button = 0, mousePosition = emitClick });
                DrawEmit(new Event { type = EventType.Layout });
                DrawEmit(new Event { type = EventType.MouseUp, button = 0, mousePosition = emitClick });
                Undo.FlushUndoRecordObjects();
                Assert.True(emitRet);
                Assert.NotEqual(MaterialGlobalIlluminationFlags.EmissiveIsBlack, mat1.globalIlluminationFlags);
                Assert.Equal(mat1.globalIlluminationFlags, mat2.globalIlluminationFlags);
                Assert.Contains("Emission Flags", Undo.GetCurrentGroupName(), StringComparison.Ordinal);

                // 5. FloatProperty & IntegerProperty text-field commit write-backs across 2 targets
                var pVal = MaterialEditor.GetMaterialProperty(new Object[] { mat1, mat2 }, "_Val");
                var pInt = MaterialEditor.GetMaterialProperty(new Object[] { mat1, mat2 }, "_IntVal");
                var fieldRect = new Rect(0, 0, 200, 18);
                var fieldClick = new Vector2(150f, 9f);
                void ResetFocus()
                {
                    EditorGUI.s_RecycledEditor.EndEditing();
                    EditorGUI.s_DelayedTextEditor.EndEditing();
                    GUIUtility.hotControl = 0;
                    GUIUtility.keyboardControl = 0;
                    EditorGUIUtility.editingTextField = false;
                    Input.imeCompositionMode = IMECompositionMode.Auto;
                }
                ResetFocus();
                void DrawFloat(Event e) => Pass(e, () => meMulti.FloatProperty(fieldRect, pVal, "Val"), instance: 915);
                DrawFloat(new Event { type = EventType.MouseDown, button = 0, mousePosition = fieldClick });
                DrawFloat(new Event { type = EventType.MouseUp, button = 0, mousePosition = fieldClick });
                DrawFloat(new Event { type = EventType.KeyDown, character = '4' });
                DrawFloat(new Event { type = EventType.KeyDown, character = '2' });
                DrawFloat(new Event { type = EventType.KeyDown, keyCode = KeyCode.Return });
                Assert.Equal(42f, mat1.GetFloat("_Val"));
                Assert.Equal(42f, mat2.GetFloat("_Val"));

                ResetFocus();
                void DrawInt(Event e) => Pass(e, () => meMulti.IntegerProperty(fieldRect, pInt, "Int"), instance: 916);
                DrawInt(new Event { type = EventType.MouseDown, button = 0, mousePosition = fieldClick });
                DrawInt(new Event { type = EventType.MouseUp, button = 0, mousePosition = fieldClick });
                DrawInt(new Event { type = EventType.KeyDown, character = '1' });
                DrawInt(new Event { type = EventType.KeyDown, character = '9' });
                DrawInt(new Event { type = EventType.KeyDown, keyCode = KeyCode.Return });
                Assert.Equal(19, mat1.GetInteger("_IntVal"));
                Assert.Equal(19, mat2.GetInteger("_IntVal"));

                // 6. RenderQueueField DelayedIntField commit clamps [-1, 5000] across 2 targets + Undo
                ResetFocus();
                var rqRect = new Rect(0, 0, 300, 18);
                var rqNumClick = new Vector2(280f, 9f);
                Undo.IncrementCurrentGroup();
                void DrawRq(Event e) => Pass(e, () =>
                {
                    GUI.BeginGroup(new Rect(0, 0, 400, 100));
                    try { meMulti.RenderQueueField(rqRect); }
                    finally { GUI.EndGroup(); }
                }, instance: 917);
                DrawRq(new Event { type = EventType.MouseDown, button = 0, clickCount = 1, mousePosition = rqNumClick });
                DrawRq(new Event { type = EventType.MouseUp, button = 0, clickCount = 1, mousePosition = rqNumClick });
                foreach (char c in "9999")
                    DrawRq(new Event { type = EventType.KeyDown, character = c });
                DrawRq(new Event { type = EventType.KeyDown, keyCode = KeyCode.Return, character = '\n' });
                Undo.FlushUndoRecordObjects();
                Assert.Equal(5000, mat1.renderQueue);
                Assert.Equal(5000, mat2.renderQueue);
                Assert.Contains("Render Queue", Undo.GetCurrentGroupName(), StringComparison.Ordinal);

                // 7. LightmapEmissionProperty PopupMenuChanged preserves EmissiveIsBlack bit while updating Realtime/Baked
                mat1.globalIlluminationFlags = MaterialGlobalIlluminationFlags.BakedEmissive | MaterialGlobalIlluminationFlags.EmissiveIsBlack;
                mat2.globalIlluminationFlags = MaterialGlobalIlluminationFlags.BakedEmissive | MaterialGlobalIlluminationFlags.EmissiveIsBlack;
                Pass(new Event { type = EventType.ExecuteCommand, commandName = "PopupMenuChanged" }, () =>
                {
                    int before = GUIUtility.GetControlID(FocusType.Passive);
                    // IntPopup inside LightmapEmissionProperty takes 1 label ID + 1 popup ID (before + 2) or popup ID directly; probe first via info on before + 1 and before + 2
                    var info = new EditorGUI.PopupCallbackInfo(before + 1);
                    info.SetEnumValueDelegate(null, null, 0); // index 0 = RealtimeEmissive
                    EditorGUI.PopupCallbackInfo.instance = info;
                    meMulti.LightmapEmissionProperty(new Rect(0, 0, 260, 18), 0);
                });
                Assert.Equal(MaterialGlobalIlluminationFlags.RealtimeEmissive | MaterialGlobalIlluminationFlags.EmissiveIsBlack, mat1.globalIlluminationFlags);
                Assert.Equal(MaterialGlobalIlluminationFlags.RealtimeEmissive | MaterialGlobalIlluminationFlags.EmissiveIsBlack, mat2.globalIlluminationFlags);
            }
            finally
            {
                EditorGUI.PopupCallbackInfo.instance = null;
                GUI.ResetState();
                EditorGUI.s_RecycledEditor.EndEditing();
                EditorGUI.s_DelayedTextEditor.EndEditing();
                GUIUtility.hotControl = 0;
                GUIUtility.keyboardControl = 0;
                EditorGUIUtility.editingTextField = false;
                Input.imeCompositionMode = savedIme;
                Event.current = prevEvent;
                EditorGUIUtility.labelWidth = savedLw;
                EditorGUIUtility.fieldWidth = savedFw;
                EditorStyles.SetToggleForTests(null);
                darkPopupField.SetValue(null, savedDarkPopup);
                lightPopupField.SetValue(null, savedLightPopup);
                Object.DestroyImmediate(meMulti);
                Object.DestroyImmediate(meInst);
                Object.DestroyImmediate(tex2d);
                Object.DestroyImmediate(cube);
            }
        }
    }
}
