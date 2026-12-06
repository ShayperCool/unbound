using System;
using System.Collections.Generic;
using Unbound.Box2D.Collision;
using Unbound.Box2D.Collision.Collider;
using Unbound.Box2D.Collision.Shapes;
using Unbound.Box2D.Common;
using Unbound.Runtime;
using UnityEngine.Tilemaps;
using Xunit;
using B2 = System.Numerics.Vector2;
using B2Settings = Unbound.Box2D.Common.Settings;
using B2Transform = Unbound.Box2D.Common.Transform;

namespace UnityEngine.Tests
{
    public sealed class Physics2DNonBoxSkinTests : IDisposable
    {
        readonly Physics2DMeasuredScope release = new Physics2DMeasuredScope();
        readonly List<Object> objects = new List<Object>();
        readonly float oldSkin = Physics2D.defaultContactOffset;
        readonly bool oldAuto = Physics2D.autoSyncTransforms;
        readonly bool oldStartIn = Physics2D.queriesStartInColliders;
        readonly Vector2 oldGravity = Physics2D.gravity;
        readonly SimulationMode2D oldMode = Physics2D.simulationMode;

        public Physics2DNonBoxSkinTests()
        {
            Physics2D.autoSyncTransforms = false;
            Physics2D.queriesStartInColliders = true;
            Physics2D.gravity = Vector2.zero;
            Physics2D.simulationMode = SimulationMode2D.Script;
            Physics2D.defaultContactOffset = 0.01f;
        }

        public void Dispose()
        {
            foreach (var obj in objects) if (obj) Object.DestroyImmediate(obj);
            Physics2D.defaultContactOffset = oldSkin;
            Physics2D.autoSyncTransforms = oldAuto;
            Physics2D.queriesStartInColliders = oldStartIn;
            Physics2D.gravity = oldGravity;
            Physics2D.simulationMode = oldMode;
            release.Dispose();
        }

        GameObject Root(string name = "nonbox-skin")
        {
            var go = new GameObject(name);
            objects.Add(go);
            return go;
        }

        Tile MakeGridTile(Sprite sprite = null)
        {
            if (sprite == null)
            {
                var tex = new Texture2D(4, 4);
                objects.Add(tex);
                sprite = Sprite.Create(tex, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f), 4f);
                objects.Add(sprite);
            }
            var tile = ScriptableObject.CreateInstance<Tile>();
            objects.Add(tile);
            tile.sprite = sprite;
            tile.colliderType = Tile.ColliderType.Grid;
            return tile;
        }

        [Theory]
        [InlineData("6000.0.71f1", true)]
        [InlineData("6000.3.0f1", false)]
        public void DefaultContactOffsetClampingAndLinearSlopSelectMeasuredRelease(string version, bool measured)
        {
            Physics2DWorld.Reset();
            ProjectInfo.UnityVersion = version;

            Physics2D.defaultContactOffset = -1f;
            Assert.Equal(0.0001f, Physics2D.defaultContactOffset, 6);

            Physics2D.defaultContactOffset = 1.5f;
            Assert.Equal(measured ? 1.0f : 1.5f, Physics2D.defaultContactOffset, 6);

            Physics2D.defaultContactOffset = 0.1f;
            Assert.Equal(0.1f, B2Settings.PolygonRadius, 6);
            Assert.Equal(measured ? 0.005f : 0.05f, B2Settings.LinearSlop, 6);
        }

