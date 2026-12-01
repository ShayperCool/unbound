using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("UnityEngine")]
    public sealed class TerrainCallbacksTests
    {
        sealed class Capture : ILogHandler
        {
            public readonly List<string> Lines = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(logType + ":" + string.Format(format, args));
            public void LogException(Exception exception, Object context) =>
                Lines.Add("Exception:" + exception.Message);
        }

        [Fact]
        public void HeightmapAndTextureCallbacksFollowMeasuredRulesAndWarnWhenUnmeasured()
        {
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            Stubs.Forget("UnityEngine.TerrainCallbacks.heightmapChanged");
            Stubs.Forget("UnityEngine.TerrainCallbacks.textureChanged");

            var events = new List<string>();
            TerrainCallbacks.HeightmapChangedCallback onHeight = (t, r, s) =>
                events.Add($"H:{(t == null ? "<null>" : t.name)}:{r.x},{r.y},{r.width},{r.height}:{(s ? "1" : "0")}");
            TerrainCallbacks.TextureChangedCallback onTex = (t, name, r, s) =>
                events.Add($"T:{(t == null ? "<null>" : t.name)}:{name}:{r.x},{r.y},{r.width},{r.height}:{(s ? "1" : "0")}");

            var td = new TerrainData { heightmapResolution = 33, alphamapResolution = 16 };
            td.terrainLayers = new[] { new TerrainLayer(), new TerrainLayer() };
            var goA = new GameObject("T_A");
            var tA = goA.AddComponent<Terrain>();
            tA.terrainData = td;
            var goD = new GameObject("T_Disabled");
            var tD = goD.AddComponent<Terrain>();
            tD.terrainData = td;
            tD.enabled = false;
            var goI = new GameObject("T_Inactive");
            var tI = goI.AddComponent<Terrain>();
            tI.terrainData = td;
            goI.SetActive(false);

            try
            {
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    TerrainCallbacks.heightmapChanged += onHeight;
                    TerrainCallbacks.textureChanged += onTex;
                    Assert.Empty(capture.Lines);

                    // Immediate SetHeights fires only for active & enabled Terrain while TerrainData.users stays unchanged.
                    Assert.Equal(3, td.users.Length);
                    td.SetHeights(4, 6, new float[3, 5]);
                    Assert.Equal(new[] { "H:T_A:4,6,5,3:1" }, events);
                    events.Clear();

                    // Delayed edit in patch (1,1) snaps to [16..33) on SyncHeightmap.
                    td.SetHeightsDelayLOD(20, 20, new float[2, 2]);
                    td.SyncHeightmap();
                    Assert.Equal(new[] { "H:T_A:20,20,2,2:0", "H:T_A:16,16,17,17:1" }, events);
                    events.Clear();

                    // Clean SyncHeightmap does not fire.
                    td.SyncHeightmap();
                    Assert.Empty(events);

                    // Disjoint delayed alphamap regions union exactly on SyncTexture.
                    td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(1, 2, 2, 2), true);
                    td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(8, 9, 2, 3), true);
                    td.SyncTexture(TerrainData.AlphamapTextureName);
                    Assert.Equal(new[]
                    {
                        "T:T_A:alphamap:1,2,2,2:0",
                        "T:T_A:alphamap:8,9,2,3:0",
                        "T:T_A:alphamap:1,2,9,10:1",
                    }, events);
                    events.Clear();

                    // Unknown texture names throw ArgumentException.
                    Assert.Throws<ArgumentException>(() => td.DirtyTextureRegion("nope", new RectInt(0, 0, 1, 1), false));
                    Assert.Throws<ArgumentException>(() => td.SyncTexture("nope"));
                    Assert.Empty(events);

                    TerrainCallbacks.heightmapChanged -= onHeight;
                    TerrainCallbacks.textureChanged -= onTex;
                }

                // Unmeasured release emits loud Stubs.Ignored on subscription and does not fire callbacks.
                capture.Lines.Clear();
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    TerrainCallbacks.heightmapChanged += onHeight;
                    TerrainCallbacks.textureChanged += onTex;
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEngine.TerrainCallbacks.heightmapChanged"));
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEngine.TerrainCallbacks.textureChanged"));

                    td.SetHeights(0, 0, new float[2, 2]);
                    td.SetAlphamaps(0, 0, new float[2, 2, 2]);
                    td.DirtyTextureRegion("nope", new RectInt(0, 0, 1, 1), false);
                    td.SyncTexture("nope");
                    Assert.Empty(events);

                    TerrainCallbacks.heightmapChanged -= onHeight;
                    TerrainCallbacks.textureChanged -= onTex;
                }
            }
            finally
            {
                TerrainCallbacks.heightmapChanged -= onHeight;
                TerrainCallbacks.textureChanged -= onTex;
                Debug.unityLogger.logHandler = prevHandler;
                Stubs.Forget("UnityEngine.TerrainCallbacks.heightmapChanged");
                Stubs.Forget("UnityEngine.TerrainCallbacks.textureChanged");
                Object.DestroyImmediate(goI);
                Object.DestroyImmediate(goD);
                Object.DestroyImmediate(goA);
                Object.DestroyImmediate(td);
            }
        }
    }
}
