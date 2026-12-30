#nullable enable
using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unbound.AndroidHost;
using Unbound.PlayerHost;
using Unbound.Runtime;
using Unbound.StandaloneHost;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class StandaloneAssetIndexSeedTests
    {
        static void WriteStr(BinaryWriter w, string s)
        {
            var bytes = Encoding.UTF8.GetBytes(s ?? "");
            w.Write((uint)bytes.Length);
            w.Write(bytes);
        }

        static void WriteOptStr(BinaryWriter w, string? s)
        {
            if (s == null)
            {
                w.Write((byte)0);
            }
            else
            {
                w.Write((byte)1);
                WriteStr(w, s);
            }
        }

        static void WriteAssetEntries(BinaryWriter w, IReadOnlyList<StandaloneAssetEntry> entries)
        {
            w.Write((uint)entries.Count);
            for (int i = 0; i < entries.Count; i++)
            {
                var e = entries[i];
                WriteStr(w, e.Guid);
                WriteStr(w, e.UnityPath);
                WriteStr(w, e.PackPath);
                WriteStr(w, e.Kind);
                w.Write(e.MainFileId);
                WriteOptStr(w, e.MainName);
            }
        }

        static byte[] BuildAndroidBootConfigV8(IReadOnlyList<StandaloneAssetEntry> entries)
        {
            using var ms = new MemoryStream();
            using var w = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true);
            w.Write((byte)'U'); w.Write((byte)'B'); w.Write((byte)'C'); w.Write((byte)'1');
            w.Write(8u);
            for (int i = 0; i < 11; i++) WriteStr(w, i == 0 ? "/data/unbound" : "");
            w.Write(0.02f); w.Write(0.3333f); w.Write(1.0f);
            w.Write(0); w.Write(0);
            w.Write(0f); w.Write(0f); w.Write(1f);
            w.Write((byte)0); w.Write((byte)0); w.Write((byte)0);
            w.Write(0u); w.Write(0u); w.Write(0u); w.Write(0u);
            w.Write(0u); w.Write(0u); w.Write(0u);
            w.Write((byte)1); w.Write(0u); w.Write(0u);
            w.Write(0u); w.Write(0u);
            w.Write((byte)0); w.Write(0u);
            w.Write(0u); w.Write(0u);
            w.Write(0);
            WriteStr(w, "");
            w.Write(4096);
            WriteStr(w, "en-US");
            w.Write(2800);
            WriteAssetEntries(w, entries);
            return ms.ToArray();
        }

        static byte[] BuildDesktopBootConfigV102(IReadOnlyList<StandaloneAssetEntry> entries)
        {
            using var ms = new MemoryStream();
            using var w = new BinaryWriter(ms, Encoding.UTF8, leaveOpen: true);
            w.Write((byte)'U'); w.Write((byte)'B'); w.Write((byte)'C'); w.Write((byte)'1');
            w.Write(102u);
            for (int i = 0; i < 10; i++) WriteStr(w, i == 0 ? "/game/Data" : "");
            w.Write(1280); w.Write(720);
            w.Write((byte)0);
            w.Write(0u); // CommandLine
            for (int i = 0; i < 8; i++) WriteStr(w, "");
            w.Write((byte)0);
            w.Write(1280); w.Write(720);
            w.Write((byte)1);
            w.Write((byte)0); w.Write((byte)1); w.Write((byte)1);
            WriteStr(w, "Assets/Scenes/Main.unity");
            w.Write(0u); // BuildScenes
            w.Write(0u); w.Write(0u); w.Write(0u); w.Write(0u);
            w.Write(0.02d); w.Write((byte)0); w.Write(0.3333f); w.Write(0.03f); w.Write(1f);
            w.Write(0); w.Write(0u);
            w.Write(0); w.Write(1); w.Write(0);
            w.Write(0f); w.Write(0f); w.Write(1f);
            w.Write((byte)1); w.Write((byte)1); w.Write((byte)1);
            w.Write(0u); w.Write(0u); w.Write(0u); w.Write(0u);
            w.Write(0u); w.Write(0u); w.Write(0u);
            w.Write(0u); w.Write(0u);
            w.Write(0u);
            w.Write((byte)0); w.Write(0u);
            w.Write(0u); w.Write(0u);
            WriteStr(w, "");
            WriteStr(w, "");
            WriteAssetEntries(w, entries);
            return ms.ToArray();
        }

        [Fact]
        public void AndroidV8SeedEliminatesFfiForEagerAssetsAndResourcesWhilePreservingLazyDiskExtraction()
        {
            var prevCall = Native.CallOverride;
            var prevFinder = Resources.PackedFinder;
            try
            {
                string texGuid = "11111111111111111111111111111111";
                string prefabGuid = "22222222222222222222222222222222";
                string textGuid = "33333333333333333333333333333333";
                string fontGuid = "44444444444444444444444444444444";
                string missingGuid = "99999999999999999999999999999999";

                var entries = new[]
                {
                    new StandaloneAssetEntry
                    {
                        Guid = texGuid,
                        UnityPath = "Assets/Resources/UI/Hero.png",
                        PackPath = "assets/UI/Hero.utex",
                        Kind = "texture",
                        MainFileId = 2800000,
                        MainName = "Hero",
                    },
                    new StandaloneAssetEntry
                    {
                        Guid = prefabGuid,
                        UnityPath = "Assets/Resources/Prefabs/Enemy.prefab",
                        PackPath = "assets/Prefabs/Enemy.prefab.udoc",
                        Kind = "yaml",
                        MainFileId = 100000,
                        MainName = "Enemy",
                    },
                    new StandaloneAssetEntry
                    {
                        Guid = textGuid,
                        UnityPath = "Assets/Resources/Config/levels.json",
                        PackPath = "assets/Config/levels.json",
                        Kind = "text",
                        MainFileId = 4900000,
                        MainName = "levels",
                    },
                    new StandaloneAssetEntry
                    {
                        Guid = fontGuid,
                        UnityPath = "Assets/Fonts/Main.ttf",
                        PackPath = "assets/Fonts/Main.ttf",
                        Kind = "font",
                        MainFileId = 12800000,
                        MainName = "Main",
                    },
                };

                var cfg = AndroidEntry.ParseBootConfigBinary(BuildAndroidBootConfigV8(entries));
                Assert.Equal(4, cfg.AssetIndex.Count);

                int assetInfoCalls = 0;
                int resourcesFindCalls = 0;
                var calledGuids = new List<string>();
                Native.CallOverride = (method, req) =>
                {
                    if (method == "resources-find")
                    {
                        resourcesFindCalls++;
                        return "[]";
                    }
                    if (method == "asset-info")
                    {
                        assetInfoCalls++;
                        if (req.Contains(textGuid, StringComparison.OrdinalIgnoreCase))
                        {
                            calledGuids.Add(textGuid);
                            return "{\"guid\":\"" + textGuid + "\",\"path\":\"Assets/Resources/Config/levels.json\",\"file\":\"/data/unbound/assets/Config/levels.json\",\"kind\":\"text\",\"mainFileId\":4900000,\"mainName\":\"levels\"}";
                        }
                        if (req.Contains(fontGuid, StringComparison.OrdinalIgnoreCase))
                        {
                            calledGuids.Add(fontGuid);
                            return "{\"guid\":\"" + fontGuid + "\",\"path\":\"Assets/Fonts/Main.ttf\",\"file\":\"/data/unbound/assets/Fonts/Main.ttf\",\"kind\":\"font\",\"mainFileId\":12800000,\"mainName\":\"Main\"}";
                        }
                        throw new InvalidOperationException("native `asset-info` failed: no asset");
                    }
                    throw new InvalidOperationException($"unexpected native call: {method}");
                };

                AssetDatabaseRuntime.ClearInfoCache();
                StandaloneHostRuntime.SeedAssetIndexAndResources(cfg.DataDir, cfg.AssetIndex, lazyDiskExtraction: true);

                // Eager packed assets resolve by GUID and path with ZERO native FFI calls.
                Assert.True(AssetDatabaseRuntime.TryInfo(texGuid, out var texInfo));
                Assert.Equal("texture", texInfo.Kind);
                Assert.Equal(Path.Combine("/data/unbound", "assets/UI/Hero.utex"), texInfo.File);
                Assert.True(AssetDatabaseRuntime.TryInfoByPath("Assets/Resources/Prefabs/Enemy.prefab", out var prefabInfo));
                Assert.Equal(prefabGuid, prefabInfo.Guid);
                // Missing 32-hex GUID also short-circuits with ZERO FFI calls.
                Assert.False(AssetDatabaseRuntime.TryInfo(missingGuid, out _));
                Assert.Equal(0, assetInfoCalls);

                // Resources.PackedFinder resolves exact and folder queries with ZERO resources-find FFI calls.
                var allPaths = Resources.GetAllPathsInternal("");
                Assert.Equal(3, allPaths.Length);
                var uiPaths = Resources.GetAllPathsInternal("UI");
                Assert.Single(uiPaths);
                Assert.Equal("Assets/Resources/UI/Hero.png", uiPaths[0]);
                Assert.Equal(0, resourcesFindCalls);

                // Control: Android lazy-disk kinds (`text`, `font`) STILL invoke native `asset-info` once
                // so the APK host extracts them on demand before managed importers read `info.File`.
                Assert.True(AssetDatabaseRuntime.TryInfo(textGuid, out var textInfo));
                Assert.Equal("text", textInfo.Kind);
                Assert.True(AssetDatabaseRuntime.TryInfo(fontGuid, out var fontInfo));
                Assert.Equal("font", fontInfo.Kind);
                Assert.Equal(2, assetInfoCalls);
                Assert.Equal(new[] { textGuid, fontGuid }, calledGuids);

                // Subsequent lookup hits the populated cache with no additional FFI call.
                Assert.True(AssetDatabaseRuntime.TryInfo(textGuid, out _));
                Assert.Equal(2, assetInfoCalls);
            }
            finally
            {
                Resources.PackedFinder = prevFinder;
                Native.CallOverride = prevCall;
                AssetDatabaseRuntime.ClearInfoCache();
            }
        }

        [Fact]
        public void DesktopV102SeedEliminatesFfiForAllPackedAssetsIncludingTextAndResources()
        {
            var prevCall = Native.CallOverride;
            var prevFinder = Resources.PackedFinder;
            try
            {
                string textGuid = "55555555555555555555555555555555";
                string sceneGuid = "66666666666666666666666666666666";
                var entries = new[]
                {
                    new StandaloneAssetEntry
                    {
                        Guid = textGuid,
                        UnityPath = "Assets/Sub/Resources/Data/table.bytes",
                        PackPath = "assets/Data/table.bytes",
                        Kind = "text",
                        MainFileId = 4900000,
                        MainName = "table",
                    },
                    new StandaloneAssetEntry
                    {
                        Guid = sceneGuid,
                        UnityPath = "Assets/Scenes/Main.unity",
                        PackPath = "scenes/Main.unity.udoc",
                        Kind = "scene",
                        MainFileId = 0,
                        MainName = null,
                    },
                };

                var cfg = PlayerEntry.ParseBootConfigBinary(BuildDesktopBootConfigV102(entries));
                Assert.Equal(2, cfg.AssetIndex.Count);

                int nativeCalls = 0;
                Native.CallOverride = (method, req) =>
                {
                    nativeCalls++;
                    throw new InvalidOperationException($"unexpected FFI call: {method}");
                };

                AssetDatabaseRuntime.ClearInfoCache();
                StandaloneHostRuntime.SeedAssetIndexAndResources(cfg.DataDir, cfg.AssetIndex, lazyDiskExtraction: false);

                // Desktop standalone keeps every file on disk, so even text & scene resolve with 0 FFI calls.
                Assert.True(AssetDatabaseRuntime.TryInfo(textGuid, out var textInfo));
                Assert.Equal("text", textInfo.Kind);
                Assert.True(AssetDatabaseRuntime.TryInfo(sceneGuid, out var sceneInfo));
                Assert.Equal("scene", sceneInfo.Kind);
                Assert.Single(Resources.GetAllPathsInternal("Data"));
                Assert.Equal(0, nativeCalls);
            }
            finally
            {
                Resources.PackedFinder = prevFinder;
                Native.CallOverride = prevCall;
                AssetDatabaseRuntime.ClearInfoCache();
            }
        }
    }
}