        [Fact]
        public void PolygonCollider2DCapturesRetainsAndRefreshesSkin()
        {
            Physics2D.defaultContactOffset = 0.01f;
            var go = Root("poly");
            var poly = go.AddComponent<PolygonCollider2D>();
            poly.points = new[] { new Vector2(-2f, -0.5f), new Vector2(2f, -0.5f), new Vector2(2f, 0.5f), new Vector2(-2f, 0.5f) };

            // Changing defaultContactOffset before SyncTransforms still preserves the captured 0.01 skin.
            Physics2D.defaultContactOffset = 0.1f;
            poly.offset = Vector2.zero;
            poly.useDelaunayMesh = false;
            Physics2D.SyncTransforms();
            Assert.Equal(0.01f, poly.m_Fixtures[0].Shape.Radius, 6);

            // Control: changing useDelaunayMesh refreshes to 0.1.
            poly.useDelaunayMesh = true;
            Physics2D.SyncTransforms();
            Assert.Equal(0.1f, poly.m_Fixtures[0].Shape.Radius, 6);

            // Setting points even to the same array refreshes skin.
            Physics2D.defaultContactOffset = 0.02f;
            poly.points = poly.points;
            Physics2D.SyncTransforms();
            Assert.Equal(0.02f, poly.m_Fixtures[0].Shape.Radius, 6);

            // Setting pathCount even to the same value refreshes skin.
            Physics2D.defaultContactOffset = 0.03f;
            poly.pathCount = poly.pathCount;
            Physics2D.SyncTransforms();
            Assert.Equal(0.03f, poly.m_Fixtures[0].Shape.Radius, 6);
        }

        [Fact]
        public void EdgeCollider2DAdjacentUpdatesModifyChainInPlaceWithoutRefreshingSkin()
        {
            Physics2D.defaultContactOffset = 0.01f;
            var go = Root("edge");
            var edge = go.AddComponent<EdgeCollider2D>();
            edge.points = new[] { new Vector2(-2f, 0f), new Vector2(2f, 0f) };
            edge.edgeRadius = 0.05f;
            Physics2D.SyncTransforms();
            var chain = Assert.IsType<ChainShape>(edge.m_Fixtures[0].Shape);
            Assert.Equal(0.06f, chain.Radius, 6);

            Physics2D.defaultContactOffset = 0.1f;
            edge.edgeRadius = 0.05f;
            edge.useAdjacentStartPoint = true;
            edge.adjacentStartPoint = new Vector2(-3f, 0.5f);
            edge.useAdjacentEndPoint = true;
            edge.adjacentEndPoint = new Vector2(3f, -0.5f);
            Physics2D.SyncTransforms();

            Assert.Same(chain, edge.m_Fixtures[0].Shape);
            Assert.Equal(0.06f, chain.Radius, 6);
            Assert.True(chain.HasPrevVertex);
            Assert.True(chain.HasNextVertex);
            Assert.Equal(-3f, chain.PrevVertex.X, 5);
            Assert.Equal(0.5f, chain.PrevVertex.Y, 5);
            Assert.Equal(3f, chain.NextVertex.X, 5);
            Assert.Equal(-0.5f, chain.NextVertex.Y, 5);

            // Control: changing edgeRadius refreshes skin.
            edge.edgeRadius = 0.08f;
            Physics2D.SyncTransforms();
            Assert.Equal(0.18f, edge.m_Fixtures[0].Shape.Radius, 6);
        }

        [Fact]
        public void CompositeCollider2DEnableOffsetAndManualGenerationControlSkin()
        {
            Physics2D.defaultContactOffset = 0.01f;
            var go = Root("comp");
            go.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static;
            var src = go.AddComponent<BoxCollider2D>();
            src.size = new Vector2(4f, 1f);
            src.compositeOperation = Collider2D.CompositeOperation.Merge;
            var comp = go.AddComponent<CompositeCollider2D>();
            comp.geometryType = CompositeCollider2D.GeometryType.Outlines;
            comp.generationType = CompositeCollider2D.GenerationType.Manual;
            comp.edgeRadius = 0.05f;
            comp.GenerateGeometry();
            Physics2D.SyncTransforms();
            Assert.Equal(0.06f, comp.m_Fixtures[0].Shape.Radius, 6);

            Physics2D.defaultContactOffset = 0.1f;
            // Control: enabled toggle is a no-op and Manual edgeRadius edit retains geometry & skin.
            comp.enabled = false;
            Assert.True(comp.enabled);
            comp.edgeRadius = 0.08f;
            Physics2D.SyncTransforms();
            Assert.Equal(0.06f, comp.m_Fixtures[0].Shape.Radius, 6);

            // GenerateGeometry applies both new edgeRadius and new contact offset.
            comp.GenerateGeometry();
            Physics2D.SyncTransforms();
            Assert.Equal(0.18f, comp.m_Fixtures[0].Shape.Radius, 6);

            // Offset shifts composite fixtures and refreshes skin.
            Physics2D.defaultContactOffset = 0.02f;
            comp.offset = new Vector2(0f, 0.25f);
            Physics2D.SyncTransforms();
            Assert.Equal(0.10f, comp.m_Fixtures[0].Shape.Radius, 6);
            Assert.Equal(0.25f, comp.bounds.center.y, 4);

            // Deactivate/reactivate refreshes skin even when enabled toggle did not.
            Physics2D.defaultContactOffset = 0.04f;
            go.SetActive(false);
            go.SetActive(true);
            Physics2D.SyncTransforms();
            Assert.Equal(0.12f, comp.m_Fixtures[0].Shape.Radius, 6);
        }

