using System;
using System.Collections.Generic;
using System.Globalization;
using Unbound.Runtime;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>Default-resources scripts that name Editor classes Unbound does not load (the Tree
    /// Creator's tree data, a sub-asset of every Tree Creator prefab: tests/projects/treebillboards
    /// Resources/Creator) are reported by their class, not as a missing script; other unknown
    /// default-resources scripts are still missing.</summary>
    public class EditorOnlyScriptTests : IDisposable
    {
        const string DefaultResources = "0000000000000000e000000000000000";
        readonly List<string> m_Logs = new List<string>();
        readonly ILogHandler m_Previous = Debug.unityLogger.logHandler;

        public EditorOnlyScriptTests() => Debug.unityLogger.logHandler = new Capture(m_Previous, m_Logs);

        public void Dispose() => Debug.unityLogger.logHandler = m_Previous;

        sealed class Capture : ILogHandler
        {
            readonly ILogHandler m_Inner;
            readonly List<string> m_Logs;
            internal Capture(ILogHandler inner, List<string> logs) { m_Inner = inner; m_Logs = logs; }

            public void LogFormat(LogType type, Object context, string format, params object[] args)
            {
                m_Logs.Add(type + ": " + (args == null || args.Length == 0 ? format : string.Format(CultureInfo.InvariantCulture, format, args)));
                m_Inner.LogFormat(type, context, format, args);
            }

            public void LogException(Exception exception, Object context) => m_Inner.LogException(exception, context);
        }

        [Fact]
        public void TreeCreatorDataIsNamedNotMissing()
        {
            Assert.Equal("TreeEditor.TreeData", EngineScripts.EditorOnlyClass(DefaultResources, 12106));
            Assert.Null(GameDomain.ResolveScript(DefaultResources, 12106));
            Assert.True(MissingScripts.ReportEditorOnly(new ObjectRef(12106, DefaultResources, 0),
                new YDocument { ClassId = 114, FileId = 11400000, TypeName = "MonoBehaviour" }));
            var warning = Assert.Single(m_Logs);
            Assert.StartsWith("Warning: Unbound does not load the Editor's TreeEditor.TreeData (MonoBehaviour 11400000", warning);
        }

        /// <summary>The Editor's messages are measured for scripts no asset is; Unity's built-in
        /// scripts exist, and without the native side nothing can be told (both: named loudly).</summary>
        [Fact]
        public void OnlyAScriptNoAssetIsTakesTheEditorsMessages()
        {
            Assert.False(MissingScripts.NamesNoAsset(DefaultResources));
            Assert.False(MissingScripts.NamesNoAsset(null));
            Assert.False(MissingScripts.NamesNoAsset("0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e01"));
        }

        /// <summary>An asset object of a missing script says so the first time a load hands it
        /// out by itself, and is given as null; one reached through its own file's reference first
        /// says nothing later (tests/projects/missingscripts 04.asset, 08.linked).</summary>
        [Fact]
        public void AMissingScriptsObjectIsSaidOnceWhenLoadedByItself()
        {
            var direct = ScriptableObject.CreateInstanceWithoutCallbacks(typeof(ScriptableObject));
            var reached = ScriptableObject.CreateInstanceWithoutCallbacks(typeof(ScriptableObject));
            var plain = ScriptableObject.CreateInstanceWithoutCallbacks(typeof(ScriptableObject));
            try
            {
                MissingScripts.Mark(direct);
                MissingScripts.Mark(reached);
                Assert.True(MissingScripts.IsMissing(direct) && !MissingScripts.IsMissing(plain) && !MissingScripts.IsMissing(null));
                Assert.Null(MissingScripts.Loaded(direct));
                Assert.Null(MissingScripts.Loaded(direct));
                Assert.Equal(new[] { "Warning: " + MissingScripts.UnknownMessage }, m_Logs);
                MissingScripts.Reached(reached);
                Assert.Null(MissingScripts.Loaded(reached));
                Assert.Same(plain, MissingScripts.Loaded(plain));
                Assert.Single(m_Logs);
                // An empty script reference says the Editor's other message (10.empty).
                var empty = ScriptableObject.CreateInstanceWithoutCallbacks(typeof(ScriptableObject));
                MissingScripts.Mark(empty, MissingScripts.EmptyMessage);
                Assert.Null(MissingScripts.Loaded(empty));
                Assert.Equal("Warning: The referenced script on this Behaviour (Game Object '<null>') is missing!", m_Logs[1]);
                Object.DestroyImmediate(empty);
            }
            finally
            {
                Object.DestroyImmediate(direct);
                Object.DestroyImmediate(reached);
                Object.DestroyImmediate(plain);
            }
        }

        [Fact]
        public void OtherDefaultResourcesScriptsAreMissing()
        {
            Assert.Null(EngineScripts.EditorOnlyClass(DefaultResources, 12998));
            Assert.Null(EngineScripts.EditorOnlyClass("1234567890abcdef1234567890abcdef", 12106));
            MissingScripts.Report(new ObjectRef(12998, DefaultResources, 0),
                new YDocument { ClassId = 114, FileId = 11400002, TypeName = "MonoBehaviour" });
            var warning = Assert.Single(m_Logs);
            Assert.StartsWith($"Warning: The referenced script (guid {DefaultResources}, fileID 12998) on this Behaviour is missing!", warning);
        }

        [Fact]
        public void SceneTemplateAndColorPresetLibraryBuiltinScriptsResolveAndLoad()
        {
            Assert.Equal(typeof(UnityEditor.SceneTemplate.SceneTemplateAsset), GameDomain.ResolveScript(DefaultResources, 13966));
            Assert.Equal((DefaultResources, 13966L), EngineScripts.ScriptOf(typeof(UnityEditor.SceneTemplate.SceneTemplateAsset)));
            Assert.Equal(typeof(UnityEditor.ColorPresetLibrary), GameDomain.ResolveScript(DefaultResources, 12323));
            Assert.Equal((DefaultResources, 12323L), EngineScripts.ScriptOf(typeof(UnityEditor.ColorPresetLibrary)));

            const string sceneTemplateYaml = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &11400000
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {fileID: 0}
  m_Enabled: 1
  m_EditorHideFlags: 0
  m_Script: {fileID: 13966, guid: 0000000000000000e000000000000000, type: 0}
  m_Name: Basic
  m_EditorClassIdentifier: 
  templateName: Basic (URP)
  description: Default template
  addToDefaults: 1
";
            var stFile = ObjectGraphBuilder.Build(UnityYaml.Parse(sceneTemplateYaml), "Basic.scenetemplate", null, ObjectGraphBuilder.Kind.Asset, null);
            var st = Assert.IsType<UnityEditor.SceneTemplate.SceneTemplateAsset>(stFile.Objects[11400000]);
            Assert.Equal("Basic (URP)", st.templateName);
            Assert.Equal("Default template", st.description);
            Assert.True(st.addToDefaults);

            const string colorsYaml = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &1
MonoBehaviour:
  m_ObjectHideFlags: 52
  m_GameObject: {fileID: 0}
  m_Enabled: 1
  m_EditorHideFlags: 1
  m_Script: {fileID: 12323, guid: 0000000000000000e000000000000000, type: 0}
  m_Name: Palette
  m_EditorClassIdentifier: 
  m_Presets:
  - m_Name: Red
    m_Color: {r: 1, g: 0, b: 0, a: 1}
  - m_Name: White
    m_Color: {r: 1, g: 1, b: 1, a: 1}
";
            var clFile = ObjectGraphBuilder.Build(UnityYaml.Parse(colorsYaml), "Palette.colors", null, ObjectGraphBuilder.Kind.Asset, null);
            var cl = Assert.IsType<UnityEditor.ColorPresetLibrary>(clFile.Objects[1]);
            Assert.Equal(2, cl.Count());
            Assert.Equal("Red", cl.GetName(0));
            Assert.Equal(new Color(1f, 0f, 0f, 1f), Assert.IsType<Color>(cl.GetPreset(0)));
            Assert.Equal("White", cl.GetName(1));

            cl.Add(new Color(0f, 1f, 0f, 1f), "Green");
            Assert.Equal(3, cl.Count());
            cl.Replace(1, new Color(0f, 0f, 1f, 1f));
            cl.SetName(1, "Blue");
            Assert.Equal("Blue", cl.GetName(1));
            Assert.Equal(new Color(0f, 0f, 1f, 1f), Assert.IsType<Color>(cl.GetPreset(1)));
            cl.Move(2, 0, insertAfterDestIndex: false);
            Assert.Equal("Green", cl.GetName(0));
            cl.Remove(0);
            Assert.Equal(2, cl.Count());
            Assert.Empty(m_Logs);

            Object.DestroyImmediate(st);
            Object.DestroyImmediate(cl);
        }
    }
}
