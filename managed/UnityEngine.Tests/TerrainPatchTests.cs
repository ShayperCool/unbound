using System.Linq;
using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Experimental.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The heightmap's patch quadtree and its level of detail (tests/projects/terrainlod).</summary>
    public class TerrainPatchTests : IDisposable
    {
        readonly List<Object> m_Objects = new List<Object>();

        public void Dispose()
        {
            foreach (var o in m_Objects) Object.DestroyImmediate(o);
        }

        /// <summary>Every edge mask tiles the patch's 16 × 16 cells once, clockwise from above, and
        /// uses no odd vertex of an edge next to a coarser node.</summary>
        [Fact]
        public void EveryEdgeMaskTilesThePatch()
        {
            for (int mask = 0; mask < 16; mask++)
            {
                var indices = TerrainRenderer.PatchIndices(mask);
                Assert.Equal(0, indices.Length % 3);
                double area = 0;
                for (int t = 0; t < indices.Length; t += 3)
                {
                    int a = indices[t], b = indices[t + 1], c = indices[t + 2];
                    double cross = (b % 17 - a % 17) * (c / 17 - a / 17) - (c % 17 - a % 17) * (b / 17 - a / 17);
                    Assert.True(cross < 0, $"mask {mask}: triangle {t / 3} is flat or turned");
                    area -= cross / 2;
                }
                Assert.Equal(256, area);
                foreach (var v in indices)
                {
                    int x = v % 17, z = v / 17;
                    if ((mask & 1) == 0 && x == 0) Assert.Equal(0, z & 1);
                    if ((mask & 2) == 0 && x == 16) Assert.Equal(0, z & 1);
                    if ((mask & 4) == 0 && z == 16) Assert.Equal(0, x & 1);
                    if ((mask & 8) == 0 && z == 0) Assert.Equal(0, x & 1);
                }
            }
        }

        (Terrain, TerrainData) Bumpy(int resolution, float amplitude, float placeX = 0f)
        {
            var data = new TerrainData { heightmapResolution = resolution };
            m_Objects.Add(data);
            data.size = new Vector3(256f, 40f, 256f);
            var heights = new float[resolution, resolution];
            for (int y = 0; y < resolution; y++)
                for (int x = 0; x < resolution; x++)
                    heights[y, x] = 0.5f + amplitude * Mathf.Sin(x * 0.37f) * Mathf.Cos(y * 0.29f);
            data.SetHeights(0, 0, heights);
            var go = new GameObject("patches");
            m_Objects.Add(go);
            go.transform.position = new Vector3(placeX, 0f, 0f);
            go.SetActive(false);
            var terrain = go.AddComponent<Terrain>();
            terrain.allowAutoConnect = false;
            terrain.terrainData = data;
            go.SetActive(true);
            return (terrain, data);
        }

        /// <summary>The bounds follow every change of the heights, of the size and of the
        /// resolution (the height range is kept between changes).</summary>
        [Fact]
        public void BoundsFollowTheHeights()
        {
            var (_, data) = Bumpy(33, 0f);
            Assert.Equal(20f, data.bounds.center.y, 2);
            Assert.Equal(0f, data.bounds.size.y, 2);
            data.SetHeights(0, 0, new float[,] { { 1f } });
            Assert.Equal(20f, data.bounds.size.y, 2);
            Assert.Equal(30f, data.bounds.center.y, 2);
            data.size = new Vector3(256f, 80f, 256f);
            Assert.Equal(40f, data.bounds.size.y, 2);
            data.heightmapResolution = 65;
            Assert.Equal(0f, data.bounds.size.y, 2);
        }

        static List<(int Level, int X, int Z)> DrawnNodes(TerrainRenderer.PatchTree tree)
        {
            var drawn = new List<(int, int, int)>();
            for (int level = 0; level <= tree.Levels; level++)
            {
                int side = tree.Side(level);
                for (int i = 0; i < side * side; i++)
                    if (tree.State[level][i] == TerrainRenderer.Drawn) drawn.Add((level, i % side, i / side));
            }
            return drawn;
        }

        /// <summary>The level-of-detail overrides replace the patches' errors and height ranges, in
        /// the getters' order and in heights of 0 to 1; a new override rebuilds the patches.</summary>
        [Fact]
        public void OverridesReplaceThePatchErrorsAndRanges()
        {
            var (terrain, data) = Bumpy(129, 0.3f);
            var before = terrain.Renderer.PatchesOf(data);
            int count = data.GetMaximumHeightError().Length;
            Assert.Equal(1 + 4 + 16 + 64, count);
            data.OverrideMaximumHeightError(Enumerable.Range(0, count).Select(i => 0.001f * i).ToArray());
            var tree = terrain.Renderer.PatchesOf(data);
            Assert.NotSame(before, tree);
            float height = data.size.y;
            // Level 0 holds the first 64 values, the root (level 3) the last.
            Assert.Equal(0.001f * 5 * height, tree.Error[0][5], 4);
            Assert.Equal(0.001f * (count - 1) * height, tree.Error[3][0], 4);

            data.OverrideMinMaxPatchHeights(Enumerable.Range(0, count).Select(i => new PatchExtents { min = 0.1f, max = 0.2f + 0.001f * i }).ToArray());
            var ranged = terrain.Renderer.PatchesOf(data);
            Assert.NotSame(tree, ranged);
            Assert.Equal(0.1f * height, ranged.Bounds[0][5].min.y, 4);
            Assert.Equal((0.2f + 0.001f * 5) * height, ranged.Bounds[0][5].max.y, 4);
            Assert.Equal(0.001f * 5 * height, ranged.Error[0][5], 4);
            Assert.Same(ranged, terrain.Renderer.PatchesOf(data));
        }

        /// <summary>A flat heightmap has no error: one root patch at any distance.</summary>
        [Fact]
        public void AFlatTerrainDrawsItsRoot()
        {
            var (terrain, data) = Bumpy(129, 0f);
            var tree = terrain.Renderer.PatchesOf(data);
            Assert.Equal(3, tree.Levels);
            TerrainRenderer.UpdateLod(terrain, tree, new Vector3(128f, 30f, -10f), Matrix4x4.identity, false, 500f);
            Assert.Equal(new[] { (3, 0, 0) }, DrawnNodes(tree));
        }

        /// <summary>Drawn nodes cover the terrain once, neighbours differ by one level at most, and
        /// heightmapMaximumLOD keeps the finest drawn level at its value.</summary>
        [Theory]
        [InlineData(0)]
        [InlineData(1)]
        public void DrawnNodesCoverTheTerrainAndMeetGently(int maximumLOD)
        {
            var (terrain, data) = Bumpy(257, 0.3f);
            terrain.heightmapPixelError = 3f;
            terrain.heightmapMaximumLOD = maximumLOD;
            var tree = terrain.Renderer.PatchesOf(data);
            var camera = new Vector3(20f, 25f, 20f);
            var frustum = Matrix4x4.Perspective(60f, 16f / 9f, 0.3f, 2000f) * View(camera, new Vector3(200f, 0f, 200f));
            TerrainRenderer.UpdateLod(terrain, tree, camera, frustum, false, 8f);
            var drawn = DrawnNodes(tree);
            var cover = new int[256 / 16, 256 / 16];
            foreach (var (level, x, z) in drawn)
            {
                Assert.True(level >= maximumLOD);
                int span = 1 << level;
                for (int zz = z * span; zz < (z + 1) * span; zz++)
                    for (int xx = x * span; xx < (x + 1) * span; xx++)
                        cover[zz, xx]++;
                // A neighbour drawn two levels coarser would leave a crack.
                int mask = TerrainRenderer.EdgeMask(tree, level, x, z);
                for (int d = 0; d < 4; d++)
                {
                    if ((mask & (1 << d)) != 0) continue;
                    int nx = x + (d == 0 ? -1 : d == 1 ? 1 : 0), nz = z + (d == 2 ? 1 : d == 3 ? -1 : 0);
                    int px = nx / 2, pz = nz / 2, side = tree.Side(level + 1);
                    Assert.Equal(TerrainRenderer.Drawn, tree.State[level + 1][pz * side + px]);
                }
            }
            foreach (var c in cover) Assert.Equal(1, c);
            Assert.Contains(drawn, n => n.Level == maximumLOD);
            Assert.Contains(drawn, n => n.Level > maximumLOD + 1);
        }

        /// <summary>heightmapMaximumLOD and heightmapMinimumLODSimplification keep their sum within
        /// the heightmap's levels (11 without terrain data), and neither goes below zero.</summary>
        [Fact]
        public void TheLodSettingsStayWithinTheLevels()
        {
            var (terrain, _) = Bumpy(257, 0.3f);
            terrain.heightmapMaximumLOD = 3;
            terrain.heightmapMinimumLODSimplification = 2;
            Assert.Equal(3, terrain.heightmapMaximumLOD);
            Assert.Equal(1, terrain.heightmapMinimumLODSimplification);
            terrain.heightmapMaximumLOD = 9;
            Assert.Equal(3, terrain.heightmapMaximumLOD);
            terrain.heightmapMaximumLOD = -2;
            Assert.Equal(0, terrain.heightmapMaximumLOD);
            terrain.heightmapMinimumLODSimplification = 7;
            Assert.Equal(4, terrain.heightmapMinimumLODSimplification);
            terrain.heightmapMinimumLODSimplification = -1;
            Assert.Equal(0, terrain.heightmapMinimumLODSimplification);

            var go = new GameObject("no data");
            m_Objects.Add(go);
            var bare = go.AddComponent<Terrain>();
            bare.heightmapMaximumLOD = 20;
            Assert.Equal(11, bare.heightmapMaximumLOD);
            bare.heightmapMinimumLODSimplification = 5;
            Assert.Equal(0, bare.heightmapMinimumLODSimplification);
        }

        /// <summary>The drawn level per finest patch of a tile.</summary>
        static int[,] LevelGrid(TerrainRenderer.PatchTree tree)
        {
            int side = tree.Side(0);
            var grid = new int[side, side];
            foreach (var (level, x, z) in DrawnNodes(tree))
                for (int zz = z << level; zz < (z + 1) << level; zz++)
                    for (int xx = x << level; xx < (x + 1) << level; xx++)
                        grid[zz, xx] = level;
            return grid;
        }

        /// <summary>A camera's world-to-camera matrix: Unity's camera space looks down -z.</summary>
        static Matrix4x4 View(Vector3 position, Vector3 target) => Matrix4x4.Scale(new Vector3(1f, 1f, -1f)) * Matrix4x4.LookAt(position, target, Vector3.up).inverse;

        static FrameBuilder.CameraContext Looking(Vector3 position, Vector3 target, bool orthographic = false)
        {
            var view = View(position, target);
            var projection = orthographic ? Matrix4x4.Ortho(-200f, 200f, -112.5f, 112.5f, 0.3f, 2000f) : Matrix4x4.Perspective(60f, 16f / 9f, 0.3f, 2000f);
            return new FrameBuilder.CameraContext { Position = position, View = view, Projection = projection, Viewport = new Rect(0f, 0f, 480f, 270f), Orthographic = orthographic };
        }

        /// <summary>Connected tiles meet like nodes of one tree: across the seam drawn patches differ
        /// by one level at most and the finer side follows the coarser one's edge. Unconnected,
        /// a flat tile beside a bumpy one keeps its root.</summary>
        [Theory]
        [InlineData(true)]
        [InlineData(false)]
        public void ConnectedTilesMeetAcrossTheSeam(bool connected)
        {
            var (west, westData) = Bumpy(257, 0.3f);
            var (east, eastData) = Bumpy(257, 0f, 256f);
            if (connected)
            {
                west.SetNeighbors(null, null, east, null);
                east.SetNeighbors(west, null, null, null);
            }
            west.heightmapPixelError = east.heightmapPixelError = 2f;
            var camera = Looking(new Vector3(250f, 12f, 128f), new Vector3(150f, 0f, 128f));
            TerrainRenderer.UpdateGroupLod(west, camera, camera.Projection * camera.View, 270f);
            if (!connected) TerrainRenderer.UpdateGroupLod(east, camera, camera.Projection * camera.View, 270f);
            var westTree = west.Renderer.PatchesOf(westData);
            var eastTree = east.Renderer.PatchesOf(eastData);
            var westLevels = LevelGrid(westTree);
            var eastLevels = LevelGrid(eastTree);
            int side = westTree.Side(0), widest = 0;
            for (int z = 0; z < side; z++)
            {
                int fine = westLevels[z, side - 1], coarse = eastLevels[z, 0];
                widest = Math.Max(widest, Math.Abs(fine - coarse));
                if (!connected) continue;
                // The bumpy side's edge folds exactly where the flat side is coarser.
                int x = (side - 1) >> fine, nodeZ = z >> fine;
                bool whole = (TerrainRenderer.EdgeMask(westTree, fine, x, nodeZ) & 2) != 0;
                Assert.Equal(coarse <= fine, whole);
            }
            if (connected) Assert.Equal(1, widest);
            else
            {
                Assert.Equal(new[] { (4, 0, 0) }, DrawnNodes(eastTree));
                Assert.True(widest >= 2);
            }
        }

        /// <summary>Orthographic, a node is drawn whole when the pixel error exceeds its error × the
        /// viewport's height / (2 × the orthographic size), wherever the camera is; seen in
        /// perspective from afar the same tree keeps its root.</summary>
        [Fact]
        public void OrthographicLevelsFollowTheScaleNotTheDistance()
        {
            var (terrain, data) = Bumpy(129, 0.3f);
            terrain.heightmapPixelError = 4f;
            var tree = terrain.Renderer.PatchesOf(data);
            float rootError = tree.Error[tree.Levels][0];
            var top = Matrix4x4.Ortho(-200f, 200f, -200f, 200f, 0.3f, 5000f) * View(new Vector3(128f, 3000f, 128f), new Vector3(128f, 0f, 128.001f));
            TerrainRenderer.UpdateLod(terrain, tree, new Vector3(128f, 3000f, 128f), top, true, 2f / rootError);
            Assert.Equal(new[] { (tree.Levels, 0, 0) }, DrawnNodes(tree));
            TerrainRenderer.UpdateLod(terrain, tree, new Vector3(128f, 3000f, 128f), top, true, 8f / rootError);
            Assert.DoesNotContain(DrawnNodes(tree), n => n.Level == tree.Levels);
            // Perspective, the same factor and place draws the root: the distance hides the error.
            TerrainRenderer.UpdateLod(terrain, tree, new Vector3(128f, 3000f, 128f), top, false, 8f / rootError);
            Assert.Equal(new[] { (tree.Levels, 0, 0) }, DrawnNodes(tree));
        }

        /// <summary>A node outside the view is drawn whole however large its error.</summary>
        [Fact]
        public void NodesOutsideTheViewAreDrawnWhole()
        {
            var (terrain, data) = Bumpy(129, 0.3f);
            terrain.heightmapPixelError = 1f;
            var tree = terrain.Renderer.PatchesOf(data);
            var camera = new Vector3(64f, 20f, -5f);
            var away = Matrix4x4.Perspective(60f, 16f / 9f, 0.3f, 2000f) * View(camera, camera + new Vector3(0f, 0f, -1f));
            TerrainRenderer.UpdateLod(terrain, tree, camera, away, false, 1000f);
            Assert.Equal(new[] { (tree.Levels, 0, 0) }, DrawnNodes(tree));
            var toward = Matrix4x4.Perspective(60f, 16f / 9f, 0.3f, 2000f) * View(camera, camera + new Vector3(0f, 0f, 1f));
            TerrainRenderer.UpdateLod(terrain, tree, camera, toward, false, 1000f);
            Assert.Contains(DrawnNodes(tree), n => n.Level == 0);
        }

        /// <summary>A patch takes the base map from the base map distance on, measured to its bounds'
        /// nearest point; orthographic views and templates without a base map never do.</summary>
        [Fact]
        public void PatchesPastTheBaseMapDistanceTakeTheBaseMap()
        {
            var bounds = new Bounds(new Vector3(100f, 0f, 0f), new Vector3(40f, 10f, 40f));
            var camera = Vector3.zero;
            float limit = TerrainRenderer.SqrBaseMapDistance(false, true, 90f);
            // The centre lies past 90 but the near face (x = 80) does not.
            Assert.True(TerrainRenderer.DrawsSplats(bounds, camera, limit));
            Assert.False(TerrainRenderer.DrawsSplats(bounds, camera, TerrainRenderer.SqrBaseMapDistance(false, true, 80f)));
            // At distance zero even a patch around the camera takes the base map.
            Assert.False(TerrainRenderer.DrawsSplats(new Bounds(camera, Vector3.one), camera, TerrainRenderer.SqrBaseMapDistance(false, true, 0f)));
            Assert.True(TerrainRenderer.DrawsSplats(bounds, camera, TerrainRenderer.SqrBaseMapDistance(true, true, 0f)));
            Assert.True(TerrainRenderer.DrawsSplats(bounds, camera, TerrainRenderer.SqrBaseMapDistance(false, false, 0f)));
        }

        /// <summary>A base map generation pass's "Size" tag scales the base map resolution.</summary>
        [Theory]
        [InlineData("1", 1f)]
        [InlineData("1/4", 0.25f)]
        [InlineData("0.5", 0.5f)]
        [InlineData("", 1f)]
        [InlineData("1/0", 1f)]
        [InlineData("half", 1f)]
        public void TheSizeTagScalesTheBaseMap(string tag, float expected) => Assert.Equal(expected, TerrainRenderer.SizeOf(tag));

        /// <summary>A base map's "Format" tag names a render texture format (URP's) or a texture
        /// format (the built-in shaders'); the maps are linear.</summary>
        [Theory]
        [InlineData("RGBA32", GraphicsFormat.R8G8B8A8_UNorm)]
        [InlineData("ARGB32", GraphicsFormat.R8G8B8A8_UNorm)]
        [InlineData("R8", GraphicsFormat.R8_UNorm)]
        [InlineData("A2R10G10B10", GraphicsFormat.None)]
        [InlineData("7", GraphicsFormat.None)]
        [InlineData("", GraphicsFormat.None)]
        public void TheFormatTagNamesALinearFormat(string tag, GraphicsFormat expected) => Assert.Equal(expected, TerrainRenderer.BaseMapFormat(tag));

        /// <summary>GetMaximumHeightError and GetPatchMinMaxHeights list every patch level by level
        /// from the finest, row by row, in heights of 0 to 1: the finest patches have no error, a
        /// parent's range spans its children's, and a peak in one corner shows in that corner's
        /// patches only.</summary>
        [Fact]
        public void PatchErrorsAndRangesListEveryLevelFromTheFinest()
        {
            var data = new TerrainData { heightmapResolution = 65 };
            m_Objects.Add(data);
            var heights = new float[65, 65];
            heights[60, 3] = 0.5f; // a peak at x = 3, z = 60: the finest patch (0, 3)
            data.SetHeights(0, 0, heights);
            var errors = data.GetMaximumHeightError();
            var extents = data.GetPatchMinMaxHeights();
            Assert.Equal(16 + 4 + 1, errors.Length);
            Assert.Equal(errors.Length, extents.Length);
            for (int i = 0; i < 16; i++) Assert.Equal(0f, errors[i]);
            for (int i = 0; i < 16; i++) Assert.Equal(i == 3 * 4 + 0 ? 0.5f : 0f, extents[i].max, 4);
            // Level 1: the peak lies in node (0, 1), between its vertices; level 2: the root.
            for (int i = 0; i < 4; i++) Assert.Equal(i == 2 ? 0.5f : 0f, errors[16 + i], 4);
            Assert.Equal(0.5f, errors[20], 4);
            Assert.Equal(0.5f, extents[20].max, 4);
            Assert.Equal(0f, extents[20].min);
        }

        /// <summary>SetHeights updates the patches' errors and ranges at once; SetHeightsDelayLOD
        /// gives the patches it touches an endless error until SyncHeightmap, and their ranges at
        /// once.</summary>
        [Fact]
        public void DelayedHeightsReachThePatchesOnSync()
        {
            var data = new TerrainData { heightmapResolution = 33 };
            m_Objects.Add(data);
            Assert.Equal(0f, data.GetPatchMinMaxHeights()[^1].max);
            data.SetHeights(5, 7, new float[,] { { 0.25f } });
            Assert.Equal(0.25f, data.GetPatchMinMaxHeights()[^1].max, 4);
            data.SetHeightsDelayLOD(9, 9, new float[,] { { 0.75f } });
            Assert.Equal(0.75f, data.GetHeight(9, 9) / data.size.y, 4);
            Assert.Equal(0.75f, data.GetPatchMinMaxHeights()[^1].max, 4);
            Assert.Equal(float.PositiveInfinity, data.GetMaximumHeightError()[^1]);
            // (9, 9) lies in the finest patch (0, 0) only; the others keep their errors.
            var errors = data.GetMaximumHeightError();
            Assert.Equal(float.PositiveInfinity, errors[0]);
            Assert.Equal(new[] { 0f, 0f, 0f }, errors[1..4]);
            data.SyncHeightmap();
            Assert.Equal(0.75f, data.GetPatchMinMaxHeights()[^1].max, 4);
            Assert.Equal(0.75f, data.GetMaximumHeightError()[^1], 4);
        }

        /// <summary>A delayed write marks only the patches over it, at every level: one quadrant's
        /// nodes and the root for a sample inside it, both neighbours for a sample on their border.</summary>
        [Fact]
        public void DelayedHeightsMarkOnlyThePatchesOverThem()
        {
            var data = new TerrainData { heightmapResolution = 65 };
            m_Objects.Add(data);
            data.SetHeightsDelayLOD(40, 10, new float[,] { { 0.5f } });
            var errors = data.GetMaximumHeightError();
            // Level 0 (4 × 4): only patch (2, 0); level 1 (2 × 2): only node (1, 0); the root.
            for (int i = 0; i < 16; i++) Assert.Equal(i == 2 ? float.PositiveInfinity : 0f, errors[i]);
            for (int i = 0; i < 4; i++) Assert.Equal(i == 1 ? float.PositiveInfinity : 0f, errors[16 + i]);
            Assert.Equal(float.PositiveInfinity, errors[20]);

            data.SyncHeightmap();
            data.SetHeightsDelayLOD(32, 5, new float[,] { { 0.25f } });
            errors = data.GetMaximumHeightError();
            // x = 32 lies on the border of patches 1 and 2 and of level-1 nodes 0 and 1.
            for (int i = 0; i < 16; i++) Assert.Equal(i == 1 || i == 2 ? float.PositiveInfinity : 0f, errors[i]);
            Assert.Equal(float.PositiveInfinity, errors[16]);
            Assert.Equal(float.PositiveInfinity, errors[17]);
            Assert.NotEqual(float.PositiveInfinity, errors[18]);
        }

        /// <summary>A tree prefab is taken for a billboard tree when a material's shader names a
        /// BillboardShader and it has no LOD group; a plain shader's tree is not.</summary>
        [Fact]
        public void BillboardTreesAreThoseWhoseShadersNameABillboardShader()
        {
            var bark = Shader.Create("Unbound Tests/Billboard Bark", 2000);
            var rendertex = Shader.Create("Unbound Tests/Billboard Bark Rendertex", 2000);
            var plain = Shader.Create("Unbound Tests/Plain Bark", 2000);
            Shader.Register(bark);
            Shader.Register(rendertex);
            Shader.Register(plain);
            ShaderPassInfo.s_CallForTests = name => System.Text.Json.JsonSerializer.Serialize(new
            {
                shader = name, found = true, tags = new Dictionary<string, string>(),
                dependencies = name == bark.name ? new Dictionary<string, string> { ["BillboardShader"] = rendertex.name } : new Dictionary<string, string>(),
                passes = new[] { new { name = "", tags = new Dictionary<string, string>() } },
            });
            try
            {
                GameObject Tree(Shader shader, bool lod)
                {
                    var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
                    m_Objects.Add(go);
                    var material = new Material(shader);
                    m_Objects.Add(material);
                    go.GetComponent<MeshRenderer>().sharedMaterial = material;
                    if (lod) go.AddComponent<LODGroup>();
                    return go;
                }
                Assert.True(TerrainRenderer.NamesBillboardShader(Tree(bark, false)));
                Assert.False(TerrainRenderer.NamesBillboardShader(Tree(plain, false)));
                Assert.False(TerrainRenderer.NamesBillboardShader(Tree(bark, true)));
            }
            finally { ShaderPassInfo.ResetForTests(); }
        }

        /// <summary>Terrain patch vertex normals match GetInterpolatedNormal in the interior but
        /// clamp out-of-bounds samples at unconnected borders rather than extrapolating linearly
        /// (matches Unity 6000.0.71f1 Editor, tests/projects/grass, tests/projects/terrain).</summary>
        [Fact]
        public void PatchVertexNormalsClampAtUnconnectedBordersAndMatchInterior()
        {
            var data = new TerrainData { heightmapResolution = 33 };
            m_Objects.Add(data);
            data.size = new Vector3(32f, 10f, 32f);
            var heights = new float[33, 33];
            for (int z = 0; z < 33; z++)
                for (int x = 0; x < 33; x++)
                    heights[z, x] = 0.05f + 0.6f * x / 32f + 0.2f * z / 32f;
            data.SetHeights(0, 0, heights);
            var go = new GameObject("sloped-border");
            m_Objects.Add(go);
            go.SetActive(false);
            var terrain = go.AddComponent<Terrain>();
            terrain.allowAutoConnect = false;
            terrain.terrainData = data;
            go.SetActive(true);

            // Interior vertex matches GetInterpolatedNormal (3x3 Sobel agrees with quad-diagonal sum).
            var interior = TerrainRenderer.PatchVertexNormal(terrain, data, 16, 16);
            var interpolated = data.GetInterpolatedNormal(0.5f, 0.5f);
            Assert.True((interior - interpolated).magnitude < 1e-5f, $"interior {interior} vs {interpolated}");

            // Unconnected border clamps out-of-bounds samples (half perpendicular slope vs linear extrapolation).
            var zZero = TerrainRenderer.PatchVertexNormal(terrain, data, 16, 0);
            var zZeroExtrap = data.GetInterpolatedNormal(0.5f, 0f);
            Assert.True(Math.Abs(zZero.z) < Math.Abs(zZeroExtrap.z) * 0.6f, $"z=0 clamped {zZero} should be gentler than extrapolated {zZeroExtrap}");
            Assert.True(Math.Abs(zZero.x - interior.x) < 0.02f);

            var xZero = TerrainRenderer.PatchVertexNormal(terrain, data, 0, 16);
            var xZeroExtrap = data.GetInterpolatedNormal(0f, 0.5f);
            Assert.True(Math.Abs(xZero.x) < Math.Abs(xZeroExtrap.x) * 0.6f, $"x=0 clamped {xZero} should be gentler than extrapolated {xZeroExtrap}");

            // Flat terrain and degenerate zero-width terrain stay unit/finite without NaN.
            var flat = new TerrainData { heightmapResolution = 33 };
            m_Objects.Add(flat);
            flat.size = new Vector3(32f, 10f, 32f);
            Assert.Equal(Vector3.up, TerrainRenderer.PatchVertexNormal(null, flat, 0, 0));
            flat.size = new Vector3(0f, 10f, 0f);
            var degenerate = TerrainRenderer.PatchVertexNormal(null, flat, 0, 0);
            Assert.False(float.IsNaN(degenerate.x) || float.IsNaN(degenerate.y) || float.IsNaN(degenerate.z));
            Assert.Equal(Vector3.up, degenerate);
        }

        /// <summary>Connected terrain tiles sample across left/right/top/bottom and diagonal
        /// neighbours (including vertical position offsets), giving continuous seam normals;
        /// disconnecting or clearing a neighbour falls back cleanly to border clamping.</summary>
        [Fact]
        public void PatchVertexNormalsBridgeConnectedNeighborsAndDiagonalCorners()
        {
            Terrain MakeTile(string name, Vector3 pos, Func<float, float, float> heightAt)
            {
                var data = new TerrainData { heightmapResolution = 33 };
                m_Objects.Add(data);
                data.size = new Vector3(32f, 10f, 32f);
                var heights = new float[33, 33];
                for (int z = 0; z < 33; z++)
                    for (int x = 0; x < 33; x++)
                        heights[z, x] = heightAt(pos.x + x, pos.z + z);
                data.SetHeights(0, 0, heights);
                var go = new GameObject(name);
                m_Objects.Add(go);
                go.transform.position = pos;
                go.SetActive(false);
                var t = go.AddComponent<Terrain>();
                t.allowAutoConnect = false;
                t.terrainData = data;
                go.SetActive(true);
                return t;
            }

            // Continuous ramp across a 2x2 grid of 32x32 tiles.
            float Ramp(float wx, float wz) => 0.1f + 0.4f * (wx / 64f) + 0.3f * (wz / 64f);
            var sw = MakeTile("sw", new Vector3(0f, 0f, 0f), Ramp);
            var se = MakeTile("se", new Vector3(32f, 0f, 0f), Ramp);
            var nw = MakeTile("nw", new Vector3(0f, 0f, 32f), Ramp);
            var ne = MakeTile("ne", new Vector3(32f, 0f, 32f), Ramp);

            // Control before connecting: border vertices clamp and diverge from the continuous interior normal.
            var interior = TerrainRenderer.PatchVertexNormal(sw, sw.terrainData, 16, 16);
            var seamUnconnected = TerrainRenderer.PatchVertexNormal(sw, sw.terrainData, 32, 16);
            Assert.True((seamUnconnected - interior).magnitude > 0.02f);

            // Connect the 2x2 grid: seam and 4-way corner normals match the continuous interior normal.
            sw.SetNeighbors(null, nw, se, null);
            se.SetNeighbors(sw, ne, null, null);
            nw.SetNeighbors(null, null, ne, sw);
            ne.SetNeighbors(nw, null, null, se);

            var swEast = TerrainRenderer.PatchVertexNormal(sw, sw.terrainData, 32, 16);
            var seWest = TerrainRenderer.PatchVertexNormal(se, se.terrainData, 0, 16);
            Assert.True((swEast - seWest).magnitude < 1e-5f, $"seam mismatch {swEast} vs {seWest}");
            Assert.True((swEast - interior).magnitude < 1e-4f, $"connected seam {swEast} vs interior {interior}");

            var swNorth = TerrainRenderer.PatchVertexNormal(sw, sw.terrainData, 16, 32);
            var nwSouth = TerrainRenderer.PatchVertexNormal(nw, nw.terrainData, 16, 0);
            Assert.True((swNorth - nwSouth).magnitude < 1e-5f, $"north seam mismatch {swNorth} vs {nwSouth}");

            // Diagonal corner control: perturbing NE(1,1) changes SW(32,32) through left/right -> top.
            var cornerBefore = TerrainRenderer.PatchVertexNormal(sw, sw.terrainData, 32, 32);
            ne.terrainData.SetHeights(1, 1, new float[,] { { 0.95f } });
            var cornerAfter = TerrainRenderer.PatchVertexNormal(sw, sw.terrainData, 32, 32);
            Assert.True((cornerAfter - cornerBefore).magnitude > 0.02f, $"diagonal neighbour edit did not affect corner: {cornerBefore} vs {cornerAfter}");

            // Vertical offset on a neighbour changes the seam normal.
            se.transform.position = new Vector3(32f, 2f, 0f);
            var seamOffset = TerrainRenderer.PatchVertexNormal(sw, sw.terrainData, 32, 16);
            Assert.True((seamOffset - swEast).magnitude > 0.05f, $"vertical offset did not affect seam: {swEast} vs {seamOffset}");

            // Destroying a neighbour's TerrainData falls back cleanly to clamping without throwing.
            Object.DestroyImmediate(se.terrainData);
            var seamDestroyed = TerrainRenderer.PatchVertexNormal(sw, sw.terrainData, 32, 16);
            Assert.True((seamDestroyed - seamUnconnected).magnitude < 1e-5f);
        }

        /// <summary>Cached terrain patch meshes reuse their built Mesh when unchanged, and rebuild
        /// when a connected neighbour changes heights, swaps TerrainData, moves vertically or
        /// disconnects.</summary>
        [Fact]
        public void PatchMeshCacheRebuildsWhenNeighborNormalsChange()
        {
            var (west, westData) = Bumpy(33, 0.25f, 0f);
            var (east, eastData) = Bumpy(33, 0.25f, 256f);
            var shader = Shader.Create("Unbound Tests/Terrain Patch Cache", 2000);
            var material = new Material(shader);
            m_Objects.Add(material);
            west.materialTemplate = material;
            west.SetNeighbors(null, null, east, null);
            east.SetNeighbors(west, null, null, null);
            var camera = Looking(new Vector3(128f, 60f, -60f), new Vector3(128f, 0f, 128f));
            var draws = new List<FrameBuilder.DrawItem>();

            Mesh CollectOnce()
            {
                draws.Clear();
                west.Renderer.CollectDraws(camera, draws);
                Assert.NotEmpty(draws);
                var tree = west.Renderer.PatchesOf(westData);
                Assert.NotEmpty(tree.Meshes);
                return tree.Meshes.Values.First();
            }

            var initial = CollectOnce();
            // Steady state reuses the cached patch mesh with no rebuild.
            Assert.Same(initial, CollectOnce());

            // Modifying the neighbour's heights invalidates the cached patch mesh.
            eastData.SetHeights(1, 16, new float[,] { { 0.95f } });
            var afterHeight = CollectOnce();
            Assert.NotSame(initial, afterHeight);

            // Swapping the neighbour's TerrainData invalidates the cached patch mesh.
            var replacementData = new TerrainData { heightmapResolution = 33 };
            m_Objects.Add(replacementData);
            replacementData.size = eastData.size;
            east.terrainData = replacementData;
            var afterSwap = CollectOnce();
            Assert.NotSame(afterHeight, afterSwap);

            // Moving the neighbour vertically invalidates the cached patch mesh.
            east.transform.position = new Vector3(256f, 5f, 0f);
            var afterMoveY = CollectOnce();
            Assert.NotSame(afterSwap, afterMoveY);

            // Disconnecting the neighbour invalidates the cached patch mesh.
            west.SetNeighbors(null, null, null, null);
            var afterDisconnect = CollectOnce();
            Assert.NotSame(afterMoveY, afterDisconnect);
            Assert.Same(afterDisconnect, CollectOnce());
        }

        /// <summary>Mixed-resolution and mismatched-size neighbours do not cross-sample raw indices,
        /// avoiding false slopes along a seam whose grid spacing differs.</summary>
        [Fact]
        public void MixedResolutionNeighborsDoNotIntroduceFalseSlope()
        {
            Terrain MakeZRamp(string name, int resolution, Vector3 size, Vector3 pos)
            {
                var data = new TerrainData { heightmapResolution = resolution };
                m_Objects.Add(data);
                data.size = size;
                var heights = new float[resolution, resolution];
                for (int z = 0; z < resolution; z++)
                {
                    float h = 0.1f + 0.3f * z / (resolution - 1);
                    for (int x = 0; x < resolution; x++) heights[z, x] = h;
                }
                data.SetHeights(0, 0, heights);
                var go = new GameObject(name);
                m_Objects.Add(go);
                go.transform.position = pos;
                go.SetActive(false);
                var t = go.AddComponent<Terrain>();
                t.allowAutoConnect = false;
                t.terrainData = data;
                go.SetActive(true);
                return t;
            }

            var west = MakeZRamp("west-33", 33, new Vector3(32f, 10f, 32f), Vector3.zero);
            var east65 = MakeZRamp("east-65", 65, new Vector3(32f, 10f, 32f), new Vector3(32f, 0f, 0f));
            var eastWide = MakeZRamp("east-wide", 33, new Vector3(64f, 10f, 32f), new Vector3(32f, 0f, 0f));

            // Pure Z ramp has zero X slope everywhere; mismatched resolution must not invent one.
            var unconnected = TerrainRenderer.PatchVertexNormal(west, west.terrainData, 32, 16);
            Assert.True(Math.Abs(unconnected.x) < 1e-5f);

            west.SetNeighbors(null, null, east65, null);
            east65.SetNeighbors(west, null, null, null);
            var mixedRes = TerrainRenderer.PatchVertexNormal(west, west.terrainData, 32, 16);
            Assert.True(Math.Abs(mixedRes.x) < 1e-5f, $"mixed resolution introduced false X slope: {mixedRes}");
            Assert.True((mixedRes - unconnected).magnitude < 1e-5f);

            west.SetNeighbors(null, null, eastWide, null);
            eastWide.SetNeighbors(west, null, null, null);
            var mixedSize = TerrainRenderer.PatchVertexNormal(west, west.terrainData, 32, 16);
            Assert.True(Math.Abs(mixedSize.x) < 1e-5f, $"mismatched size introduced false X slope: {mixedSize}");
        }

        /// <summary>Large world Y elevation preserves local height precision for both freshly built
        /// and previously cached terrain patches.</summary>
        [Fact]
        public void HighElevationPreservesLocalNormalsFreshAndCached()
        {
            Terrain MakeRamp(string name, float y)
            {
                var data = new TerrainData { heightmapResolution = 33 };
                m_Objects.Add(data);
                data.size = new Vector3(32f, 1f, 32f);
                var heights = new float[33, 33];
                for (int z = 0; z < 33; z++)
                    for (int x = 0; x < 33; x++)
                        heights[z, x] = x / 32f;
                data.SetHeights(0, 0, heights);
                var go = new GameObject(name);
                m_Objects.Add(go);
                go.transform.position = new Vector3(0f, y, 0f);
                go.SetActive(false);
                var t = go.AddComponent<Terrain>();
                t.allowAutoConnect = false;
                t.terrainData = data;
                go.SetActive(true);
                return t;
            }

            const float HighY = 16777216f;
            var atZero = MakeRamp("elev-zero", 0f);
            var freshHigh = MakeRamp("elev-fresh-high", HighY);

            var expected = TerrainRenderer.PatchVertexNormal(atZero, atZero.terrainData, 16, 16);
            var freshNormal = TerrainRenderer.PatchVertexNormal(freshHigh, freshHigh.terrainData, 16, 16);
            Assert.True(Math.Abs(expected.x) > 0.02f);
            Assert.True((freshNormal - expected).magnitude < 1e-5f, $"fresh high-Y normal lost slope: {freshNormal} vs {expected}");

            // Build cached mesh at Y=0, then translate to HighY; cached mesh and freshly built mesh agree.
            var shader = Shader.Create("Unbound Tests/Terrain HighY", 2000);
            var material = new Material(shader);
            m_Objects.Add(material);
            atZero.materialTemplate = material;
            freshHigh.materialTemplate = material;
            var draws = new List<FrameBuilder.DrawItem>();
            atZero.Renderer.CollectDraws(Looking(new Vector3(16f, 20f, -20f), new Vector3(16f, 0f, 16f)), draws);
            atZero.transform.position = new Vector3(0f, HighY, 0f);
            draws.Clear();
            atZero.Renderer.CollectDraws(Looking(new Vector3(16f, HighY + 20f, -20f), new Vector3(16f, HighY, 16f)), draws);
            draws.Clear();
            freshHigh.Renderer.CollectDraws(Looking(new Vector3(16f, HighY + 20f, -20f), new Vector3(16f, HighY, 16f)), draws);

            var cachedMesh = atZero.Renderer.PatchesOf(atZero.terrainData).Meshes.Values.First();
            var freshMesh = freshHigh.Renderer.PatchesOf(freshHigh.terrainData).Meshes.Values.First();
            Assert.Equal(cachedMesh.normals.Length, freshMesh.normals.Length);
            for (int i = 0; i < cachedMesh.normals.Length; i++)
                Assert.True((cachedMesh.normals[i] - freshMesh.normals[i]).magnitude < 1e-5f, $"vertex {i}: {cachedMesh.normals[i]} vs {freshMesh.normals[i]}");
        }

        /// <summary>Moving connected tiles together reuses all cached patch meshes; editing one
        /// neighbour invalidates only border patches touching that neighbour and keeps interior
        /// patch meshes cached.</summary>
        [Fact]
        public void CommonMotionReusesCacheAndNeighborEditsKeepInteriorPatches()
        {
            var (west, westData) = Bumpy(65, 0.3f, 0f);
            var (east, eastData) = Bumpy(65, 0.3f, 256f);
            var shader = Shader.Create("Unbound Tests/Terrain Selective Cache", 2000);
            var material = new Material(shader);
            m_Objects.Add(material);
            west.materialTemplate = material;
            west.heightmapPixelError = 1f;
            east.heightmapPixelError = 1f;
            west.SetNeighbors(null, null, east, null);
            east.SetNeighbors(west, null, null, null);

            var draws = new List<FrameBuilder.DrawItem>();
            void CollectAtY(float y)
            {
                draws.Clear();
                west.Renderer.CollectDraws(Looking(new Vector3(128f, y + 60f, -20f), new Vector3(128f, y, 128f)), draws);
                Assert.NotEmpty(draws);
            }

            CollectAtY(0f);
            var tree = west.Renderer.PatchesOf(westData);
            // At pixelError=1 with bumpy 65x65 (4x4 finest patches), find both an interior (1,1) and east-border (3,*) level-0 patch.
            KeyValuePair<long, Mesh> FindPatch(Func<int, int, int, bool> pred) =>
                tree.Meshes.First(kv =>
                {
                    long packed = kv.Key >> 4;
                    int x = (int)(packed & 0xFFFFFL);
                    int z = (int)((packed >> 20) & 0xFFFFFL);
                    int level = (int)(packed >> 40);
                    return pred(level, x, z);
                });

            var interiorBefore = FindPatch((lvl, x, z) => lvl == 0 && x > 0 && x < 3 && z > 0 && z < 3);
            var eastBorderBefore = FindPatch((lvl, x, z) => lvl == 0 && x == 3);

            // Moving both connected tiles together vertically reuses every cached patch mesh.
            west.transform.position = new Vector3(0f, 15f, 0f);
            east.transform.position = new Vector3(256f, 15f, 0f);
            CollectAtY(15f);
            Assert.Same(interiorBefore.Value, tree.Meshes[interiorBefore.Key]);
            Assert.Same(eastBorderBefore.Value, tree.Meshes[eastBorderBefore.Key]);

            // Editing the east neighbour invalidates the east-border patch while keeping the interior patch cached.
            eastData.SetHeights(1, 16, new float[,] { { 0.95f } });
            CollectAtY(15f);
            Assert.Same(interiorBefore.Value, tree.Meshes[interiorBefore.Key]);
            Assert.NotSame(eastBorderBefore.Value, tree.Meshes[eastBorderBefore.Key]);
        }
    }
}