        [Fact]
        public void TilemapCollider2DIncrementalChangesPreserveUnchangedTileSkin()
        {
            var tile = MakeGridTile();
            var twin = MakeGridTile(tile.sprite);
            Physics2D.defaultContactOffset = 0.01f;

            var grid = Root("grid");
            grid.AddComponent<Grid>();
            var layer = new GameObject("tilemap", typeof(Tilemap));
            layer.transform.SetParent(grid.transform, false);
            var map = layer.GetComponent<Tilemap>();
            map.SetTile(new Vector3Int(0, 0, 0), tile);
            map.SetTile(new Vector3Int(3, 0, 0), tile);
            var col = layer.AddComponent<TilemapCollider2D>();
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();

            Physics2D.defaultContactOffset = 0.1f;
            // Identical twin tile is a no-op and retains 0.01 skin.
            map.SetTile(new Vector3Int(0, 0, 0), twin);
            col.ProcessTilemapChanges();
            Assert.Equal(0.01f, col.m_Fixtures[0].Shape.Radius, 6);

            // Incremental edit: tile (0,0,0) keeps 0.01 while re-added (3,0,0) and new (6,0,0) take 0.1.
            map.SetTile(new Vector3Int(3, 0, 0), null);
            col.ProcessTilemapChanges();
            map.SetTile(new Vector3Int(3, 0, 0), tile);
            map.SetTile(new Vector3Int(6, 0, 0), tile);
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();

            Assert.Equal(3, col.m_Fixtures.Count);
            Assert.Equal(0.01f, col.m_Fixtures[0].Shape.Radius, 6);
            Assert.Equal(0.1f, col.m_Fixtures[1].Shape.Radius, 6);
            Assert.Equal(0.1f, col.m_Fixtures[2].Shape.Radius, 6);

            // Full rebuild via extrusionFactor edit refreshes all tiles including tile 0.
            col.extrusionFactor = 0.01f;
            Physics2D.SyncTransforms();
            Assert.Equal(0.1f, col.m_Fixtures[0].Shape.Radius, 6);
        }

