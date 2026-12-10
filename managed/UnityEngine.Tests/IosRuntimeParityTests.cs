using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;
using UnityEngine.LowLevel;
using Xunit;
using PL = UnityEngine.PlayerLoop;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public class IosRuntimeParityTests
    {
        struct CustomEarlySystem { }
        struct CustomUpdateSystem { }
        struct CustomPostLateSystem { }

        [Fact]
        public void StandalonePlayerLoopInitializesMeasuredProfileAndRunsCustomDelegates()
        {
            var prevLoop = LowLevel.PlayerLoop.GetCurrentPlayerLoop();
            var prevPlaying = EditorSession.IsPlaying;
            try
            {
                EditorSession.IsPlaying = true;
                Time.ResetForPlayMode();
                PlayerLoopDriver.EnsureInitializedForStandalone();

                var defaultLoop = LowLevel.PlayerLoop.GetDefaultPlayerLoop();
                Assert.NotNull(defaultLoop.subSystemList);
                Assert.True(defaultLoop.subSystemList.Length >= 8);

                var current = LowLevel.PlayerLoop.GetCurrentPlayerLoop();
                var log = new List<string>();
                for (int i = 0; i < current.subSystemList.Length; i++)
                {
                    var phase = current.subSystemList[i];
                    if (phase.type == typeof(PL.EarlyUpdate))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomEarlySystem), updateDelegate = () => log.Add("early") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                    else if (phase.type == typeof(PL.Update))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomUpdateSystem), updateDelegate = () => log.Add("update") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                    else if (phase.type == typeof(PL.PostLateUpdate))
                    {
                        var list = new List<PlayerLoopSystem>(phase.subSystemList)
                        {
                            new PlayerLoopSystem { type = typeof(CustomPostLateSystem), updateDelegate = () => log.Add("postlate") },
                        };
                        phase.subSystemList = list.ToArray();
                        current.subSystemList[i] = phase;
                    }
                }
                LowLevel.PlayerLoop.SetPlayerLoop(current);

                PlayerLoopDriver.StepStandaloneFrame(1.0 / 60.0);

                Assert.Equal(new[] { "early", "update", "postlate" }, log);
            }
            finally
            {
                LowLevel.PlayerLoop.SetPlayerLoop(prevLoop);
                EditorSession.IsPlaying = prevPlaying;
            }
        }

        [Fact]
        public void PackedResourcesLoadLoadAllAndLoadAsyncWorkWithoutNativeConnection()
        {
            var prevFinder = Resources.PackedFinder;
            var prevInfo = AssetDatabaseRuntime.InfoOverride;
            AssetDatabaseRuntime.Importers.TryGetValue("text", out var prevTextImporter);
            string tmpDir = Path.Combine(Path.GetTempPath(), $"unbound-ios-res-test-{Guid.NewGuid():N}");
            Directory.CreateDirectory(tmpDir);
            string configFile = Path.Combine(tmpDir, "config.txt");
            string itemFile = Path.Combine(tmpDir, "item.txt");
            File.WriteAllText(configFile, "hello-packed-resources");
            File.WriteAllText(itemFile, "nested-item");

            string guidConfig = "11111111111111111111111111111111";
            string guidItem = "22222222222222222222222222222222";
            try
            {
                var table = new List<(string ResPath, string Guid, string AssetPath, string File)>
                {
                    ("Config/Main", guidConfig, "Assets/Resources/Config/Main.txt", configFile),
                    ("Config/Sub/Item", guidItem, "Assets/Resources/Config/Sub/Item.txt", itemFile),
                };

                Resources.PackedFinder = (query, folder) =>
                {
                    var found = new List<(string, string)>();
                    string prefix = string.IsNullOrEmpty(query) ? "" : query + "/";
                    foreach (var row in table)
                    {
                        if (!folder)
                        {
                            if (string.Equals(row.ResPath, query, StringComparison.OrdinalIgnoreCase))
                                found.Add((row.Guid, row.AssetPath));
                        }
                        else if (string.IsNullOrEmpty(query)
                            || string.Equals(row.ResPath, query, StringComparison.OrdinalIgnoreCase)
                            || row.ResPath.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                        {
                            found.Add((row.Guid, row.AssetPath));
                        }
                    }
                    return found;
                };

                AssetDatabaseRuntime.InfoOverride = guid =>
                {
                    foreach (var row in table)
                    {
                        if (string.Equals(row.Guid, guid, StringComparison.OrdinalIgnoreCase))
                        {
                            return new AssetDatabaseRuntime.AssetInfo
                            {
                                Guid = row.Guid,
                                Path = row.AssetPath,
                                File = row.File,
                                Kind = "text",
                            };
                        }
                    }
                    throw new InvalidOperationException("not found: " + guid);
                };

                AssetDatabaseRuntime.Importers["text"] = info =>
                {
                    var textAsset = new TextAsset(info.File, Path.GetFileNameWithoutExtension(info.Path), new FileInfo(info.File).Length);
                    var lf = new LoadedFile { MainObject = textAsset };
                    lf.Objects[4900000] = textAsset;
                    return lf;
                };

                var loaded = Resources.Load<TextAsset>("Config/Main");
                Assert.NotNull(loaded);
                Assert.Equal("hello-packed-resources", loaded.text);

                // Missing resource returns null cleanly instead of throwing native-not-connected.
                Assert.Null(Resources.Load<TextAsset>("Does/Not/Exist"));

                var all = Resources.LoadAll<TextAsset>("Config");
                Assert.Equal(2, all.Length);

                var req = Resources.LoadAsync<TextAsset>("Config/Sub/Item");
                Assert.NotNull(req);
                var asyncAsset = Assert.IsType<TextAsset>(req.asset);
                Assert.Equal("nested-item", asyncAsset.text);
            }
            finally
            {
                Resources.PackedFinder = prevFinder;
                AssetDatabaseRuntime.InfoOverride = prevInfo;
                if (prevTextImporter != null) AssetDatabaseRuntime.Importers["text"] = prevTextImporter;
                else AssetDatabaseRuntime.Importers.Remove("text");
                try { Directory.Delete(tmpDir, recursive: true); } catch { }
            }
        }
    }
}
