using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.AssetImporters;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public class ScriptedImporterReimportAndMetaTests : IDisposable
    {
        readonly List<Object> m_Objects = new List<Object>();
        readonly List<string> m_TempDirs = new List<string>();

        public void Dispose()
        {
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null && !m_Objects[i].m_Destroyed)
                    Object.DestroyImmediate(m_Objects[i], true);
            m_Objects.Clear();
            foreach (var dir in m_TempDirs)
            {
                try { if (Directory.Exists(dir)) Directory.Delete(dir, true); }
                catch (IOException) { }
            }
        }

        [Serializable]
        struct NestedMetaSettings
        {
            [SerializeField] public int m_DefaultPivotSpace;
            [SerializeField] public uint m_MosaicPadding;
            [SerializeField] public bool m_GenerateModelPrefab;
            [SerializeField] public string m_Label;
        }

        sealed class MetaNamingTestImporter : ScriptedImporter
        {
            [SerializeField] public int m_ImporterVersion = 2;
            [SerializeField] public TextureImporterSettings m_TextureImporterSettings = new TextureImporterSettings();
            [SerializeField] public NestedMetaSettings m_CustomSettings;
            [SerializeField] public bool m_GeneratePhysicsShape;
            [SerializeField] public Bounds m_Bounds = new Bounds(new Vector3(1f, 2f, 3f), new Vector3(4f, 6f, 8f));
            [SerializeField] public BoundsInt m_BoundsInt = new BoundsInt(1, 2, 3, 4, 5, 6);
            [SerializeField] public LayerMask m_LayerMask = 12;
            [SerializeField] public RectOffset m_RectOffset = new RectOffset(1, 2, 3, 4);
            [SerializeField] public AnimationCurve m_Curve = new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(1f, 2f));
            [SerializeField] public Gradient m_Gradient = new Gradient();

            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        sealed class BoolCoercionTarget : ScriptableObject
        {
            [SerializeField] public TextureImporterSettings m_TextureImporterSettings = new TextureImporterSettings();
            [SerializeField] public int m_IntFlag;
            [SerializeField] public uint m_UIntFlag;
            [SerializeField] public bool m_TrueBool;
            [SerializeField] public float m_FloatValue = 1.5f;
            [SerializeField] public string m_StringValue = "hello";
        }

        sealed class SpriteHolderBehaviour : MonoBehaviour
        {
            [SerializeField] public Sprite[] m_Frames;
            [SerializeField] public List<Sprite> m_ExtraFrames = new List<Sprite>();
        }

        sealed class CrossRootRefBehaviour : MonoBehaviour
        {
            [SerializeField] public GameObject m_TargetGo;
            [SerializeField] public SpriteRenderer m_TargetRenderer;
        }

        sealed class SimpleSaveAndReimportImporter : ScriptedImporter
        {
            [SerializeField] public int m_Revision = 1;
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        sealed class LogCapture : ILogHandler
        {
            internal readonly List<string> Lines = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add($"{logType}:{string.Format(format, args)}");
            public void LogException(Exception exception, Object context) =>
                Lines.Add($"Exception:{exception.Message}");
        }

        [Fact]
        public void ScriptedImporterWriteCustomMetaStripsMPrefixAndRoundTripsWithYamlReader()
        {
            var importer = (MetaNamingTestImporter)ObjectConstruction.CreateWithBacking(typeof(MetaNamingTestImporter));
            m_Objects.Add(importer);
            importer.m_AssetPath = "Assets/Sample.custom";
            importer.m_ImporterVersion = 7;
            importer.m_TextureImporterSettings.readable = true;
            importer.m_TextureImporterSettings.sRGBTexture = false;
            importer.m_TextureImporterSettings.vtOnly = true;
            importer.m_TextureImporterSettings.npotScale = TextureImporterNPOTScale.ToLarger;
            importer.m_TextureImporterSettings.spritePixelsPerUnit = 32f;
            importer.m_CustomSettings = new NestedMetaSettings
            {
                m_DefaultPivotSpace = 1,
                m_MosaicPadding = 8,
                m_GenerateModelPrefab = false,
                m_Label = "updated",
            };
            importer.m_GeneratePhysicsShape = true;
            importer.m_Bounds = new Bounds(new Vector3(5f, 6f, 7f), new Vector3(2f, 4f, 6f));
            importer.m_BoundsInt = new BoundsInt(3, 4, 5, 7, 8, 9);
            importer.m_LayerMask = 42;
            importer.m_RectOffset = new RectOffset(5, 6, 7, 8);
            importer.m_Curve = new AnimationCurve(new Keyframe(0f, 0.5f), new Keyframe(2f, 3.5f))
            {
                preWrapMode = WrapMode.Loop,
                postWrapMode = WrapMode.PingPong,
            };
            var grad = new Gradient { mode = GradientMode.Fixed, colorSpace = ColorSpace.Linear };
            grad.SetKeys(
                new[] { new GradientColorKey(Color.red, 0f), new GradientColorKey(Color.blue, 1f) },
                new[] { new GradientAlphaKey(0.25f, 0f), new GradientAlphaKey(1f, 1f) });
            importer.m_Gradient = grad;

            // Existing .meta section with stripped Unity 6000.0.71f1 keys must be updated in place
            // without duplicating m_* keys alongside them.
            var root = UnityYamlText.ParseTopLevel(
                "ScriptedImporter:\n"
                + "  externalObjects: {}\n"
                + "  userData: \n"
                + "  importerVersion: 2\n"
                + "  textureImporterSettings:\n"
                + "    isReadable: 0\n"
                + "  customSettings:\n"
                + "    defaultPivotSpace: 0\n"
                + "    mosaicPadding: 4\n"
                + "    generateModelPrefab: 1\n"
                + "    label: initial\n"
                + "  generatePhysicsShape: 0\n");

            Assert.True(importer.WriteCustomMeta(root.Get("ScriptedImporter")));
            string written = UnityYamlText.WriteTopLevel(root);

            Assert.Contains("  importerVersion: 7\n", written);
            Assert.Contains("  textureImporterSettings:\n", written);
            Assert.Contains("    isReadable: 1\n", written);
            Assert.Contains("    sRGBTexture: 0\n", written);
            Assert.Contains("    vTOnly: 1\n", written);
            Assert.Contains("    nPOTScale: 2\n", written);
            Assert.Contains("  customSettings:\n", written);
            Assert.Contains("    defaultPivotSpace: 1\n", written);
            Assert.Contains("    mosaicPadding: 8\n", written);
            Assert.Contains("    generateModelPrefab: 0\n", written);
            Assert.Contains("    label: updated\n", written);
            Assert.Contains("  generatePhysicsShape: 1\n", written);
            Assert.Contains("    center: {x: 5, y: 6, z: 7}\n", written);
            Assert.Contains("    bits: 42\n", written);
            Assert.Contains("    left: 5\n", written);
            Assert.Contains("    curve:\n", written);
            Assert.Contains("    mode: 1\n", written);

            Assert.DoesNotContain("m_ImporterVersion", written);
            Assert.DoesNotContain("m_TextureImporterSettings", written);
            Assert.DoesNotContain("m_IsReadable", written);
            Assert.DoesNotContain("m_CustomSettings", written);
            Assert.DoesNotContain("m_DefaultPivotSpace", written);
            Assert.DoesNotContain("m_GeneratePhysicsShape", written);

            // Round-trip back into a fresh ScriptedImporter via YamlReader(..., metaNames: true).
            var parsed = UnityYamlText.ParseTopLevel(written).Get("ScriptedImporter").ToNode();
            var reloaded = (MetaNamingTestImporter)ObjectConstruction.CreateWithBacking(typeof(MetaNamingTestImporter));
            m_Objects.Add(reloaded);
            new YamlReader(null, metaNames: true).ReadScriptObject(reloaded, parsed);

            Assert.Equal(7, reloaded.m_ImporterVersion);
            Assert.True(reloaded.m_TextureImporterSettings.readable);
            Assert.False(reloaded.m_TextureImporterSettings.sRGBTexture);
            Assert.True(reloaded.m_TextureImporterSettings.vtOnly);
            Assert.Equal(TextureImporterNPOTScale.ToLarger, reloaded.m_TextureImporterSettings.npotScale);
            Assert.Equal(32f, reloaded.m_TextureImporterSettings.spritePixelsPerUnit);
            Assert.Equal(1, reloaded.m_CustomSettings.m_DefaultPivotSpace);
            Assert.Equal(8u, reloaded.m_CustomSettings.m_MosaicPadding);
            Assert.False(reloaded.m_CustomSettings.m_GenerateModelPrefab);
            Assert.Equal("updated", reloaded.m_CustomSettings.m_Label);
            Assert.True(reloaded.m_GeneratePhysicsShape);
            Assert.Equal(new Vector3(5f, 6f, 7f), reloaded.m_Bounds.center);
            Assert.Equal(new Vector3(2f, 4f, 6f), reloaded.m_Bounds.size);
            Assert.Equal(new BoundsInt(3, 4, 5, 7, 8, 9), reloaded.m_BoundsInt);
            Assert.Equal(42, reloaded.m_LayerMask.value);
            Assert.Equal(5, reloaded.m_RectOffset.left);
            Assert.Equal(8, reloaded.m_RectOffset.bottom);
            Assert.Equal(2, reloaded.m_Curve.length);
            Assert.Equal(3.5f, reloaded.m_Curve.keys[1].value, 3);
            Assert.Equal(WrapMode.Loop, reloaded.m_Curve.preWrapMode);
            Assert.Equal(WrapMode.PingPong, reloaded.m_Curve.postWrapMode);
            Assert.Equal(GradientMode.Fixed, reloaded.m_Gradient.mode);
            Assert.Equal(ColorSpace.Linear, reloaded.m_Gradient.colorSpace);

            // Control: normal UnityYamlWriter (MetaNames = false) keeps m_* keys verbatim.
            var normalOut = new StringBuilder("ScriptedImporter:\n");
            var normalWriter = new UnityYamlWriter.Writer(normalOut, new Dictionary<Object, long>());
            normalWriter.Fields(importer, typeof(MetaNamingTestImporter), 1);
            string normalYaml = normalOut.ToString();
            Assert.Contains("  m_ImporterVersion: 7\n", normalYaml);
            Assert.Contains("  m_TextureImporterSettings:\n", normalYaml);
            Assert.Contains("    m_IsReadable: 1\n", normalYaml);
            Assert.Contains("    m_Center: {x: 5, y: 6, z: 7}\n", normalYaml);
            Assert.Contains("    m_Bits: 42\n", normalYaml);
        }

        [Fact]
        public void SerializedPropertyBoolValueSupportsIntegralFieldsAndRejectsNonIntegralTypes()
        {
            var target = ScriptableObject.CreateInstance<BoolCoercionTarget>();
            m_Objects.Add(target);
            target.m_TextureImporterSettings.readable = false;
            target.m_IntFlag = 0;
            target.m_UIntFlag = 5;
            target.m_TrueBool = true;

            var logs = new LogCapture();
            var prevLogger = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = logs;
            try
            {
                var so = new SerializedObject(target);

                var readableProp = so.FindProperty("m_TextureImporterSettings.m_IsReadable");
                Assert.NotNull(readableProp);
                Assert.Equal(SerializedPropertyType.Integer, readableProp.propertyType);
                Assert.False(readableProp.boolValue);

                readableProp.boolValue = true;
                Assert.True(readableProp.boolValue);
                Assert.Equal(1, readableProp.intValue);
                Assert.True(so.ApplyModifiedPropertiesWithoutUndo());
                Assert.True(target.m_TextureImporterSettings.readable);

                readableProp.boolValue = false;
                Assert.False(readableProp.boolValue);
                Assert.Equal(0, readableProp.intValue);
                Assert.True(so.ApplyModifiedPropertiesWithoutUndo());
                Assert.False(target.m_TextureImporterSettings.readable);

                // Non-zero integer evaluates to true and writes 1/0 back cleanly.
                var intProp = so.FindProperty("m_IntFlag");
                intProp.intValue = 42;
                Assert.True(intProp.boolValue);
                intProp.boolValue = false;
                Assert.Equal(0, intProp.intValue);

                var uintProp = so.FindProperty("m_UIntFlag");
                Assert.True(uintProp.boolValue);
                uintProp.boolValue = false;
                Assert.Equal(0u, uintProp.uintValue);
                uintProp.boolValue = true;
                Assert.Equal(1u, uintProp.uintValue);

                // Control: native bool property still works as Boolean.
                var boolProp = so.FindProperty("m_TrueBool");
                Assert.Equal(SerializedPropertyType.Boolean, boolProp.propertyType);
                Assert.True(boolProp.boolValue);
                boolProp.boolValue = false;
                Assert.True(so.ApplyModifiedPropertiesWithoutUndo());
                Assert.False(target.m_TrueBool);

                Assert.Empty(logs.Lines);

                // Control: non-integral, non-boolean properties still report unsupported without mutating.
                var floatProp = so.FindProperty("m_FloatValue");
                Assert.False(floatProp.boolValue);
                floatProp.boolValue = true;
                Assert.Equal(1.5f, floatProp.floatValue);

                var stringProp = so.FindProperty("m_StringValue");
                Assert.False(stringProp.boolValue);
                stringProp.boolValue = true;
                Assert.Equal("hello", stringProp.stringValue);

                Assert.Equal(4, logs.Lines.Count);
                Assert.All(logs.Lines, l => Assert.Contains("type is not a supported int value", l));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogger;
            }
        }

        [Fact]
        public void ForceUpdateReimportsLoadedGameObjectScriptedImporterUpdatesSubAssetsAndRemapsReferences()
        {
            string tempRoot = Path.Combine(Path.GetTempPath(), "unbound_si_reimport_" + Guid.NewGuid().ToString("N"));
            m_TempDirs.Add(tempRoot);
            Directory.CreateDirectory(Path.Combine(tempRoot, "Assets"));
            File.WriteAllText(Path.Combine(tempRoot, "Assets", "Hero.mockase"), "v1");
            File.WriteAllText(Path.Combine(tempRoot, "Assets", "Hero.mockase.meta"), "fileFormatVersion: 2\nguid: d1000000000000000000000000000001\n");

            const string guid = "d1000000000000000000000000000001";
            const string path = "Assets/Hero.mockase";

            string prevProjectPath = ProjectInfo.ProjectPath;
            bool hadPrevImporter = AssetDatabaseRuntime.Importers.TryGetValue("scripted", out var prevImporter);
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;
            var prevLogger = Debug.unityLogger.logHandler;
            var logs = new LogCapture();

            int importCount = 0;
            bool includeSecret = false;
            bool injectHookMarker = false;
            bool generatePrefab = true;

            var texBacking = new Texture2D(8, 8);
            m_Objects.Add(texBacking);

            LoadedFile BuildImport(AssetDatabaseRuntime.AssetInfo info)
            {
                importCount++;
                var file = new LoadedFile { Guid = guid, Path = path };

                var sprite0 = Sprite.Create(texBacking, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 100f);
                sprite0.name = "Frame_0";
                sprite0.IsPersistentAsset = true;
                file.Objects[21300001] = sprite0;

                var clip = new AnimationClip { name = "Idle" };
                clip.IsPersistentAsset = true;
                AnimationUtility.SetObjectReferenceCurve(
                    clip,
                    EditorCurveBinding.PPtrCurve("", typeof(SpriteRenderer), "m_Sprite"),
                    new[] { new ObjectReferenceKeyframe { time = 0f, value = sprite0 } });
                file.Objects[7400001] = clip;

                var controller = new AnimatorController { name = "Hero" };
                controller.IsPersistentAsset = true;
                controller.AddLayer("Base Layer");
                var sm = controller.layers[0].stateMachine;
                sm.IsPersistentAsset = true;
                var state = sm.AddState("Idle");
                state.motion = clip;
                state.IsPersistentAsset = true;
                file.Objects[9100001] = controller;
                file.Objects[11070001] = sm;
                file.Objects[11020001] = state;

                if (generatePrefab)
                {
                    GameObject root;
                    using (ScriptedImports.Scope())
                    using (ObjectRegistry.AsAssets())
                    {
                        root = new GameObject("Hero") { m_IsPrefabAsset = true, IsPersistentAsset = true };
                        var sr = root.AddComponent<SpriteRenderer>();
                        sr.sprite = sprite0;
                        sr.IsPersistentAsset = true;
                        var anim = root.AddComponent<Animator>();
                        anim.runtimeAnimatorController = controller;
                        anim.IsPersistentAsset = true;
                        file.Objects[100001] = root;
                        file.Objects[400001] = root.transform;
                        file.Objects[21200001] = sr;
                        file.Objects[9500001] = anim;

                        if (includeSecret)
                        {
                            var secret = new GameObject("Secret") { m_IsPrefabAsset = true, IsPersistentAsset = true };
                            secret.transform.SetParent(root.transform, false);
                            var secretSr = secret.AddComponent<SpriteRenderer>();
                            secretSr.sprite = sprite0;
                            secretSr.IsPersistentAsset = true;
                            file.Objects[100002] = secret;
                            file.Objects[400002] = secret.transform;
                            file.Objects[21200002] = secretSr;
                        }
                    }
                    file.MainObject = root;
                }
                else
                {
                    file.MainObject = sprite0;
                }

                if (injectHookMarker)
                {
                    var marker = new TextAsset($"Injected-{importCount}") { name = "HookMarker", IsPersistentAsset = true };
                    file.Objects[4900001] = marker;
                }

                return file;
            }

            try
            {
                ProjectInfo.ProjectPath = tempRoot;
                ProjectImports.ResetForTests();
                Debug.unityLogger.logHandler = logs;
                AssetDatabaseRuntime.Importers["scripted"] = BuildImport;
                AssetDatabaseRuntime.InfoOverride = g =>
                    string.Equals(g, guid, StringComparison.OrdinalIgnoreCase)
                        ? new AssetDatabaseRuntime.AssetInfo
                        {
                            Guid = guid,
                            Path = path,
                            File = Path.Combine(tempRoot, "Assets", "Hero.mockase"),
                            Kind = "scripted",
                            ListedKind = "default",
                        }
                        : null;

                using var listing = AssetDatabase.ListForTests(
                    "[{\"guid\":\"" + guid + "\",\"path\":\"" + path + "\",\"kind\":\"scripted\"}]");

                // 1. Cold load imports the asset once.
                var initialMain = AssetDatabase.LoadMainAssetAtPath(path) as GameObject;
                Assert.NotNull(initialMain);
                Assert.Equal(1, importCount);
                Assert.Null(initialMain.transform.Find("Secret"));

                var initialAll = AssetDatabase.LoadAllAssetsAtPath(path);
                var initialSprite = initialAll.OfType<Sprite>().Single();
                var initialClip = initialAll.OfType<AnimationClip>().Single();
                var initialController = initialAll.OfType<AnimatorController>().Single();
                int rootId = initialMain.GetInstanceID();
                int spriteId = initialSprite.GetInstanceID();
                int clipId = initialClip.GetInstanceID();

                // 2. ForceUpdate reimport while loaded MUST re-run the importer, preserve surviving
                //    identities, sync new children, adopt injected sub-assets, remap PPtr curves and
                //    animator controller references, and destroy replaced objects without leaking.
                includeSecret = true;
                injectHookMarker = true;
                logs.Lines.Clear();
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);

                Assert.Equal(2, importCount);
                Assert.DoesNotContain(logs.Lines, l => l.Contains("does not import a loaded asset again"));

                var mainAfter = AssetDatabase.LoadMainAssetAtPath(path) as GameObject;
                Assert.Same(initialMain, mainAfter);
                Assert.Equal(rootId, mainAfter.GetInstanceID());
                Assert.NotNull(mainAfter.transform.Find("Secret"));

                var allAfter = AssetDatabase.LoadAllAssetsAtPath(path);
                var spriteAfter = allAfter.OfType<Sprite>().Single();
                var clipAfter = allAfter.OfType<AnimationClip>().Single();
                var markerAfter = allAfter.OfType<TextAsset>().SingleOrDefault(t => t.name == "HookMarker");
                var controllerAfter = allAfter.OfType<AnimatorController>().Single();

                Assert.Same(initialSprite, spriteAfter);
                Assert.Equal(spriteId, spriteAfter.GetInstanceID());
                Assert.Same(initialClip, clipAfter);
                Assert.Equal(clipId, clipAfter.GetInstanceID());
                Assert.NotNull(markerAfter);
                Assert.Equal("Injected-2", markerAfter.text);

                // PPtr curve on kept AnimationClip must reference the kept live Sprite, not a destroyed copy.
                Assert.Single(clipAfter.m_ObjectCurves);
                var curveSprite = clipAfter.m_ObjectCurves[0].Values[0] as Sprite;
                Assert.Same(initialSprite, curveSprite);
                Assert.False(curveSprite.m_Destroyed);

                // Animator on kept root must reference the live controller whose clip is the kept live clip.
                var animComp = mainAfter.GetComponent<Animator>();
                Assert.Same(controllerAfter, animComp.runtimeAnimatorController);
                Assert.Contains(initialClip, controllerAfter.animationClips);
                Assert.True(initialController.m_Destroyed);

                // 3. Repeated ForceUpdate cycles keep object counts stable and update sub-asset content.
                for (int i = 0; i < 4; i++)
                {
                    var prevCtrl = AssetDatabase.LoadAllAssetsAtPath(path).OfType<AnimatorController>().Single();
                    AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);
                    Assert.True(prevCtrl.m_Destroyed);
                }
                Assert.Equal(6, importCount);
                Assert.Equal("Injected-6", AssetDatabase.LoadAllAssetsAtPath(path).OfType<TextAsset>().Single().text);
                Assert.Same(initialMain, AssetDatabase.LoadMainAssetAtPath(path));

                // 4. Switching main asset type (GameObject -> Sprite) replaces MainObject and destroys old prefab.
                generatePrefab = false;
                injectHookMarker = false;
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);
                Assert.Equal(7, importCount);
                Assert.Same(initialSprite, AssetDatabase.LoadMainAssetAtPath(path));
                Assert.True(initialMain.m_Destroyed);
                Assert.Empty(AssetDatabase.LoadAllAssetsAtPath(path).OfType<GameObject>());
                Assert.Empty(AssetDatabase.LoadAllAssetsAtPath(path).OfType<TextAsset>());

                // 5. Switching back (Sprite -> GameObject) adopts the new prefab and remaps its references to kept sub-assets.
                generatePrefab = true;
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);
                Assert.Equal(8, importCount);
                var rebuiltMain = AssetDatabase.LoadMainAssetAtPath(path) as GameObject;
                Assert.NotNull(rebuiltMain);
                Assert.False(rebuiltMain.m_Destroyed);
                Assert.Same(initialSprite, rebuiltMain.GetComponent<SpriteRenderer>().sprite);
                Assert.Same(initialSprite, rebuiltMain.transform.Find("Secret").GetComponent<SpriteRenderer>().sprite);
                var rebuiltCtrl = AssetDatabase.LoadAllAssetsAtPath(path).OfType<AnimatorController>().Single();
                Assert.Same(rebuiltCtrl, rebuiltMain.GetComponent<Animator>().runtimeAnimatorController);
                Assert.Contains(initialClip, rebuiltCtrl.animationClips);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLogger;
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                if (hadPrevImporter) AssetDatabaseRuntime.Importers["scripted"] = prevImporter;
                else AssetDatabaseRuntime.Importers.Remove("scripted");
                AssetDatabaseRuntime.Invalidate(guid);
                ProjectImports.ResetForTests();
                ProjectInfo.ProjectPath = prevProjectPath;
            }
        }

        [Fact]
        public void ReimportScriptedInPlacePreservesAdoptedSkinnedWeightsRemapsMaterialsScriptsAndOverrideControllers()
        {
            string tempRoot = Path.Combine(Path.GetTempPath(), "unbound_si_remap_" + Guid.NewGuid().ToString("N"));
            m_TempDirs.Add(tempRoot);
            Directory.CreateDirectory(Path.Combine(tempRoot, "Assets"));
            File.WriteAllText(Path.Combine(tempRoot, "Assets", "Rig.mockrig"), "v1");
            File.WriteAllText(Path.Combine(tempRoot, "Assets", "Rig.mockrig.meta"),
                "fileFormatVersion: 2\nguid: d1000000000000000000000000000002\n"
                + "ScriptedImporter:\n  externalObjects: {}\n  userData: \n  revision: 1\n");

            const string guid = "d1000000000000000000000000000002";
            const string path = "Assets/Rig.mockrig";

            string prevProjectPath = ProjectInfo.ProjectPath;
            bool hadPrevImporter = AssetDatabaseRuntime.Importers.TryGetValue("scripted", out var prevImporter);
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;

            int importCount = 0;
            bool addAdoptedRoot = false;
            var texBacking = new Texture2D(4, 4);
            m_Objects.Add(texBacking);
            var sharedShader = Shader.Find("Hidden/InternalErrorShader");

            LoadedFile BuildImport(AssetDatabaseRuntime.AssetInfo info)
            {
                importCount++;
                var file = new LoadedFile { Guid = guid, Path = path };

                var sprite = Sprite.Create(texBacking, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 100f);
                sprite.name = "RigSprite";
                sprite.IsPersistentAsset = true;
                file.Objects[21300010] = sprite;

                var clipA = new AnimationClip { name = "ClipA" };
                clipA.IsPersistentAsset = true;
                var clipB = new AnimationClip { name = "ClipB" };
                clipB.IsPersistentAsset = true;
                file.Objects[7400010] = clipA;
                file.Objects[7400011] = clipB;

                var mesh = new Mesh { name = "RigMesh", IsPersistentAsset = true };
                mesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up };
                mesh.triangles = new[] { 0, 1, 2 };
                mesh.AddBlendShapeFrame("Smile", 100f, new[] { Vector3.up, Vector3.zero, Vector3.zero }, null, null);
                file.Objects[4300010] = mesh;

                var mat = new Material(sharedShader) { name = "RigMat", IsPersistentAsset = true };
                mat.mainTexture = texBacking;
                file.Objects[2100010] = mat;

                var baseCtrl = new AnimatorController { name = "BaseCtrl", IsPersistentAsset = true };
                baseCtrl.AddLayer("Base Layer");
                var sm = baseCtrl.layers[0].stateMachine;
                sm.IsPersistentAsset = true;
                var st = sm.AddState("Idle");
                st.motion = clipA;
                st.IsPersistentAsset = true;
                file.Objects[9100010] = baseCtrl;
                file.Objects[11070010] = sm;
                file.Objects[11020010] = st;

                var overrideCtrl = new AnimatorOverrideController(baseCtrl) { name = "OverrideCtrl", IsPersistentAsset = true };
                overrideCtrl[clipA] = clipB;
                file.Objects[22100010] = overrideCtrl;

                using (ScriptedImports.Scope())
                using (ObjectRegistry.AsAssets())
                {
                    var rootA = new GameObject("RootA") { m_IsPrefabAsset = true, IsPersistentAsset = true };
                    var srA = rootA.AddComponent<SpriteRenderer>();
                    srA.sprite = sprite;
                    srA.IsPersistentAsset = true;
                    file.Objects[100010] = rootA;
                    file.Objects[400010] = rootA.transform;
                    file.Objects[21200010] = srA;

                    var rootB = new GameObject("RootB") { m_IsPrefabAsset = true, IsPersistentAsset = true };
                    var srB = rootB.AddComponent<SpriteRenderer>();
                    srB.sprite = sprite;
                    srB.IsPersistentAsset = true;
                    file.Objects[100011] = rootB;
                    file.Objects[400011] = rootB.transform;
                    file.Objects[21200011] = srB;

                    if (addAdoptedRoot)
                    {
                        var adoptedRoot = new GameObject("AdoptedRoot") { m_IsPrefabAsset = true, IsPersistentAsset = true };
                        var smr = adoptedRoot.AddComponent<SkinnedMeshRenderer>();
                        smr.sharedMesh = mesh;
                        smr.sharedMaterial = mat;
                        smr.SetBlendShapeWeight(0, 75f);
                        smr.IsPersistentAsset = true;

                        var holder = adoptedRoot.AddComponent<SpriteHolderBehaviour>();
                        holder.m_Frames = new[] { sprite };
                        holder.m_ExtraFrames = new List<Sprite> { sprite };
                        holder.IsPersistentAsset = true;

                        var legacyAnim = adoptedRoot.AddComponent<Animation>();
                        legacyAnim.m_Animation = clipA;
                        legacyAnim.m_Animations.Add(clipA);
                        legacyAnim.m_Animations.Add(clipB);
                        legacyAnim.IsPersistentAsset = true;

                        file.Objects[100012] = adoptedRoot;
                        file.Objects[400012] = adoptedRoot.transform;
                        file.Objects[13700012] = smr;
                        file.Objects[11400012] = holder;
                        file.Objects[11100012] = legacyAnim;
                    }

                    file.MainObject = rootA;
                }

                return file;
            }

            try
            {
                ProjectInfo.ProjectPath = tempRoot;
                ProjectImports.ResetForTests();
                AssetDatabaseRuntime.Importers["scripted"] = BuildImport;
                AssetDatabaseRuntime.InfoOverride = g =>
                    string.Equals(g, guid, StringComparison.OrdinalIgnoreCase)
                        ? new AssetDatabaseRuntime.AssetInfo
                        {
                            Guid = guid,
                            Path = path,
                            File = Path.Combine(tempRoot, "Assets", "Rig.mockrig"),
                            Kind = "scripted",
                            ListedKind = "default",
                        }
                        : null;

                using var listing = AssetDatabase.ListForTests(
                    "[{\"guid\":\"" + guid + "\",\"path\":\"" + path + "\",\"kind\":\"scripted\"}]");

                var initialRootA = AssetDatabase.LoadMainAssetAtPath(path) as GameObject;
                Assert.NotNull(initialRootA);
                var initialAll = AssetDatabase.LoadAllAssetsAtPath(path);
                var initialSprite = initialAll.OfType<Sprite>().Single();
                var initialClipA = initialAll.OfType<AnimationClip>().Single(c => c.name == "ClipA");
                var initialClipB = initialAll.OfType<AnimationClip>().Single(c => c.name == "ClipB");
                var initialMesh = initialAll.OfType<Mesh>().Single();
                var initialMat = initialAll.OfType<Material>().Single();

                // Reimport with 2 matched roots + 1 newly adopted root containing SkinnedMeshRenderer,
                // MonoBehaviour with Sprite[]/List<Sprite>, and legacy Animation with m_Animations.
                addAdoptedRoot = true;
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);
                Assert.Equal(2, importCount);

                var afterAll = AssetDatabase.LoadAllAssetsAtPath(path);
                var adoptedGo = afterAll.OfType<GameObject>().Single(g => g.name == "AdoptedRoot");
                var smrAfter = adoptedGo.GetComponent<SkinnedMeshRenderer>();
                Assert.Equal(75f, smrAfter.GetBlendShapeWeight(0), 3);
                Assert.Same(initialMesh, smrAfter.sharedMesh);
                Assert.Same(initialMat, smrAfter.sharedMaterial);
                Assert.Same(texBacking, initialMat.mainTexture);

                var holderAfter = adoptedGo.GetComponent<SpriteHolderBehaviour>();
                Assert.Single(holderAfter.m_Frames);
                Assert.Same(initialSprite, holderAfter.m_Frames[0]);
                Assert.Single(holderAfter.m_ExtraFrames);
                Assert.Same(initialSprite, holderAfter.m_ExtraFrames[0]);

                var animAfter = adoptedGo.GetComponent<Animation>();
                Assert.Same(initialClipA, animAfter.m_Animation);
                Assert.Equal(2, animAfter.m_Animations.Count);
                Assert.Same(initialClipA, animAfter.m_Animations[0]);
                Assert.Same(initialClipB, animAfter.m_Animations[1]);

                var overrideAfter = afterAll.OfType<AnimatorOverrideController>().Single();
                Assert.Same(initialClipB, overrideAfter[initialClipA]);

                // SaveAndReimport() on a loaded ScriptedImporter reimports in place eagerly.
                var importer = (SimpleSaveAndReimportImporter)ObjectConstruction.CreateWithBacking(typeof(SimpleSaveAndReimportImporter));
                m_Objects.Add(importer);
                importer.m_AssetPath = path;
                importer.m_SettingsType = "ScriptedImporter";
                importer.m_Settings = UnityYamlText.ParseTopLevel("ScriptedImporter:\n  externalObjects: {}\n  userData: \n  revision: 1\n")
                    .Get("ScriptedImporter").ToNode();
                importer.m_Revision = 2;
                EditorUtility.SetDirty(importer);
                importer.SaveAndReimport();

                Assert.Equal(3, importCount);
                Assert.Contains("  revision: 2\n", File.ReadAllText(Path.Combine(tempRoot, "Assets", "Rig.mockrig.meta")));
                Assert.Same(initialRootA, AssetDatabase.LoadMainAssetAtPath(path));
            }
            finally
            {
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                if (hadPrevImporter) AssetDatabaseRuntime.Importers["scripted"] = prevImporter;
                else AssetDatabaseRuntime.Importers.Remove("scripted");
                AssetDatabaseRuntime.Invalidate(guid);
                ProjectImports.ResetForTests();
                ProjectInfo.ProjectPath = prevProjectPath;
            }
        }

        [Fact]
        public void ReimportScriptedInPlaceAdvancesAnimationClipVersionsAndRebindsLiveAnimator()
        {
            string tempRoot = Path.Combine(Path.GetTempPath(), "unbound_si_clipver_" + Guid.NewGuid().ToString("N"));
            m_TempDirs.Add(tempRoot);
            Directory.CreateDirectory(Path.Combine(tempRoot, "Assets"));
            File.WriteAllText(Path.Combine(tempRoot, "Assets", "Anim.mockanim"), "v1");
            File.WriteAllText(Path.Combine(tempRoot, "Assets", "Anim.mockanim.meta"),
                "fileFormatVersion: 2\nguid: d1000000000000000000000000000003\n"
                + "ScriptedImporter:\n  externalObjects: {}\n  userData: \n");

            const string guid = "d1000000000000000000000000000003";
            const string path = "Assets/Anim.mockanim";

            string prevProjectPath = ProjectInfo.ProjectPath;
            bool hadPrevImporter = AssetDatabaseRuntime.Importers.TryGetValue("scripted", out var prevImporter);
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;

            int versionPass = 1;
            var texBacking = new Texture2D(4, 4);
            m_Objects.Add(texBacking);

            LoadedFile BuildImport(AssetDatabaseRuntime.AssetInfo info)
            {
                var file = new LoadedFile { Guid = guid, Path = path };

                var sprite = Sprite.Create(texBacking, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 100f);
                sprite.name = "FrameSprite";
                sprite.IsPersistentAsset = true;
                file.Objects[21300020] = sprite;

                var floatClip = new AnimationClip { name = "FloatClip", IsPersistentAsset = true };
                float posX = versionPass * 10f;
                floatClip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Constant(0f, 1f, posX));
                file.Objects[7400020] = floatClip;

                var pptrClip = new AnimationClip { name = "PptrClip", IsPersistentAsset = true };
                AnimationUtility.SetObjectReferenceCurve(
                    pptrClip,
                    EditorCurveBinding.PPtrCurve("", typeof(SpriteRenderer), "m_Sprite"),
                    new[] { new ObjectReferenceKeyframe { time = 0f, value = sprite } });
                pptrClip.SetCurve("", typeof(Transform), "localPosition.y", AnimationCurve.Constant(0f, 1f, versionPass * 5f));
                file.Objects[7400021] = pptrClip;

                file.MainObject = floatClip;
                return file;
            }

            try
            {
                ProjectInfo.ProjectPath = tempRoot;
                ProjectImports.ResetForTests();
                AssetDatabaseRuntime.Importers["scripted"] = BuildImport;
                AssetDatabaseRuntime.InfoOverride = g =>
                    string.Equals(g, guid, StringComparison.OrdinalIgnoreCase)
                        ? new AssetDatabaseRuntime.AssetInfo
                        {
                            Guid = guid,
                            Path = path,
                            File = Path.Combine(tempRoot, "Assets", "Anim.mockanim"),
                            Kind = "scripted",
                            ListedKind = "default",
                        }
                        : null;

                using var listing = AssetDatabase.ListForTests(
                    "[{\"guid\":\"" + guid + "\",\"path\":\"" + path + "\",\"kind\":\"scripted\"}]");

                var all0 = AssetDatabase.LoadAllAssetsAtPath(path);
                var sprite0 = all0.OfType<Sprite>().Single();
                var floatClip0 = all0.OfType<AnimationClip>().Single(c => c.name == "FloatClip");
                var pptrClip0 = all0.OfType<AnimationClip>().Single(c => c.name == "PptrClip");

                int floatVer0 = floatClip0.m_Version;
                int floatEvtVer0 = floatClip0.m_EventsVersion;
                int pptrVer0 = pptrClip0.m_Version;
                int pptrEvtVer0 = pptrClip0.m_EventsVersion;

                // Bind a live Animator to floatClip0 before any reimport.
                var ctrl = new AnimatorController { name = "LiveCtrl" };
                m_Objects.Add(ctrl);
                ctrl.AddLayer("Base Layer");
                var state = ctrl.layers[0].stateMachine.AddState("Move");
                state.motion = floatClip0;

                var go = new GameObject("LiveRig");
                m_Objects.Add(go);
                var animator = go.AddComponent<Animator>();
                animator.runtimeAnimatorController = ctrl;
                animator.Update(0.1f);
                Assert.Equal(10f, go.transform.localPosition.x, 3);

                // 1st ForceUpdate: float-curve-only change + PPtr clip update.
                versionPass = 2;
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);

                Assert.Same(floatClip0, AssetDatabase.LoadMainAssetAtPath(path));
                Assert.True(floatClip0.m_Version > floatVer0, $"Expected floatClip m_Version > {floatVer0}, got {floatClip0.m_Version}");
                Assert.True(floatClip0.m_EventsVersion > floatEvtVer0);
                Assert.True(pptrClip0.m_Version > pptrVer0, $"Expected pptrClip m_Version > {pptrVer0}, got {pptrClip0.m_Version}");
                Assert.True(pptrClip0.m_EventsVersion > pptrEvtVer0);

                int floatVer1 = floatClip0.m_Version;
                int pptrVer1 = pptrClip0.m_Version;

                animator.Update(0.1f);
                Assert.Equal(20f, go.transform.localPosition.x, 3);

                // 2nd ForceUpdate: both versions must strictly advance again (no collision with pass 1).
                versionPass = 3;
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);

                Assert.True(floatClip0.m_Version > floatVer1, $"Expected floatClip m_Version > {floatVer1}, got {floatClip0.m_Version}");
                Assert.True(pptrClip0.m_Version > pptrVer1, $"Expected pptrClip m_Version > {pptrVer1}, got {pptrClip0.m_Version}");

                animator.Update(0.1f);
                Assert.Equal(30f, go.transform.localPosition.x, 3);

                // Verify PPtr curve still points to surviving sprite0 after repeated swaps.
                var pptrKeys = AnimationUtility.GetObjectReferenceCurve(
                    pptrClip0,
                    EditorCurveBinding.PPtrCurve("", typeof(SpriteRenderer), "m_Sprite"));
                Assert.Single(pptrKeys);
                Assert.Same(sprite0, pptrKeys[0].value);
            }
            finally
            {
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                if (hadPrevImporter) AssetDatabaseRuntime.Importers["scripted"] = prevImporter;
                else AssetDatabaseRuntime.Importers.Remove("scripted");
                AssetDatabaseRuntime.Invalidate(guid);
                ProjectImports.ResetForTests();
                ProjectInfo.ProjectPath = prevProjectPath;
            }
        }

        [Fact]
        public void RemapObjectReferencesMarksMaterialChangedAndClearsSpriteSecondaryCache()
        {
            var shaderOld = Shader.Find("Hidden/InternalErrorShader");
            var shaderNew = Shader.Find("Hidden/BlitCopy");
            Assert.NotNull(shaderOld);
            Assert.NotNull(shaderNew);
            Assert.NotSame(shaderOld, shaderNew);
            var texOld = new Texture2D(4, 4);
            var texNew = new Texture2D(4, 4);
            var texAtlasPage = new Texture2D(4, 4);
            m_Objects.Add(texOld);
            m_Objects.Add(texNew);
            m_Objects.Add(texAtlasPage);

            // 1. Textureless Material shader remap marks dirty & bumps version (needed for SyncFast & variants).
            var matNoTex = new Material(shaderOld) { name = "ShaderOnlyMat" };
            m_Objects.Add(matNoTex);
            matNoTex.m_Dirty = false;
            int verBeforeShader = matNoTex.m_Version;
            matNoTex.RemapObjectReferences(o => ReferenceEquals(o, shaderOld) ? shaderNew : o);
            Assert.Same(shaderNew, matNoTex.shader);
            Assert.True(matNoTex.m_Dirty);
            Assert.True(matNoTex.m_Version > verBeforeShader);

            // 2. Material with texture remap marks dirty, bumps version, and invalidates MaterialVariant children.
            var matWithTex = new Material(shaderOld) { name = "TexMat" };
            matWithTex.mainTexture = texOld;
            m_Objects.Add(matWithTex);
            var variant = new Material(matWithTex) { name = "TexMatVariant" };
            variant.parent = matWithTex;
            m_Objects.Add(variant);
            Assert.Same(texOld, variant.mainTexture);

            matWithTex.m_Dirty = false;
            int verBeforeTex = matWithTex.m_Version;
            matWithTex.RemapObjectReferences(o => ReferenceEquals(o, texOld) ? texNew : o);
            Assert.Same(texNew, matWithTex.mainTexture);
            Assert.True(matWithTex.m_Dirty);
            Assert.True(matWithTex.m_Version > verBeforeTex);
            Assert.Same(texNew, variant.mainTexture);

            // 3. Sprite.RemapSecondaryTextures clears cached SecondaryProperties and remaps m_OwnSecondaryTextures.
            var sprite = Sprite.Create(texNew, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 100f);
            m_Objects.Add(sprite);
            sprite.SetSecondaryTextures(new[] { new SecondarySpriteTexture { name = "_MaskTex", texture = texOld } });
            var propsBefore = sprite.SecondaryProperties();
            int maskId = Shader.PropertyToID("_MaskTex");
            Assert.NotNull(propsBefore);
            Assert.Same(texOld, propsBefore[maskId]);

            sprite.RemapSecondaryTextures(o => ReferenceEquals(o, texOld) ? texNew : o);
            var propsAfter = sprite.SecondaryProperties();
            Assert.NotNull(propsAfter);
            Assert.NotSame(propsBefore, propsAfter);
            Assert.Same(texNew, propsAfter[maskId]);

            // Verify m_OwnSecondaryTextures is also remapped when atlas-bound secondary textures override m_SecondaryTextures.
            sprite.SetSecondaryTextures(new[] { new SecondarySpriteTexture { name = "_MaskTex", texture = texOld } });
            sprite.BindAtlasSecondary(new[] { "_MaskTex" }, _ => texAtlasPage);
            Assert.Same(texAtlasPage, sprite.SecondaryProperties()[maskId]);
            sprite.RemapSecondaryTextures(o => ReferenceEquals(o, texOld) ? texNew : o);
            sprite.BindAtlasSecondary(Array.Empty<string>(), _ => null);
            Assert.Same(texNew, sprite.SecondaryProperties()[maskId]);
        }

        [Fact]
        public void ReimportScriptedInPlaceResolvesCrossRootReferencesToNewlyAddedChildren()
        {
            string tempRoot = Path.Combine(Path.GetTempPath(), "unbound_si_xroot_" + Guid.NewGuid().ToString("N"));
            m_TempDirs.Add(tempRoot);
            Directory.CreateDirectory(Path.Combine(tempRoot, "Assets"));
            File.WriteAllText(Path.Combine(tempRoot, "Assets", "Multi.mockmulti"), "v1");
            File.WriteAllText(Path.Combine(tempRoot, "Assets", "Multi.mockmulti.meta"),
                "fileFormatVersion: 2\nguid: d1000000000000000000000000000004\n"
                + "ScriptedImporter:\n  externalObjects: {}\n  userData: \n");

            const string guid = "d1000000000000000000000000000004";
            const string path = "Assets/Multi.mockmulti";

            string prevProjectPath = ProjectInfo.ProjectPath;
            bool hadPrevImporter = AssetDatabaseRuntime.Importers.TryGetValue("scripted", out var prevImporter);
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;

            bool addCrossRootChild = false;

            LoadedFile BuildImport(AssetDatabaseRuntime.AssetInfo info)
            {
                var file = new LoadedFile { Guid = guid, Path = path };
                using (ScriptedImports.Scope())
                using (ObjectRegistry.AsAssets())
                {
                    var rootA = new GameObject("RootA") { m_IsPrefabAsset = true, IsPersistentAsset = true };
                    var crossRef = rootA.AddComponent<CrossRootRefBehaviour>();
                    crossRef.IsPersistentAsset = true;
                    file.Objects[100030] = rootA;
                    file.Objects[400030] = rootA.transform;
                    file.Objects[11400030] = crossRef;

                    var rootB = new GameObject("RootB") { m_IsPrefabAsset = true, IsPersistentAsset = true };
                    file.Objects[100031] = rootB;
                    file.Objects[400031] = rootB.transform;

                    if (addCrossRootChild)
                    {
                        var childB = new GameObject("NewChildInB") { m_IsPrefabAsset = true, IsPersistentAsset = true };
                        childB.transform.SetParent(rootB.transform, false);
                        var srB = childB.AddComponent<SpriteRenderer>();
                        srB.IsPersistentAsset = true;
                        file.Objects[100032] = childB;
                        file.Objects[400032] = childB.transform;
                        file.Objects[21200032] = srB;

                        // RootA (synced first) references newly added child & component in RootB (synced second).
                        crossRef.m_TargetGo = childB;
                        crossRef.m_TargetRenderer = srB;
                    }

                    file.MainObject = rootA;
                }
                return file;
            }

            try
            {
                ProjectInfo.ProjectPath = tempRoot;
                ProjectImports.ResetForTests();
                AssetDatabaseRuntime.Importers["scripted"] = BuildImport;
                AssetDatabaseRuntime.InfoOverride = g =>
                    string.Equals(g, guid, StringComparison.OrdinalIgnoreCase)
                        ? new AssetDatabaseRuntime.AssetInfo
                        {
                            Guid = guid,
                            Path = path,
                            File = Path.Combine(tempRoot, "Assets", "Multi.mockmulti"),
                            Kind = "scripted",
                            ListedKind = "default",
                        }
                        : null;

                using var listing = AssetDatabase.ListForTests(
                    "[{\"guid\":\"" + guid + "\",\"path\":\"" + path + "\",\"kind\":\"scripted\"}]");

                var rootA0 = AssetDatabase.LoadMainAssetAtPath(path) as GameObject;
                Assert.NotNull(rootA0);
                var rootB0 = AssetDatabase.LoadAllAssetsAtPath(path).OfType<GameObject>().Single(g => g.name == "RootB");

                addCrossRootChild = true;
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);

                Assert.Same(rootA0, AssetDatabase.LoadMainAssetAtPath(path));
                Assert.Equal(1, rootB0.transform.childCount);
                var persistentChildB = rootB0.transform.GetChild(0).gameObject;
                var persistentSrB = persistentChildB.GetComponent<SpriteRenderer>();
                Assert.NotNull(persistentSrB);
                Assert.False(persistentChildB.m_Destroyed);
                Assert.False(persistentSrB.m_Destroyed);

                var crossRefAfter = rootA0.GetComponent<CrossRootRefBehaviour>();
                Assert.Same(persistentChildB, crossRefAfter.m_TargetGo);
                Assert.Same(persistentSrB, crossRefAfter.m_TargetRenderer);
            }
            finally
            {
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                if (hadPrevImporter) AssetDatabaseRuntime.Importers["scripted"] = prevImporter;
                else AssetDatabaseRuntime.Importers.Remove("scripted");
                AssetDatabaseRuntime.Invalidate(guid);
                ProjectImports.ResetForTests();
                ProjectInfo.ProjectPath = prevProjectPath;
            }
        }
    }
}