        [Theory]
        [InlineData("6000.0.71f1", true)]
        [InlineData("6000.3.0f1", false)]
        public void RoundedPolygonTestPointAndSmallCircleCastSelectMeasuredRelease(string version, bool measured)
        {
            Physics2DWorld.Reset();
            ProjectInfo.UnityVersion = version;
            Physics2D.defaultContactOffset = 0.01f;

            var boxGo = Root("boxR");
            var box = boxGo.AddComponent<BoxCollider2D>();
            box.size = new Vector2(2f, 1f);
            box.edgeRadius = 0.05f;
            Physics2D.SyncTransforms();

            float diagIn = 0.048f / Mathf.Sqrt(2f);
            float diagOut = 0.052f / Mathf.Sqrt(2f);
            Assert.Equal(measured, box.OverlapPoint(new Vector2(0f, 0.548f)));
            Assert.False(box.OverlapPoint(new Vector2(0f, 0.552f)));
            Assert.Equal(measured, box.OverlapPoint(new Vector2(1f + diagIn, 0.5f + diagIn)));
            Assert.False(box.OverlapPoint(new Vector2(1f + diagOut, 0.5f + diagOut)));

            // Small circle (r = 0.04) cast at defaultContactOffset = 0.1 uses actual radius on measured release.
            Object.DestroyImmediate(boxGo);
            var circleGo = Root("small");
            circleGo.AddComponent<CircleCollider2D>().radius = 0.04f;
            Physics2D.SyncTransforms();
            Physics2D.defaultContactOffset = 0.1f;
            var hit = Physics2D.BoxCast(new Vector2(0f, 4f), new Vector2(0.8f, 0.6f), 0f, Vector2.down, 6f);
            Assert.NotNull(hit.collider);
            Assert.Equal(measured ? 0.0325f : 0.0625f, hit.point.y, 4);
        }

        [Fact]
        public void UnattachedStaticColliderCastHonorsIgnoreSiblingColliders()
        {
            var a = Root("A").AddComponent<PolygonCollider2D>();
            a.points = new[] { new Vector2(-1f, -0.5f), new Vector2(1f, -0.5f), new Vector2(1f, 0.5f), new Vector2(-1f, 0.5f) };
            var bGo = Root("B");
            bGo.transform.position = new Vector3(0f, 3f, 0f);
            var b = bGo.AddComponent<PolygonCollider2D>();
            b.points = a.points;
            Physics2D.SyncTransforms();

            var hits = new RaycastHit2D[4];
            Assert.Equal(0, b.Cast(Vector2.down, hits, 5f, ignoreSiblingColliders: true));
            Assert.Equal(1, b.Cast(Vector2.down, hits, 5f, ignoreSiblingColliders: false));
            Assert.Same(a, hits[0].collider);
        }

        [Fact]
        public void RoundedPolygonTestPointAndCollidePolygonsAllocateZeroBytes()
        {
            var polyA = new PolygonShape();
            polyA.SetAsBox(1f, 0.5f);
            polyA.Radius = 0.06f;
            var polyB = new PolygonShape();
            polyB.SetAsBox(1f, 0.5f);
            polyB.Radius = 0.01f;
            var xfA = new B2Transform(B2.Zero, 0f);
            var xfB = new B2Transform(new B2(0f, 1.05f), 0f);
            var xfCorner = new B2Transform(new B2(2.02f, 1.02f), 0f);
            var point = new B2(0f, 0.54f);
            var manifold = new Manifold();
            var cornerManifold = new Manifold();

            for (int i = 0; i < 64; i++)
            {
                polyA.TestPoint(xfA, point);
                CollisionUtils.CollidePolygons(ref manifold, polyA, xfA, polyB, xfB, 0.0005f, false, out _, rounded: true);
                CollisionUtils.CollidePolygons(ref cornerManifold, polyA, xfA, polyB, xfCorner, 0.0005f, false, out _, rounded: true);
            }

            long before = GC.GetAllocatedBytesForCurrentThread();
            int inside = 0;
            for (int i = 0; i < 256; i++)
            {
                if (polyA.TestPoint(xfA, point)) inside++;
                CollisionUtils.CollidePolygons(ref manifold, polyA, xfA, polyB, xfB, 0.0005f, false, out _, rounded: true);
                CollisionUtils.CollidePolygons(ref cornerManifold, polyA, xfA, polyB, xfCorner, 0.0005f, false, out _, rounded: true);
            }
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Equal(0, allocated);
            Assert.Equal(256, inside);
            Assert.True(manifold.PointCount > 0);
            Assert.Equal(1, cornerManifold.PointCount);
            Assert.Equal(ManifoldType.Circles, cornerManifold.Type);
        }

