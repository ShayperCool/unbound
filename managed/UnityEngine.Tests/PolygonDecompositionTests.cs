using System;
using System.Collections.Generic;
using Unbound.Runtime;
using V = System.Numerics.Vector2;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Regression tests for <see cref="PolygonDecomposition"/>: verifies convex output
    /// validity, vertex limits (&lt;= 8), winding normalization, area conservation, collinear /
    /// coincident / degenerate input handling, holes, and high-vertex-count scalability.</summary>
    public sealed class PolygonDecompositionTests
    {
        static float Cross(V a, V b) => a.X * b.Y - a.Y * b.X;

        static float SignedArea(IReadOnlyList<V> poly)
        {
            float area = 0f;
            int n = poly.Count;
            for (int i = 0, j = n - 1; i < n; j = i++)
                area += Cross(poly[j], poly[i]);
            return area * 0.5f;
        }

        static void AssertValidConvexDecomposition(IReadOnlyList<V> input, List<List<V>> pieces, float areaTolerance = 1e-2f)
        {
            Assert.NotEmpty(pieces);
            float expectedArea = MathF.Abs(SignedArea(input));
            float totalArea = 0f;
            foreach (var piece in pieces)
            {
                Assert.InRange(piece.Count, 3, 8);
                float pieceArea = SignedArea(piece);
                Assert.True(pieceArea > 0f, $"Piece must be CCW with positive area, got {pieceArea}");
                totalArea += pieceArea;
                for (int i = 0; i < piece.Count; i++)
                {
                    var a = piece[i];
                    var b = piece[(i + 1) % piece.Count];
                    var c = piece[(i + 2) % piece.Count];
                    Assert.True(float.IsFinite(a.X) && float.IsFinite(a.Y));
                    Assert.True(Cross(b - a, c - b) >= -1e-4f,
                        $"Non-convex corner at vertex {i} of piece: cross={Cross(b - a, c - b)}");
                }
            }
            Assert.InRange(MathF.Abs(totalArea - expectedArea), 0f, MathF.Max(areaTolerance, expectedArea * 1e-3f));
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void SimpleConvexAndCwConvexPolygonsStaySingleValidPiece(bool clockwise)
        {
            var pentagon = new List<V>();
            for (int i = 0; i < 5; i++)
            {
                float a = i * MathF.Tau / 5f;
                pentagon.Add(new V(MathF.Cos(a) * 4f, MathF.Sin(a) * 4f));
            }
            if (clockwise) pentagon.Reverse();

            var pieces = PolygonDecomposition.ConvexPieces(pentagon);
            Assert.Single(pieces);
            AssertValidConvexDecomposition(pentagon, pieces);
        }

        [Theory]
        [InlineData(12, false)]
        [InlineData(64, false)]
        [InlineData(64, true)]
        [InlineData(512, false)]
        public void HighVertexCountConvexPolygonPartitionsLinearlyWithAreaConservation(int vertexCount, bool clockwise)
        {
            var circle = new List<V>(vertexCount);
            for (int i = 0; i < vertexCount; i++)
            {
                float a = i * MathF.Tau / vertexCount;
                circle.Add(new V(MathF.Cos(a) * 10f, MathF.Sin(a) * 10f));
            }
            if (clockwise) circle.Reverse();

            var pieces = PolygonDecomposition.ConvexPieces(circle);
            AssertValidConvexDecomposition(circle, pieces);
            // Direct fan slicing emits ceil((N - 2) / 6) pieces.
            int expectedPieces = (vertexCount - 2 + 5) / 6;
            Assert.Equal(expectedPieces, pieces.Count);
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void ConcaveLShapeAndStarDecomposeCleanlyInBothWindings(bool clockwise)
        {
            var lShape = new List<V>
            {
                new V(0, 0), new V(4, 0), new V(4, 1),
                new V(1, 1), new V(1, 4), new V(0, 4),
            };
            if (clockwise) lShape.Reverse();
            var lPieces = PolygonDecomposition.ConvexPieces(lShape);
            AssertValidConvexDecomposition(lShape, lPieces);
            Assert.InRange(lPieces.Count, 2, 3);

            // 16-point star (32 vertices, 16 reflex corners)
            var star = new List<V>(32);
            for (int i = 0; i < 32; i++)
            {
                float a = i * MathF.Tau / 32f;
                float r = (i & 1) == 0 ? 10f : 4f;
                star.Add(new V(MathF.Cos(a) * r, MathF.Sin(a) * r));
            }
            if (clockwise) star.Reverse();
            var starPieces = PolygonDecomposition.ConvexPieces(star);
            AssertValidConvexDecomposition(star, starPieces);
        }

        [Fact]
        public void HighVertexCountConcaveCombAndSpiralStayValidAndConserveArea()
        {
            // Sawtooth / comb polygon with 400 vertices and 100 deep concave notches.
            const int teeth = 100;
            var comb = new List<V>(teeth * 4 + 2);
            comb.Add(new V(0f, 0f));
            comb.Add(new V(teeth * 2f, 0f));
            for (int i = teeth - 1; i >= 0; i--)
            {
                float x = i * 2f;
                comb.Add(new V(x + 1.8f, 6f));
                comb.Add(new V(x + 1.2f, 6f));
                comb.Add(new V(x + 0.9f, 1.5f));
                comb.Add(new V(x + 0.2f, 1.5f));
            }
            var pieces = PolygonDecomposition.ConvexPieces(comb);
            AssertValidConvexDecomposition(comb, pieces, areaTolerance: 0.1f);

            // Also verify TilePieces on the same large concave outline.
            var tilePieces = PolygonDecomposition.TilePieces(comb);
            AssertValidConvexDecomposition(comb, tilePieces, areaTolerance: 0.1f);
        }

        [Fact]
        public void CollinearCoincidentAndWrapAroundCollinearVerticesAreCleaned()
        {
            // Square with many collinear points along every edge, duplicated consecutive vertices,
            // and a collinear wrap-around vertex at index 0.
            var poly = new List<V>
            {
                new V(2f, 0f), // collinear midpoint on bottom edge (wraps around with last vertex)
                new V(4f, 0f),
                new V(4f, 0f), // exact duplicate
                new V(4f, 1f), new V(4f, 2f), new V(4f, 3f), // collinear chain on right edge
                new V(4f, 4f),
                new V(3f, 4f), new V(2f, 4f), new V(1f, 4f), // collinear chain on top edge
                new V(0f, 4f),
                new V(0f, 2f),
                new V(0f, 0f),
                new V(1f, 0f),
                new V(2f, 0f), // duplicate of index 0
            };

            var pieces = PolygonDecomposition.ConvexPieces(poly);
            Assert.Single(pieces);
            Assert.Equal(4, pieces[0].Count);
            Assert.InRange(MathF.Abs(SignedArea(pieces[0]) - 16f), 0f, 1e-3f);
        }

        [Fact]
        public void DegenerateEmptyAllCollinearAndNanInputsFailSafeWithoutThrowing()
        {
            Assert.Empty(PolygonDecomposition.ConvexPieces(Array.Empty<V>()));
            Assert.Empty(PolygonDecomposition.ConvexPieces(new[] { new V(0, 0), new V(1, 0) }));
            Assert.Empty(PolygonDecomposition.ConvexPieces(new[]
            {
                new V(0, 0), new V(1, 0), new V(2, 0), new V(3, 0), new V(4, 0),
            }));
            Assert.Empty(PolygonDecomposition.ConvexPieces(new[]
            {
                new V(5, 5), new V(5, 5), new V(5, 5), new V(5, 5),
            }));
            Assert.Empty(PolygonDecomposition.ConvexPieces(new[]
            {
                new V(float.NaN, 0), new V(1, 0), new V(1, float.PositiveInfinity),
            }));

            // Valid square with one NaN point sprinkled in still yields a valid triangle or square.
            var withNan = new[]
            {
                new V(float.NaN, 0), new V(0, 0), new V(2, 0), new V(2, 2), new V(0, 2),
            };
            var recovered = PolygonDecomposition.ConvexPieces(withNan);
            Assert.Single(recovered);
            Assert.InRange(MathF.Abs(SignedArea(recovered[0]) - 4f), 0f, 1e-3f);
        }

        [Fact]
        public void ConvexPiecesWithHolesConservesNetAreaAcrossMultipleHoles()
        {
            var outer = new List<V>
            {
                new V(0, 0), new V(10, 0), new V(10, 10), new V(0, 10),
            };
            // Two clockwise holes (each 2x2 = area 4, total hole area = 8 -> net area = 92)
            var hole1 = new List<V>
            {
                new V(2, 2), new V(2, 4), new V(4, 4), new V(4, 2),
            };
            var hole2 = new List<V>
            {
                new V(6, 5), new V(6, 7), new V(8, 7), new V(8, 5),
            };

            var pieces = PolygonDecomposition.ConvexPiecesWithHoles(new List<List<V>> { outer, hole1, hole2 });
            Assert.NotEmpty(pieces);
            float totalArea = 0f;
            foreach (var piece in pieces)
            {
                Assert.InRange(piece.Count, 3, 8);
                float a = SignedArea(piece);
                Assert.True(a > 0f);
                totalArea += a;
                for (int i = 0; i < piece.Count; i++)
                {
                    var p0 = piece[i];
                    var p1 = piece[(i + 1) % piece.Count];
                    var p2 = piece[(i + 2) % piece.Count];
                    Assert.True(Cross(p1 - p0, p2 - p1) >= -1e-4f);
                }
            }
            Assert.InRange(MathF.Abs(totalArea - 92f), 0f, 1e-2f);
        }
    }
}
