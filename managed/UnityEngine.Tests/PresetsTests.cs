using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unbound.Tests;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEditor.Presets;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class PresetsTests
    {
        sealed class PresetScript : MonoBehaviour
        {
            public int count = 3;
            public float speed = 1.5f;
            public string label = "default";
            public Color tint = Color.red;
            [SerializeField] int hidden = 7;
            internal int Hidden { get => hidden; set => hidden = value; }
        }

        sealed class CurveScript : MonoBehaviour
        {
            public AnimationCurve curve = AnimationCurve.Linear(0, 0, 1, 1);
        }

        [Serializable]
        sealed class ManagedPayload
        {
            public int x = 7;
        }

        sealed class ManagedRefScript : MonoBehaviour
        {
            [SerializeReference] public object item = new ManagedPayload();
        }

        sealed class PresetData : ScriptableObject
        {
            public int value = 4;
        }

        sealed class SampleScriptedImporter : ScriptedImporter
        {
            public int scale = 2;
            public string tag = "initial";
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        sealed class AwakeOrderScript : MonoBehaviour
        {
            public int count = 3;
            public string label = "initial";
            [NonSerialized] public string AwakeSnapshot = "not-awoken";
            void Awake() => AwakeSnapshot = $"{count}|{label}";
        }

        [RequireComponent(typeof(BoxCollider))]
        sealed class RequireBoxScript : MonoBehaviour { }

        [ExcludeFromPreset]
        sealed class ExcludedScript : MonoBehaviour { }

        sealed class LogCapture : ILogHandler, IDisposable
        {
            readonly ILogHandler m_Previous;
            internal readonly List<string> Lines = new List<string>();
            internal LogCapture()
            {
                m_Previous = Debug.unityLogger.logHandler;
                Debug.unityLogger.logHandler = this;
            }
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add($"{logType}: {string.Format(format, args)}");
            public void LogException(Exception exception, Object context) =>
                Lines.Add($"Exception: {exception.GetType().Name}: {exception.Message}");
            public void Dispose() => Debug.unityLogger.logHandler = m_Previous;
        }

        [Fact]
        public void PresetTypeDistinguishesValidDefaultExcludedScriptedImporterAndMissingScript()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("Target");
            var script = go.AddComponent<PresetScript>();
            var excluded = go.AddComponent<ExcludedScript>();
            var box = go.AddComponent<BoxCollider>();
            var data = ScriptableObject.CreateInstance<PresetData>();
            var clip = new AnimationClip();
            var tex = new Texture2D(2, 2);
            var texImporter = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            var scriptedImporter = (SampleScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(SampleScriptedImporter));
            var preset = new Preset(go.transform);
            try
            {
                var transformType = new PresetType(go.transform);
                Assert.True(transformType.IsValid());
                Assert.True(transformType.IsValidDefault());
                Assert.Equal("UnityEngine.Transform", transformType.GetManagedTypeName());

                var scriptType = new PresetType(script);
                Assert.True(scriptType.IsValid());
                Assert.True(scriptType.IsValidDefault());
                Assert.Equal(typeof(PresetScript).FullName, scriptType.GetManagedTypeName());

                var dataType = new PresetType(data);
                Assert.True(dataType.IsValid());
                Assert.True(dataType.IsValidDefault());

                var clipType = new PresetType(clip);
                Assert.True(clipType.IsValid());
                Assert.False(clipType.IsValidDefault());
                Assert.Equal("UnityEngine.AnimationClip", clipType.GetManagedTypeName());

                // TextureImporter must resolve cleanly without logging an unsupported class warning.
                using (var logs = new LogCapture())
                {
                    var importerType = new PresetType(texImporter);
                    Assert.True(importerType.IsValid());
                    Assert.True(importerType.IsValidDefault());
                    Assert.Equal("UnityEditor.TextureImporter", importerType.GetManagedTypeName());
                    Assert.DoesNotContain(logs.Lines, line => line.Contains("is not supported yet"));
                }

                // ScriptedImporter subclasses are valid default PresetTypes.
                var scriptedType = new PresetType(scriptedImporter);
                Assert.True(scriptedType.IsValid());
                Assert.True(scriptedType.IsValidDefault());
                Assert.Equal(typeof(SampleScriptedImporter).FullName, scriptedType.GetManagedTypeName());

                // Missing MonoScript (native id 114, null script, empty fallback) is invalid yet reports MonoBehaviour.
                var missingScriptType = new PresetType(114, null, "");
                Assert.False(missingScriptType.IsValid());
                Assert.False(missingScriptType.IsValidDefault());
                Assert.Equal("UnityEngine.MonoBehaviour", missingScriptType.GetManagedTypeName());

                Assert.False(new PresetType(go).IsValid());
                Assert.False(new PresetType(go).IsValidDefault());
                Assert.False(new PresetType(excluded).IsValid());
                Assert.False(new PresetType(tex).IsValid());
                Assert.False(new PresetType(preset).IsValid());
                Assert.False(default(PresetType).IsValid());
                Assert.Equal("UnityEngine.Object", default(PresetType).GetManagedTypeName());

                Assert.Equal(transformType, new PresetType(go.transform));
                Assert.NotEqual(transformType, new PresetType(box));
                Assert.Throws<ArgumentNullException>(() => new PresetType((Object)null));
            }
            finally
            {
                Object.DestroyImmediate(preset);
                Object.DestroyImmediate(scriptedImporter);
                Object.DestroyImmediate(texImporter);
                Object.DestroyImmediate(tex);
                Object.DestroyImmediate(clip);
                Object.DestroyImmediate(data);
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void DefaultPresetConstructorsAndDefaultValueFollowUnity()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var go = new GameObject("Box");
            var preset = new Preset(go.transform);
            try
            {
                var two = new DefaultPreset("f", preset);
                Assert.Equal("f", two.filter);
                Assert.Same(preset, two.preset);
                Assert.True(two.enabled);

                var three = new DefaultPreset("g", preset, false);
                Assert.Equal("g", three.filter);
                Assert.Same(preset, three.preset);
                Assert.False(three.enabled);

                var def = default(DefaultPreset);
                Assert.Null(def.filter);
                Assert.Null(def.preset);
                Assert.True(def.enabled);
            }
            finally
            {
                Object.DestroyImmediate(preset);
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void PresetCapturesAndAppliesTransformBoxAndScriptProperties()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var srcGo = new GameObject("Source");
            var dstGo = new GameObject("Dest");
            var partialGo = new GameObject("Partial");
            Preset transformPreset = null, scriptPreset = null, boxPreset = null;
            try
            {
                srcGo.transform.localPosition = new Vector3(1, 2, 3);
                srcGo.transform.localScale = new Vector3(2, 3, 4);
                transformPreset = new Preset(srcGo.transform);
                Assert.True(transformPreset.IsValid());
                Assert.Equal("UnityEngine.Transform", transformPreset.GetTargetFullTypeName());
                Assert.Equal("Transform", transformPreset.GetTargetTypeName());
                Assert.True(transformPreset.CanBeAppliedTo(dstGo.transform));
                Assert.False(transformPreset.CanBeAppliedTo(null));
                Assert.False(transformPreset.CanBeAppliedTo(dstGo));

                Assert.True(transformPreset.ApplyTo(dstGo.transform));
                Assert.Equal(new Vector3(1, 2, 3), dstGo.transform.localPosition);
                Assert.Equal(new Vector3(2, 3, 4), dstGo.transform.localScale);
                Assert.True(transformPreset.DataEquals(dstGo.transform));

                // Partial apply: only m_LocalScale changes.
                Assert.True(transformPreset.ApplyTo(partialGo.transform, new[] { "m_LocalScale" }));
                Assert.Equal(Vector3.zero, partialGo.transform.localPosition);
                Assert.Equal(new Vector3(2, 3, 4), partialGo.transform.localScale);
                Assert.False(transformPreset.DataEquals(partialGo.transform));

                // Excluded property is skipped on ApplyTo and ignored by DataEquals (measured).
                transformPreset.excludedProperties = new[] { "m_LocalPosition" };
                Assert.True(transformPreset.DataEquals(partialGo.transform));

                // Script fields (including private [SerializeField]) and UpdateProperties.
                var srcScript = srcGo.AddComponent<PresetScript>();
                srcScript.count = 9;
                srcScript.label = "preset";
                srcScript.tint = Color.green;
                srcScript.Hidden = 42;
                scriptPreset = new Preset(srcScript);
                var dstScript = dstGo.AddComponent<PresetScript>();
                Assert.True(scriptPreset.ApplyTo(dstScript));
                Assert.Equal((9, "preset", Color.green, 42), (dstScript.count, dstScript.label, dstScript.tint, dstScript.Hidden));

                srcScript.count = 15;
                Assert.True(scriptPreset.UpdateProperties(srcScript));
                Assert.True(scriptPreset.ApplyTo(dstScript));
                Assert.Equal(15, dstScript.count);

                // BoxCollider.
                var srcBox = srcGo.AddComponent<BoxCollider>();
                srcBox.size = new Vector3(4, 5, 6);
                srcBox.isTrigger = true;
                var dstBox = dstGo.AddComponent<BoxCollider>();
                boxPreset = new Preset(srcBox);
                Assert.False(transformPreset.ApplyTo(dstBox));
                Assert.True(boxPreset.ApplyTo(dstBox));
                Assert.Equal(new Vector3(4, 5, 6), dstBox.size);
                Assert.True(dstBox.isTrigger);

                // Error paths (RemoveFromDefault(null) throws NullReferenceException as in Unity).
                Assert.Throws<ArgumentNullException>(() => new Preset(null));
                Assert.Throws<NotSupportedException>(() => new Preset(srcGo));
                Assert.Throws<ArgumentNullException>(() => transformPreset.ApplyTo(null));
                Assert.Throws<ArgumentNullException>(() => Preset.GetDefaultPresetsForObject(null));
                Assert.Throws<NullReferenceException>(() => Preset.RemoveFromDefault(null));
            }
            finally
            {
                if (boxPreset != null) Object.DestroyImmediate(boxPreset);
                if (scriptPreset != null) Object.DestroyImmediate(scriptPreset);
                if (transformPreset != null) Object.DestroyImmediate(transformPreset);
                Object.DestroyImmediate(partialGo);
                Object.DestroyImmediate(dstGo);
                Object.DestroyImmediate(srcGo);
            }
        }

        [Fact]
        public void UnmappedTypesUnserializedLeafFieldsCoupledPresetsAndUnsupportedFiltersReportLoudly()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var clip = new AnimationClip();
            var rectGo = new GameObject("Rect", typeof(RectTransform));
            var newlineGo = new GameObject("Rect\n");
            var curveGo = new GameObject("Curve");
            var curveScript = curveGo.AddComponent<CurveScript>();
            var managedRefGo = new GameObject("ManagedRef");
            var managedRefScript = managedRefGo.AddComponent<ManagedRefScript>();
            var audioImporter = (AudioImporter)AssetImporter.FromMeta(
                "Assets/A.wav",
                "0123456789abcdef0123456789abcdef",
                "AudioImporter",
                TestYaml.DocumentBody("AudioImporter:\n  externalObjects: {}\n  serializedVersion: 6\n  userData: \n"));
            var shader = Shader.Create("PresetsTests/Variant", 2000);
            var parentMat = new Material(shader);
            var variantMat = new Material(shader) { parent = parentMat };
            Preset clipPreset = null, rectPreset = null, curvePreset = null, managedRefPreset = null;
            Preset audioPreset = null, variantPreset = null, coupledPreset = null;
            string clipMember = "UnityEditor.Presets.Preset (serialized properties of UnityEngine.AnimationClip)";
            string rectMember = "UnityEditor.Presets.Preset (serialized properties of UnityEngine.RectTransform)";
            string audioCaptureMember = "UnityEditor.Presets.Preset (serialized properties of UnityEditor.AudioImporter)";
            string audioApplyMember = "UnityEditor.Presets.Preset.ApplyTo (serialized properties of UnityEditor.AudioImporter)";
            string variantCaptureMember = "UnityEditor.Presets.Preset (serialized properties of UnityEngine.Material (variant))";
            string variantApplyMember = "UnityEditor.Presets.Preset.ApplyTo (serialized properties of UnityEngine.Material (variant))";
            string curveMember = $"UnityEditor.Presets.Preset (property type AnimationCurve on {typeof(CurveScript).FullName}.curve)";
            string managedRefMember = $"UnityEditor.Presets.Preset (property type ManagedReference on {typeof(ManagedRefScript).FullName}.item)";
            string coupledMember = "UnityEditor.Presets.Preset (coupled presets)";
            string filterMember = Preset.UnsupportedFilterNotice;
            string[] allMembers =
            {
                clipMember, rectMember, audioCaptureMember, audioApplyMember,
                variantCaptureMember, variantApplyMember, curveMember, managedRefMember,
                coupledMember, filterMember,
            };
            foreach (var m in allMembers) Stubs.Forget(m);
            try
            {
                using var logs = new LogCapture();
                clipPreset = new Preset(clip);
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(clipMember));

                rectPreset = new Preset(rectGo.GetComponent<RectTransform>());
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(rectMember));

                // Unmeasured native importer (AudioImporter) reports loudly on both capture and apply.
                audioPreset = new Preset(audioImporter);
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(audioCaptureMember));
                Assert.True(audioPreset.ApplyTo(audioImporter));
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(audioApplyMember));

                // Material variants report loudly on both capture and apply.
                Assert.True(variantMat.isVariant);
                variantPreset = new Preset(variantMat);
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(variantCaptureMember));
                Assert.True(variantPreset.ApplyTo(variantMat));
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(variantApplyMember));

                curvePreset = new Preset(curveScript);
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(curveMember));
                Assert.DoesNotContain(curvePreset.PropertyModifications, p => p.propertyPath == "curve");

                // Non-null [SerializeReference] field reports loudly instead of recursing silently into child fields.
                managedRefPreset = new Preset(managedRefScript);
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(managedRefMember));
                Assert.DoesNotContain(managedRefPreset.PropertyModifications, p => p.propertyPath.StartsWith("item.", StringComparison.Ordinal));

                // Coupled preset YAML reports loudly and sets IsCoupled; null resolver with objectReference does not throw.
                var docs = UnityYaml.Parse(@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!181963792 &1
Preset:
  m_Name: Coupled
  m_TargetType:
    m_NativeTypeID: 4
    m_ManagedTypePPtr: {fileID: 0}
    m_ManagedTypeFallback: 
  m_Properties:
  - target: {fileID: 0}
    propertyPath: m_Ref
    value: 
    objectReference: {fileID: 123, guid: 0123456789abcdef0123456789abcdef, type: 3}
  m_ExcludedProperties: []
  m_CoupledType:
    m_NativeTypeID: 20
    m_ManagedTypePPtr: {fileID: 0}
    m_ManagedTypeFallback: 
  m_CoupledProperties: []
");
                coupledPreset = new Preset();
                coupledPreset.ReadSerialized(docs[0].Body, null);
                Assert.True(coupledPreset.IsCoupled());
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(coupledMember));

                // PresetType equality distinguishes null vs empty fallback (matching Unity's PresetType.Equals).
                Assert.False(default(PresetType).Equals(new PresetType(0, null, "")));

                // Exact end (\z, not before trailing \n); unsupported keywords (t:), unquoted glob:, unclosed quote, and non-default target report loudly.
                Assert.True(Preset.FilterTakes("glob:\"Rect*\"", rectGo.transform));
                Assert.False(Preset.FilterTakes("glob:\"Rect\"", newlineGo.transform));
                Assert.False(Preset.FilterTakes("glob:\"Rect*\" t:Transform", rectGo.transform));
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(filterMember));
                Stubs.Forget(filterMember);
                logs.Lines.Clear();
                Assert.False(Preset.FilterTakes("glob:Rect*", rectGo.transform));
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(filterMember));
                Stubs.Forget(filterMember);
                logs.Lines.Clear();
                Assert.False(Preset.FilterTakes("\"Rect\"", rectGo.transform));
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(filterMember));
                Stubs.Forget(filterMember);
                logs.Lines.Clear();
                Assert.False(Preset.FilterTakes("\"Rect", rectGo.transform));
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(filterMember));
                Stubs.Forget(filterMember);
                logs.Lines.Clear();
                Assert.False(Preset.FilterTakes("glob:\"Mat*\"", parentMat));
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(filterMember));
            }
            finally
            {
                foreach (var m in allMembers) Stubs.Forget(m);
                if (coupledPreset != null) Object.DestroyImmediate(coupledPreset);
                if (variantPreset != null) Object.DestroyImmediate(variantPreset);
                if (audioPreset != null) Object.DestroyImmediate(audioPreset);
                if (managedRefPreset != null) Object.DestroyImmediate(managedRefPreset);
                if (curvePreset != null) Object.DestroyImmediate(curvePreset);
                if (rectPreset != null) Object.DestroyImmediate(rectPreset);
                if (clipPreset != null) Object.DestroyImmediate(clipPreset);
                Object.DestroyImmediate(variantMat);
                Object.DestroyImmediate(parentMat);
                Object.DestroyImmediate(audioImporter);
                Object.DestroyImmediate(managedRefGo);
                Object.DestroyImmediate(curveGo);
                Object.DestroyImmediate(newlineGo);
                Object.DestroyImmediate(rectGo);
                Object.DestroyImmediate(clip);
            }
        }

        [Fact]
        public void FilterTakesMatchesMeasuredComponentAssetImporterAndScriptableObjectRules()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var hero = new GameObject("HeroUnit");
            var lower = new GameObject("heroLower");
            var item1 = new GameObject("Item1");
            var item12 = new GameObject("Item12");
            var multi = new GameObject("My Hero Sub Item");
            var slash = new GameObject("Hero/Slash");
            var texRoot = (TextureImporter)AssetImporter.FromMeta("Assets/Textures/Hero.png", "11111111111111111111111111111111", "TextureImporter",
                TestYaml.DocumentBody("TextureImporter:\n  externalObjects: {}\n  serializedVersion: 13\n  userData: \n"));
            var texSub = (TextureImporter)AssetImporter.FromMeta("Assets/Textures/Sub/Icon.png", "22222222222222222222222222222222", "TextureImporter",
                TestYaml.DocumentBody("TextureImporter:\n  externalObjects: {}\n  serializedVersion: 13\n  userData: \n"));
            var texDeep = (TextureImporter)AssetImporter.FromMeta("Assets/Textures/Sub/Deep/Map.png", "33333333333333333333333333333333", "TextureImporter",
                TestYaml.DocumentBody("TextureImporter:\n  externalObjects: {}\n  serializedVersion: 13\n  userData: \n"));
            var fpSub = (SampleScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(SampleScriptedImporter));
            fpSub.m_AssetPath = "Assets/Filters/Sub/HeroChild.fp";
            var memSo = ScriptableObject.CreateInstance<PresetData>();
            memSo.name = "MyMemory";
            try
            {
                // Component filters
                Assert.True(Preset.FilterTakes("glob:\"Hero*\"", hero.transform));
                Assert.False(Preset.FilterTakes("glob:\"Hero*\"", lower.transform));
                Assert.True(Preset.FilterTakes("glob:\"hero*\"", lower.transform));
                Assert.True(Preset.FilterTakes("glob:\"Item?\"", item1.transform));
                Assert.False(Preset.FilterTakes("glob:\"Item?\"", item12.transform));
                Assert.False(Preset.FilterTakes("glob:\"Hero*\"", slash.transform));
                Assert.True(Preset.FilterTakes("glob:\"Hero**\"", slash.transform));
                Assert.True(Preset.FilterTakes("Hero", lower.transform));
                Assert.True(Preset.FilterTakes("Hero Sub", multi.transform));
                Assert.True(Preset.FilterTakes("Sub Hero", multi.transform));
                Assert.False(Preset.FilterTakes("Hero Sub", hero.transform));

                // AssetImporter filters (relative folder globs, **/ -> (.+/)?, filename glob, plain name)
                Assert.True(Preset.FilterTakes("glob:\"Assets/Textures/**/*.png\"", texRoot));
                Assert.True(Preset.FilterTakes("glob:\"Assets/Textures/**/*.png\"", texSub));
                Assert.True(Preset.FilterTakes("glob:\"Assets/Textures/**/*.png\"", texDeep));
                Assert.True(Preset.FilterTakes("glob:\"Assets/Textures/*.png\"", texRoot));
                Assert.False(Preset.FilterTakes("glob:\"Assets/Textures/*.png\"", texSub));
                Assert.True(Preset.FilterTakes("glob:\"Assets/Textures/Sub/**\"", texSub));
                Assert.True(Preset.FilterTakes("glob:\"Sub/*.png\"", texSub));
                Assert.True(Preset.FilterTakes("glob:\"Textures/**.png\"", texSub));
                Assert.True(Preset.FilterTakes("glob:\"Tex**/Sub/*.png\"", texSub));
                Assert.False(Preset.FilterTakes("glob:\"Assets/Textures/Sub/Icon.png/\"", texSub));
                Assert.True(Preset.FilterTakes("glob:\"*.fp\"", fpSub));
                Assert.False(Preset.FilterTakes("glob:\"assets/filters/**/*.fp\"", fpSub));
                Assert.True(Preset.FilterTakes("glob:\"Assets/Filters/**\" Hero", fpSub));
                Assert.False(Preset.FilterTakes("Assets/Filters/Sub", fpSub));

                // Unity GlobSearchUtilities maps every **/ to (.+/)? and wraps with ^(.+/)?{regex}/?$
                // (so a**/b matches both "ab" and "ax/b", and "Sub/HeroUnit" matches both "Hero*" and "Sub/Hero*").
                var fpAb = (SampleScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(SampleScriptedImporter));
                var fpAxB = (SampleScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(SampleScriptedImporter));
                var slashSub = new GameObject("Sub/HeroUnit");
                fpAb.m_AssetPath = "ab";
                fpAxB.m_AssetPath = "ax/b";
                try
                {
                    Assert.True(Preset.FilterTakes("glob:\"a**/b\"", fpAb));
                    Assert.True(Preset.FilterTakes("glob:\"a**/b\"", fpAxB));
                    Assert.True(Preset.FilterTakes("glob:\"Hero*\"", slashSub.transform));
                    Assert.True(Preset.FilterTakes("glob:\"Sub/Hero*\"", slashSub.transform));
                }
                finally
                {
                    Object.DestroyImmediate(slashSub);
                    Object.DestroyImmediate(fpAxB);
                    Object.DestroyImmediate(fpAb);
                }

                // In-memory ScriptableObject matches name glob/word, fails path glob
                Assert.True(Preset.FilterTakes("glob:\"My*\"", memSo));
                Assert.True(Preset.FilterTakes("my", memSo));
                Assert.False(Preset.FilterTakes("glob:\"Assets/Data/**\"", memSo));

                // Unmeasured glob/search operators and target-dependent forms report loudly.
                string notice = Preset.UnsupportedFilterNotice;
                var assetSo = ScriptableObject.CreateInstance<PresetData>();
                assetSo.name = "MyData";
                assetSo.IsPersistentAsset = true;
                try
                {
                    void AssertUnsupported(string filter, Object target)
                    {
                        Stubs.Forget(notice);
                        using var logs = new LogCapture();
                        Assert.False(Preset.FilterTakes(filter, target));
                        Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(notice));
                    }

                    AssertUnsupported("glob:\"Assets/Textures/file-[0-9]1.png\"", texRoot);
                    AssertUnsupported("glob:\"(Assets/Textures/Hero.png|Assets/Textures/Sub/Icon.png)\"", texRoot);
                    AssertUnsupported("glob:\"Assets/Filters/**/*.{fp|FP}\"", fpSub);
                    AssertUnsupported("glob:\"Assets/**/*.{png,jpg}\"", texRoot);
                    AssertUnsupported("Hero*", hero.transform);
                    AssertUnsupported("Item?", item1.transform);
                    AssertUnsupported("-Hero", hero.transform);
                    AssertUnsupported("Hero|Sub", hero.transform);
                    AssertUnsupported("a=b", hero.transform);
                    AssertUnsupported(".fp", fpSub);
                    AssertUnsupported("Hero.fp", fpSub);
                    AssertUnsupported("MyData.asset", assetSo);
                }
                finally
                {
                    Stubs.Forget(notice);
                    Object.DestroyImmediate(assetSo);
                }
            }
            finally
            {
                Object.DestroyImmediate(memSo);
                Object.DestroyImmediate(fpSub);
                Object.DestroyImmediate(texDeep);
                Object.DestroyImmediate(texSub);
                Object.DestroyImmediate(texRoot);
                Object.DestroyImmediate(slash);
                Object.DestroyImmediate(multi);
                Object.DestroyImmediate(item12);
                Object.DestroyImmediate(item1);
                Object.DestroyImmediate(lower);
                Object.DestroyImmediate(hero);
            }
        }

        sealed class LifecyclePresetData : ScriptableObject
        {
            public int count = 4;
            [NonSerialized] public int awakeCount = -1;
            [NonSerialized] public int enableCount = -1;
            void Awake() => awakeCount = count;
            void OnEnable() => enableCount = count;
        }

        [Fact]
        public void ObjectFactoryCreateInstanceScriptableAppliesDefaultPresetsBeforeAwakeAndOnEnable()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var proto = ScriptableObject.CreateInstance<LifecyclePresetData>();
            proto.count = 11;
            var preset = new Preset(proto);
            var defaults = new List<(PresetType, List<DefaultPreset>)>
            {
                (new PresetType(proto), new List<DefaultPreset> { new DefaultPreset("", preset, true) }),
            };
            LifecyclePresetData made = null;
            LifecyclePresetData runtime = null;
            try
            {
                using var scope = Preset.DefaultsForTests(defaults);
                made = ObjectFactory.CreateInstance<LifecyclePresetData>();
                Assert.Equal(11, made.count);
                Assert.Equal(11, made.awakeCount);
                Assert.Equal(11, made.enableCount);

                runtime = ScriptableObject.CreateInstance<LifecyclePresetData>();
                Assert.Equal(4, runtime.count);
                Assert.Equal(4, runtime.awakeCount);
                Assert.Equal(4, runtime.enableCount);
            }
            finally
            {
                if (runtime != null) Object.DestroyImmediate(runtime);
                if (made != null) Object.DestroyImmediate(made);
                Object.DestroyImmediate(preset);
                Object.DestroyImmediate(proto);
            }
        }

        [Fact]
        public void ObjectFactoryAddComponentRectTransformAppliesDefaultPresetLookup()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string rectNotice = "UnityEditor.Presets.Preset.ApplyTo (serialized properties of UnityEngine.RectTransform)";
            var srcGo = new GameObject("RectSrc");
            var srcRect = srcGo.AddComponent<RectTransform>();
            var targetGo = new GameObject("RectTarget");
            Preset rectPreset = null;
            try
            {
                rectPreset = new Preset(srcRect);
                var defaults = new List<(PresetType, List<DefaultPreset>)>
                {
                    (new PresetType(srcRect), new List<DefaultPreset> { new DefaultPreset("", rectPreset, true) }),
                };
                Stubs.Forget(rectNotice);
                using var scope = Preset.DefaultsForTests(defaults);
                using var logs = new LogCapture();
                var added = ObjectFactory.AddComponent<RectTransform>(targetGo);
                Assert.IsType<RectTransform>(added);
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(rectNotice));
            }
            finally
            {
                Stubs.Forget(rectNotice);
                if (rectPreset != null) Object.DestroyImmediate(rectPreset);
                Object.DestroyImmediate(targetGo);
                Object.DestroyImmediate(srcGo);
            }
        }

        [Fact]
        public void ObjectFactoryAppliesDefaultsBeforeAwakeAndComponentWasAddedWhileRuntimeAndUnmeasuredDoNot()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var srcGo = new GameObject("Src");
            srcGo.transform.localPosition = new Vector3(1, 2, 3);
            var srcBox = srcGo.AddComponent<BoxCollider>();
            srcBox.size = new Vector3(4, 5, 6);
            srcBox.isTrigger = true;
            var srcBeh = srcGo.AddComponent<AwakeOrderScript>();
            srcBeh.count = 10;
            srcBeh.label = "base";
            var srcSo = ScriptableObject.CreateInstance<PresetData>();
            srcSo.value = 11;

            var tPreset = new Preset(srcGo.transform);
            var boxBase = new Preset(srcBox);
            srcBox.size = new Vector3(9, 8, 7);
            srcBox.isTrigger = false;
            var boxOverlay = new Preset(srcBox) { excludedProperties = new[] { "m_IsTrigger" } };
            srcBox.size = new Vector3(99, 99, 99);
            var boxDisabled = new Preset(srcBox);
            var behBase = new Preset(srcBeh);
            srcBeh.count = 99;
            srcBeh.label = "overlay";
            var behOverlay = new Preset(srcBeh) { excludedProperties = new[] { "count" } };
            var soPreset = new Preset(srcSo);

            var defaults = new List<(PresetType, List<DefaultPreset>)>
            {
                (new PresetType(srcGo.transform), new List<DefaultPreset> { new DefaultPreset("glob:\"Hero*\"", tPreset, true) }),
                (new PresetType(srcBox), new List<DefaultPreset>
                {
                    new DefaultPreset("", boxBase, true),
                    new DefaultPreset("", boxOverlay, true),
                    new DefaultPreset("", boxDisabled, false),
                }),
                (new PresetType(srcBeh), new List<DefaultPreset>
                {
                    new DefaultPreset("", behBase, true),
                    new DefaultPreset("glob:\"Hero*\"", behOverlay, true),
                }),
                (new PresetType(srcSo), new List<DefaultPreset> { new DefaultPreset("", soPreset, true) }),
            };

            var events = new List<string>();
            Action<Component> onAdded = c =>
            {
                if (c is BoxCollider b) events.Add($"Box:{b.size}:{b.isTrigger}");
                else if (c is AwakeOrderScript a) events.Add($"Beh:{a.count}|{a.label}|awake={a.AwakeSnapshot}");
            };

            var cleanup = new List<Object>();
            bool prevPlay = EditorSession.IsPlaying;
            ObjectFactory.componentWasAdded += onAdded;
            try
            {
                EditorSession.IsPlaying = true;
                using var scope = Preset.DefaultsForTests(defaults);

                // CreateGameObject applies defaults before componentWasAdded and before Awake.
                var hero = ObjectFactory.CreateGameObject("HeroRoot", typeof(BoxCollider), typeof(AwakeOrderScript));
                cleanup.Add(hero);
                Assert.Equal(new Vector3(1, 2, 3), hero.transform.localPosition);
                Assert.Equal(new Vector3(9, 8, 7), hero.GetComponent<BoxCollider>().size);
                Assert.True(hero.GetComponent<BoxCollider>().isTrigger);
                var heroBeh = hero.GetComponent<AwakeOrderScript>();
                Assert.Equal((10, "overlay", "10|overlay"), (heroBeh.count, heroBeh.label, heroBeh.AwakeSnapshot));
                Assert.Contains("Beh:10|overlay|awake=not-awoken", events);

                // AddComponent on already-active GameObject applies defaults BEFORE Awake, then componentWasAdded.
                events.Clear();
                var activeHost = new GameObject("HeroActive");
                cleanup.Add(activeHost);
                var activeBeh = ObjectFactory.AddComponent<AwakeOrderScript>(activeHost);
                Assert.Equal((10, "overlay", "10|overlay"), (activeBeh.count, activeBeh.label, activeBeh.AwakeSnapshot));
                Assert.Equal(new[] { "Beh:10|overlay|awake=10|overlay" }, events);

                // RequireComponent dependency also receives defaults before componentWasAdded.
                events.Clear();
                var reqHost = new GameObject("HeroReq");
                cleanup.Add(reqHost);
                ObjectFactory.AddComponent<RequireBoxScript>(reqHost);
                Assert.Equal(new Vector3(9, 8, 7), reqHost.GetComponent<BoxCollider>().size);
                Assert.True(reqHost.GetComponent<BoxCollider>().isTrigger);
                Assert.Contains("Box:(9.00, 8.00, 7.00):True", events);

                // CreateInstance<ScriptableObject> applies defaults.
                var factorySo = ObjectFactory.CreateInstance<PresetData>();
                cleanup.Add(factorySo);
                Assert.Equal(11, factorySo.value);

                // Runtime APIs do NOT apply defaults.
                var rtGo = new GameObject("HeroRuntime");
                cleanup.Add(rtGo);
                var rtBox = rtGo.AddComponent<BoxCollider>();
                var rtBeh = rtGo.AddComponent<AwakeOrderScript>();
                var rtSo = ScriptableObject.CreateInstance<PresetData>();
                cleanup.Add(rtSo);
                Assert.Equal(Vector3.zero, rtGo.transform.localPosition);
                Assert.Equal(Vector3.one, rtBox.size);
                Assert.False(rtBox.isTrigger);
                Assert.Equal((3, "initial", "3|initial"), (rtBeh.count, rtBeh.label, rtBeh.AwakeSnapshot));
                Assert.Equal(4, rtSo.value);

                // Unmeasured release does NOT apply defaults through ObjectFactory.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    var unmeasuredGo = ObjectFactory.CreateGameObject("HeroUnmeasured", typeof(BoxCollider));
                    cleanup.Add(unmeasuredGo);
                    Assert.Equal(Vector3.zero, unmeasuredGo.transform.localPosition);
                    Assert.Equal(Vector3.one, unmeasuredGo.GetComponent<BoxCollider>().size);
                    Assert.False(unmeasuredGo.GetComponent<BoxCollider>().isTrigger);
                }
            }
            finally
            {
                EditorSession.IsPlaying = prevPlay;
                ObjectFactory.componentWasAdded -= onAdded;
                foreach (var o in cleanup) Object.DestroyImmediate(o);
                Object.DestroyImmediate(soPreset);
                Object.DestroyImmediate(behOverlay);
                Object.DestroyImmediate(behBase);
                Object.DestroyImmediate(boxDisabled);
                Object.DestroyImmediate(boxOverlay);
                Object.DestroyImmediate(boxBase);
                Object.DestroyImmediate(tPreset);
                Object.DestroyImmediate(srcSo);
                Object.DestroyImmediate(srcGo);
            }
        }

        [Fact]
        public void PresetManagerPostProcessorAppliesTextureAndScriptedImporterDefaultsOnlyWhenImportSettingsMissing()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var texSrc = (TextureImporter)AssetImporter.FromMeta(
                "Assets/Textures/Src.png", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "TextureImporter",
                TestYaml.DocumentBody("TextureImporter:\n  externalObjects: {}\n  serializedVersion: 13\n  mipmaps:\n    enableMipMap: 0\n  isReadable: 1\n  spritePixelsToUnits: 32\n  textureSettings:\n    filterMode: 2\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"));
            var texDst = (TextureImporter)AssetImporter.FromMeta(
                "Assets/Textures/Fresh.png", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "TextureImporter",
                TestYaml.DocumentBody("TextureImporter:\n  externalObjects: {}\n  serializedVersion: 13\n  mipmaps:\n    enableMipMap: 1\n  isReadable: 0\n  spritePixelsToUnits: 100\n  textureSettings:\n    filterMode: 1\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"));
            var scriptedSrc = (SampleScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(SampleScriptedImporter));
            scriptedSrc.scale = 10;
            scriptedSrc.tag = "tuned";
            var scriptedDst = (SampleScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(SampleScriptedImporter));
            scriptedDst.m_AssetPath = "Assets/Tunes/Fresh.dp";

            Preset texPreset = null, scriptedPreset = null;
            try
            {
                using var logs = new LogCapture();
                texPreset = new Preset(texSrc);
                scriptedPreset = new Preset(scriptedSrc);
                Assert.DoesNotContain(logs.Lines, line => line.Contains("not implemented"));

                var defaults = new List<(PresetType, List<DefaultPreset>)>
                {
                    (new PresetType(texSrc), new List<DefaultPreset> { new DefaultPreset("glob:\"Assets/Textures/**/*.png\"", texPreset, true) }),
                    (new PresetType(scriptedSrc), new List<DefaultPreset> { new DefaultPreset("glob:\"Assets/Tunes/*.dp\"", scriptedPreset, true) }),
                };
                using var scope = Preset.DefaultsForTests(defaults);

                var pp = new PresetManagerPostProcessor();
                Assert.Equal(-1000, pp.GetPostprocessOrder());

                // importSettingsMissing == false: does nothing.
                pp.m_AssetImporter = texDst;
                pp.OnPreprocessAsset();
                Assert.False(texDst.isReadable);
                Assert.True(texDst.mipmapEnabled);

                pp.m_AssetImporter = scriptedDst;
                pp.OnPreprocessAsset();
                Assert.Equal((2, "initial"), (scriptedDst.scale, scriptedDst.tag));

                // importSettingsMissing == true: applies defaults cleanly without NotImplemented notices.
                texDst.m_ImportSettingsMissing = true;
                pp.m_AssetImporter = texDst;
                pp.OnPreprocessAsset();
                texDst.m_ImportSettingsMissing = false;
                Assert.True(texDst.isReadable);
                Assert.False(texDst.mipmapEnabled);
                Assert.Equal(FilterMode.Trilinear, texDst.filterMode);
                Assert.Equal(32f, texDst.spritePixelsPerUnit);

                scriptedDst.m_ImportSettingsMissing = true;
                pp.m_AssetImporter = scriptedDst;
                pp.OnPreprocessAsset();
                scriptedDst.m_ImportSettingsMissing = false;
                Assert.Equal((10, "tuned"), (scriptedDst.scale, scriptedDst.tag));
                Assert.DoesNotContain(logs.Lines, line => line.Contains("not implemented") || line.Contains("skipped"));

                // Unmeasured release does NOT apply importer defaults even when importSettingsMissing is true.
                var unmeasuredScripted = (SampleScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(SampleScriptedImporter));
                unmeasuredScripted.m_AssetPath = "Assets/Tunes/Fresh.dp";
                try
                {
                    using (TestRelease.Pin(TestRelease.Unmeasured))
                    {
                        unmeasuredScripted.m_ImportSettingsMissing = true;
                        pp.m_AssetImporter = unmeasuredScripted;
                        pp.OnPreprocessAsset();
                        unmeasuredScripted.m_ImportSettingsMissing = false;
                    }
                    Assert.Equal((2, "initial"), (unmeasuredScripted.scale, unmeasuredScripted.tag));
                }
                finally { Object.DestroyImmediate(unmeasuredScripted); }

                // Startup script/assembly assets are excluded from startup new-meta preprocessing.
                Assert.True(AssetPostprocessing.IsStartupScriptAsset("Assets/Editor/Foo.cs", "script"));
                Assert.True(AssetPostprocessing.IsStartupScriptAsset("Assets/Editor/Foo.asmdef", "text"));
                Assert.True(AssetPostprocessing.IsStartupScriptAsset("Assets/Editor/Foo.asmref", "text"));
                Assert.False(AssetPostprocessing.IsStartupScriptAsset("Assets/Textures/Fresh.png", "texture"));
                Assert.False(AssetPostprocessing.IsStartupScriptAsset("Assets/Tunes/Fresh.dp", "other"));

                // Importer presets round-trip userData/bundles and DataEquals (no internal TypeTree metadata).
                Assert.DoesNotContain(texPreset.PropertyModifications, m =>
                    m.propertyPath.StartsWith("m_InternalIDToNameTable", StringComparison.Ordinal)
                    || m.propertyPath.StartsWith("m_UsedFileIDs", StringComparison.Ordinal)
                    || m.propertyPath.StartsWith("m_Output", StringComparison.Ordinal));
                Assert.True(texPreset.DataEquals(texDst));

                // Real Unity 6000.0.71f1 Editor-authored TexBase.preset YAML applies cleanly and satisfies DataEquals.
                // Also verify live TextureImporter userData and mixed-case AssetBundle fields stay in sync with
                // SerializedObject / CaptureProperties / ApplyTo / DataEquals.
                texSrc.userData = "tex-user-data";
                texSrc.SetBundleFields("MyTexBundle", "HD");
                var texCommonPreset = new Preset(texSrc);
                try
                {
                    Assert.Contains(texCommonPreset.PropertyModifications, m => m.propertyPath == "m_UserData" && m.value == "tex-user-data");
                    Assert.Contains(texCommonPreset.PropertyModifications, m => m.propertyPath == "m_AssetBundleName" && m.value == "mytexbundle");
                    Assert.Contains(texCommonPreset.PropertyModifications, m => m.propertyPath == "m_AssetBundleVariant" && m.value == "hd");
                    Assert.True(texCommonPreset.ApplyTo(texDst));
                    Assert.Equal("tex-user-data", texDst.userData);
                    Assert.Equal("mytexbundle", texDst.assetBundleName);
                    Assert.Equal("hd", texDst.assetBundleVariant);
                    Assert.True(texCommonPreset.DataEquals(texDst));
                    texDst.userData = "other";
                    Assert.False(texCommonPreset.DataEquals(texDst));
                    texDst.userData = "tex-user-data";
                    Assert.True(texCommonPreset.DataEquals(texDst));
                }
                finally { Object.DestroyImmediate(texCommonPreset); }

                string repoDir = AppContext.BaseDirectory;
                while (repoDir != null && !System.IO.File.Exists(System.IO.Path.Combine(repoDir, "tests/projects/defaultpresets/Assets/Presets/TexBase.preset")))
                    repoDir = System.IO.Path.GetDirectoryName(repoDir);
                Assert.NotNull(repoDir);
                var texAuthored = new Preset();
                var metaSection = UnityYamlText.ParseTopLevel(System.IO.File.ReadAllText(System.IO.Path.Combine(repoDir, "tests/projects/defaultpresets/Assets/Textures/Existing.png.meta"))).Get("TextureImporter").ToNode();
                var realMetaTex = (TextureImporter)AssetImporter.FromMeta(
                    "Assets/Textures/Existing.png", "cccccccccccccccccccccccccccccccc", "TextureImporter", metaSection);
                try
                {
                    var presetDoc = UnityYamlText.Parse(System.IO.File.ReadAllText(System.IO.Path.Combine(repoDir, "tests/projects/defaultpresets/Assets/Presets/TexBase.preset")))[0].Body.ToNode();
                    texAuthored.ReadSerialized(presetDoc, null);
                    Assert.True(texAuthored.ApplyTo(realMetaTex));
                    var captured = new Preset(realMetaTex);
                    try
                    {
                        var exp = new Dictionary<string, string>(StringComparer.Ordinal);
                        foreach (var m in texAuthored.PropertyModifications) exp[m.propertyPath] = m.value ?? "";
                        var act = new Dictionary<string, string>(StringComparer.Ordinal);
                        foreach (var m in captured.PropertyModifications) act[m.propertyPath] = m.value ?? "";
                        var diffs = new List<string>();
                        foreach (var kv in exp)
                            if (!act.TryGetValue(kv.Key, out var v) || v != kv.Value)
                                diffs.Add($"{kv.Key}: exp='{kv.Value}' act='{(act.TryGetValue(kv.Key, out var av) ? av : "<missing>")}'");
                        foreach (var kv in act)
                            if (!exp.ContainsKey(kv.Key))
                                diffs.Add($"EXTRA {kv.Key}='{kv.Value}'");
                        Assert.Empty(diffs);
                    }
                    finally { Object.DestroyImmediate(captured); }
                    Assert.True(texAuthored.DataEquals(realMetaTex));
                }
                finally
                {
                    Object.DestroyImmediate(realMetaTex);
                    Object.DestroyImmediate(texAuthored);
                }

                scriptedSrc.userData = "preset-user-data";
                scriptedSrc.SetAssetBundleNameAndVariant("mybundle", "hd");
                var scriptedFullPreset = new Preset(scriptedSrc);
                try
                {
                    Assert.True(scriptedFullPreset.ApplyTo(scriptedDst));
                    Assert.Equal("preset-user-data", scriptedDst.userData);
                    Assert.Equal("mybundle", scriptedDst.assetBundleName);
                    Assert.Equal("hd", scriptedDst.assetBundleVariant);
                    Assert.True(scriptedFullPreset.DataEquals(scriptedDst));
                }
                finally { Object.DestroyImmediate(scriptedFullPreset); }

                // Unity-authored TuneBase.preset YAML applies cleanly and satisfies DataEquals.
                var tuneAuthored = new Preset();
                try
                {
                    tuneAuthored.ReadSerialized(TestYaml.DocumentBody(
                        "Preset:\n" +
                        "  m_Name: TuneBase\n" +
                        "  m_TargetType:\n" +
                        "    m_NativeTypeID: 2089858483\n" +
                        "    m_ManagedTypePPtr: {fileID: 0}\n" +
                        "    m_ManagedTypeFallback: " + typeof(SampleScriptedImporter).FullName + "\n" +
                        "  m_Properties:\n" +
                        "  - target: {fileID: 0}\n    propertyPath: m_ExternalObjects.Array.size\n    value: 0\n    objectReference: {fileID: 0}\n" +
                        "  - target: {fileID: 0}\n    propertyPath: m_UserData\n    value: \n    objectReference: {fileID: 0}\n" +
                        "  - target: {fileID: 0}\n    propertyPath: m_AssetBundleName\n    value: \n    objectReference: {fileID: 0}\n" +
                        "  - target: {fileID: 0}\n    propertyPath: m_AssetBundleVariant\n    value: \n    objectReference: {fileID: 0}\n" +
                        "  - target: {fileID: 0}\n    propertyPath: scale\n    value: 10\n    objectReference: {fileID: 0}\n" +
                        "  - target: {fileID: 0}\n    propertyPath: tag\n    value: tbase\n    objectReference: {fileID: 0}\n" +
                        "  m_ExcludedProperties: []\n" +
                        "  m_CoupledType:\n    m_NativeTypeID: 0\n    m_ManagedTypePPtr: {fileID: 0}\n    m_ManagedTypeFallback: \n" +
                        "  m_CoupledProperties: []\n"), null);
                    Assert.True(tuneAuthored.ApplyTo(scriptedDst));
                    Assert.Equal((10, "tbase", "", "", ""), (scriptedDst.scale, scriptedDst.tag, scriptedDst.userData, scriptedDst.assetBundleName, scriptedDst.assetBundleVariant));
                    Assert.True(tuneAuthored.DataEquals(scriptedDst));
                }
                finally { Object.DestroyImmediate(tuneAuthored); }

                // EnsurePreprocessed on a ScriptedImporter kind must NOT set Preprocessed (otherwise
                // ScriptedImports.Import would skip OnPreprocessAsset on existing .meta assets).
                const string copiedPath = "Assets/Tunes/CopiedExisting.dp";
                AssetPostprocessing.ForgetPreprocessed(copiedPath);
                AssetPostprocessing.EnsurePreprocessed(copiedPath, "other");
                Assert.False(AssetPostprocessing.Preprocessed(copiedPath));

                // Direct field mutation on a ScriptedImporter (without SetDirty) changes SnapshotCustomFields
                // and persists when ImporterMeta.Write(..., forceCustomWrite: true) runs.
                string tmpRoot = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "unbound-preset-meta-" + Guid.NewGuid().ToString("N"));
                string tmpAssets = System.IO.Path.Combine(tmpRoot, "Assets");
                System.IO.Directory.CreateDirectory(tmpAssets);
                string prevProject = ProjectInfo.ProjectPath;
                try
                {
                    ProjectInfo.ProjectPath = tmpRoot;
                    AssetDatabase.SetRootsForTests(("Assets", true));
                    string assetFile = System.IO.Path.Combine(tmpAssets, "DirectEdit.dp");
                    string metaFile = assetFile + ".meta";
                    System.IO.File.WriteAllText(assetFile, "dp\n");
                    const string initialMeta =
                        "fileFormatVersion: 2\n" +
                        "guid: 55555555555555555555555555555555\n" +
                        "ScriptedImporter:\n" +
                        "  externalObjects: {}\n" +
                        "  serializedVersion: 2\n" +
                        "  userData: \n" +
                        "  assetBundleName: \n" +
                        "  assetBundleVariant: \n" +
                        "  script: {fileID: 11500000, guid: 11111111111111111111111111111111, type: 3}\n" +
                        "  scale: 2\n" +
                        "  tag: initial\n";
                    System.IO.File.WriteAllText(metaFile, initialMeta);
                    var directImporter = (SampleScriptedImporter)ObjectConstruction.CreateWithBacking(typeof(SampleScriptedImporter));
                    directImporter.m_AssetPath = "Assets/DirectEdit.dp";
                    directImporter.m_SettingsType = "ScriptedImporter";
                    directImporter.m_Settings = TestYaml.DocumentBody("ScriptedImporter:\n  scale: 2\n  tag: initial\n");
                    try
                    {
                        string snapBefore = directImporter.SnapshotCustomFields();
                        Assert.False(ImporterMeta.Write(directImporter, forceCustomWrite: false));
                        directImporter.scale = 99; // Direct field mutation without EditorUtility.SetDirty
                        string snapAfter = directImporter.SnapshotCustomFields();
                        Assert.NotEqual(snapBefore, snapAfter);
                        Assert.True(ImporterMeta.Write(directImporter, forceCustomWrite: true));
                        Assert.Contains("scale: 99", System.IO.File.ReadAllText(metaFile));
                    }
                    finally { Object.DestroyImmediate(directImporter); }
                }
                finally
                {
                    AssetDatabase.SetRootsForTests(null);
                    ProjectInfo.ProjectPath = prevProject;
                    try { System.IO.Directory.Delete(tmpRoot, true); } catch { }
                }
            }
            finally
            {
                if (scriptedPreset != null) Object.DestroyImmediate(scriptedPreset);
                if (texPreset != null) Object.DestroyImmediate(texPreset);
                Object.DestroyImmediate(scriptedDst);
                Object.DestroyImmediate(scriptedSrc);
                Object.DestroyImmediate(texDst);
                Object.DestroyImmediate(texSrc);
            }
        }

        [Fact]
        public void PresetManagerCacheInvalidatesWhenEditedThroughSerializedObjectOrSettingsEdit()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            string tmpRoot = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "unbound-preset-cache-" + Guid.NewGuid().ToString("N"));
            string settingsDir = System.IO.Path.Combine(tmpRoot, "ProjectSettings");
            System.IO.Directory.CreateDirectory(settingsDir);
            System.IO.File.WriteAllText(System.IO.Path.Combine(settingsDir, "PresetManager.asset"),
                "%YAML 1.1\n" +
                "%TAG !u! tag:unity3d.com,2011:\n" +
                "--- !u!1386491679 &1\n" +
                "PresetManager:\n" +
                "  m_ObjectHideFlags: 0\n" +
                "  serializedVersion: 2\n" +
                "  m_DefaultPresets:\n" +
                "  - first:\n" +
                "      m_NativeTypeID: 4\n" +
                "      m_ManagedTypePPtr: {fileID: 0}\n" +
                "      m_ManagedTypeFallback: \n" +
                "    second:\n" +
                "    - m_Preset: {fileID: 0}\n" +
                "      m_Filter: HeroInitial\n" +
                "      m_Disabled: 0\n");
            string prevProject = ProjectInfo.ProjectPath;
            var go = new GameObject("CacheHost");
            try
            {
                ProjectInfo.ProjectPath = tmpRoot;
                SettingsAssets.Reset();
                var transformType = new PresetType(go.transform);

                // Populate cache via GetDefaultPresetsForType.
                var initial = Preset.GetDefaultPresetsForType(transformType);
                Assert.Single(initial);
                Assert.Equal("HeroInitial", initial[0].filter);

                // Mutate PresetManager.asset in place via SerializedObject -> SettingsAssets.Applied must invalidate cache.
                var file = SettingsAssets.AtPath("ProjectSettings/PresetManager.asset");
                Assert.NotNull(file?.Object);
                using (var so = new SerializedObject(file.Object))
                {
                    var filterProp = so.FindProperty("m_DefaultPresets.Array.data[0].second.Array.data[0].m_Filter");
                    Assert.NotNull(filterProp);
                    filterProp.stringValue = "HeroEditedSO";
                    Assert.True(so.ApplyModifiedPropertiesWithoutUndo());
                }
                var afterSo = Preset.GetDefaultPresetsForType(transformType);
                Assert.Single(afterSo);
                Assert.Equal("HeroEditedSO", afterSo[0].filter);

                // Mutate PresetManager.asset in place via SettingsAssets.Edit -> must also invalidate cache.
                SettingsAssets.Edit("PresetManager", body =>
                {
                    var entries = body.Get("m_DefaultPresets");
                    entries.Items[0].Get("second").Items[0].Set("m_Filter", YText.Scalar("HeroEditedApi"));
                });
                var afterEdit = Preset.GetDefaultPresetsForType(transformType);
                Assert.Single(afterEdit);
                Assert.Equal("HeroEditedApi", afterEdit[0].filter);

                // AssetDatabaseRuntime.Invalidate / AssetDatabase.Invalidate must also invalidate the cached defaults
                // (e.g. when a referenced .preset asset is deleted, created, or reimported).
                var cachedField = typeof(Preset).GetField("s_CachedDefaults", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                Assert.NotNull(cachedField);
                Assert.NotNull(cachedField.GetValue(null));
                AssetDatabaseRuntime.Invalidate("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
                Assert.Null(cachedField.GetValue(null));
                _ = Preset.GetDefaultPresetsForType(transformType);
                Assert.NotNull(cachedField.GetValue(null));
                AssetDatabase.Invalidate();
                Assert.Null(cachedField.GetValue(null));

                // Small-batch AssetDatabase.Import / Relist (<= RelistLimit) must also invalidate cached defaults.
                _ = Preset.GetDefaultPresetsForType(transformType);
                Assert.NotNull(cachedField.GetValue(null));
                var relistMethod = typeof(AssetDatabase).GetMethod("Relist", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                Assert.NotNull(relistMethod);
                relistMethod.Invoke(null, new object[] { "Assets/Presets/Hero.preset", null });
                Assert.Null(cachedField.GetValue(null));
            }
            finally
            {
                Object.DestroyImmediate(go);
                ProjectInfo.ProjectPath = prevProject;
                SettingsAssets.Reset();
                try { System.IO.Directory.Delete(tmpRoot, true); } catch { }
            }
        }

        [Fact]
        public void MinimalMetaTextureImporterSyncsCommonFieldsInMemoryAndPersistentScriptableObjectDotFilterReportsLoudly()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            // Minimal TextureImporter .meta section omitting userData, assetBundleName, and assetBundleVariant.
            var tex = (TextureImporter)ObjectConstruction.CreateWithBacking(typeof(TextureImporter));
            tex.m_AssetPath = "Assets/MinimalTex.png";
            tex.m_SettingsType = "TextureImporter";
            tex.m_Settings = TestYaml.DocumentBody("TextureImporter:\n  maxTextureSize: 512\n");
            var saved = tex.CopySettings();
            Preset captured = null;
            var soAsset = ScriptableObject.CreateInstance<PresetData>();
            soAsset.name = "MyData";
            soAsset.IsPersistentAsset = true;
            try
            {
                using var listing = AssetDatabase.ListForTests(
                    "[{\"guid\":\"99999999999999999999999999999999\",\"path\":\"Assets/MinimalTex.png\",\"kind\":\"texture\",\"importer\":\"TextureImporter\"," +
                    "\"bundle\":\"\",\"variant\":\"\",\"labels\":[]}]");

                // Live SetBundleFields / userData must be reflected in SerializedObject & Preset even when absent from .meta.
                tex.userData = "min-meta-data";
                tex.SetBundleFields("MyMinimalBundle", "HD");
                Assert.Equal("myminimalbundle", tex.assetBundleName);
                Assert.Equal("hd", tex.assetBundleVariant);
                Assert.True(tex.m_BundleFieldsChanged);
                Assert.DoesNotContain("myminimalbundle.hd", AssetDatabase.GetAllAssetBundleNames());

                using (var so = new SerializedObject(tex))
                {
                    Assert.Equal("min-meta-data", so.FindProperty("m_UserData").stringValue);
                    Assert.Equal("myminimalbundle", so.FindProperty("m_AssetBundleName").stringValue);
                    Assert.Equal("hd", so.FindProperty("m_AssetBundleVariant").stringValue);

                    so.FindProperty("m_UserData").stringValue = "edited-data";
                    so.FindProperty("m_AssetBundleName").stringValue = "DraftBundle";
                    so.FindProperty("m_AssetBundleVariant").stringValue = "SD";
                    Assert.True(so.ApplyModifiedPropertiesWithoutUndo());
                }
                Assert.Equal("edited-data", tex.userData);
                Assert.Equal("draftbundle", tex.assetBundleName);
                Assert.Equal("sd", tex.assetBundleVariant);
                // Applying SerializedObject (e.g. during AssetImporterEditor.HasModified) must NOT leak into AssetDatabase.
                Assert.Equal("", AssetDatabase.GetImplicitAssetBundleName("Assets/MinimalTex.png"));
                Assert.DoesNotContain("draftbundle.sd", AssetDatabase.GetAllAssetBundleNames());

                captured = new Preset(tex);
                Assert.True(captured.DataEquals(tex));

                // Discard / RestoreSettings clears in-memory fields and dirty flag without touching AssetDatabase.
                tex.RestoreSettings(saved);
                Assert.Equal("", tex.userData);
                Assert.Equal("", tex.assetBundleName);
                Assert.Equal("", tex.assetBundleVariant);
                Assert.False(tex.m_BundleFieldsChanged);
                Assert.DoesNotContain("draftbundle.sd", AssetDatabase.GetAllAssetBundleNames());

                // Plain '.' token on a persistent ScriptableObject must report loudly via Stubs.NotImplemented.
                Stubs.Forget(Preset.UnsupportedFilterNotice);
                using var logs = new LogCapture();
                Assert.False(Preset.FilterTakes("MyData.asset", soAsset));
                Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(Preset.UnsupportedFilterNotice));

                // Without any user AssetPostprocessor in the game domain, PresetManagerPostProcessor alone
                // must NOT force native prefab expansion through HierarchyPostprocessing.
                AssetPostprocessing.ForgetOrder();
                Assert.False(AssetPostprocessing.HasUserOnPreprocessAsset());
                Assert.False(HierarchyPostprocessing.PrefabImportsCalled);

                // Persisting a non-UsesDirtyFlagForWrite importer (AudioImporter) via ImporterMeta.Write
                // must clear m_BundleFieldsChanged so a subsequent unrelated save does not re-sync bundles.
                string tmpRoot = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "unbound-audio-bundle-clear-" + Guid.NewGuid().ToString("N"));
                string tmpAssets = System.IO.Path.Combine(tmpRoot, "Assets");
                System.IO.Directory.CreateDirectory(tmpAssets);
                string prevProject = ProjectInfo.ProjectPath;
                var layoutsField = typeof(ImporterLayout).GetField("s_Layouts", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                var layouts = (System.Collections.Generic.Dictionary<string, ImporterLayout>)layoutsField.GetValue(null);
                bool hadAudioLayout = layouts.TryGetValue("AudioImporter", out var prevAudioLayout);
                var audio = (AudioImporter)ObjectConstruction.CreateWithBacking(typeof(AudioImporter));
                try
                {
                    layouts["AudioImporter"] = null;
                    ProjectInfo.ProjectPath = tmpRoot;
                    AssetDatabase.SetRootsForTests(("Assets", true));
                    string audioPath = System.IO.Path.Combine(tmpAssets, "Clip.wav");
                    System.IO.File.WriteAllBytes(audioPath, Array.Empty<byte>());
                    const string audioMeta =
                        "fileFormatVersion: 2\n" +
                        "guid: 88888888888888888888888888888888\n" +
                        "AudioImporter:\n" +
                        "  externalObjects: {}\n" +
                        "  serializedVersion: 6\n" +
                        "  forceToMono: 0\n" +
                        "  userData: \n" +
                        "  assetBundleName: \n" +
                        "  assetBundleVariant: \n";
                    System.IO.File.WriteAllText(audioPath + ".meta", audioMeta);
                    audio.m_AssetPath = "Assets/Clip.wav";
                    audio.m_SettingsType = "AudioImporter";
                    audio.m_Settings = UnityYamlText.ParseTopLevel(audioMeta).Get("AudioImporter").ToNode();
                    audio.m_ImportedSettings = MetaSettings.ToJson(audio.m_Settings);
                    audio.SetBundleFields("Pack", "");
                    Assert.True(audio.m_BundleFieldsChanged);
                    Assert.True(ImporterMeta.Write(audio));
                    Assert.False(audio.m_BundleFieldsChanged);
                    Assert.Contains("assetBundleName: pack", System.IO.File.ReadAllText(audioPath + ".meta"));

                    // Property setters (assetBundleName / assetBundleVariant) must also clear m_BundleFieldsChanged.
                    audio.SetBundleFields("Staged", "HD");
                    Assert.True(audio.m_BundleFieldsChanged);
                    audio.assetBundleName = "Direct";
                    Assert.False(audio.m_BundleFieldsChanged);
                    audio.SetBundleFields("Direct", "SD");
                    Assert.True(audio.m_BundleFieldsChanged);
                    audio.assetBundleVariant = "Ultra";
                    Assert.False(audio.m_BundleFieldsChanged);

                    // Reverting SetBundleFields back to the on-disk .meta clears m_BundleFieldsChanged even when Write returns false.
                    audio.SetBundleFields("TempBundle", "");
                    audio.SetBundleFields("direct", "ultra");
                    Assert.True(audio.m_BundleFieldsChanged);
                    Assert.False(ImporterMeta.Write(audio));
                    Assert.False(audio.m_BundleFieldsChanged);

                    // AssetPostprocessing.Preprocess must write bundle-only SetBundleFields changes on non-UsesDirtyFlagForWrite
                    // importers without calling native import-settings.
                    AssetDatabase.List("[{\"guid\":\"cccccccccccccccccccccccccccccccc\",\"path\":\"Assets/Clip.wav\",\"kind\":\"audio\"}]");
                    try
                    {
                        var bundleHook = typeof(AudioBundleOnlyPostprocessor).GetMethod(nameof(AudioBundleOnlyPostprocessor.ApplyBundles));
                        using (AssetImporter.Importing("Assets/Clip.wav", audio))
                        using (AssetPostprocessing.HooksForTests("OnPreprocessAsset", new List<(int, Type, System.Reflection.MethodInfo)>
                            { (0, typeof(AudioBundleOnlyPostprocessor), bundleHook) }))
                        using (var preprocessLogs = new LogCapture())
                        {
                            AssetPostprocessing.Preprocess("Assets/Clip.wav", "audio", "cccccccccccccccccccccccccccccccc");
                            Assert.False(audio.m_BundleFieldsChanged);
                            Assert.Contains("assetBundleName: ppbundle", System.IO.File.ReadAllText(audioPath + ".meta"));
                            Assert.Contains("assetBundleVariant: pphd", System.IO.File.ReadAllText(audioPath + ".meta"));
                            Assert.DoesNotContain(preprocessLogs.Lines, line => line.Contains("settings its preprocessors set were refused"));
                        }
                    }
                    finally
                    {
                        AssetPostprocessing.ForgetPreprocessed("Assets/Clip.wav");
                    }

                    // EnsurePreprocessed marks Preprocessed(path) true even when no user postprocessor is loaded.
                    AssetPostprocessing.ForgetPreprocessed("Assets/NoHooks.png");
                    try
                    {
                        AssetPostprocessing.EnsurePreprocessed("Assets/NoHooks.png", "texture");
                        Assert.True(AssetPostprocessing.Preprocessed("Assets/NoHooks.png"));
                    }
                    finally { AssetPostprocessing.ForgetPreprocessed("Assets/NoHooks.png"); }

                    // PreprocessNewAsset on a new prefab preserves the ImportSession when OnPostprocessPrefab hooks exist,
                    // so OnPreprocessAsset and OnPostprocessPrefab share the same postprocessor instance.
                    const string prefabPath = "Assets/NewItem.prefab";
                    AssetPostprocessing.ForgetPreprocessed(prefabPath);
                    PrefabSessionReusePostprocessor.LastOnPreprocess = null;
                    try
                    {
                        var preMethod = typeof(PrefabSessionReusePostprocessor).GetMethod(nameof(PrefabSessionReusePostprocessor.CapturePreprocess));
                        var postMethod = typeof(PrefabSessionReusePostprocessor).GetMethod(nameof(PrefabSessionReusePostprocessor.HandlePrefab));
                        using (AssetPostprocessing.HooksForTests("OnPreprocessAsset", new List<(int, Type, System.Reflection.MethodInfo)>
                            { (0, typeof(PrefabSessionReusePostprocessor), preMethod) }))
                        using (AssetPostprocessing.HooksForTests("OnPostprocessPrefab", new List<(int, Type, System.Reflection.MethodInfo)>
                            { (0, typeof(PrefabSessionReusePostprocessor), postMethod) }))
                        {
                            AssetPostprocessing.PreprocessNewAsset(prefabPath, "prefab");
                            Assert.NotNull(PrefabSessionReusePostprocessor.LastOnPreprocess);
                            var reused = AssetPostprocessing.Session(prefabPath).Instance(typeof(PrefabSessionReusePostprocessor));
                            Assert.Same(PrefabSessionReusePostprocessor.LastOnPreprocess, reused);
                        }
                    }
                    finally
                    {
                        PrefabSessionReusePostprocessor.LastOnPreprocess = null;
                        AssetPostprocessing.ForgetPreprocessed(prefabPath);
                    }
                }
                finally
                {
                    AssetDatabase.Invalidate();
                    Object.DestroyImmediate(audio);
                    if (hadAudioLayout) layouts["AudioImporter"] = prevAudioLayout;
                    else layouts.Remove("AudioImporter");
                    AssetDatabase.SetRootsForTests(null);
                    ProjectInfo.ProjectPath = prevProject;
                    try { System.IO.Directory.Delete(tmpRoot, true); } catch { }
                }
            }
            finally
            {
                Stubs.Forget(Preset.UnsupportedFilterNotice);
                if (captured != null) Object.DestroyImmediate(captured);
                Object.DestroyImmediate(soAsset);
                Object.DestroyImmediate(tex);
            }
        }

        sealed class AudioBundleOnlyPostprocessor : AssetPostprocessor
        {
            // Not a message name: other tests' editor domain must not see a postprocessor.
            public void ApplyBundles() => assetImporter?.SetBundleFields("PPBundle", "PPHD");
        }

        sealed class PrefabSessionReusePostprocessor : AssetPostprocessor
        {
            internal static PrefabSessionReusePostprocessor LastOnPreprocess;
            // Not message names: other tests' editor domain must not see a postprocessor.
            public void CapturePreprocess() => LastOnPreprocess = this;
            public void HandlePrefab(GameObject _) { }
        }

        [Fact]
        public void LegacyV1PresetManagerDefaultListParsesFiltersDisabledAndCacheInvalidation()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            string tmpRoot = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "unbound-preset-v1-" + Guid.NewGuid().ToString("N"));
            string settingsDir = System.IO.Path.Combine(tmpRoot, "ProjectSettings");
            System.IO.Directory.CreateDirectory(settingsDir);
            string pmFile = System.IO.Path.Combine(settingsDir, "PresetManager.asset");
            string prevProject = ProjectInfo.ProjectPath;
            var go = new GameObject("V1Host");
            try
            {
                ProjectInfo.ProjectPath = tmpRoot;
                var transformType = new PresetType(go.transform);

                // Empty m_DefaultList: [] -> HasConfiguredDefaults is false and no entries are returned.
                System.IO.File.WriteAllText(pmFile,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n  m_DefaultList: []\n");
                SettingsAssets.Reset();
                Assert.False(Preset.HasConfiguredDefaults());
                Assert.Empty(Preset.GetAllDefaultTypes());
                Assert.Empty(Preset.GetDefaultPresetsForType(transformType));

                // Legacy v1 m_DefaultList with omitted m_Filter/m_Disabled, explicit filter, and disabled entry.
                System.IO.File.WriteAllText(pmFile,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n" +
                    "  m_DefaultList:\n" +
                    "  - type:\n" +
                    "      m_NativeTypeID: 4\n" +
                    "      m_ManagedTypePPtr: {fileID: 0}\n" +
                    "      m_ManagedTypeFallback: \n" +
                    "    defaultPresets:\n" +
                    "    - m_Preset: {fileID: 0}\n" +
                    "    - m_Preset: {fileID: 0}\n" +
                    "      m_Filter: glob:\"Hero*\"\n" +
                    "      m_Disabled: 0\n" +
                    "    - m_Preset: {fileID: 0}\n" +
                    "      m_Filter: \n" +
                    "      m_Disabled: 1\n");
                SettingsAssets.Reset();
                Assert.True(Preset.HasConfiguredDefaults());
                var types = Preset.GetAllDefaultTypes();
                Assert.Single(types);
                Assert.Equal(transformType, types[0]);
                var defaults = Preset.GetDefaultPresetsForType(transformType);
                Assert.Equal(3, defaults.Length);
                Assert.Equal("", defaults[0].filter);
                Assert.True(defaults[0].enabled);
                Assert.Equal("glob:\"Hero*\"", defaults[1].filter);
                Assert.True(defaults[1].enabled);
                Assert.Equal("", defaults[2].filter);
                Assert.False(defaults[2].enabled);

                // SerializedObject(PresetManager) projects legacy v1 m_DefaultList into m_DefaultPresets without dirtying disk.
                var pmFileObj = SettingsAssets.AtPath("ProjectSettings/PresetManager.asset");
                Assert.NotNull(pmFileObj?.Object);
                string v1DiskBefore = System.IO.File.ReadAllText(pmFile);
                using (var so = new SerializedObject(pmFileObj.Object))
                {
                    Assert.Null(so.FindProperty("m_DefaultList"));
                    var dp = so.FindProperty("m_DefaultPresets");
                    Assert.NotNull(dp);
                    Assert.Equal(1, dp.arraySize);
                    Assert.Equal(4, dp.GetArrayElementAtIndex(0).FindPropertyRelative("first.m_NativeTypeID").intValue);
                    var second = dp.GetArrayElementAtIndex(0).FindPropertyRelative("second");
                    Assert.Equal(3, second.arraySize);
                    Assert.Equal("", second.GetArrayElementAtIndex(0).FindPropertyRelative("m_Filter").stringValue);
                    Assert.False(second.GetArrayElementAtIndex(0).FindPropertyRelative("m_Disabled").boolValue);
                    Assert.Equal("glob:\"Hero*\"", second.GetArrayElementAtIndex(1).FindPropertyRelative("m_Filter").stringValue);
                    Assert.True(second.GetArrayElementAtIndex(2).FindPropertyRelative("m_Disabled").boolValue);
                }
                Assert.False(pmFileObj.Dirty);
                Assert.Equal(v1DiskBefore, System.IO.File.ReadAllText(pmFile));

                // Unmeasured release family must not claim configured defaults.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                    Assert.False(Preset.HasConfiguredDefaults());

                // Editing v1 m_DefaultList through SettingsAssets.Edit must invalidate the cache.
                SettingsAssets.Edit("PresetManager", body =>
                {
                    body.Get("m_DefaultList").Items[0].Get("defaultPresets").Items[0].Set("m_Filter", YText.Scalar("EditedV1"));
                });
                var afterEdit = Preset.GetDefaultPresetsForType(transformType);
                Assert.Equal("EditedV1", afterEdit[0].filter);

                // Editing projected m_DefaultPresets via SerializedObject upgrades in memory to v2 and invalidates cache.
                using (var so = new SerializedObject(pmFileObj.Object))
                {
                    var fProp = so.FindProperty("m_DefaultPresets.Array.data[0].second.Array.data[0].m_Filter");
                    Assert.NotNull(fProp);
                    fProp.stringValue = "EditedViaSO";
                    Assert.True(so.ApplyModifiedPropertiesWithoutUndo());
                }
                Assert.Equal("EditedViaSO", Preset.GetDefaultPresetsForType(transformType)[0].filter);

                // Duplicate PresetType entries in v1 m_DefaultList deduplicate (first entry wins) in both Preset APIs and SerializedObject.
                System.IO.File.WriteAllText(pmFile,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n" +
                    "  m_DefaultList:\n" +
                    "  - type:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n" +
                    "    defaultPresets:\n    - m_Preset: {fileID: 0}\n      m_Filter: FirstWins\n" +
                    "  - type:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n" +
                    "    defaultPresets:\n    - m_Preset: {fileID: 0}\n      m_Filter: SecondDropped\n");
                SettingsAssets.Reset();
                Assert.Single(Preset.GetAllDefaultTypes());
                var dupDefaults = Preset.GetDefaultPresetsForType(transformType);
                Assert.Single(dupDefaults);
                Assert.Equal("FirstWins", dupDefaults[0].filter);
                using (var so = new SerializedObject(SettingsAssets.AtPath("ProjectSettings/PresetManager.asset").Object))
                {
                    var dp = so.FindProperty("m_DefaultPresets");
                    Assert.Equal(1, dp.arraySize);
                    Assert.Equal("FirstWins", dp.GetArrayElementAtIndex(0).FindPropertyRelative("second.Array.data[0].m_Filter").stringValue);
                }

                // Cross-version serializedVersion gating (matches Unity 6000.0.71f1):
                // 1) serializedVersion: 2 with empty m_DefaultPresets and non-empty m_DefaultList -> empty.
                System.IO.File.WriteAllText(pmFile,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n" +
                    "  m_DefaultPresets: {}\n" +
                    "  m_DefaultList:\n" +
                    "  - type:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n" +
                    "    defaultPresets:\n    - m_Preset: {fileID: 0}\n      m_Filter: IgnoredV1\n");
                SettingsAssets.Reset();
                Assert.False(Preset.HasConfiguredDefaults());
                Assert.Empty(Preset.GetAllDefaultTypes());
                Assert.Empty(Preset.GetDefaultPresetsForType(transformType));

                // 2) serializedVersion omitted (1) with both m_DefaultPresets and m_DefaultList -> v1 m_DefaultList wins.
                System.IO.File.WriteAllText(pmFile,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n" +
                    "  m_DefaultPresets:\n" +
                    "  - first:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n" +
                    "    second:\n    - m_Preset: {fileID: 0}\n      m_Filter: IgnoredV2\n      m_Disabled: 0\n" +
                    "  m_DefaultList:\n" +
                    "  - type:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n" +
                    "    defaultPresets:\n    - m_Preset: {fileID: 0}\n      m_Filter: FromV1\n");
                SettingsAssets.Reset();
                Assert.True(Preset.HasConfiguredDefaults());
                var v1Wins = Preset.GetDefaultPresetsForType(transformType);
                Assert.Single(v1Wins);
                Assert.Equal("FromV1", v1Wins[0].filter);

                // 3) serializedVersion omitted (1) with only m_DefaultPresets -> empty (ignores v2 field).
                System.IO.File.WriteAllText(pmFile,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n" +
                    "  m_DefaultPresets:\n" +
                    "  - first:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n" +
                    "    second:\n    - m_Preset: {fileID: 0}\n      m_Filter: IgnoredV2Only\n      m_Disabled: 0\n");
                SettingsAssets.Reset();
                Assert.False(Preset.HasConfiguredDefaults());
                Assert.Empty(Preset.GetAllDefaultTypes());
                Assert.Empty(Preset.GetDefaultPresetsForType(transformType));

                // 4) serializedVersion: 2 with both m_DefaultPresets and m_DefaultList -> v2 m_DefaultPresets wins.
                System.IO.File.WriteAllText(pmFile,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n" +
                    "  m_DefaultPresets:\n" +
                    "  - first:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n" +
                    "    second:\n    - m_Preset: {fileID: 0}\n      m_Filter: FromV2\n      m_Disabled: 0\n" +
                    "  m_DefaultList:\n" +
                    "  - type:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n" +
                    "    defaultPresets:\n    - m_Preset: {fileID: 0}\n      m_Filter: FromV1\n");
                SettingsAssets.Reset();
                var precedence = Preset.GetDefaultPresetsForType(transformType);
                Assert.Single(precedence);
                Assert.Equal("FromV2", precedence[0].filter);

                // Unrecognized v1 m_DefaultList schemas (missing defaultPresets, non-Seq defaultPresets, map-shaped m_DefaultList) report loudly.
                string[] badV1Assets =
                {
                    "  m_DefaultList:\n  - type:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n    preset: {fileID: 0}\n",
                    "  m_DefaultList:\n  - type:\n      m_NativeTypeID: 4\n      m_ManagedTypePPtr: {fileID: 0}\n      m_ManagedTypeFallback: \n    defaultPresets: {fileID: 0}\n",
                    "  m_DefaultList:\n    unexpectedKey: 1\n",
                };
                foreach (var badYaml in badV1Assets)
                {
                    System.IO.File.WriteAllText(pmFile,
                        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1386491679 &1\nPresetManager:\n  m_ObjectHideFlags: 0\n" + badYaml);
                    SettingsAssets.Reset();
                    Stubs.Forget(Preset.UnrecognizedV1EntryNotice);
                    using (var logs = new LogCapture())
                    {
                        Assert.Empty(Preset.GetDefaultPresetsForType(transformType));
                        Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(Preset.UnrecognizedV1EntryNotice));
                    }
                }
            }
            finally
            {
                Stubs.Forget(Preset.UnrecognizedV1EntryNotice);
                Object.DestroyImmediate(go);
                ProjectInfo.ProjectPath = prevProject;
                SettingsAssets.Reset();
                try { System.IO.Directory.Delete(tmpRoot, true); } catch { }
            }
        }

        [Fact]
        public void UnmeasuredReleaseReportsLoudlyAcrossPresetApisWithoutThrowing()
        {
            var go = new GameObject("Unmeasured");
            Preset preset = null;
            string[] members =
            {
                "UnityEditor.Presets.PresetType.ctor",
                "UnityEditor.Presets.Preset.ctor",
                "UnityEditor.Presets.Preset.ApplyTo",
                "UnityEditor.Presets.Preset.DataEquals",
                "UnityEditor.Presets.Preset.UpdateProperties",
                "UnityEditor.Presets.Preset.GetAllDefaultTypes",
                "UnityEditor.Presets.Preset.GetDefaultPresetsForType",
                "UnityEditor.Presets.Preset.GetDefaultPresetsForObject",
            };
            foreach (var m in members) Stubs.Forget(m);
            try
            {
                using (TestRelease.Pin(TestRelease.Unmeasured))
                using (var logs = new LogCapture())
                {
                    var pt = new PresetType(go.transform);
                    Assert.False(pt.IsValid());
                    preset = new Preset(go.transform);
                    Assert.False(preset.IsValid());
                    Assert.False(preset.ApplyTo(go.transform));
                    Assert.False(preset.DataEquals(go.transform));
                    Assert.False(preset.UpdateProperties(go.transform));
                    Assert.Empty(Preset.GetAllDefaultTypes());
                    Assert.Empty(Preset.GetDefaultPresetsForType(pt));
                    Assert.Empty(Preset.GetDefaultPresetsForObject(go.transform));
                    foreach (var m in members)
                        Assert.Contains(logs.Lines, line => line.Contains("Unbound:") && line.Contains(m));
                }
            }
            finally
            {
                foreach (var m in members) Stubs.Forget(m);
                if (preset != null) Object.DestroyImmediate(preset);
                Object.DestroyImmediate(go);
            }
        }
    }
}
