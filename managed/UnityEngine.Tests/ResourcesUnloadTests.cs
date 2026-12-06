using System.Collections.Generic;
using System.Linq;
using Unbound.Runtime;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    public class ResourcesUnloadTests
    {
        static int Hits(string member) => Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        static List<string> Errors(System.Action action)
        {
            var errors = new List<string>();
            Application.LogCallback capture = (message, stack, type) => { if (type == LogType.Error) errors.Add(message); };
            Application.logMessageReceived += capture;
            try { action(); }
            finally { Application.logMessageReceived -= capture; }
            return errors;
        }

        [Fact]
        public void AMaterialSharingItsFileIsNotReadAgain()
        {
            var material = new Material { name = "shared", color = Color.red, IsPersistentAsset = true };
            var texture = new Texture2D(2, 2) { name = "atlas", IsPersistentAsset = true };
            material.mainTexture = texture;
            var file = new LoadedFile { Guid = "0123456789abcdef0123456789abcdef", Path = "Assets/Shared.asset", MainObject = material };
            file.Objects[1] = material;
            file.Objects[2] = texture;
            AssetDatabaseRuntime.AddLoaded(file);
            const string member = "Resources.UnloadAsset(Material)";
            int before = Hits(member);
            try
            {
                using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
                {
                    var errors = Errors(() => Resources.UnloadAsset(material));
                    Assert.Empty(errors);
                    Assert.Equal(before + 1, Hits(member));
                    // Neither reverted nor its sibling destroyed.
                    Assert.Equal(Color.red, material.color);
                    Assert.True(texture != null);
                    // Its slot (its shader declares no _MainTex, so mainTexture does not answer).
                    Assert.Same(texture, material.SlotTexture(Shader.PropertyToID("_MainTex")));
                    Assert.Same(material, AssetDatabaseRuntime.Load(file.Guid, 1, typeof(Material)));
                    Assert.Same(texture, AssetDatabaseRuntime.Load(file.Guid, 2, typeof(Texture2D)));
                }
            }
            finally
            {
                AssetDatabaseRuntime.Invalidate(file.Guid);
                AssetDatabaseRuntime.ForgetPersistentIds(file.Guid);
                Object.DestroyImmediate(material, true);
                Object.DestroyImmediate(texture, true);
            }
        }

        [Fact]
        public void ARuntimeCustomRenderTextureIsRefusedAsANonAsset()
        {
            var crt = new CustomRenderTexture(8, 8) { m_Loaded = true };
            int unloaded = 0;
            System.Action<CustomRenderTexture> onUnloaded = t => { if (t == crt) unloaded++; };
            CustomRenderTextureManager.textureUnloaded += onUnloaded;
            try
            {
                var errors = Errors(() => Resources.UnloadAsset(crt));
                Assert.Equal(new[] { "UnloadAsset can only be used on assets;" }, errors);
                Assert.Equal(0, unloaded);
                var all = new List<CustomRenderTexture>();
                CustomRenderTextureManager.GetAllCustomRenderTextures(all);
                Assert.Contains(crt, all);
            }
            finally
            {
                CustomRenderTextureManager.textureUnloaded -= onUnloaded;
                CustomRenderTextureManager.Unregister(crt);
                Object.DestroyImmediate(crt);
            }
        }

        [Fact]
        public void ACustomRenderTextureAssetIsUnloaded()
        {
            var crt = new CustomRenderTexture(8, 8) { m_Loaded = true, IsPersistentAsset = true };
            int unloaded = 0;
            System.Action<CustomRenderTexture> onUnloaded = t => { if (t == crt) unloaded++; };
            CustomRenderTextureManager.textureUnloaded += onUnloaded;
            try
            {
                var errors = Errors(() => Resources.UnloadAsset(crt));
                Assert.Empty(errors);
                Assert.Equal(1, unloaded);
                var all = new List<CustomRenderTexture>();
                CustomRenderTextureManager.GetAllCustomRenderTextures(all);
                Assert.DoesNotContain(crt, all);
            }
            finally
            {
                CustomRenderTextureManager.textureUnloaded -= onUnloaded;
                Object.DestroyImmediate(crt, true);
            }
        }

        [Fact]
        public void PersistentAssetIdSurvivesUnloadAndReassignsOnReloadUntilForgotten()
        {
            const string guid = "fedcba9876543210fedcba9876543210";
            const string matGuid = "fedcba9876543210fedcba9876543211";
            var first = ScriptableObject.CreateInstance<ScriptableObject>();
            first.IsPersistentAsset = true;
            var file = new LoadedFile { Guid = guid, Path = "Assets/UnloadReload.asset", MainObject = first };
            file.Objects[11400000] = first;
            AssetDatabaseRuntime.AddLoaded(file);
            int id = first.GetInstanceID();

            var runtime = ScriptableObject.CreateInstance<ScriptableObject>();
            int runtimeId = runtime.GetInstanceID();
            Object.DestroyImmediate(runtime);
            Assert.False(Resources.InstanceIDIsValid(runtimeId));
            Assert.Null(Resources.InstanceIDToObject(runtimeId));
            Assert.Null(UnityEditor.EditorUtility.InstanceIDToObject(runtimeId));

            var dispatcher = new ObjectDispatcher();
            try
            {
                Assert.True(Resources.InstanceIDIsValid(id));
                Assert.Same(first, Resources.InstanceIDToObject(id));

                Resources.UnloadAsset(first);
                Assert.True(first == null);

                // Without a native host, querying the unloaded ID must not throw.
                Assert.False(Resources.InstanceIDIsValid(id));
                Assert.Null(Resources.InstanceIDToObject(id));

                // When the asset exists on disk, 6000.0 keeps the persistent ID valid while unloaded
                // and resolves metadata without loading; an unmeasured release family does not.
                AssetDatabaseRuntime.AssetExistsOverride = g => g == guid;
                try
                {
                    using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
                    {
                        Assert.True(Resources.InstanceIDIsValid(id));
                        Assert.True(Object.DoesObjectWithInstanceIDExist(id));
                        Assert.True(UnityEditor.AssetDatabase.Contains(id));
                        Assert.True(UnityEditor.AssetDatabase.TryGetGUIDAndLocalFileIdentifier(id, out string outGuid, out long outFileId));
                        Assert.Equal(guid, outGuid);
                        Assert.Equal(11400000L, outFileId);

                        // Serializing an unloaded LazyLoadReference<T> preserves {fileID, guid, type} without loading.
                        var holder = ScriptableObject.CreateInstance<LazyRefHolder>();
                        holder.target = new LazyLoadReference<ScriptableObject> { instanceID = id };
                        try
                        {
                            string json = UnityEditor.EditorJsonUtility.ToJson(holder);
                            Assert.Contains($"\"fileID\":11400000", json);
                            Assert.Contains($"\"guid\":\"{guid}\"", json);
                            string yaml = Unbound.Runtime.UnityYamlWriter.Write(new Object[] { holder });
                            Assert.Contains($"{{fileID: 11400000, guid: {guid}, type: 2}}", yaml);
                            Assert.Null(ObjectRegistry.FindById(id));
                        }
                        finally
                        {
                            Object.DestroyImmediate(holder);
                        }
                    }
                    using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
                    {
                        Assert.False(Resources.InstanceIDIsValid(id));
                        Assert.False(UnityEditor.AssetDatabase.Contains(id));
                    }
                }
                finally
                {
                    AssetDatabaseRuntime.AssetExistsOverride = null;
                }

                // Reloading a new object into the same (guid, fileId) slot reuses the stable ID
                // and updates active ObjectDispatcher queues.
                using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
                {
                    dispatcher.EnableTypeTracking<ScriptableObject>(ObjectDispatcher.TypeTrackingFlags.Assets);
                    dispatcher.ClearTypeChanges<ScriptableObject>();

                    var reloaded = ScriptableObject.CreateInstance<ScriptableObject>();
                    reloaded.IsPersistentAsset = true;
                    var reloadedFile = new LoadedFile { Guid = guid, Path = "Assets/UnloadReload.asset", MainObject = reloaded };
                    reloadedFile.Objects[11400000] = reloaded;
                    AssetDatabaseRuntime.AddLoaded(reloadedFile);

                    Assert.Equal(id, reloaded.GetInstanceID());
                    Assert.Same(reloaded, Resources.InstanceIDToObject(id));
                    Assert.Same(reloaded, UnityEditor.EditorUtility.InstanceIDToObject(id));
                    Assert.True(Resources.InstanceIDIsValid(id));

                    using (var dispatch = dispatcher.GetTypeChangesAndClear<ScriptableObject>(Unity.Collections.Allocator.Temp))
                    {
                        bool foundInDispatch = false;
                        for (int i = 0; i < dispatch.changedID.Length; i++)
                            if (dispatch.changedID[i] == id) foundInDispatch = true;
                        Assert.True(foundInDispatch);
                    }

                    // Direct DestroyImmediate(asset, true) forgets the persistent ID and returns C# null.
                    Object.DestroyImmediate(reloaded, true);
                    Assert.False(Resources.InstanceIDIsValid(id));
                    Assert.True(ReferenceEquals(Resources.InstanceIDToObject(id), null));
                    Assert.True(ReferenceEquals(UnityEditor.EditorUtility.InstanceIDToObject(id), null));
                    Assert.False(UnityEditor.AssetDatabase.Contains(id));

                    // Same for a persistent Material destroyed directly while its file is loaded.
                    var mat = new Material { name = "mat", IsPersistentAsset = true };
                    var matFile = new LoadedFile { Guid = matGuid, Path = "Assets/DestroyedMat.mat", MainObject = mat };
                    matFile.Objects[2100000] = mat;
                    AssetDatabaseRuntime.AddLoaded(matFile);
                    int matId = mat.GetInstanceID();
                    Object.DestroyImmediate(mat, true);
                    Assert.False(Resources.InstanceIDIsValid(matId));
                    Assert.True(ReferenceEquals(Resources.InstanceIDToObject(matId), null));
                    Assert.False(UnityEditor.AssetDatabase.Contains(matId));

                    // Dual-fileId persistent object (e.g. SpriteAtlas v2): DestroyImmediate clears both aliases.
                    var dual = ScriptableObject.CreateInstance<ScriptableObject>();
                    dual.IsPersistentAsset = true;
                    var dualFile = new LoadedFile { Guid = matGuid, Path = "Assets/DualAlias.asset", MainObject = dual };
                    dualFile.Objects[11400000] = dual;
                    dualFile.Objects[21300000] = dual;
                    AssetDatabaseRuntime.AddLoaded(dualFile);
                    int dualId = dual.GetInstanceID();
                    Object.DestroyImmediate(dual, true);
                    Assert.False(Resources.InstanceIDIsValid(dualId));
                    AssetDatabaseRuntime.Invalidate(matGuid);
                    var dualReloaded = ScriptableObject.CreateInstance<ScriptableObject>();
                    dualReloaded.IsPersistentAsset = true;
                    var dualReloadedFile = new LoadedFile { Guid = matGuid, Path = "Assets/DualAlias.asset", MainObject = dualReloaded };
                    dualReloadedFile.Objects[11400000] = dualReloaded;
                    AssetDatabaseRuntime.AddLoaded(dualReloadedFile);
                    Assert.NotEqual(dualId, dualReloaded.GetInstanceID());
                }
            }
            finally
            {
                dispatcher.Dispose();
                AssetDatabaseRuntime.AssetExistsOverride = null;
                AssetDatabaseRuntime.Invalidate(guid);
                AssetDatabaseRuntime.ForgetPersistentIds(guid);
                AssetDatabaseRuntime.Invalidate(matGuid);
                AssetDatabaseRuntime.ForgetPersistentIds(matGuid);
            }
        }

        class LazyRefHolder : ScriptableObject
        {
            public LazyLoadReference<ScriptableObject> target;
        }

        class SharedBundleNode : ScriptableObject
        {
            public int value;
        }

        static bool IsFoundInAll(System.Type type, int id) =>
            Resources.FindObjectsOfTypeAll(type).Any(o => o != null && o.GetInstanceID() == id);

        [Fact]
        public void SharedFileAssetsUnloadIndividuallyOnMeasuredRelease()
        {
            const string guid = "fedcba9876543210fedcba9876543299";
            const string scriptGuid = "fedcba9876543210fedcba9876543297";
            const string path = "Assets/Resources/SharedBundleTest.asset";
            string yaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &11400000
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_Name: SharedBundleTest
  m_Script: {{fileID: 11500000, guid: {scriptGuid}, type: 3}}
  value: 10
--- !u!114 &11400001
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_Name: SharedSub
  m_Script: {{fileID: 11500000, guid: {scriptGuid}, type: 3}}
  value: 20
--- !u!21 &2100000
Material:
  serializedVersion: 8
  m_ObjectHideFlags: 0
  m_Name: SharedMat
  m_Shader: {{fileID: 0}}
  m_SavedProperties:
    serializedVersion: 3
    m_TexEnvs: []
    m_Ints: []
    m_Floats: []
    m_Colors:
    - _Color: {{r: 1, g: 0, b: 0, a: 1}}
";
            var scriptsByGuid = (Dictionary<string, System.Type>)typeof(GameDomain)
                .GetField("s_ScriptsByGuid", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic)
                .GetValue(null);
            scriptsByGuid[scriptGuid] = typeof(SharedBundleNode);

            var main = ScriptableObject.CreateInstance<SharedBundleNode>();
            main.name = "SharedBundleTest";
            main.value = 10;
            main.IsPersistentAsset = true;
            var sub = ScriptableObject.CreateInstance<SharedBundleNode>();
            sub.name = "SharedSub";
            sub.value = 20;
            sub.IsPersistentAsset = true;
            var mat = new Material { name = "SharedMat", color = Color.red, IsPersistentAsset = true };

            var file = new LoadedFile { Guid = guid, Path = path, MainObject = main, MainFileId = 11400000 };
            file.Objects[11400000] = main;
            file.Objects[11400001] = sub;
            file.Objects[2100000] = mat;
            AssetDatabaseRuntime.AddLoaded(file);

            int mainId = main.GetInstanceID();
            int subId = sub.GetInstanceID();
            int matId = mat.GetInstanceID();

            var prevReload = AssetDatabaseRuntime.ReloadDocuments;
            var prevExists = AssetDatabaseRuntime.AssetExistsOverride;
            AssetDatabaseRuntime.ReloadDocuments = g => g == guid ? UnityYaml.Parse(yaml) : null;
            AssetDatabaseRuntime.AssetExistsOverride = g => g == guid;
            Material reloadedMat = null;
            SharedBundleNode reloadedSub = null;
            SharedBundleNode reloadedMain = null;
            try
            {
                using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
                {
                    main.value = 111;
                    sub.value = 222;
                    mat.color = Color.magenta;

                    Assert.Empty(Errors(() => Resources.UnloadAsset(mat)));
                    Assert.False(IsFoundInAll(typeof(Material), matId));
                    Assert.True(Resources.InstanceIDIsValid(matId));
                    Assert.True(mat != null);
                    Assert.Equal(111, main.value);
                    Assert.Equal(222, sub.value);

                    reloadedMat = AssetDatabaseRuntime.Load(guid, 2100000, typeof(Material)) as Material;
                    Assert.NotNull(reloadedMat);
                    Assert.Equal(matId, reloadedMat.GetInstanceID());
                    Assert.NotSame(mat, reloadedMat);
                    Assert.True(mat == reloadedMat);
                    Assert.True(IsFoundInAll(typeof(Material), matId));
                    Assert.Equal(Color.red, reloadedMat.color);
                    Assert.Equal(Color.red, mat.color);
                    reloadedMat.color = Color.cyan;
                    Assert.Equal(Color.cyan, mat.color);

                    // Unload sub ScriptableObject without disturbing main SO or reloaded Material.
                    Assert.Empty(Errors(() => Resources.UnloadAsset(sub)));
                    Assert.True(sub == null);
                    Assert.False(IsFoundInAll(typeof(SharedBundleNode), subId));
                    Assert.True(main != null && main.value == 111);
                    Assert.True(reloadedMat != null && reloadedMat.color == Color.cyan);
                    Assert.True(file.UnloadedObjects.ContainsKey(11400001L));

                    // Reload sub ScriptableObject individually via ReloadUnloadedObject.
                    reloadedSub = AssetDatabaseRuntime.Load(guid, 11400001, typeof(SharedBundleNode)) as SharedBundleNode;
                    Assert.NotNull(reloadedSub);
                    Assert.Equal(subId, reloadedSub.GetInstanceID());
                    Assert.NotSame(sub, reloadedSub);
                    Assert.Equal(20, reloadedSub.value);
                    Assert.Equal(111, main.value);

                    // Unload main ScriptableObject without disturbing siblings.
                    Assert.Empty(Errors(() => Resources.UnloadAsset(main)));
                    Assert.True(main == null);
                    Assert.False(IsFoundInAll(typeof(SharedBundleNode), mainId));
                    Assert.False(AssetDatabaseRuntime.IsMainLoaded(guid));
                    Assert.True(reloadedSub != null && reloadedSub.value == 20);
                    Assert.True(reloadedMat != null && reloadedMat.color == Color.cyan);

                    // Main instance ID stays resolvable while unloaded without loading the main object.
                    Assert.Equal(mainId, AssetDatabaseRuntime.GetOrReserveMainInstanceId(guid));
                    Assert.False(AssetDatabaseRuntime.IsMainLoaded(guid));

                    // Requesting a sibling Material via LoadMain must not reload the unloaded main ScriptableObject.
                    var matLookup = AssetDatabaseRuntime.LoadMain(guid, typeof(Material)) as Material;
                    Assert.Same(reloadedMat, matLookup);
                    Assert.False(AssetDatabaseRuntime.IsMainLoaded(guid));
                    Assert.True(file.UnloadedObjects.ContainsKey(11400000L));

                    // Reloading the main ScriptableObject restores its persistent ID and saved value.
                    reloadedMain = AssetDatabaseRuntime.LoadMain(guid, typeof(SharedBundleNode)) as SharedBundleNode;
                    Assert.NotNull(reloadedMain);
                    Assert.Equal(mainId, reloadedMain.GetInstanceID());
                    Assert.NotSame(main, reloadedMain);
                    Assert.Equal(10, reloadedMain.value);
                    Assert.True(AssetDatabaseRuntime.IsMainLoaded(guid));
                }
            }
            finally
            {
                scriptsByGuid.Remove(scriptGuid);
                AssetDatabaseRuntime.ReloadDocuments = prevReload;
                AssetDatabaseRuntime.AssetExistsOverride = prevExists;
                AssetDatabaseRuntime.Invalidate(guid);
                AssetDatabaseRuntime.ForgetPersistentIds(guid);
                if (reloadedMain != null) Object.DestroyImmediate(reloadedMain, true);
                if (reloadedSub != null) Object.DestroyImmediate(reloadedSub, true);
                if (reloadedMat != null) Object.DestroyImmediate(reloadedMat, true);
                if (main != null) Object.DestroyImmediate(main, true);
                if (sub != null) Object.DestroyImmediate(sub, true);
                if (mat != null) Object.DestroyImmediate(mat, true);
            }
        }

        [Fact]
        public void MonoScriptAndSettingsSingletonsAreRefusedOnMeasuredRelease()
        {
            const string scriptGuid = "fedcba9876543210fedcba9876543298";
            var script = UnityEditor.MonoScript.ForPluginClass(typeof(SharedBundleNode), scriptGuid, AssetImporters.MonoScriptFileId);
            var file = new LoadedFile { Guid = scriptGuid, Path = "Assets/SharedBundleNode.cs", MainObject = script };
            file.Objects[AssetImporters.MonoScriptFileId] = script;
            AssetDatabaseRuntime.AddLoaded(file);
            int scriptId = script.GetInstanceID();

            var settings = (UnityEditor.EditorSettings)System.Activator.CreateInstance(typeof(UnityEditor.EditorSettings), nonPublic: true);
            settings.IsPersistentAsset = true;
            int settingsId = settings.GetInstanceID();
            const string expected = "UnloadAsset may only be used on individual assets and can not be used on GameObject's / Components / AssetBundles or GameManagers";
            try
            {
                using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured))
                {
                    Assert.Equal(new[] { expected }, Errors(() => Resources.UnloadAsset(script)));
                    Assert.True(script != null);
                    Assert.Equal(scriptId, script.GetInstanceID());
                    Assert.True(IsFoundInAll(typeof(UnityEditor.MonoScript), scriptId));

                    Assert.Equal(new[] { expected }, Errors(() => Resources.UnloadAsset(settings)));
                    Assert.True(settings != null);
                    Assert.Equal(settingsId, settings.GetInstanceID());
                }

                // Control: unmeasured release retains legacy refusal without the individual-asset error.
                using (UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured))
                {
                    Assert.Empty(Errors(() => Resources.UnloadAsset(script)));
                    Assert.True(script != null);
                }
            }
            finally
            {
                AssetDatabaseRuntime.Invalidate(scriptGuid);
                AssetDatabaseRuntime.ForgetPersistentIds(scriptGuid);
                Object.DestroyImmediate(script, true);
                Object.DestroyImmediate(settings, true);
            }
        }
    }
}