        [Fact]
        public void RoundedPolygonCornerToCornerContactsDistanceCastAndDynamicsMatch()
        {
            Physics2D.defaultContactOffset = 0.01f;
            var goA = Root("cornerA");
            var boxA = goA.AddComponent<BoxCollider2D>();
            boxA.size = new Vector2(2f, 1f);
            boxA.edgeRadius = 0.05f;

            var goB = Root("cornerB");
            goB.transform.position = new Vector3(2.02f, 1.02f, 0f);
            var polyB = goB.AddComponent<PolygonCollider2D>();
            polyB.points = new[] { new Vector2(-1f, -0.5f), new Vector2(1f, -0.5f), new Vector2(1f, 0.5f), new Vector2(-1f, 0.5f) };
            Physics2D.SyncTransforms();

            // Corner distance sqrt(0.02^2 + 0.02^2) = 0.028284 < totalRadius 0.07 => penetration -0.041716.
            var dist = Physics2D.Distance(boxA, polyB);
            Assert.True(dist.isValid);
            Assert.True(dist.isOverlapped);
            Assert.Equal(Mathf.Sqrt(0.0008f) - 0.07f, dist.distance, 4);
            Assert.Equal(Mathf.Sqrt(0.5f), dist.normal.x, 4);
            Assert.Equal(Mathf.Sqrt(0.5f), dist.normal.y, 4);

            var hits = new RaycastHit2D[4];
            Assert.Equal(1, polyB.Cast(new Vector2(-1f, -1f).normalized, hits, 2f, ignoreSiblingColliders: false));
            Assert.Equal(0f, hits[0].distance, 4);
            Assert.Equal(Mathf.Sqrt(0.5f), hits[0].normal.x, 4);
            Assert.Equal(Mathf.Sqrt(0.5f), hits[0].normal.y, 4);

            // Control: outside rounded corner (2.06, 1.06 => distance 0.08485 > 0.07) is separated.
            goB.transform.position = new Vector3(2.06f, 1.06f, 0f);
            Physics2D.SyncTransforms();
            var miss = Physics2D.Distance(boxA, polyB);
            Assert.False(miss.isOverlapped);
            Assert.True(miss.distance > 0.01f);

            // Dynamic corner impact stops cleanly instead of tunneling.
            goB.transform.position = new Vector3(2.08f, 1.08f, 0f);
            var rb = goB.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Dynamic;
            rb.freezeRotation = true;
            rb.sleepMode = RigidbodySleepMode2D.NeverSleep;
            rb.linearVelocity = new Vector2(-1f, -1f);
            Physics2D.SyncTransforms();

            for (int i = 0; i < 10; i++) Physics2D.Simulate(0.02f);
            Assert.True(rb.position.x > 2.04f && rb.position.y > 1.04f);
            Assert.InRange(rb.linearVelocity.magnitude, 0f, 1e-3f);
        }

        [Fact]
        public void RoundedOctagonTestPointMatchesMeasuredEarlyReturn()
        {
            Physics2D.defaultContactOffset = 0.06f;
            var go = Root("oct");
            var poly = go.AddComponent<PolygonCollider2D>();
            poly.CreatePrimitive(8);
            Physics2D.SyncTransforms();
            Physics2D.defaultContactOffset = 0.01f; // effective margin = 0.05

            var pts = poly.points;
            float area2 = 0f;
            for (int i = 0; i < pts.Length; i++)
            {
                var a = pts[i];
                var b = pts[(i + 1) % pts.Length];
                area2 += a.x * b.y - b.x * a.y;
            }
            if (area2 < 0f) Array.Reverse(pts);
            var v0 = pts[0];
            var v1 = pts[1];
            var v2 = pts[2];
            var t0 = (v1 - v0).normalized;
            var n0 = new Vector2(t0.y, -t0.x);
            var t1 = (v2 - v1).normalized;
            var n1 = new Vector2(t1.y, -t1.x);

            Assert.False(poly.OverlapPoint(v1 + 0.04f * t1 + 0.045f * n1));
            Assert.True(poly.OverlapPoint(0.5f * (v0 + v1) + 0.045f * n0));
            Assert.True(poly.OverlapPoint(0.5f * (v1 + v2) + 0.045f * n1));
            Assert.False(poly.OverlapPoint(0.5f * (v1 + v2) + 0.055f * n1));
            Assert.True(poly.OverlapPoint(v1 + 0.045f * (n0 + n1).normalized));
        }

