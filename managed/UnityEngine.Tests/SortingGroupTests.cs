using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public class SortingGroupTests
    {
        static FrameBuilder.DrawItem Draw(string name, int order, float distance, params FrameBuilder.SortLevel[] groups) => new FrameBuilder.DrawItem
        {
            Queue = 3000,
            SortingOrder = order,
            Distance = distance,
            Sequence = name[0],
            Groups = groups.Length == 0 ? null : groups,
            Color = new Color(name[0], 0, 0, 0),
        };

        static FrameBuilder.SortLevel Group(int id, int order, float distance) =>
            new FrameBuilder.SortLevel { Id = id, SortingOrder = order, Distance = distance };

        static string Order(List<FrameBuilder.DrawItem> items)
        {
            FrameBuilder.SortForCamera(items);
            var s = "";
            foreach (var item in items) s += (char)item.Color.r;
            return s;
        }

        /// <summary>A renderer's groups, outermost first: a group at the root, one between it and
        /// the renderer, a disabled one skipped; the renderer's enclosing group is the nearest.</summary>
        [Fact]
        public void TheGroupsAboveARendererEndAtTheRoot()
        {
            var root = new GameObject("root");
            var middle = new GameObject("middle");
            var disabled = new GameObject("disabled");
            var leaf = new GameObject("leaf");
            middle.transform.SetParent(root.transform);
            disabled.transform.SetParent(middle.transform);
            leaf.transform.SetParent(disabled.transform);
            var outer = root.AddComponent<UnityEngine.Rendering.SortingGroup>();
            var inner = middle.AddComponent<UnityEngine.Rendering.SortingGroup>();
            disabled.AddComponent<UnityEngine.Rendering.SortingGroup>().enabled = false;
            var renderer = leaf.AddComponent<MeshRenderer>();
            try
            {
                var groups = FrameBuilder.GroupsOf(renderer, new FrameBuilder.CameraContext());
                Assert.Equal(new[] { outer.GetInstanceID(), inner.GetInstanceID() }, System.Array.ConvertAll(groups, g => g.Id));
                Assert.Same(inner, UnityEngine.Rendering.SortingGroup.Enclosing(renderer));
                inner.enabled = false;
                Assert.Same(outer, UnityEngine.Rendering.SortingGroup.Enclosing(renderer));
                outer.enabled = false;
                Assert.Null(UnityEngine.Rendering.SortingGroup.Enclosing(renderer));
                Assert.Null(FrameBuilder.GroupsOf(renderer, new FrameBuilder.CameraContext()));
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }

        /// <summary>A layer range takes a renderer by its outermost sorting group's layer (up to
        /// one sorting at the root), else its own (tests/projects/sortinggroup2d).</summary>
        [Fact]
        public void ALayerRangeTakesARendererByItsOutermostGroupsLayer()
        {
            var root = new GameObject("root");
            var middle = new GameObject("middle");
            var leaf = new GameObject("leaf");
            middle.transform.SetParent(root.transform);
            leaf.transform.SetParent(middle.transform);
            var renderer = leaf.AddComponent<SpriteRenderer>();
            try
            {
                Assert.Equal(renderer.sortingLayerID, FrameBuilder.FilteredLayerId(renderer));
                var inner = middle.AddComponent<UnityEngine.Rendering.SortingGroup>();
                inner.m_SortingLayerID = 101;
                Assert.Equal(101, FrameBuilder.FilteredLayerId(renderer));
                var outer = root.AddComponent<UnityEngine.Rendering.SortingGroup>();
                outer.m_SortingLayerID = 202;
                Assert.Equal(202, FrameBuilder.FilteredLayerId(renderer));
                inner.m_SortAtRoot = true;
                Assert.Equal(101, FrameBuilder.FilteredLayerId(renderer));
                inner.m_SortAtRoot = false;
                outer.enabled = false;
                Assert.Equal(101, FrameBuilder.FilteredLayerId(renderer));
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }

        [Fact]
        public void AGroupSortsAsOneUnitByItsOwnOrder()
        {
            // Group 1 (order 5) holds a renderer with order -100: it still draws after the free
            // renderer with order 0, because the group's order is what counts outside it.
            var items = new List<FrameBuilder.DrawItem>
            {
                Draw("g", -100, 1f, Group(1, 5, 1f)),
                Draw("f", 0, 1f),
            };
            Assert.Equal("fg", Order(items));
        }

        [Fact]
        public void InsideAGroupRenderersSortAmongThemselves()
        {
            var items = new List<FrameBuilder.DrawItem>
            {
                Draw("b", 2, 1f, Group(1, 0, 5f)),
                Draw("a", 1, 1f, Group(1, 0, 5f)),
                Draw("x", 1, 1f, Group(2, 0, 9f)),
            };
            // Group 2 is farther: drawn first. Inside group 1, order 1 before order 2.
            Assert.Equal("xab", Order(items));
        }

        [Fact]
        public void BuiltinOpaqueSortHonorsQuantizedDistanceAndNoDistanceSort()
        {
            Shader earlyShader, lateShader;
            using (ObjectRegistry.AsAssets())
            {
                earlyShader = Shader.Create("Test/EarlyOpaque", 2000);
                lateShader = Shader.Create("Test/LateOpaque", 2000);
            }
            Assert.True(earlyShader.GetInstanceID() < lateShader.GetInstanceID());
            var earlyMat = new Material(earlyShader) { renderQueue = 2000 };
            var lateMat = new Material(lateShader) { renderQueue = 2000 };
            try
            {
                // Same quantized distance bucket (12.66^2 vs 12.96^2): FrontToBack breaks ties by
                // shader/state, so earlyShader draws before lateShader even though lateShader is closer.
                var sameBucket = new List<FrameBuilder.DrawItem>
                {
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 160.27f, Material = lateMat, Sequence = 1, Color = new Color('L', 0, 0, 0) },
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 167.96f, Material = earlyMat, Sequence = 2, Color = new Color('E', 0, 0, 0) },
                };
                FrameBuilder.SortForCamera(sameBucket, UnityEngine.Rendering.OpaqueSortMode.FrontToBack);
                Assert.Equal('E', (char)sameBucket[0].Color.r);
                Assert.Equal('L', (char)sameBucket[1].Color.r);

                // Control: different quantized distance buckets (5^2 vs 500^2): FrontToBack draws
                // closer bucket first, whereas NoDistanceSort ignores distance and draws earlyShader first.
                var diffBucketFtb = new List<FrameBuilder.DrawItem>
                {
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 25f, Material = lateMat, Sequence = 1, Color = new Color('L', 0, 0, 0) },
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 250000f, Material = earlyMat, Sequence = 2, Color = new Color('E', 0, 0, 0) },
                };
                FrameBuilder.SortForCamera(diffBucketFtb, UnityEngine.Rendering.OpaqueSortMode.FrontToBack);
                Assert.Equal('L', (char)diffBucketFtb[0].Color.r);
                Assert.Equal('E', (char)diffBucketFtb[1].Color.r);

                var diffBucketNoDist = new List<FrameBuilder.DrawItem>
                {
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 25f, Material = lateMat, Sequence = 1, Color = new Color('L', 0, 0, 0) },
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 250000f, Material = earlyMat, Sequence = 2, Color = new Color('E', 0, 0, 0) },
                };
                FrameBuilder.SortForCamera(diffBucketNoDist, UnityEngine.Rendering.OpaqueSortMode.NoDistanceSort);
                Assert.Equal('E', (char)diffBucketNoDist[0].Color.r);
                Assert.Equal('L', (char)diffBucketNoDist[1].Color.r);

                // Control: same shader and material within one quantized distance bucket still
                // sorts front-to-back before mesh handle under FrontToBack, while NoDistanceSort
                // skips distance and groups by mesh handle.
                var sameMatFtb = new List<FrameBuilder.DrawItem>
                {
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 167.96f, Material = earlyMat, Mesh = 1, Sequence = 1, Color = new Color('F', 0, 0, 0) },
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 160.27f, Material = earlyMat, Mesh = 99, Sequence = 2, Color = new Color('N', 0, 0, 0) },
                };
                FrameBuilder.SortForCamera(sameMatFtb, UnityEngine.Rendering.OpaqueSortMode.FrontToBack);
                Assert.Equal('N', (char)sameMatFtb[0].Color.r);
                Assert.Equal('F', (char)sameMatFtb[1].Color.r);

                var sameMatNoDist = new List<FrameBuilder.DrawItem>
                {
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 167.96f, Material = earlyMat, Mesh = 1, Sequence = 1, Color = new Color('F', 0, 0, 0) },
                    new FrameBuilder.DrawItem { Queue = 2000, Distance = 160.27f, Material = earlyMat, Mesh = 99, Sequence = 2, Color = new Color('N', 0, 0, 0) },
                };
                FrameBuilder.SortForCamera(sameMatNoDist, UnityEngine.Rendering.OpaqueSortMode.NoDistanceSort);
                Assert.Equal('F', (char)sameMatNoDist[0].Color.r);
                Assert.Equal('N', (char)sameMatNoDist[1].Color.r);

                Assert.Equal(RenderWorldNative.SortModeBuiltinCamera, FrameBuilder.BuiltinCameraSortCriteria(UnityEngine.Rendering.OpaqueSortMode.Default));
                Assert.Equal(RenderWorldNative.SortModeBuiltinCamera, FrameBuilder.BuiltinCameraSortCriteria(UnityEngine.Rendering.OpaqueSortMode.FrontToBack));
                Assert.Equal(
                    RenderWorldNative.SortModeBuiltinCamera | RenderWorldNative.SortModeBuiltinNoDistanceSort,
                    FrameBuilder.BuiltinCameraSortCriteria(UnityEngine.Rendering.OpaqueSortMode.NoDistanceSort));

                // Built-in shaders resolved via Shader.Find must receive positive ascending asset
                // instance IDs (just like BuiltinObjects.Get), not negative descending runtime IDs
                // that would invert FrontToBack opaque shader tie-breaking order.
                var detailA = Shader.Find("Hidden/TerrainEngine/Details/WavingDoublePass");
                var detailB = Shader.Find("Hidden/TerrainEngine/Details/BillboardWavingDoublePass");
                Assert.NotNull(detailA);
                Assert.NotNull(detailB);
                Assert.True(detailA.GetInstanceID() > 0, $"Expected positive asset ID for {detailA.name}, got {detailA.GetInstanceID()}");
                Assert.True(detailB.GetInstanceID() > 0, $"Expected positive asset ID for {detailB.name}, got {detailB.GetInstanceID()}");
                var internalShader = BuiltinShaders.Internal("Hidden/Unbound/AssetIdCheck");
                Assert.NotNull(internalShader);
                Assert.True(internalShader.GetInstanceID() > 0, $"Expected positive asset ID for {internalShader.name}, got {internalShader.GetInstanceID()}");
            }
            finally
            {
                Object.DestroyImmediate(earlyMat);
                Object.DestroyImmediate(lateMat);
                Object.DestroyImmediate(earlyShader);
                Object.DestroyImmediate(lateShader);
            }
        }

        [Fact]
        public void BuiltinOpaqueGrabPassSortsAfterNonGrabInSameQueue()
        {
            Shader grabShader, plainShader;
            using (ObjectRegistry.AsAssets())
            {
                grabShader = Shader.Create("Test/GrabOpaque", 2000);
                plainShader = Shader.Create("Test/PlainOpaque", 2000);
            }
            var grabMat = new Material(grabShader) { renderQueue = 2000 };
            var plainMatQ2000 = new Material(plainShader) { renderQueue = 2000 };
            var plainMatQ2001 = new Material(plainShader) { renderQueue = 2001 };
            try
            {
                ShaderPassInfo.ResetForTests();
                ShaderPassInfo.s_CallForTests = req =>
                {
                    bool isGrab = req.Contains("Test/GrabOpaque", System.StringComparison.Ordinal);
                    return isGrab
                        ? "{\"shader\":\"Test/GrabOpaque\",\"found\":true,\"known\":true,\"has_grab_pass\":true,\"tags\":{},\"passes\":[]}"
                        : "{\"shader\":\"Test/PlainOpaque\",\"found\":true,\"known\":true,\"has_grab_pass\":false,\"tags\":{},\"passes\":[]}";
                };

                foreach (var mode in new[]
                {
                    UnityEngine.Rendering.OpaqueSortMode.FrontToBack,
                    UnityEngine.Rendering.OpaqueSortMode.NoDistanceSort,
                })
                {
                    // GrabPass draw is closer, lower shader ID, and earlier sequence than plain
                    // queue-2000 draw; it must still sort after plain q=2000 and before plain q=2001.
                    var items = new List<FrameBuilder.DrawItem>
                    {
                        new FrameBuilder.DrawItem { Queue = 2000, Distance = 3f, Material = grabMat, Sequence = 1, Color = new Color('G', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2001, Distance = 4f, Material = plainMatQ2001, Sequence = 2, Color = new Color('N', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2000, Distance = 5f, Material = plainMatQ2000, Sequence = 3, Color = new Color('P', 0, 0, 0) },
                    };
                    FrameBuilder.SortForCamera(items, mode);
                    Assert.Equal('P', (char)items[0].Color.r);
                    Assert.Equal('G', (char)items[1].Color.r);
                    Assert.Equal('N', (char)items[2].Color.r);
                }
            }
            finally
            {
                ShaderPassInfo.ResetForTests();
                Object.DestroyImmediate(grabMat);
                Object.DestroyImmediate(plainMatQ2000);
                Object.DestroyImmediate(plainMatQ2001);
                Object.DestroyImmediate(grabShader);
                Object.DestroyImmediate(plainShader);
            }
        }

        [Fact]
        public void BuiltinOpaqueSortsBySortingLayerOrderAndSortingGroup()
        {
            Shader alphaTestShader, geomShader;
            using (ObjectRegistry.AsAssets())
            {
                geomShader = Shader.Create("Test/OpaqueGeomOrder", 2000);
                alphaTestShader = Shader.Create("Test/OpaqueAlphaTestOrder", 2450);
            }
            var geomMat = new Material(geomShader) { renderQueue = 2000 };
            var alphaTestMat = new Material(alphaTestShader) { renderQueue = 2450 };
            var transMat = new Material(alphaTestShader) { renderQueue = 3000 };
            try
            {
                foreach (var mode in new[]
                {
                    UnityEngine.Rendering.OpaqueSortMode.FrontToBack,
                    UnityEngine.Rendering.OpaqueSortMode.NoDistanceSort,
                })
                {
                    // Coplanar AlphaTest (2450) sprites with sortingOrder 0 vs 1, Geometry (2000)
                    // with sortingOrder 2, AlphaTest on sortingLayer 1 order 0, and Transparent (3000)
                    // on layer 0 order 0 (still draws last).
                    var items = new List<FrameBuilder.DrawItem>
                    {
                        new FrameBuilder.DrawItem { Queue = 3000, SortingLayer = 0, SortingOrder = 0, Distance = 10f, Material = transMat, Sequence = 1, Color = new Color('T', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingLayer = 1, SortingOrder = 0, Distance = 1f, Material = alphaTestMat, Sequence = 2, Color = new Color('L', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2000, SortingLayer = 0, SortingOrder = 2, Distance = 1f, Material = geomMat, Sequence = 3, Color = new Color('G', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingLayer = 0, SortingOrder = 1, Distance = 1f, Material = alphaTestMat, Sequence = 4, Color = new Color('B', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingLayer = 0, SortingOrder = 0, Distance = 5f, Material = alphaTestMat, Sequence = 5, Color = new Color('A', 0, 0, 0) },
                    };
                    FrameBuilder.SortForCamera(items, mode);
                    Assert.Equal("ABGLT", string.Concat(items.ConvertAll(i => (char)i.Color.r)));

                    // Verify managed fallback comparator matches native SortForCamera bit-for-bit.
                    bool noDist = mode == UnityEngine.Rendering.OpaqueSortMode.NoDistanceSort;
                    var itemsManaged = new List<FrameBuilder.DrawItem>(items);
                    itemsManaged.Reverse();
                    itemsManaged.Sort((a, b) => FrameBuilder.CompareBuiltinDraw(in a, in b, noDist));
                    Assert.Equal("ABGLT", string.Concat(itemsManaged.ConvertAll(i => (char)i.Color.r)));

                    // Opaque SortingGroup precedence and child sortingOrder within the same group.
                    var grouped = new List<FrameBuilder.DrawItem>
                    {
                        new FrameBuilder.DrawItem { Queue = 2450, SortingOrder = 1, Distance = 1f, Material = alphaTestMat, Sequence = 1, Groups = new[] { Group(10, 5, 1f) }, Color = new Color('D', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingOrder = 9, Distance = 5f, Material = alphaTestMat, Sequence = 2, Groups = new[] { Group(20, 1, 5f) }, Color = new Color('A', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingOrder = 0, Distance = 1f, Material = alphaTestMat, Sequence = 3, Groups = new[] { Group(10, 5, 1f) }, Color = new Color('C', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2000, SortingOrder = 3, Distance = 1f, Material = geomMat, Sequence = 4, Color = new Color('B', 0, 0, 0) },
                    };
                    FrameBuilder.SortForCamera(grouped, mode);
                    Assert.Equal("ABCD", string.Concat(grouped.ConvertAll(i => (char)i.Color.r)));
                    var groupedManaged = new List<FrameBuilder.DrawItem>(grouped);
                    groupedManaged.Reverse();
                    groupedManaged.Sort((a, b) => FrameBuilder.CompareBuiltinDraw(in a, in b, noDist));
                    Assert.Equal("ABCD", string.Concat(groupedManaged.ConvertAll(i => (char)i.Color.r)));

                    // Equal-(layer, order[, dist]) SortingGroups + interleaved-sequence ungrouped
                    // draw must keep each SortingGroup atomic and preserve strict weak ordering.
                    var tieItems = new List<FrameBuilder.DrawItem>
                    {
                        new FrameBuilder.DrawItem { Queue = 2450, SortingOrder = 1, Distance = 5f, Material = alphaTestMat, Sequence = 1, Groups = new[] { Group(20, 0, 5f) }, Color = new Color('E', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingOrder = 0, Distance = 5f, Material = alphaTestMat, Sequence = 2, Color = new Color('A', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingOrder = 0, Distance = 5f, Material = alphaTestMat, Sequence = 3, Groups = new[] { Group(20, 0, 5f) }, Color = new Color('D', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingOrder = 1, Distance = 5f, Material = alphaTestMat, Sequence = 4, Groups = new[] { Group(10, 0, 5f) }, Color = new Color('C', 0, 0, 0) },
                        new FrameBuilder.DrawItem { Queue = 2450, SortingOrder = 0, Distance = 5f, Material = alphaTestMat, Sequence = 5, Groups = new[] { Group(10, 0, 5f) }, Color = new Color('B', 0, 0, 0) },
                    };
                    for (int i = 0; i < tieItems.Count; i++)
                    {
                        var a = tieItems[i];
                        Assert.Equal(0, FrameBuilder.CompareBuiltinDraw(in a, in a, noDist));
                        for (int j = 0; j < tieItems.Count; j++)
                        {
                            var b = tieItems[j];
                            int ab = System.Math.Sign(FrameBuilder.CompareBuiltinDraw(in a, in b, noDist));
                            int ba = System.Math.Sign(FrameBuilder.CompareBuiltinDraw(in b, in a, noDist));
                            Assert.Equal(-ba, ab);
                            for (int k = 0; k < tieItems.Count; k++)
                            {
                                var c = tieItems[k];
                                int bc = System.Math.Sign(FrameBuilder.CompareBuiltinDraw(in b, in c, noDist));
                                int ac = System.Math.Sign(FrameBuilder.CompareBuiltinDraw(in a, in c, noDist));
                                if (ab < 0 && bc < 0) Assert.True(ac < 0);
                            }
                        }
                    }
                    FrameBuilder.SortForCamera(tieItems, mode);
                    Assert.Equal("ABCDE", string.Concat(tieItems.ConvertAll(i => (char)i.Color.r)));
                    var tieManaged = new List<FrameBuilder.DrawItem>(tieItems);
                    tieManaged.Reverse();
                    tieManaged.Sort((a, b) => FrameBuilder.CompareBuiltinDraw(in a, in b, noDist));
                    Assert.Equal("ABCDE", string.Concat(tieManaged.ConvertAll(i => (char)i.Color.r)));
                }
            }
            finally
            {
                Object.DestroyImmediate(geomMat);
                Object.DestroyImmediate(alphaTestMat);
                Object.DestroyImmediate(transMat);
                Object.DestroyImmediate(geomShader);
                Object.DestroyImmediate(alphaTestShader);
            }
        }
    }
}
