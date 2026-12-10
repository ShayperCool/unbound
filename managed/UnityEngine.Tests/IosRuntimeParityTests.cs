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

        [Fact]
        public void IosTouchesDriveInputTouchesAndSimulatedMouseButtons()
        {
            bool prevSim = Input.simulateMouseWithTouches;
            try
            {
                Input.simulateMouseWithTouches = true;
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);

                var began = new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(120f, 340f), phase = TouchPhase.Began },
                };
                Input.SetIosTouches(began);
                Assert.Equal(1, Input.touchCount);
                Assert.Equal(new Vector2(120f, 340f), Input.GetTouch(0).position);
                Assert.Equal(new Vector3(120f, 340f, 0f), Input.mousePosition);
                Assert.True(Input.GetMouseButton(0));
                Assert.True(Input.GetMouseButtonDown(0));
                Assert.False(Input.GetMouseButtonUp(0));

                var moved = new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(150f, 360f), deltaPosition = new Vector2(30f, 20f), phase = TouchPhase.Moved },
                };
                Input.SetIosTouches(moved);
                Assert.True(Input.GetMouseButton(0));
                Assert.False(Input.GetMouseButtonDown(0));
                Assert.Equal(new Vector3(150f, 360f, 0f), Input.mousePosition);

                var ended = new[]
                {
                    new Touch { fingerId = 1, position = new Vector2(150f, 360f), phase = TouchPhase.Ended },
                };
                Input.SetIosTouches(ended);
                Assert.False(Input.GetMouseButton(0));
                Assert.False(Input.GetMouseButtonDown(0));
                Assert.True(Input.GetMouseButtonUp(0));

                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Assert.Equal(0, Input.touchCount);
                Assert.False(Input.GetMouseButton(0));
                Assert.False(Input.GetMouseButtonUp(0));
            }
            finally
            {
                Input.SetIosTouches(ReadOnlySpan<Touch>.Empty);
                Input.simulateMouseWithTouches = prevSim;
            }
        }

        [Fact]
        public void HeadlessAssetDatabaseImportAndRefreshWorkWithoutNativeConnection()
        {
            string prevProject = ProjectInfo.ProjectPath;
            string tmpProj = Path.Combine(Path.GetTempPath(), $"unbound-headless-adb-{Guid.NewGuid():N}");
            Directory.CreateDirectory(Path.Combine(tmpProj, "Assets"));
            try
            {
                ProjectInfo.ProjectPath = tmpProj;
                UnityEditor.AssetDatabase.Invalidate();

                var mat = new Material(Shader.Find("Standard") ?? Shader.Create("Standard", 2000));
                UnityEditor.AssetDatabase.CreateAsset(mat, "Assets/HeadlessMat.mat");

                Assert.True(File.Exists(Path.Combine(tmpProj, "Assets", "HeadlessMat.mat")));
                Assert.True(File.Exists(Path.Combine(tmpProj, "Assets", "HeadlessMat.mat.meta")));

                string guid = UnityEditor.AssetDatabase.AssetPathToGUID("Assets/HeadlessMat.mat");
                Assert.Equal(32, guid.Length);

                // Refresh must succeed cleanly without Native.IsReady.
                UnityEditor.AssetDatabase.Refresh();
                Assert.Equal("Assets/HeadlessMat.mat", UnityEditor.AssetDatabase.GUIDToAssetPath(guid));
            }
            finally
            {
                ProjectInfo.ProjectPath = prevProject;
                UnityEditor.AssetDatabase.Invalidate();
                try { Directory.Delete(tmpProj, recursive: true); } catch { }
            }
        }

        [Fact]
        public void NativeAotSafeHexArrayAndStandaloneJobSystemWorkWithoutNativeApi()
        {
            var ints = (int[])Unbound.Runtime.BuiltinReaders.HexArray("010000002a000000", typeof(int));
            Assert.Equal(new[] { 1, 42 }, ints);

            Unbound.Runtime.Jobs.JobSystem.Flush();
            Assert.True(Unbound.Runtime.Jobs.JobSystem.ProcessorCount >= 1);
            Assert.True(Unbound.Runtime.Jobs.JobSystem.MaximumWorkers >= 1);
        }
    }
}