        [Fact]
        public void QueriesStartInCollidersFalseSkipsPerProxyOnMultiFixtureColliders()
        {
            var tile = MakeGridTile();
            var grid = Root("multiGrid");
            grid.AddComponent<Grid>();
            var layer = new GameObject("multiTilemap", typeof(Tilemap));
            layer.transform.SetParent(grid.transform, false);
            var map = layer.GetComponent<Tilemap>();
            map.SetTile(new Vector3Int(0, 0, 0), tile);
            map.SetTile(new Vector3Int(2, 0, 0), tile);
            var tc = layer.AddComponent<TilemapCollider2D>();
            tc.ProcessTilemapChanges();
            Physics2D.SyncTransforms();

            Physics2D.queriesStartInColliders = true;
            var hitIn = Physics2D.BoxCast(new Vector2(0.5f, 0.5f), new Vector2(0.2f, 0.2f), 0f, Vector2.right, 5f);
            Assert.Same(tc, hitIn.collider);
            Assert.Equal(0f, hitIn.distance, 4);

            Physics2D.queriesStartInColliders = false;
            var hitNext = Physics2D.BoxCast(new Vector2(0.5f, 0.5f), new Vector2(0.2f, 0.2f), 0f, Vector2.right, 5f);
            Assert.Same(tc, hitNext.collider);
            Assert.True(hitNext.distance > 1.3f && hitNext.distance < 1.5f);
            Object.DestroyImmediate(grid);

            var polyGo = Root("multiPoly");
            var poly = polyGo.AddComponent<PolygonCollider2D>();
            poly.pathCount = 2;
            poly.SetPath(0, new[] { new Vector2(-0.5f, -0.5f), new Vector2(0.5f, -0.5f), new Vector2(0.5f, 0.5f), new Vector2(-0.5f, 0.5f) });
            poly.SetPath(1, new[] { new Vector2(2.5f, -0.5f), new Vector2(3.5f, -0.5f), new Vector2(3.5f, 0.5f), new Vector2(2.5f, 0.5f) });
            Physics2D.SyncTransforms();

            var polyHit = Physics2D.BoxCast(new Vector2(0f, 0f), new Vector2(0.2f, 0.2f), 0f, Vector2.right, 5f);
            Assert.Same(poly, polyHit.collider);
            Assert.True(polyHit.distance > 2.3f && polyHit.distance < 2.5f);
        }

        [Fact]
        public void CompositeCollider2DManualVertexDistanceRetainsGeneratedValueUntilRegenerate()
        {
            var go = Root("compManualVdist");
            go.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static;
            var src = go.AddComponent<BoxCollider2D>();
            src.size = new Vector2(0.2f, 0.2f);
            src.compositeOperation = Collider2D.CompositeOperation.Merge;
            var comp = go.AddComponent<CompositeCollider2D>();
            comp.geometryType = CompositeCollider2D.GeometryType.Outlines;
            comp.generationType = CompositeCollider2D.GenerationType.Manual;
            comp.vertexDistance = 0.001f;
            comp.GenerateGeometry();
            Physics2D.SyncTransforms();
            Assert.Single(comp.m_Fixtures);

            // Editing vertexDistance in Manual mode followed by offset keeps the generated vertexDistance.
            comp.vertexDistance = 1f;
            comp.offset = new Vector2(0f, 0.1f);
            Physics2D.SyncTransforms();
            Assert.Single(comp.m_Fixtures);

            // Explicit GenerateGeometry() applies the new vertexDistance.
            comp.GenerateGeometry();
            Physics2D.SyncTransforms();
            Assert.Empty(comp.m_Fixtures);
        }
    }
}
