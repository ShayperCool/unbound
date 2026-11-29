using System;
using System.Collections.Generic;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The shapes 2D colliders take when added to an object with a renderer (Unity
    /// 6000.0.71f1 Editor rules, tests/projects/spriteoutlines).</summary>
    public sealed class Collider2DFitTests : IDisposable
    {
        readonly Physics2DMeasuredScope release = new Physics2DMeasuredScope();
        readonly List<Object> objects = new List<Object>();

        /// <summary>A 40x20 texel sprite at 20 pixels per unit, pivot (0.25, 0.75): bounds 2 x 1
        /// units centred (0.5, -0.25) from the pivot.</summary>
        Sprite OffCentre()
        {
            var texture = new Texture2D(40, 20); objects.Add(texture);
            var sprite = Sprite.Create(texture, new Rect(0, 0, 40, 20), new Vector2(.25f, .75f), 20); objects.Add(sprite);
            return sprite;
        }

        GameObject Sprited(Sprite sprite, bool flipX, bool flipY)
        {
            var go = new GameObject("sprited"); objects.Add(go);
            var renderer = go.AddComponent<SpriteRenderer>();
            renderer.sprite = sprite; renderer.flipX = flipX; renderer.flipY = flipY;
            return go;
        }

        static void Near(Vector2 expected, Vector2 actual)
        {
            Assert.Equal(expected.x, actual.x, 5);
            Assert.Equal(expected.y, actual.y, 5);
        }

        [Fact]
        public void BoundsColliderShapesFollowTheFlippedSprite()
        {
            var sprite = OffCentre();
            var plain = Sprited(sprite, false, false);
            var box = plain.AddComponent<BoxCollider2D>();
            Near(new Vector2(2, 1), box.size); Near(new Vector2(.5f, -.25f), box.offset);
            var flipped = Sprited(sprite, true, true);
            flipped.transform.localScale = new Vector3(3, .5f, 1);
            flipped.transform.rotation = Quaternion.Euler(0, 0, 40);
            Near(new Vector3(-.5f, .25f, 0), flipped.GetComponent<SpriteRenderer>().localBounds.center);
            var circle = flipped.AddComponent<CircleCollider2D>();
            Assert.Equal(1f, circle.radius, 5); Near(new Vector2(-.5f, .25f), circle.offset);
            var capsule = flipped.AddComponent<CapsuleCollider2D>();
            Near(new Vector2(2, 1), capsule.size); Near(new Vector2(-.5f, .25f), capsule.offset);
            var edge = flipped.AddComponent<EdgeCollider2D>();
            Near(new Vector2(-1.5f, .25f), edge.points[0]); Near(new Vector2(.5f, .25f), edge.points[1]);
            var flippedBox = flipped.AddComponent<BoxCollider2D>();
            Near(new Vector2(-.5f, .25f), flippedBox.offset);
        }

        [Fact]
        public void ABoxFitsTheSimpleSpriteWhileTheOthersFitTheDrawnSize()
        {
            var go = Sprited(OffCentre(), true, false);
            var renderer = go.GetComponent<SpriteRenderer>();
            renderer.drawMode = SpriteDrawMode.Sliced;
            renderer.size = new Vector2(4, 2);
            var box = go.AddComponent<BoxCollider2D>();
            Near(new Vector2(2, 1), box.size); Near(new Vector2(-.5f, -.25f), box.offset);
            var circle = go.AddComponent<CircleCollider2D>();
            Assert.Equal(2f, circle.radius, 5); Near(new Vector2(-1f, -.5f), circle.offset);
        }

        [Fact]
        public void WithoutBoundsTheDefaultsStay()
        {
            var empty = new GameObject("empty"); objects.Add(empty);
            Near(Vector2.one, empty.AddComponent<BoxCollider2D>().size);
            Assert.Equal(.5f, empty.AddComponent<CircleCollider2D>().radius);
            var polygon = empty.AddComponent<PolygonCollider2D>();
            Near(new Vector2(0, 1), polygon.GetPath(0)[0]);
            // A sprite renderer without a sprite: the box takes the empty sprite bounds, kept at the
            // smallest size; the others keep their defaults.
            var noSprite = new GameObject("noSprite"); objects.Add(noSprite);
            noSprite.AddComponent<SpriteRenderer>();
            Near(new Vector2(.0001f, .0001f), noSprite.AddComponent<BoxCollider2D>().size);
            Near(new Vector2(.5f, 1), noSprite.AddComponent<CapsuleCollider2D>().size);
            // A renderer added after the collider changes nothing.
            var later = new GameObject("later"); objects.Add(later);
            var box = later.AddComponent<BoxCollider2D>();
            later.AddComponent<SpriteRenderer>().sprite = OffCentre();
            Near(Vector2.one, box.size);
        }

        [Fact]
        public void APolygonWithoutASpriteOutlineCirclesTheBounds()
        {
            // Without the engine host the sprite has no traced outline: a pentagon around the
            // flipped bounds, radius the larger half extent.
            var go = Sprited(OffCentre(), false, true);
            var points = go.AddComponent<PolygonCollider2D>().GetPath(0);
            Assert.Equal(5, points.Length);
            Near(new Vector2(.5f, 1.25f), points[0]);
            Near(new Vector2(.5f - Mathf.Sin(2f * Mathf.PI / 5), .25f + Mathf.Cos(2f * Mathf.PI / 5)), points[1]);
        }

        [Fact]
        public void FittedShapesKeepTheirLimits()
        {
            GameObject Bounded(Vector3 centre, Vector3 size)
            {
                var go = Sprited(OffCentre(), false, false);
                go.GetComponent<SpriteRenderer>().localBounds = new Bounds(centre, size);
                return go;
            }
            // An edge spans bounds from about 1.005e-4 wide; narrower ones keep the default edge.
            var narrow = Bounded(new Vector3(.5f, .25f, 0), new Vector3(1.004e-4f, 2, 0)).AddComponent<EdgeCollider2D>();
            Near(new Vector2(-.5f, 0), narrow.points[0]); Near(new Vector2(.5f, 0), narrow.points[1]);
            var spanned = Bounded(new Vector3(.5f, .25f, 0), new Vector3(1.006e-4f, 2, 0)).AddComponent<EdgeCollider2D>();
            Assert.Equal(.5f - 1.006e-4f / 2, spanned.points[0].x, 6); Assert.Equal(.25f, spanned.points[0].y, 5);
            Assert.Equal(.5f + 1.006e-4f / 2, spanned.points[1].x, 6);
            // A circle's radius stops at 1e6.
            Assert.Equal(1e6f, Bounded(new Vector3(3, -1, 0), new Vector3(4e6f, 1, 0)).AddComponent<CircleCollider2D>().radius);
            // A centre that is not a number: zero offsets, edge ends at the origin.
            var nan = Bounded(new Vector3(float.NaN, .5f, 0), new Vector3(2, 1, 0));
            Near(Vector2.zero, nan.AddComponent<BoxCollider2D>().offset);
            Near(Vector2.zero, nan.AddComponent<CircleCollider2D>().offset);
            Near(Vector2.zero, nan.AddComponent<EdgeCollider2D>().points[1]);
            // With no sprite outline, invalid projected bounds yield five points at the origin.
            var polygon = nan.AddComponent<PolygonCollider2D>();
            var pentagon = polygon.GetPath(0);
            Assert.Equal(5, pentagon.Length);
            Assert.All(pentagon, point => Assert.Equal(Vector2.zero, point));
            Assert.Equal(0, polygon.shapeCount);
            Assert.Equal(ColliderErrorState2D.None, polygon.errorState);
        }

        [Theory]
        [InlineData(TestRelease.Measured, ColliderErrorState2D.None)]
        [InlineData(TestRelease.Unmeasured, ColliderErrorState2D.NoShapes)]
        public void CoincidentPolygonPathsKeepTheirPoints(string version, ColliderErrorState2D expectedError)
        {
            using var pin = TestRelease.Pin(version);
            var owner = new GameObject("polygon"); objects.Add(owner);
            var polygon = owner.AddComponent<PolygonCollider2D>();
            var point = new Vector2(2, 3);
            var coincident = new[] { point, point, point };
            polygon.points = coincident;
            polygon.pathCount = 2;
            polygon.SetPath(1, coincident);
            Assert.Equal(coincident, polygon.points);
            Assert.Equal(coincident, polygon.GetPath(1));
            Assert.Equal(0, polygon.shapeCount);
            Assert.Equal(expectedError, polygon.errorState);

            polygon.SetPath(0, new[] { Vector2.zero, Vector2.right, Vector2.up });
            Assert.Equal(1, polygon.shapeCount);
            Assert.Equal(ColliderErrorState2D.None, polygon.errorState);

            polygon.pathCount = 0;
            Assert.Equal(0, polygon.shapeCount);
            Assert.Equal(ColliderErrorState2D.NoShapes, polygon.errorState);
        }

        [Theory]
        [InlineData(0)]
        [InlineData(2)]
        public void ShortPolygonPathsDependOnTheirOrder(int shortPathLength)
        {
            var owner = new GameObject("polygon"); objects.Add(owner);
            var polygon = owner.AddComponent<PolygonCollider2D>();
            var point = new Vector2(2, 3);
            var coincident = new[] { point, point, point };
            var shortPath = shortPathLength == 0 ? Array.Empty<Vector2>() : new[] { Vector2.zero, Vector2.right };

            polygon.pathCount = 2;
            polygon.SetPath(0, coincident);
            if (shortPath.Length > 0) polygon.SetPath(1, shortPath);
            Assert.Equal(coincident, polygon.GetPath(0));
            Assert.Equal(shortPath, polygon.GetPath(1));
            Assert.Equal(0, polygon.shapeCount);
            Assert.Equal(ColliderErrorState2D.None, polygon.errorState);

            polygon.pathCount = 0;
            polygon.pathCount = 2;
            if (shortPath.Length > 0) polygon.SetPath(0, shortPath);
            polygon.SetPath(1, coincident);
            Assert.Equal(shortPath, polygon.GetPath(0));
            Assert.Equal(coincident, polygon.GetPath(1));
            Assert.Equal(0, polygon.shapeCount);
            Assert.Equal(ColliderErrorState2D.NoShapes, polygon.errorState);
        }

        [Fact]
        public void PrimitivesAndSizesAreThoseUnityKeeps()
        {
            var go = new GameObject("shaped"); objects.Add(go);
            var polygon = go.AddComponent<PolygonCollider2D>();
            polygon.CreatePrimitive(3, new Vector2(2, 1), new Vector2(1, -1));
            var points = polygon.GetPath(0);
            Near(new Vector2(1, 0), points[0]);
            Near(new Vector2(1 - 2 * Mathf.Sin(2f * Mathf.PI / 3), -1 + Mathf.Cos(2f * Mathf.PI / 3)), points[1]);
            var box = go.AddComponent<BoxCollider2D>();
            box.size = new Vector2(-3, 0);
            Near(new Vector2(.0001f, .0001f), box.size);
            var capsule = go.AddComponent<CapsuleCollider2D>();
            capsule.size = new Vector2(2, -1);
            Near(new Vector2(2, .0001f), capsule.size);
            var circle = go.AddComponent<CircleCollider2D>();
            circle.radius = 1e7f;
            Assert.Equal(1e6f, circle.radius);
            circle.radius = -3;
            Assert.Equal(.0001f, circle.radius);
        }

        public void Dispose()
        {
            foreach (var value in objects) if (value) Object.DestroyImmediate(value);
            release.Dispose();
        }
    }
}
