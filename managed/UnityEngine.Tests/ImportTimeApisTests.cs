using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Editor APIs a project's import reaches that were stubs (they said "not implemented"): each
    /// now does what Unity's own C# does (ArrayUtility, Undo.selectionUndoRedoPerformed,
    /// ShaderUtil.RegisterShader) or what a project without an inspector window gets.
    /// </summary>
    [Collection("Frames")]
    public sealed class ImportTimeApisTests : IDisposable
    {
        readonly ILogHandler m_Handler = Debug.unityLogger.logHandler;
        readonly Capture m_Logs = new Capture();

        public ImportTimeApisTests() { Debug.unityLogger.logHandler = m_Logs; }

        public void Dispose() => Debug.unityLogger.logHandler = m_Handler;

        sealed class Capture : ILogHandler
        {
            internal readonly List<string> Lines = new List<string>();
            public void LogException(Exception exception, Object context) => Lines.Add(exception.Message);
            public void LogFormat(LogType type, Object context, string format, params object[] args) =>
                Lines.Add(type + ": " + string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args));
        }

        [Fact]
        public void ArrayUtilityContainsFindsTheItem()
        {
            Assert.True(ArrayUtility.Contains(new[] { "a", "b" }, "b"));
            Assert.False(ArrayUtility.Contains(new[] { "a", "b" }, "c"));
            Assert.True(ArrayUtility.Contains(new string[] { null }, null));
            Assert.Throws<ArgumentNullException>(() => ArrayUtility.Contains<int>(null, 1));
            Assert.Empty(m_Logs.Lines);
        }

        [Fact]
        public void ARegisteredShaderIsFoundByItsName()
        {
            var shader = ShaderUtil.CreateShaderAsset("Shader \"Tests/ImportTimeApis/Registered\" { SubShader { Pass { } } }");
            try
            {
                // Not findable until it is registered.
                Shader.Unregister(shader);
                Assert.Null(Shader.Find("Tests/ImportTimeApis/Registered"));
                ShaderUtil.RegisterShader(shader);
                Assert.Same(shader, Shader.Find("Tests/ImportTimeApis/Registered"));
                Assert.Throws<ArgumentNullException>(() => ShaderUtil.RegisterShader(null));
                // A destroyed shader is a missing reference, as for other object arguments.
                var gone = ShaderUtil.CreateShaderAsset("Shader \"Tests/ImportTimeApis/Gone\" { SubShader { Pass { } } }");
                Object.DestroyImmediate(gone);
                Assert.Throws<MissingReferenceException>(() => ShaderUtil.RegisterShader(gone));
                Assert.Empty(m_Logs.Lines);
            }
            finally { Object.DestroyImmediate(shader); }
        }

        [Fact]
        public void UndoingASelectionChangeSaysSo()
        {
            var go = new GameObject("Selected");
            var heard = new List<Undo.UndoRedoType>();
            Action<Undo.UndoRedoType> listener = type => heard.Add(type);
            var previous = Selection.objects;
            Undo.selectionUndoRedoPerformed += listener;
            try
            {
                Undo.ClearAll();
                Undo.IncrementCurrentGroup();
                Selection.activeObject = go;
                Undo.IncrementCurrentGroup();
                Undo.PerformUndo();
                Undo.PerformRedo();
                Assert.Equal(new[] { Undo.UndoRedoType.Undo, Undo.UndoRedoType.Redo }, heard);
                Assert.DoesNotContain(m_Logs.Lines, l => l.Contains("not implemented"));
            }
            finally
            {
                Undo.selectionUndoRedoPerformed -= listener;
                Selection.objects = previous;
                Undo.ClearAll();
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void ImportTimeObjectsAreMadeWithoutNotices()
        {
            // A notice is logged once per member in a process: forget earlier tests' uses.
            foreach (var member in new[]
            {
                "UnityEditor.ActiveEditorTracker.ForceRebuild",
                "UnityEditor.TrueTypeFontImporter.ctor",
                "UnityEditor.Presets.PresetManager.ctor",
                "UnityEditor.ComputeShaderImporter.ctor",
                "UnityEditorInternal.AssemblyDefinitionImporter.ctor",
                "UnityEditorInternal.AssemblyDefinitionReferenceImporter.ctor",
            })
                Stubs.Forget(member);
            ActiveEditorTracker.sharedTracker.ForceRebuild();
            Assert.Empty(ActiveEditorTracker.sharedTracker.activeEditors);
            // A font's importer, as a font's import makes it from its .meta, and the preset settings.
            var font = AssetImporter.FromMeta("Assets/Fonts/Body.ttf", "9123456789abcdef0123456789abcdef", "TrueTypeFontImporter",
                TestYaml.DocumentBody("TrueTypeFontImporter:\n  fontSize: 16\n"));
            Assert.IsType<TrueTypeFontImporter>(font);
            Object.DestroyImmediate(font);
            var compute = AssetImporter.FromMeta("Assets/Shaders/Blur.compute", "a123456789abcdef0123456789abcdef", "ComputeShaderImporter",
                TestYaml.DocumentBody("ComputeShaderImporter:\n  externalObjects: {}\n"));
            Assert.IsType<UnityEditor.ComputeShaderImporter>(compute);
            Object.DestroyImmediate(compute);
            var asmdef = AssetImporter.FromMeta("Assets/Code/Game.asmdef", "b123456789abcdef0123456789abcdef", "AssemblyDefinitionImporter",
                TestYaml.DocumentBody("AssemblyDefinitionImporter:\n  externalObjects: {}\n"));
            Assert.IsType<UnityEditorInternal.AssemblyDefinitionImporter>(asmdef);
            Object.DestroyImmediate(asmdef);
            var asmref = AssetImporter.FromMeta("Assets/Code/Game.asmref", "c123456789abcdef0123456789abcdef", "AssemblyDefinitionReferenceImporter",
                TestYaml.DocumentBody("AssemblyDefinitionReferenceImporter:\n  externalObjects: {}\n"));
            Assert.IsType<UnityEditorInternal.AssemblyDefinitionReferenceImporter>(asmref);
            Object.DestroyImmediate(asmref);
            var presets = new UnityEditor.Presets.PresetManager();
            Object.DestroyImmediate(presets);
            Assert.DoesNotContain(m_Logs.Lines, l => l.Contains("not implemented"));
        }

        [Fact]
        public void PresetSettingsWithDefaultPresetsSayTheyAreNotApplied()
        {
            using var measured = TestRelease.Pin(TestRelease.Measured);
            Stubs.Forget(UnityEditor.Presets.PresetManager.DefaultPresetsNotice);
            UnityEditor.Presets.PresetManager.Loaded(UnityYamlText.Parse(Settings("m_DefaultPresets: {}"))[0].Body);
            Assert.Empty(m_Logs.Lines);
            const string v2 = "serializedVersion: 2\n  m_DefaultPresets:\n  - first:\n      m_NativeTypeID: 1006\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n    second:\n    - m_Preset: {fileID: 2655988077585873504, guid: 0123456789abcdef0123456789abcdef, type: 2}\n      m_Filter: \n      m_Disabled: 0";
            const string v1 = "m_DefaultList:\n  - type:\n      m_NativeTypeID: 108\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n    defaultPresets:\n    - m_Preset: {fileID: 2655988077585873504, guid: 0123456789abcdef0123456789abcdef, type: 2}";
            const string v1Unrecognized = "m_DefaultList:\n  - type:\n      m_NativeTypeID: 108\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n    preset: {fileID: 2655988077585873504, guid: 0123456789abcdef0123456789abcdef, type: 2}";
            const string v1NonSeqPresets = "m_DefaultList:\n  - type:\n      m_NativeTypeID: 108\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n    defaultPresets: {fileID: 2655988077585873504, guid: 0123456789abcdef0123456789abcdef, type: 2}";
            const string v1MapList = "m_DefaultList:\n    a: 1";
            const string v1UnrecognizedWithV2 = "m_DefaultPresets:\n  - first:\n      m_NativeTypeID: 1006\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n    second:\n    - m_Preset: {fileID: 2655988077585873504, guid: 0123456789abcdef0123456789abcdef, type: 2}\n  m_DefaultList:\n  - type:\n      m_NativeTypeID: 108\n    preset: {fileID: 0}";

            // Measured release: empty m_DefaultList, v2 m_DefaultPresets, and recognized v1 m_DefaultList
            // (type + defaultPresets Seq) are applied silently; unrecognized v1 schemas (missing defaultPresets,
            // non-Seq defaultPresets, map-shaped m_DefaultList, even if m_DefaultPresets is also present under v1)
            // keep their notice.
            Stubs.Forget(UnityEditor.Presets.PresetManager.DefaultPresetsNotice);
            UnityEditor.Presets.PresetManager.Loaded(UnityYamlText.Parse(Settings("m_DefaultList: []"))[0].Body);
            Assert.Empty(m_Logs.Lines);

            Stubs.Forget(UnityEditor.Presets.PresetManager.DefaultPresetsNotice);
            UnityEditor.Presets.PresetManager.Loaded(UnityYamlText.Parse(Settings(v2))[0].Body);
            Assert.Empty(m_Logs.Lines);

            Stubs.Forget(UnityEditor.Presets.PresetManager.DefaultPresetsNotice);
            UnityEditor.Presets.PresetManager.Loaded(UnityYamlText.Parse(Settings(v1))[0].Body);
            Assert.Empty(m_Logs.Lines);

            foreach (var bad in new[] { v1Unrecognized, v1NonSeqPresets, v1MapList, v1UnrecognizedWithV2 })
            {
                m_Logs.Lines.Clear();
                Stubs.Forget(UnityEditor.Presets.PresetManager.DefaultPresetsNotice);
                UnityEditor.Presets.PresetManager.Loaded(UnityYamlText.Parse(Settings(bad))[0].Body);
                Assert.Equal(new[] { "Warning: Unbound: PresetManager default presets are not applied to new imports or objects yet" }, m_Logs.Lines);
            }

            // Unmeasured release: both v2 and v1 report loudly.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                foreach (var presets in new[] { v2, v1 })
                {
                    m_Logs.Lines.Clear();
                    Stubs.Forget(UnityEditor.Presets.PresetManager.DefaultPresetsNotice);
                    UnityEditor.Presets.PresetManager.Loaded(UnityYamlText.Parse(Settings(presets))[0].Body);
                    Assert.Equal(new[] { "Warning: Unbound: PresetManager default presets are not applied to new imports or objects yet" }, m_Logs.Lines);
                }
            }
            Stubs.Forget(UnityEditor.Presets.PresetManager.DefaultPresetsNotice);
        }

        static string Settings(string presets) =>
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n  " + presets + "\n";
    }
}
