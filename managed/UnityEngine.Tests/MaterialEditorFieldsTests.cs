using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public sealed class TestMaterialEditorFieldsNoOpShaderGUI : ShaderGUI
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

    [Collection("UnityRuntime")]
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
    CustomEditor ""UnityEngine.Tests.TestMaterialEditorFieldsNoOpShaderGUI""
}";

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
            var surfNoInst = ShaderUtil.CreateShaderAsset("Shader \"Tests/MESurfNo\" { SubShader { CGPROGRAM\n#pragma surface surf Lambert noinstancing\nENDCG } }", false);
            var inc = ShaderUtil.CreateShaderAsset(IncludePragmaSrc, false);

            Assert.False(ShaderUtil.HasInstancing(plain));
            Assert.True(ShaderUtil.HasInstancing(inst));
            Assert.False(ShaderUtil.HasInstancing(procOnly));
            Assert.True(ShaderUtil.HasInstancing(surfDef));
            Assert.False(ShaderUtil.HasInstancing(surfNoInst));

            const string unknownKey = "ShaderUtil.HasInstancing of a shader Unbound cannot read";
            Stubs.Forget(unknownKey);
            var capture = new LogCapture();
            var prev = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            try
            {
                Assert.False(ShaderUtil.HasInstancing(inc));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains(unknownKey, StringComparison.Ordinal));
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

            // ShaderProperty with [Toggle] drawer logs Stubs.Ignored; PropertiesGUI with external VC logs Stubs.Ignored.
            const string drawerKey = "UnityEditor.MaterialEditor.ShaderProperty.MaterialPropertyDrawer";
            const string vcKey = "UnityEditor.PropertyEditor.VersionControlBar";
            Stubs.Forget(drawerKey);
            Stubs.Forget(vcKey);

            var capture = new LogCapture();
            var prevLog = Debug.unityLogger.logHandler;
            string prevVc = VersionControlSettings.mode;
            Debug.unityLogger.logHandler = capture;
            var assemblies = (List<Assembly>)typeof(GameDomain)
                .GetField("s_Assemblies", BindingFlags.NonPublic | BindingFlags.Static)!.GetValue(null)!;
            bool addedAssembly = !assemblies.Contains(typeof(MaterialEditorFieldsTests).Assembly);
            if (addedAssembly) assemblies.Add(typeof(MaterialEditorFieldsTests).Assembly);

            var customShader = ShaderUtil.CreateShaderAsset(CustomGuiSrc, false);
            var customMat = new Material(customShader) { name = "CustomGuiMat" };
            MaterialEditor meCustom = null;

            try
            {
                meCustom = (MaterialEditor)Editor.CreateEditor(customMat);
                Assert.IsType<TestMaterialEditorFieldsNoOpShaderGUI>(meCustom.customShaderGUI);

                var toggledProp = MaterialEditor.GetMaterialProperty(new Object[] { mat }, "_Toggled");
                var valProp = MaterialEditor.GetMaterialProperty(new Object[] { mat }, "_Val");

                GUIUtility.BeginGUI(1, 901, 0);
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

                    // PropertiesGUI with external VC mode logs VersionControlBar ignored notice, dispatches custom ShaderGUI, and guards recursion.
                    VersionControlSettings.mode = "Perforce";
                    var customGui = (TestMaterialEditorFieldsNoOpShaderGUI)meCustom.customShaderGUI;
                    customGui.RecurseOnce = true;
                    meCustom.PropertiesGUI();
                    Assert.Equal(1, customGui.Calls);
                    Assert.False(customGui.RecursiveResult);
                }
                finally
                {
                    GUIUtility.EndGUI(1);
                }

                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains(drawerKey, StringComparison.Ordinal));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains(vcKey, StringComparison.Ordinal));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("PropertiesGUI() is being called recursively", StringComparison.Ordinal));
            }
            finally
            {
                if (addedAssembly) assemblies.Remove(typeof(MaterialEditorFieldsTests).Assembly);
                VersionControlSettings.mode = prevVc;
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
    }
}
