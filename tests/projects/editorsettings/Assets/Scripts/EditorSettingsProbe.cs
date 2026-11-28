using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;

namespace EditorSettingsProbe
{
    public class EditorSettingsBehaviour : MonoBehaviour
    {
        const string Variable = "EDITOR_SETTINGS_OUT";
        readonly StringBuilder m_Out = new StringBuilder();

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
        static void Create()
        {
            if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
            new GameObject("probe").AddComponent<EditorSettingsBehaviour>();
        }

        const BindingFlags AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        static object GetStaticProp(Type t, string name) => t.GetProperty(name, AnyStatic).GetValue(null);
        static void SetStaticProp(Type t, string name, object v) => t.GetProperty(name, AnyStatic).SetValue(null, v);
        static object CallStatic(Type t, string name) => t.GetMethod(name, AnyStatic).Invoke(null, null);

        static string Try(Func<string> f)
        {
            try { return f(); }
            catch (TargetInvocationException e) { return "EX:" + (e.InnerException ?? e).GetType().Name; }
            catch (Exception e) { return "EX:" + e.GetType().Name; }
        }

        void Put(string key, string value)
        {
            m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":\"").Append(Escape(value ?? "")).Append("\"}\n");
        }

        static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");

        string ReadEditorSettingsSnapshot()
        {
            var es = typeof(EditorSettings);
#pragma warning disable CS0618
            return string.Join("|", new[]
            {
                "ser=" + EditorSettings.serializationMode,
                "beh=" + EditorSettings.defaultBehaviorMode,
                "prefabAuto=" + EditorSettings.prefabModeAllowAutoSave,
                "prefabReg=" + (EditorSettings.prefabRegularEnvironment != null ? EditorSettings.prefabRegularEnvironment.name : "<null>"),
                "prefabUI=" + (EditorSettings.prefabUIEnvironment != null ? EditorSettings.prefabUIEnvironment.name : "<null>"),
                "spMode=" + EditorSettings.spritePackerMode,
                "spPad=" + EditorSettings.spritePackerPaddingPower,
                "bc7=" + GetStaticProp(es, "bc7TextureCompressor"),
                "etcBeh=" + EditorSettings.etcTextureCompressorBehavior,
                "etcFast=" + EditorSettings.etcTextureFastCompressor,
                "etcNorm=" + EditorSettings.etcTextureNormalCompressor,
                "etcBest=" + EditorSettings.etcTextureBestCompressor,
                "texEdit=" + EditorSettings.enableTextureStreamingInEditMode,
                "texPlay=" + EditorSettings.enableTextureStreamingInPlayMode,
                "asyncSh=" + EditorSettings.asyncShaderCompilation,
                "cachePre=" + EditorSettings.cachingShaderPreprocessor,
                "userExtRaw=" + GetStaticProp(es, "Internal_ProjectGenerationUserExtensions"),
                "userExt=" + string.Join(",", EditorSettings.projectGenerationUserExtensions),
                "builtinExt=" + string.Join(",", EditorSettings.projectGenerationBuiltinExtensions),
                "legacyProbe=" + EditorSettings.useLegacyProbeSampleCount,
                "inlineMap=" + EditorSettings.serializeInlineMappingsOnOneLine,
                "pipeMode=" + EditorSettings.assetPipelineMode,
                "refreshMode=" + EditorSettings.refreshImportMode,
                "csMode=" + EditorSettings.cacheServerMode,
                "csEnd=" + EditorSettings.cacheServerEndpoint,
                "csNs=" + EditorSettings.cacheServerNamespacePrefix,
                "csDl=" + EditorSettings.cacheServerEnableDownload,
                "csUl=" + EditorSettings.cacheServerEnableUpload,
                "csAuth=" + EditorSettings.cacheServerEnableAuth,
                "csTls=" + EditorSettings.cacheServerEnableTls,
                "csVal=" + EditorSettings.cacheServerValidationMode,
                "csBatch=" + EditorSettings.cacheServerDownloadBatchSize,
                "assetSpace=" + EditorSettings.assetNamingUsesSpace,
                "refClips=" + EditorSettings.referencedClipsExactNaming,
                "webSec=" + EditorSettings.webSecurityEmulationEnabled,
                "webUrl=" + EditorSettings.webSecurityEmulationHostUrl,
                "enCook=" + EditorSettings.enableCookiesInLightmapper,
                "disCook=" + GetStaticProp(es, "disableCookiesInLightmapper"),
                "enlight=" + GetStaticProp(es, "enableEnlightenBakedGI"),
                "vcs=" + EditorSettings.externalVersionControl,
            });
#pragma warning restore CS0618
        }

