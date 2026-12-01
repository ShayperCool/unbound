using System;
using System.Collections.Generic;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Terrain auto-connect (measured on Unity 6000.0.71f1: tests/projects/terrainautoconnect).
    /// Active tiles that allow auto-connect and share a grouping ID connect to adjacent tiles on
    /// the group's TerrainMap.CreateFromPlacement grid when a camera renders (or synchronously via
    /// TerrainUtility.AutoConnect()). Connectivity is dirtied by SetConnectivityDirty, tile
    /// enable/disable/destroy, and allowAutoConnect/groupingID changes (not same-value sets or
    /// transform moves); disabled tiles keep their own prior links because ClearConnectivity only
    /// clears activeTerrains. Unmeasured release families retain the prior lazy getter rebuild.
    /// </summary>
    public class TerrainAutoConnectTests
    {
        const float k_Size = 10f;

        static void Reconnect()
        {
            Terrain.SetConnectivityDirty();
            Terrain.ConnectTiles();
        }

        sealed class Tiles : IDisposable
        {
            readonly List<GameObject> m_Objects = new List<GameObject>();
            readonly Dictionary<float, TerrainData> m_Data = new Dictionary<float, TerrainData>();

            public Terrain Add(string name, float x, float z, int group = 0, bool autoConnect = true, float size = k_Size)
            {
                if (!m_Data.TryGetValue(size, out var data))
                {
                    data = new TerrainData { heightmapResolution = 33 };
                    data.size = new Vector3(size, 5f, size);
                    m_Data[size] = data;
                }
                var go = new GameObject(name);
                go.transform.position = new Vector3(x, 0f, z);
                m_Objects.Add(go);
                var terrain = go.AddComponent<Terrain>();
                terrain.groupingID = group;
                terrain.allowAutoConnect = autoConnect;
                terrain.terrainData = data;
                return terrain;
            }

            public void Dispose()
            {
                foreach (var go in m_Objects) if (go != null) Object.DestroyImmediate(go);
                foreach (var data in m_Data.Values) Object.DestroyImmediate(data);
                Terrain.SetConnectivityDirty();
            }
        }

        static void AssertLinks(Terrain tile, Terrain left, Terrain top, Terrain right, Terrain bottom)
        {
            Assert.Same(left, tile.leftNeighbor);
            Assert.Same(top, tile.topNeighbor);
            Assert.Same(right, tile.rightNeighbor);
            Assert.Same(bottom, tile.bottomNeighbor);
        }

        [Fact]
        public void AdjacentTilesOfOneGroupBecomeLeftAndRightNeighbours()
        {
            using var tiles = new Tiles();
            var west = tiles.Add("West", 0f, 0f, group: 3);
            var east = tiles.Add("East", k_Size, 0f, group: 3);
            Reconnect();
            AssertLinks(west, null, null, east, null);
            AssertLinks(east, west, null, null, null);
        }

        [Fact]
        public void AnotherGroupOrAutoConnectOffDoesNotConnect()
        {
            using var tiles = new Tiles();
            var centre = tiles.Add("Centre", 0f, 0f, group: 1);
            var sameGroup = tiles.Add("SameGroup", k_Size, 0f, group: 1);
            var otherGroup = tiles.Add("OtherGroup", -k_Size, 0f, group: 2);
            var optedOut = tiles.Add("OptedOut", 0f, k_Size, group: 1, autoConnect: false);
            Reconnect();
            // Positive control: the same-group tile does connect.
            Assert.Same(sameGroup, centre.rightNeighbor);
            Assert.Null(centre.leftNeighbor);
            Assert.Null(otherGroup.rightNeighbor);
            // Documented for the Manual's Reconnect (both tiles must have Auto Connect enabled),
            // applied to the runtime pass.
            Assert.Null(centre.topNeighbor);
            Assert.Null(optedOut.bottomNeighbor);
        }

        [Fact]
        public void TilesThatAreNotAdjacentDoNotConnect()
        {
            using var tiles = new Tiles();
            var origin = tiles.Add("Origin", 0f, 0f);
            var touching = tiles.Add("Touching", 0f, k_Size);
            var gap = tiles.Add("Gap", 2f * k_Size + 1f, 0f);
            var diagonal = tiles.Add("Diagonal", -k_Size, -k_Size);
            var shifted = tiles.Add("Shifted", -k_Size, k_Size * 0.5f + k_Size);
            Reconnect();
            // Positive control: the tile one step along +Z is the top neighbour.
            Assert.Same(touching, origin.topNeighbor);
            Assert.Same(origin, touching.bottomNeighbor);
            // A gap, a diagonal and a half-tile offset round to tiles that are not adjacent.
            Assert.Null(origin.rightNeighbor);
            Assert.Null(gap.leftNeighbor);
            Assert.Null(origin.leftNeighbor);
            Assert.Null(origin.bottomNeighbor);
            Assert.Null(diagonal.rightNeighbor);
            Assert.Null(diagonal.topNeighbor);
            Assert.Null(shifted.rightNeighbor);
            Assert.Null(touching.leftNeighbor);
        }

        [Fact]
        public void TilesConnectWhereTheirPositionsRoundToWhateverTheirSize()
        {
            // The group's grid is the first tile's: a larger tile one grid step over is a neighbour.
            using var tiles = new Tiles();
            var small = tiles.Add("Small", 0f, 0f);
            var large = tiles.Add("Large", k_Size, 0f, size: 2f * k_Size);
            var match = tiles.Add("Match", -k_Size, 0f);
            Reconnect();
            Assert.Same(match, small.leftNeighbor);
            Assert.Same(large, small.rightNeighbor);
            Assert.Same(small, large.leftNeighbor);
        }

        [Fact]
        public void TwoByTwoGridConnectsEveryEdge()
        {
            using var tiles = new Tiles();
            var southWest = tiles.Add("SW", 0f, 0f);
            var southEast = tiles.Add("SE", k_Size, 0f);
            var northWest = tiles.Add("NW", 0f, k_Size);
            var northEast = tiles.Add("NE", k_Size, k_Size);
            Reconnect();
            AssertLinks(southWest, null, northWest, southEast, null);
            AssertLinks(southEast, southWest, northEast, null, null);
            AssertLinks(northWest, null, null, northEast, southWest);
            AssertLinks(northEast, northWest, null, null, southEast);
        }

        [Fact]
        public void SetNeighborsSetsOnlyTheTileItIsCalledOn()
        {
            // Documented: "it isn't enough to call this function on one Terrain".
            using var tiles = new Tiles();
            var a = tiles.Add("A", 0f, 0f, autoConnect: false);
            var b = tiles.Add("B", 5f * k_Size, 0f, autoConnect: false);
            a.SetNeighbors(null, null, b, null);
            Assert.Same(b, a.rightNeighbor);
            Assert.Null(b.leftNeighbor);
        }

        [Fact]
        public void SetNeighborsAndAutoConnect()
        {
            // Measured on Unity 6000.0.71f1 (tests/projects/terrainautoconnect): SetNeighbors wins
            // until connectivity is marked dirty and rebuilt; the pass reassigns auto-connect tiles
            // and leaves manual links on tiles with allowAutoConnect == false alone.
            using var tiles = new Tiles();
            var west = tiles.Add("West", 0f, 0f);
            var east = tiles.Add("East", k_Size, 0f);
            var manual = tiles.Add("Manual", 0f, 5f * k_Size, autoConnect: false);
            Reconnect();
            west.SetNeighbors(manual, null, null, null);
            manual.SetNeighbors(null, null, east, null);
            Assert.Same(manual, west.leftNeighbor);
            Assert.Null(west.rightNeighbor);
            Assert.Same(west, east.leftNeighbor);

            // Without marking dirty, a render/ConnectTiles pass does not overwrite manual links.
            Terrain.ConnectTiles();
            Assert.Same(manual, west.leftNeighbor);

            Reconnect();
            AssertLinks(west, null, null, east, null);
            AssertLinks(east, west, null, null, null);
            AssertLinks(manual, null, null, east, null);
        }

        [Fact]
        public void MeasuredDeferredTimingPropertyDirtyAndDisabledLinkRetention()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            using var tiles = new Tiles();
            var west = tiles.Add("West", 0f, 0f);
            var east = tiles.Add("East", k_Size, 0f);
            var manual = tiles.Add("Manual", 0f, 5f * k_Size, autoConnect: false);

            // Reading neighbor getters or calling SetNeighbors while dirty does not trigger
            // ConnectTiles eagerly on 6000.0; the next Cull/ConnectTiles pass overwrites auto-connect links.
            AssertLinks(west, null, null, null, null);
            Terrain.SetConnectivityDirty();
            west.SetNeighbors(manual, null, null, null);
            Assert.Same(manual, west.leftNeighbor);
            Assert.Null(east.leftNeighbor);

            // Triggering SRP Culling.Cull runs ConnectTiles() on 6000.0 (measured: terrainautoconnect srp.*).
            var camGo = new GameObject("CullCam");
            var cam = camGo.AddComponent<Camera>();
            try
            {
                Assert.True(cam.TryGetCullingParameters(out var cullParams));
                var cullPtr = Unbound.Runtime.Culling.Cull(ref cullParams);
                Unbound.Runtime.Culling.EndFrame();
                Assert.NotEqual(IntPtr.Zero, cullPtr);
            }
            finally { Object.DestroyImmediate(camGo); }
            Assert.Null(west.leftNeighbor);
            Assert.Same(east, west.rightNeighbor);
            Assert.Same(west, east.leftNeighbor);

            // Same-value property sets do not mark connectivity dirty.
            west.SetNeighbors(manual, null, null, null);
            west.allowAutoConnect = true;
            west.groupingID = 0;
            Terrain.ConnectTiles();
            Assert.Same(manual, west.leftNeighbor);

            // Changing allowAutoConnect marks connectivity dirty; opted-out tile retains its prior link
            // while west's manual link is cleared because west still allows auto-connect.
            east.allowAutoConnect = false;
            Assert.Same(manual, west.leftNeighbor);
            Terrain.ConnectTiles();
            Assert.Null(west.leftNeighbor);
            Assert.Null(west.rightNeighbor);
            Assert.Same(west, east.leftNeighbor);

            // Re-enabling allowAutoConnect reconnects on next pass; changing groupingID disconnects both.
            east.allowAutoConnect = true;
            Terrain.ConnectTiles();
            Assert.Same(east, west.rightNeighbor);
            east.groupingID = 7;
            Terrain.ConnectTiles();
            Assert.Null(west.rightNeighbor);
            Assert.Null(east.leftNeighbor);
            east.groupingID = 0;
            Terrain.ConnectTiles();
            Assert.Same(east, west.rightNeighbor);

            // Disabling a tile drops active neighbor's link on next pass while disabled tile retains its own.
            east.enabled = false;
            Assert.Same(east, west.rightNeighbor);
            Terrain.ConnectTiles();
            Assert.Null(west.rightNeighbor);
            Assert.Same(west, east.leftNeighbor);

            east.enabled = true;
            Terrain.ConnectTiles();
            Assert.Same(east, west.rightNeighbor);

            east.gameObject.SetActive(false);
            Terrain.ConnectTiles();
            Assert.Null(west.rightNeighbor);
            Assert.Same(west, east.leftNeighbor);

            east.gameObject.SetActive(true);
            Terrain.ConnectTiles();
            Object.DestroyImmediate(west.gameObject);
            Assert.Null(east.leftNeighbor);
        }

        [Fact]
        public void UnmeasuredReleaseRetainsLazyRebuildAndEagerDisableClear()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            using var tiles = new Tiles();
            var west = tiles.Add("West", 0f, 0f);
            var east = tiles.Add("East", k_Size, 0f);
            Assert.Same(east, west.rightNeighbor);

            east.enabled = false;
            Assert.Null(west.rightNeighbor);
            AssertLinks(east, null, null, null, null);

            east.enabled = true;
            Assert.Same(east, west.rightNeighbor);
            Assert.Same(west, east.leftNeighbor);

            east.gameObject.SetActive(false);
            Assert.Null(west.rightNeighbor);

            east.gameObject.SetActive(true);
            Object.DestroyImmediate(west.gameObject);
            Assert.Null(east.leftNeighbor);
        }

        sealed class WarningCapture : ILogHandler
        {
            readonly ILogHandler m_Next;
            public readonly List<string> Warnings = new List<string>();

            public WarningCapture(ILogHandler next) => m_Next = next;

            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning) Warnings.Add(args == null || args.Length == 0 ? format : string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args));
                m_Next.LogFormat(logType, context, format, args);
            }

            public void LogException(Exception exception, Object context) => m_Next.LogException(exception, context);
        }

        [Fact]
        public void ATileTwoTerrainsShareKeepsTheFirstSilently()
        {
            using var tiles = new Tiles();
            var origin = tiles.Add("Origin", 0f, 0f);
            var first = tiles.Add("First", k_Size, 0f);
            var second = tiles.Add("Second", k_Size, 0f);
            var below = tiles.Add("Below", 0f, -k_Size);
            var logger = Debug.unityLogger;
            var handler = logger.logHandler;
            var capture = new WarningCapture(handler);
            logger.logHandler = capture;
            try
            {
                Reconnect();
                Assert.Same(below, origin.bottomNeighbor);
                Assert.Same(first, origin.rightNeighbor);
                Assert.Null(second.leftNeighbor);
            }
            finally
            {
                logger.logHandler = handler;
            }
            Assert.Empty(capture.Warnings);
        }
    }
}
