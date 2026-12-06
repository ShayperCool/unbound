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
            var point = new B2(0f, 0.54f);
            var manifold = new Manifold();

            for (int i = 0; i < 64; i++)
            {
                polyA.TestPoint(xfA, point);
                CollisionUtils.CollidePolygons(ref manifold, polyA, xfA, polyB, xfB, 0.0005f, false, out _, rounded: true);
            }

            long before = GC.GetAllocatedBytesForCurrentThread();
            int inside = 0;
            for (int i = 0; i < 256; i++)
            {
                if (polyA.TestPoint(xfA, point)) inside++;
                CollisionUtils.CollidePolygons(ref manifold, polyA, xfA, polyB, xfB, 0.0005f, false, out _, rounded: true);
            }
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Equal(0, allocated);
            Assert.Equal(256, inside);
            Assert.True(manifold.PointCount > 0);
        }
    }
}
