using System;
using System.IO;
using System.Linq;
using System.Text.Json;
using Unbound.Runtime;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class AssetDatabasePackageAliasTests
    {
        const string CanonicalRootGuid = "aaaa0000000000000000000000000001";
        const string AliasRootGuid = "bbbb0000000000000000000000000001";
        const string CanonicalFolderGuid = "aaaa0000000000000000000000000002";
        const string CanonicalPrefabGuid = "aaaa0000000000000000000000000003";
        const string AliasPrefabGuid = "c116b7497ab8ca34c9188965d4295e27";
        const string UnknownGuid = "99999999999999999999999999999999";
        const string PlainAssetGuid = "aaaa0000000000000000000000000004";

        const string CanonicalRootPath = "Packages/com.unbound.sample";
        const string AliasRootPath = "Packages/com.unity.sample";
        const string CanonicalFolderPath = "Packages/com.unbound.sample/Prefabs";
        const string AliasFolderPath = "Packages/com.unity.sample/Prefabs";
        const string CanonicalPrefabPath = "Packages/com.unbound.sample/Prefabs/Rig.prefab";
        const string AliasPrefabPath = "Packages/com.unity.sample/Prefabs/Rig.prefab";

        static string BuildListingJson(string prefabFile = "")
        {
            return JsonSerializer.Serialize(new object[]
            {
                new
                {
                    guid = "00000000000000001000000000000000",
                    path = "Assets",
                    kind = "folder",
                    importer = "DefaultImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                },
                new
                {
                    guid = PlainAssetGuid,
                    path = "Assets/Plain.txt",
                    kind = "text",
                    importer = "TextScriptImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                },
                new
                {
                    guid = CanonicalRootGuid,
                    path = CanonicalRootPath,
                    kind = "folder",
                    importer = "DefaultImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                    aliasGuids = new[] { AliasRootGuid },
                    aliasPaths = new[] { AliasRootPath },
                },
                new
                {
                    guid = CanonicalFolderGuid,
                    path = CanonicalFolderPath,
                    kind = "folder",
                    importer = "DefaultImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                    aliasPaths = new[] { AliasFolderPath },
                },
                new
                {
                    guid = CanonicalPrefabGuid,
                    path = CanonicalPrefabPath,
                    file = prefabFile,
                    kind = "prefab",
                    importer = "PrefabImporter",
                    labels = new[] { "rig" },
                    bundle = "",
                    variant = "",
                    effectiveKind = "prefab",
                    mainFileId = 0L,
                    importerFileId = 0L,
                    importerOverride = false,
                    infoComplete = !string.IsNullOrEmpty(prefabFile),
                    aliasGuids = new[] { AliasPrefabGuid },
                    aliasPaths = new[] { AliasPrefabPath },
                },
            });
        }

        [Fact]
        public void AliasGuidAndVirtualPathResolveWithoutDuplicatingListingOrSearch()
        {
            using var _ = AssetDatabase.ListForTests(BuildListingJson());

            // 1. GUIDToAssetPath resolves both canonical and alias GUIDs (case-insensitive & GUID struct).
            Assert.Equal(CanonicalPrefabPath, AssetDatabase.GUIDToAssetPath(CanonicalPrefabGuid));
            Assert.Equal(CanonicalPrefabPath, AssetDatabase.GUIDToAssetPath(AliasPrefabGuid));
            Assert.Equal(CanonicalPrefabPath, AssetDatabase.GUIDToAssetPath(AliasPrefabGuid.ToUpperInvariant()));
            Assert.Equal(CanonicalPrefabPath, AssetDatabase.GUIDToAssetPath(new GUID(AliasPrefabGuid)));
            Assert.Equal(CanonicalRootPath, AssetDatabase.GUIDToAssetPath(AliasRootGuid));

            // Negative control: unknown GUID resolves to empty string.
            Assert.Equal("", AssetDatabase.GUIDToAssetPath(UnknownGuid));
            Assert.Equal("", AssetDatabase.GUIDToAssetPath(new GUID(UnknownGuid)));

            // 2. AssetPathToGUID, AssetPathExists, IsValidFolder, GetSubFolders resolve both canonical and virtual alias paths.
            Assert.Equal(CanonicalPrefabGuid, AssetDatabase.AssetPathToGUID(CanonicalPrefabPath));
            Assert.Equal(CanonicalPrefabGuid, AssetDatabase.AssetPathToGUID(AliasPrefabPath));
            Assert.Equal(CanonicalPrefabGuid, AssetDatabase.AssetPathToGUID(AliasPrefabPath.Replace('/', '\\')));
            Assert.True(AssetDatabase.AssetPathExists(CanonicalPrefabPath));
            Assert.True(AssetDatabase.AssetPathExists(AliasPrefabPath));
            Assert.True(AssetDatabase.IsValidFolder(CanonicalRootPath));
            Assert.True(AssetDatabase.IsValidFolder(AliasRootPath));
            Assert.True(AssetDatabase.IsValidFolder(AliasFolderPath));
            Assert.Equal(new[] { CanonicalFolderPath }, AssetDatabase.GetSubFolders(AliasRootPath));
            Assert.Equal(new[] { "rig" }, AssetDatabase.GetLabels(new GUID(AliasPrefabGuid)));
            Assert.Equal(typeof(GameObject), AssetDatabase.GetMainAssetTypeAtPath(AliasPrefabPath));
            Assert.Equal(typeof(GameObject), AssetDatabase.GetMainAssetTypeFromGUID(new GUID(AliasPrefabGuid)));

            // Negative controls: non-existent path under virtual package alias.
            Assert.Equal("", AssetDatabase.AssetPathToGUID("Packages/com.unity.sample/Prefabs/Missing.prefab"));
            Assert.False(AssetDatabase.AssetPathExists("Packages/com.unity.sample/Prefabs/Missing.prefab"));
            Assert.False(AssetDatabase.IsValidFolder("Packages/com.unity.sample/DoesNotExist"));

            // 3. GetAllAssetPaths and FindAssets must never return duplicate entries for aliased assets.
            var allPaths = AssetDatabase.GetAllAssetPaths();
            Assert.Equal(5, allPaths.Length);
            Assert.Equal(1, allPaths.Count(p => p == CanonicalPrefabPath));
            Assert.DoesNotContain(AliasPrefabPath, allPaths);
            Assert.DoesNotContain(AliasRootPath, allPaths);

            Assert.Equal(new[] { CanonicalPrefabGuid }, AssetDatabase.FindAssets("t:Prefab"));
            Assert.Equal(new[] { CanonicalPrefabGuid }, AssetDatabase.FindAssets("t:Prefab", new[] { CanonicalRootPath }));
            Assert.Equal(new[] { CanonicalPrefabGuid }, AssetDatabase.FindAssets("t:Prefab", new[] { AliasRootPath }));
            Assert.Equal(new[] { CanonicalPrefabGuid }, AssetDatabase.FindAssets("t:Prefab", new[] { AliasFolderPath }));
            Assert.Equal(new[] { CanonicalPrefabGuid }, AssetDatabase.FindAssets("t:Prefab", new[] { CanonicalRootPath, AliasRootPath }));
        }

        const string CanonicalTextGuid = "aaaa0000000000000000000000000005";
        const string AliasTextGuid = "dddd0000000000000000000000000005";
        const string CanonicalTextPath = "Packages/com.unbound.sample/Data/Config.txt";
        const string AliasTextPath = "Packages/com.unity.sample/Data/Config.txt";

        [Fact]
        public void LoadAssetAtPathAndRuntimeResolveCanonicalInstanceForAliasGuidAndVirtualPath()
        {
            string root = Path.Combine(Path.GetTempPath(), "unbound-alias-load-" + Guid.NewGuid().ToString("N"));
            string textFile = Path.Combine(root, "Config.txt");
            Directory.CreateDirectory(root);
            File.WriteAllText(textFile, "alias-loaded-payload");

            string listingJson = JsonSerializer.Serialize(new object[]
            {
                new
                {
                    guid = CanonicalRootGuid,
                    path = CanonicalRootPath,
                    kind = "folder",
                    importer = "DefaultImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                    aliasGuids = new[] { AliasRootGuid },
                    aliasPaths = new[] { AliasRootPath },
                },
                new
                {
                    guid = CanonicalTextGuid,
                    path = CanonicalTextPath,
                    file = textFile,
                    kind = "text",
                    importer = "TextScriptImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                    effectiveKind = "text",
                    mainFileId = 0L,
                    importerFileId = 0L,
                    importerOverride = false,
                    infoComplete = true,
                    aliasGuids = new[] { AliasTextGuid },
                    aliasPaths = new[] { AliasTextPath },
                },
                new
                {
                    guid = CanonicalPrefabGuid,
                    path = CanonicalPrefabPath,
                    file = Path.Combine(root, "Rig.prefab"),
                    kind = "prefab",
                    importer = "PrefabImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                    effectiveKind = "prefab",
                    mainFileId = 0L,
                    importerFileId = 0L,
                    importerOverride = false,
                    infoComplete = true,
                    aliasGuids = new[] { AliasPrefabGuid },
                    aliasPaths = new[] { AliasPrefabPath },
                },
            });

            AssetDatabaseRuntime.Importers.TryGetValue("text", out var prevTextImporter);
            AssetDatabaseRuntime.Importers["text"] = info =>
            {
                var textAsset = new TextAsset(File.ReadAllText(info.File));
                var lf = new LoadedFile { MainObject = textAsset };
                lf.Objects[AssetImporters.TextAssetFileId] = textAsset;
                return lf;
            };
            try
            {
                using var listing = AssetDatabase.ListForTests(listingJson);

                // Seeded runtime cache resolves alias GUID and virtual path directly without native RPCs.
                Assert.True(AssetDatabaseRuntime.TryInfo(AliasTextGuid, out var infoByAlias));
                Assert.Equal(CanonicalTextGuid, infoByAlias.Guid);
                Assert.Equal(CanonicalTextPath, infoByAlias.Path);
                Assert.True(AssetDatabaseRuntime.TryInfoByPath(AliasTextPath, out var infoByVpath));
                Assert.Equal(CanonicalTextGuid, infoByVpath.Guid);
                Assert.False(AssetDatabaseRuntime.TryInfo(UnknownGuid, out _));

                // Cold-load via alias GUID in runtime first, then via GUIDToAssetPath, LoadAssetAtPath (both
                // canonical and virtual alias paths), and LoadAssetByGUID: all must share one canonical LoadedFile.
                var fromRuntimeAlias = AssetDatabaseRuntime.LoadMain(AliasTextGuid, typeof(TextAsset)) as TextAsset;
                string resolvedTextPath = AssetDatabase.GUIDToAssetPath(AliasTextGuid);
                Assert.Equal(CanonicalTextPath, resolvedTextPath);

                var fromResolvedPath = AssetDatabase.LoadAssetAtPath<TextAsset>(resolvedTextPath);
                var fromAliasPath = AssetDatabase.LoadAssetAtPath<TextAsset>(AliasTextPath);
                var fromAliasGuid = AssetDatabase.LoadAssetByGUID<TextAsset>(new GUID(AliasTextGuid));

                Assert.NotNull(fromRuntimeAlias);
                Assert.Equal("alias-loaded-payload", fromRuntimeAlias.text);
                Assert.Same(fromRuntimeAlias, fromResolvedPath);
                Assert.Same(fromRuntimeAlias, fromAliasPath);
                Assert.Same(fromRuntimeAlias, fromAliasGuid);
                Assert.Equal(CanonicalTextPath, AssetDatabase.GetAssetPath(fromRuntimeAlias));
                Assert.Single(AssetDatabaseRuntime.LoadedFiles(), f => f != null && f.Guid == CanonicalTextGuid);

                // Prefab loaded under canonical GUID resolves identically via alias GUID and virtual alias path.
                var rigGo = new GameObject("TestRig");
                var prefabLoaded = new LoadedFile
                {
                    Guid = CanonicalPrefabGuid,
                    Path = CanonicalPrefabPath,
                    MainObject = rigGo,
                };
                prefabLoaded.Objects[100] = rigGo;
                prefabLoaded.Roots.Add(rigGo);
                AssetDatabaseRuntime.AddLoaded(prefabLoaded);

                string resolvedPrefabPath = AssetDatabase.GUIDToAssetPath(AliasPrefabGuid);
                Assert.Equal(CanonicalPrefabPath, resolvedPrefabPath);
                Assert.Same(rigGo, AssetDatabase.LoadAssetAtPath<GameObject>(resolvedPrefabPath));
                Assert.Same(rigGo, AssetDatabase.LoadAssetAtPath<GameObject>(AliasPrefabPath));
                Assert.Same(rigGo, AssetDatabase.LoadAssetByGUID<GameObject>(new GUID(AliasPrefabGuid)));
                Assert.Same(rigGo, AssetDatabaseRuntime.LoadMain(AliasPrefabGuid, typeof(GameObject)));

                // Runtime lookup helpers resolve canonical loaded state for alias GUIDs.
                Assert.True(AssetDatabaseRuntime.IsLoaded(AliasTextGuid));
                Assert.True(AssetDatabaseRuntime.IsFileLoaded(AliasTextGuid));
                Assert.True(AssetDatabaseRuntime.IsMainLoaded(AliasTextGuid));
                Assert.Same(fromRuntimeAlias, AssetDatabaseRuntime.LoadedMainObject(AliasTextGuid));
                Assert.Equal(CanonicalTextPath, AssetDatabaseRuntime.PathOf(AliasTextGuid));
                Assert.Equal(CanonicalTextGuid, AssetDatabaseRuntime.LoadedOrNull(AliasTextGuid)?.Guid);
                Assert.Equal(
                    AssetDatabaseRuntime.GetOrReserveMainInstanceId(CanonicalTextGuid),
                    AssetDatabaseRuntime.GetOrReserveMainInstanceId(AliasTextGuid));

                // InvalidateInfo(canonicalGuid) clears seeded alias GUID and alias path entries too.
                AssetDatabaseRuntime.InvalidateInfo(CanonicalTextGuid);
                Assert.Equal(CanonicalTextGuid, AssetDatabaseRuntime.LoadedOrNull(CanonicalTextGuid)?.Guid);
                var prevCallOverride = Native.CallOverride;
                try
                {
                    Native.CallOverride = (method, _) => method == "asset-info"
                        ? throw new InvalidOperationException("native `asset-info` failed: no asset")
                        : null;
                    // After InvalidateInfo, seeded cache entries for alias GUID/path must be evicted.
                    // Re-seed directly and test bidirectional invalidation via alias GUID.
                    using var reseed = AssetDatabase.ListForTests(listingJson);
                    Assert.True(AssetDatabaseRuntime.TryInfo(AliasTextGuid, out _));
                    Assert.True(AssetDatabaseRuntime.TryInfoByPath(AliasTextPath, out _));
                    AssetDatabaseRuntime.InvalidateInfo(CanonicalTextGuid);
                    Assert.False(AssetDatabaseRuntime.TryInfo(AliasTextGuid, out _));
                    Assert.False(AssetDatabaseRuntime.TryInfoByPath(AliasTextPath, out _));

                    using var reseed2 = AssetDatabase.ListForTests(listingJson);
                    Assert.True(AssetDatabaseRuntime.TryInfo(CanonicalTextGuid, out _));
                    AssetDatabaseRuntime.InvalidateInfo(AliasTextGuid);
                    Assert.False(AssetDatabaseRuntime.TryInfo(CanonicalTextGuid, out _));
                    Assert.False(AssetDatabaseRuntime.TryInfoByPath(AliasTextPath, out _));
                }
                finally
                {
                    Native.CallOverride = prevCallOverride;
                }
            }
            finally
            {
                if (prevTextImporter != null) AssetDatabaseRuntime.Importers["text"] = prevTextImporter;
                else AssetDatabaseRuntime.Importers.Remove("text");
                AssetDatabaseRuntime.Clear();
                AssetDatabaseRuntime.ClearInfoCache();
                try { Directory.Delete(root, recursive: true); } catch { }
            }
        }

        [Fact]
        public void CanonicalGuidAndPathAlwaysTakePrecedenceOverAliases()
        {
            string listing = JsonSerializer.Serialize(new object[]
            {
                new
                {
                    guid = PlainAssetGuid,
                    path = "Assets/RealOwner.txt",
                    kind = "text",
                    importer = "TextScriptImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                },
                new
                {
                    guid = CanonicalPrefabGuid,
                    path = CanonicalPrefabPath,
                    kind = "prefab",
                    importer = "PrefabImporter",
                    labels = Array.Empty<string>(),
                    bundle = "",
                    variant = "",
                    aliasGuids = new[] { PlainAssetGuid, AliasPrefabGuid },
                    aliasPaths = new[] { "Assets/RealOwner.txt", AliasPrefabPath },
                },
            });

            using var _ = AssetDatabase.ListForTests(listing);

            // Real owner's canonical GUID and path must not be overwritten by another entry's aliases.
            Assert.Equal("Assets/RealOwner.txt", AssetDatabase.GUIDToAssetPath(PlainAssetGuid));
            Assert.Equal(PlainAssetGuid, AssetDatabase.AssetPathToGUID("Assets/RealOwner.txt"));

            // Non-colliding aliases on the same entry still work.
            Assert.Equal(CanonicalPrefabPath, AssetDatabase.GUIDToAssetPath(AliasPrefabGuid));
            Assert.Equal(CanonicalPrefabGuid, AssetDatabase.AssetPathToGUID(AliasPrefabPath));
        }

        [Fact]
        public void DeferredPrefabLoadViaAliasGuidSharesSingleCanonicalLoadedFile()
        {
            const long prefabMainFileId = 100100000;
            bool prevDeferred = AssetDatabaseRuntime.s_AllowDeferredPrefabsForTests;
            var prevInfoOverride = AssetDatabaseRuntime.InfoOverride;
            try
            {
                AssetDatabaseRuntime.Clear();
                AssetDatabaseRuntime.ClearInfoCache();
                AssetDatabaseRuntime.s_AllowDeferredPrefabsForTests = true;

                // 1. Cold load via alias GUID (InfoOverride simulates native asset-info returning canonical GUID).
                var canonicalInfo = new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = CanonicalPrefabGuid,
                    Path = CanonicalPrefabPath,
                    Kind = "prefab",
                    ListedKind = "prefab",
                    MainFileId = prefabMainFileId,
                    MainName = "DeferredRig",
                };
                AssetDatabaseRuntime.InfoOverride = g =>
                    string.Equals(g, CanonicalPrefabGuid, StringComparison.OrdinalIgnoreCase)
                    || string.Equals(g, AliasPrefabGuid, StringComparison.OrdinalIgnoreCase)
                        ? canonicalInfo
                        : null;

                var fromAlias = AssetDatabaseRuntime.Load(AliasPrefabGuid, prefabMainFileId, typeof(GameObject)) as GameObject;
                Assert.NotNull(fromAlias);
                Assert.Equal("DeferredRig", fromAlias.name);
                var fromCanonical = AssetDatabaseRuntime.Load(CanonicalPrefabGuid, prefabMainFileId, typeof(GameObject)) as GameObject;
                Assert.Same(fromAlias, fromCanonical);
                Assert.Single(AssetDatabaseRuntime.LoadedFiles(), f => f != null && f.Guid == CanonicalPrefabGuid);
                Assert.DoesNotContain(AssetDatabaseRuntime.LoadedFiles(), f => f != null && f.Guid == AliasPrefabGuid);

                // 2. Reverse order: canonical load first, then alias GUID load must return the exact same stub.
                AssetDatabaseRuntime.Clear();
                AssetDatabaseRuntime.ClearInfoCache();
                var canonicalFirst = AssetDatabaseRuntime.Load(CanonicalPrefabGuid, prefabMainFileId, typeof(GameObject)) as GameObject;
                var aliasSecond = AssetDatabaseRuntime.Load(AliasPrefabGuid, prefabMainFileId, typeof(GameObject)) as GameObject;
                Assert.NotNull(canonicalFirst);
                Assert.Same(canonicalFirst, aliasSecond);
                Assert.Single(AssetDatabaseRuntime.LoadedFiles(), f => f != null && f.Guid == CanonicalPrefabGuid);
                Assert.DoesNotContain(AssetDatabaseRuntime.LoadedFiles(), f => f != null && f.Guid == AliasPrefabGuid);
            }
            finally
            {
                AssetDatabaseRuntime.s_AllowDeferredPrefabsForTests = prevDeferred;
                AssetDatabaseRuntime.InfoOverride = prevInfoOverride;
                AssetDatabaseRuntime.Clear();
                AssetDatabaseRuntime.ClearInfoCache();
            }
        }

        [Fact]
        public void RelistPreservesCanonicalEntryOnAliasCollisionAndKeepsAliasesOnInPlaceReimport()
        {
            const string collidingPathGuid = "eeee0000000000000000000000000010";
            using var _ = AssetDatabase.ListForTests(BuildListingJson());

            // 1. Importing a new real asset at an existing AliasPath must NOT delete the canonical package entry.
            AssetDatabase.ApplyRefresh(JsonSerializer.Serialize(new
            {
                assets = new[]
                {
                    new
                    {
                        path = AliasPrefabPath,
                        guid = collidingPathGuid,
                        kind = "prefab",
                        importer = "PrefabImporter",
                        labels = Array.Empty<string>(),
                        bundle = "",
                        variant = "",
                    },
                },
            }));
            Assert.Equal(collidingPathGuid, AssetDatabase.AssetPathToGUID(AliasPrefabPath));
            Assert.Equal(CanonicalPrefabPath, AssetDatabase.GUIDToAssetPath(CanonicalPrefabGuid));
            Assert.Equal(CanonicalPrefabGuid, AssetDatabase.AssetPathToGUID(CanonicalPrefabPath));
            Assert.Contains(CanonicalPrefabPath, AssetDatabase.GetAllAssetPaths());

            // 2. Importing a new real asset whose GUID matches an existing AliasGuid must NOT delete the canonical entry.
            AssetDatabase.ApplyRefresh(JsonSerializer.Serialize(new
            {
                assets = new[]
                {
                    new
                    {
                        path = "Assets/OverrideAliasGuid.prefab",
                        guid = AliasPrefabGuid,
                        kind = "prefab",
                        importer = "PrefabImporter",
                        labels = Array.Empty<string>(),
                        bundle = "",
                        variant = "",
                    },
                },
            }));
            Assert.Equal("Assets/OverrideAliasGuid.prefab", AssetDatabase.GUIDToAssetPath(AliasPrefabGuid));
            Assert.Equal(CanonicalPrefabPath, AssetDatabase.GUIDToAssetPath(CanonicalPrefabGuid));
            Assert.Equal(CanonicalPrefabGuid, AssetDatabase.AssetPathToGUID(CanonicalPrefabPath));
            Assert.Contains(CanonicalPrefabPath, AssetDatabase.GetAllAssetPaths());

            // 3. Reimporting an aliased canonical entry in place preserves its non-colliding aliases.
            using var fresh = AssetDatabase.ListForTests(BuildListingJson());
            AssetDatabase.ApplyRefresh(JsonSerializer.Serialize(new
            {
                assets = new[]
                {
                    new
                    {
                        path = CanonicalPrefabPath,
                        guid = CanonicalPrefabGuid,
                        kind = "prefab",
                        importer = "PrefabImporter",
                        labels = new[] { "rig-updated" },
                        bundle = "",
                        variant = "",
                    },
                },
            }));
            Assert.Equal(CanonicalPrefabPath, AssetDatabase.GUIDToAssetPath(AliasPrefabGuid));
            Assert.Equal(CanonicalPrefabGuid, AssetDatabase.AssetPathToGUID(AliasPrefabPath));
            Assert.Equal(new[] { "rig-updated" }, AssetDatabase.GetLabels(new GUID(AliasPrefabGuid)));
        }
    }
}