        void Start()
        {
            var dir = Environment.GetEnvironmentVariable(Variable);
            RecordEditorSettings();
            RecordFileOpenInfo();

            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
            EditorApplication.Exit(0);
        }

        void RecordEditorSettings()
        {
            var es = typeof(EditorSettings);
            var obj = CallStatic(es, "GetEditorSettings") as UnityEngine.Object;
            var loaded = AssetDatabase.LoadMainAssetAtPath("ProjectSettings/EditorSettings.asset");
            Put("es.singleton",
                (obj != null) + "|" +
                (obj == loaded) + "|" +
                (obj != null ? obj.GetType().FullName : "<null>") + "|" +
                (obj != null ? obj.name : "<null>"));

            Put("es.project", ReadEditorSettingsSnapshot());

            // Unity Remote properties (backed by EditorUserSettings config values)
            Put("es.remote.init",
                (EditorSettings.unityRemoteDevice ?? "<null>") + "|" +
                (EditorSettings.unityRemoteCompression ?? "<null>") + "|" +
                (EditorSettings.unityRemoteResolution ?? "<null>") + "|" +
                (EditorSettings.unityRemoteJoystickSource ?? "<null>"));
            EditorSettings.unityRemoteDevice = "Any iOS Device";
            EditorSettings.unityRemoteCompression = "PNG";
            EditorSettings.unityRemoteResolution = "Normal";
            EditorSettings.unityRemoteJoystickSource = "Local";
            Put("es.remote.set",
                EditorSettings.unityRemoteDevice + "|" +
                EditorSettings.unityRemoteCompression + "|" +
                EditorSettings.unityRemoteResolution + "|" +
                EditorSettings.unityRemoteJoystickSource + "|" +
                EditorUserSettings.GetConfigValue("UnityRemoteDevice"));
            EditorSettings.unityRemoteDevice = null;
            Put("es.remote.null", EditorSettings.unityRemoteDevice ?? "<null>");

            // Set every property to a distinct value
#pragma warning disable CS0618
            var scene = AssetDatabase.LoadAssetAtPath<SceneAsset>("Assets/Scenes/Probe.unity");
            EditorSettings.serializationMode = SerializationMode.ForceBinary;
            EditorSettings.defaultBehaviorMode = EditorBehaviorMode.Mode3D;
            EditorSettings.prefabModeAllowAutoSave = true;
            EditorSettings.prefabRegularEnvironment = scene;
            EditorSettings.prefabUIEnvironment = scene;
            EditorSettings.spritePackerMode = SpritePackerMode.SpriteAtlasV2;
            EditorSettings.spritePackerPaddingPower = 2;
            SetStaticProp(es, "bc7TextureCompressor", Enum.ToObject(es.GetNestedType("Bc7TextureCompressor", BindingFlags.NonPublic), 1));
            EditorSettings.etcTextureCompressorBehavior = 1;
            EditorSettings.etcTextureFastCompressor = 1;
            EditorSettings.etcTextureNormalCompressor = 2;
            EditorSettings.etcTextureBestCompressor = 3;
            EditorSettings.enableTextureStreamingInEditMode = true;
            EditorSettings.enableTextureStreamingInPlayMode = true;
            EditorSettings.asyncShaderCompilation = true;
            EditorSettings.cachingShaderPreprocessor = false;
            EditorSettings.projectGenerationUserExtensions = new[] { ".a", "*b", "", "c" };
            EditorSettings.useLegacyProbeSampleCount = false;
            EditorSettings.serializeInlineMappingsOnOneLine = true;
            EditorSettings.refreshImportMode = AssetDatabase.RefreshImportMode.OutOfProcessPerQueue;
            EditorSettings.cacheServerMode = CacheServerMode.AsPreferences;
            EditorSettings.cacheServerEndpoint = "10.0.0.1:9000";
            EditorSettings.cacheServerNamespacePrefix = "ns2";
            EditorSettings.cacheServerEnableDownload = true;
            EditorSettings.cacheServerEnableUpload = true;
            EditorSettings.cacheServerEnableAuth = true;
            EditorSettings.cacheServerEnableTls = true;
            EditorSettings.cacheServerValidationMode = CacheServerValidationMode.UploadOnly;
            EditorSettings.cacheServerDownloadBatchSize = 256;
            EditorSettings.assetNamingUsesSpace = true;
            EditorSettings.referencedClipsExactNaming = true;
            EditorSettings.webSecurityEmulationEnabled = true;
            EditorSettings.webSecurityEmulationHostUrl = "http://ignored";
            EditorSettings.enableCookiesInLightmapper = false;
            SetStaticProp(es, "disableCookiesInLightmapper", true);
            SetStaticProp(es, "enableEnlightenBakedGI", false);
#pragma warning restore CS0618
            Put("es.set", ReadEditorSettingsSnapshot());
            Put("es.prefabSame", (EditorSettings.prefabRegularEnvironment == scene) + "|" + (EditorSettings.prefabUIEnvironment == scene));
            EditorSettings.prefabRegularEnvironment = null;
            EditorSettings.prefabUIEnvironment = null;
            Put("es.prefabNull", (EditorSettings.prefabRegularEnvironment == null) + "|" + (EditorSettings.prefabUIEnvironment == null));

            // ETC compressor behavior helpers & offset checks (vary etcTextureCompressorBehavior
            // away from 1 so the probe verifies neither helper overwrites it)
            EditorSettings.etcTextureCompressorBehavior = 0;
            CallStatic(es, "SetEtcTextureCompressorLegacyBehavior");
            Put("es.etc.legacy",
                EditorSettings.etcTextureCompressorBehavior + "|" +
                EditorSettings.etcTextureFastCompressor + "|" +
                EditorSettings.etcTextureNormalCompressor + "|" +
                EditorSettings.etcTextureBestCompressor);
            EditorSettings.etcTextureCompressorBehavior = 2;
            CallStatic(es, "SetEtcTextureCompressorDefaultBehavior");
            Put("es.etc.default",
                EditorSettings.etcTextureCompressorBehavior + "|" +
                EditorSettings.etcTextureFastCompressor + "|" +
                EditorSettings.etcTextureNormalCompressor + "|" +
                EditorSettings.etcTextureBestCompressor);

            // Check ETC raw SerializedObject values vs C# getter/setter
            var so = new SerializedObject(obj);
            EditorSettings.etcTextureFastCompressor = 0;
            EditorSettings.etcTextureNormalCompressor = 0;
            EditorSettings.etcTextureBestCompressor = 0;
            so.Update();
            Put("es.etc.zero",
                EditorSettings.etcTextureFastCompressor + "/" + so.FindProperty("m_EtcTextureFastCompressor").intValue + "|" +
                EditorSettings.etcTextureNormalCompressor + "/" + so.FindProperty("m_EtcTextureNormalCompressor").intValue + "|" +
                EditorSettings.etcTextureBestCompressor + "/" + so.FindProperty("m_EtcTextureBestCompressor").intValue);

            EditorSettings.etcTextureFastCompressor = 4;
            EditorSettings.etcTextureNormalCompressor = 4;
            EditorSettings.etcTextureBestCompressor = 4;
            so.Update();
            Put("es.etc.four",
                EditorSettings.etcTextureFastCompressor + "/" + so.FindProperty("m_EtcTextureFastCompressor").intValue + "|" +
                EditorSettings.etcTextureNormalCompressor + "/" + so.FindProperty("m_EtcTextureNormalCompressor").intValue + "|" +
                EditorSettings.etcTextureBestCompressor + "/" + so.FindProperty("m_EtcTextureBestCompressor").intValue);

            EditorSettings.etcTextureFastCompressor = -1;
            EditorSettings.etcTextureNormalCompressor = 10;
            EditorSettings.etcTextureBestCompressor = -5;
            so.Update();
            Put("es.etc.oob",
                EditorSettings.etcTextureFastCompressor + "/" + so.FindProperty("m_EtcTextureFastCompressor").intValue + "|" +
                EditorSettings.etcTextureNormalCompressor + "/" + so.FindProperty("m_EtcTextureNormalCompressor").intValue + "|" +
                EditorSettings.etcTextureBestCompressor + "/" + so.FindProperty("m_EtcTextureBestCompressor").intValue);

            // Clamping / null edge cases
            var padOut = new List<string>();
            foreach (int v in new[] { -5, 0, 1, 2, 3, 4, 10 })
            {
                EditorSettings.spritePackerPaddingPower = v;
                padOut.Add(v + "->" + EditorSettings.spritePackerPaddingPower);
            }
            Put("es.spPad.edge", string.Join(",", padOut));

            var batchOut = new List<string>();
            foreach (int v in new[] { -5, 0, 1, 128, 10000 })
            {
                EditorSettings.cacheServerDownloadBatchSize = v;
                batchOut.Add(v + "->" + EditorSettings.cacheServerDownloadBatchSize);
            }
            Put("es.csBatch.edge", string.Join(",", batchOut));

            Put("es.userExt.null", Try(() => { EditorSettings.projectGenerationUserExtensions = null; return "ok"; }));
            Put("es.userExtRaw.null", Try(() => { SetStaticProp(es, "Internal_ProjectGenerationUserExtensions", null); return (string)GetStaticProp(es, "Internal_ProjectGenerationUserExtensions") ?? "<null>"; }));
            EditorSettings.cacheServerEndpoint = null;
            EditorSettings.cacheServerNamespacePrefix = null;
            Put("es.csStr.null", (EditorSettings.cacheServerEndpoint ?? "<null>") + "|" + (EditorSettings.cacheServerNamespacePrefix ?? "<null>"));

            // Play mode SaveAssets does not rewrite EditorSettings.asset
            var beforeText = File.ReadAllText("ProjectSettings/EditorSettings.asset");
            AssetDatabase.SaveAssets();
            var afterText = File.ReadAllText("ProjectSettings/EditorSettings.asset");
            Put("es.playNoSave", (beforeText == afterText).ToString());
        }

        void RecordFileOpenInfo()
        {
            var t = typeof(Editor).Assembly.GetType("UnityEditor.FileOpenInfo");
            var obj = Activator.CreateInstance(t);
            var fp = t.GetProperty("FilePath");
            var ln = t.GetProperty("LineNumber");
            Put("fileopen.default", ((string)fp.GetValue(obj) ?? "<null>") + "|" + ln.GetValue(obj));
            fp.SetValue(obj, "Assets/Scripts/Test.cs");
            ln.SetValue(obj, 42);
            Put("fileopen.set", ((string)fp.GetValue(obj) ?? "<null>") + "|" + ln.GetValue(obj));
            fp.SetValue(obj, null);
            ln.SetValue(obj, -1);
            Put("fileopen.null", ((string)fp.GetValue(obj) ?? "<null>") + "|" + ln.GetValue(obj));
        }
    }
}
