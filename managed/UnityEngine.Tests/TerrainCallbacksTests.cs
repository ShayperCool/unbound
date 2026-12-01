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

                    // Far-edge (32,32), shared border (16,20), and xMax=16 patch alignment match Unity 6000.0.
                    td.SetHeightsDelayLOD(32, 32, new float[1, 1]);
                    td.SyncHeightmap();
                    Assert.Equal(new[] { "H:T_A:32,32,1,1:0", "H:T_A:16,16,17,17:1" }, events);
                    events.Clear();

                    td.SetHeightsDelayLOD(16, 20, new float[2, 1]);
                    td.SyncHeightmap();
                    Assert.Equal(new[] { "H:T_A:16,20,1,2:0", "H:T_A:0,16,33,17:1" }, events);
                    events.Clear();

                    td.SetHeightsDelayLOD(14, 14, new float[2, 2]);
                    td.SyncHeightmap();
                    Assert.Equal(new[] { "H:T_A:14,14,2,2:0", "H:T_A:0,0,33,33:1" }, events);
                    events.Clear();

                    // Mixed delayed + immediate heightmap edit preserves pending delayed patch.
                    td.SetHeightsDelayLOD(20, 20, new float[2, 2]);
                    td.SetHeights(1, 1, new float[2, 2]);
                    td.SyncHeightmap();
                    Assert.Equal(new[] { "H:T_A:20,20,2,2:0", "H:T_A:1,1,2,2:1", "H:T_A:16,16,17,17:1" }, events);
                    events.Clear();

                    // Clean SyncHeightmap does not fire.
                    td.SyncHeightmap();
                    Assert.Empty(events);

                    // Disjoint delayed alphamap regions union on SyncTexture and on immediate DirtyTextureRegion.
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

                    td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(1, 2, 2, 2), true);
                    td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(8, 9, 2, 3), false);
                    td.SyncTexture(TerrainData.AlphamapTextureName);
                    Assert.Equal(new[]
                    {
                        "T:T_A:alphamap:1,2,2,2:0",
                        "T:T_A:alphamap:1,2,9,10:1",
                    }, events);
                    events.Clear();

                    // Mixed delayed + immediate DirtyTextureRegion("holes") unions and syncs patch-aligned.
                    td.DirtyTextureRegion(TerrainData.HolesTextureName, new RectInt(20, 20, 2, 2), true);
                    td.DirtyTextureRegion(TerrainData.HolesTextureName, new RectInt(1, 1, 2, 2), false);
                    td.SyncTexture(TerrainData.HolesTextureName);
                    Assert.Equal(new[]
                    {
                        "T:T_A:holes:20,20,2,2:0",
                        "T:T_A:holes:0,0,32,32:1",
                    }, events);
                    events.Clear();

                    // Managed validation matches Unity TerrainData.GPUCopy.cs.
                    Assert.Throws<ArgumentOutOfRangeException>(() => td.DirtyHeightmapRegion(new RectInt(-1, 0, 2, 2), TerrainHeightmapSyncControl.HeightAndLod));
                    Assert.Throws<ArgumentOutOfRangeException>(() => td.DirtyHeightmapRegion(new RectInt(0, 0, 0, 2), TerrainHeightmapSyncControl.HeightAndLod));
                    Assert.Throws<ArgumentNullException>(() => td.DirtyTextureRegion(null, new RectInt(0, 0, 1, 1), false));
                    Assert.Throws<ArgumentNullException>(() => td.DirtyTextureRegion("", new RectInt(0, 0, 1, 1), false));
                    Assert.Throws<ArgumentOutOfRangeException>(() => td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(0, 0, 0, 1), false));
                    Assert.Throws<ArgumentNullException>(() => td.SyncTexture(null));
                    Assert.Throws<ArgumentNullException>(() => td.SyncTexture(""));
                    Assert.Throws<ArgumentException>(() => td.DirtyTextureRegion("nope", new RectInt(0, 0, 1, 1), false));
                    Assert.Throws<ArgumentException>(() => td.SyncTexture("nope"));
                    Assert.Empty(events);

                    // Patches are touched before SetHeightsDelayLOD invokes heightmapChanged.
                    float observedMax = -1f, observedErr = -1f;
                    TerrainCallbacks.HeightmapChangedCallback onPatchCheck = (t, r, s) =>
                    {
                        observedMax = t.terrainData.GetPatchMinMaxHeights()[0].max;
                        observedErr = t.terrainData.GetMaximumHeightError()[0];
                    };
                    TerrainCallbacks.heightmapChanged += onPatchCheck;
                    try { td.SetHeightsDelayLOD(5, 5, new float[,] { { 0.9f } }); }
                    finally { TerrainCallbacks.heightmapChanged -= onPatchCheck; }
                    Assert.True(observedMax > 0.85f);
                    Assert.True(float.IsPositiveInfinity(observedErr));
                    td.SyncHeightmap();
                    events.Clear();

                    // Destroying a sibling Terrain during callback dispatch must not throw MissingReferenceException.
                    var goB = new GameObject("T_B");
                    var tB = goB.AddComponent<Terrain>();
                    tB.terrainData = td;
                    TerrainCallbacks.HeightmapChangedCallback onDestroySibling = (t, r, s) =>
                    {
                        if (t == tA && tB != null) Object.DestroyImmediate(goB);
                    };
                    TerrainCallbacks.heightmapChanged += onDestroySibling;
                    try { td.SetHeights(0, 0, new float[1, 1]); }
                    finally
                    {
                        TerrainCallbacks.heightmapChanged -= onDestroySibling;
                        if (goB != null) Object.DestroyImmediate(goB);
                    }
                    Assert.Equal(new[] { "H:T_A:0,0,1,1:1" }, events);
                    events.Clear();

                    // Re-entrant immediate SetHeights/SetHoles inside a delayed callback must run synched=true
                    // and bump m_LodVersion without being polluted by the outer delayed call.
                    bool reenteredHeight = false;
                    TerrainCallbacks.HeightmapChangedCallback onReentrantHeight = (t, r, s) =>
                    {
                        if (!s && !reenteredHeight)
                        {
                            reenteredHeight = true;
                            int lodInner = td.m_LodVersion;
                            td.SetHeights(1, 1, new float[,] { { 0.5f } });
                            Assert.Equal(lodInner + 1, td.m_LodVersion);
                        }
                    };
                    TerrainCallbacks.heightmapChanged += onReentrantHeight;
                    try { td.SetHeightsDelayLOD(20, 20, new float[,] { { 0.9f } }); }
                    finally { TerrainCallbacks.heightmapChanged -= onReentrantHeight; }
                    Assert.Equal(new[] { "H:T_A:20,20,1,1:0", "H:T_A:1,1,1,1:1" }, events);
                    events.Clear();
                    td.SyncHeightmap();
                    Assert.Equal(new[] { "H:T_A:16,16,17,17:1" }, events);
                    events.Clear();

                    bool reenteredHoles = false;
                    TerrainCallbacks.TextureChangedCallback onReentrantHoles = (t, name, r, s) =>
                    {
                        if (!s && !reenteredHoles && name == TerrainData.HolesTextureName)
                        {
                            reenteredHoles = true;
                            int lodInner = td.m_LodVersion;
                            td.SetHoles(1, 1, new bool[,] { { false } });
                            Assert.Equal(lodInner + 1, td.m_LodVersion);
                        }
                    };
                    TerrainCallbacks.textureChanged += onReentrantHoles;
                    try { td.SetHolesDelayLOD(20, 20, new bool[,] { { false } }); }
                    finally { TerrainCallbacks.textureChanged -= onReentrantHoles; }
                    Assert.Equal(new[] { "T:T_A:holes:20,20,1,1:0", "T:T_A:holes:1,1,1,1:1" }, events);
                    events.Clear();
                    td.SyncTexture(TerrainData.HolesTextureName);
                    Assert.Equal(new[] { "T:T_A:holes:16,16,16,16:1" }, events);
                    events.Clear();

                    TerrainCallbacks.heightmapChanged -= onHeight;
                    TerrainCallbacks.textureChanged -= onTex;
                }

                // Unmeasured release emits loud Stubs.Ignored on subscription, suppresses callbacks,
                // and preserves pre-change TerrainData dirty/LOD behavior.
                capture.Lines.Clear();
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    TerrainCallbacks.heightmapChanged += onHeight;
                    TerrainCallbacks.textureChanged += onTex;
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEngine.TerrainCallbacks.heightmapChanged"));
                    Assert.Contains(capture.Lines, l => l.Contains("UnityEngine.TerrainCallbacks.textureChanged"));

                    int lodBefore = td.m_LodVersion;
                    td.DirtyHeightmapRegion(new RectInt(0, 0, 2, 2), TerrainHeightmapSyncControl.None);
                    Assert.Equal(lodBefore + 1, td.m_LodVersion);
                    td.DirtyHeightmapRegion(new RectInt(0, 0, 2, 2), TerrainHeightmapSyncControl.HeightOnly);
                    Assert.Equal(lodBefore + 2, td.m_LodVersion);
                    td.SetHolesDelayLOD(0, 0, new bool[2, 2]);
                    Assert.Equal(lodBefore + 3, td.m_LodVersion);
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
